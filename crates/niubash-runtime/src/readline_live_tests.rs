use super::*;

#[test]
fn control_bytes_map_to_the_terminal_chord() {
    assert_eq!(
        key_from_byte(0x07),
        (KeyModifiers::CONTROL, KeyCode::Char('g'))
    );
    assert_eq!(key_from_byte(0x09), (KeyModifiers::NONE, KeyCode::Tab));
    assert_eq!(
        key_from_byte(0x7f),
        (KeyModifiers::NONE, KeyCode::Backspace)
    );
    assert_eq!(
        key_from_byte(0xfe),
        (KeyModifiers::NONE, KeyCode::Char('\u{fe}'))
    );
}

#[test]
fn meta_path_folds_to_one_alt_binding() {
    assert_eq!(
        keys_from_path(&[0x1b, b'f']),
        Some(vec![(KeyModifiers::ALT, KeyCode::Char('f'))])
    );
    assert_eq!(
        keys_from_path(&[0x18, b'r']),
        Some(vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('r')),
        ])
    );
}

#[test]
fn payload_round_trips() {
    let payload = payload_for(ROOT_EMACS, &[0xfe]);
    assert_eq!(parse_payload(&payload), Some((ROOT_EMACS, vec![0xfe])));
    assert_eq!(parse_payload("__niu_readline_abi zz 00"), None);
    assert_eq!(parse_payload("__niu_readline_abi 0 0"), None);
}

// The ABI keymaps and line globals are process-wide; serialize the
// tests that mutate them and initialize/capture the pristine baseline
// exactly once, mirroring `main()`'s startup order.
static ABI_TEST_LOCK: Mutex<()> = Mutex::new(());

fn lock_abi() -> std::sync::MutexGuard<'static, ()> {
    let guard = ABI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let _ = unsafe { readline::rl_initialize() };
    capture_baseline();
    guard
}

#[test]
fn pristine_leaves_are_unique_and_sorted_by_raw_path() {
    let _guard = lock_abi();
    let entries = baseline();
    assert!(!entries.is_empty());
    assert!(entries.windows(2).all(|pair| pair[0].key() < pair[1].key()));
}

#[test]
fn ordered_scan_keeps_prefix_shadows_depth_limit_and_macro_bytes() {
    let empty = readline::KeymapEntry {
        r#type: readline::ISFUNC,
        function: ptr::null_mut(),
    };
    // Function addresses are opaque identities to the scanner, never invoked.
    let mut token = 0u8;
    let function = readline::KeymapEntry {
        r#type: readline::ISFUNC,
        function: ptr::addr_of_mut!(token).cast(),
    };
    let mut text = [0xfeu8, b'!', 0];
    let mut maps = vec![[empty; readline::KEYMAP_SIZE]; MAX_KEYMAP_DEPTH + 2];
    maps[0][readline::ANYOTHERKEY] = function; // no prefix, ignored
    maps[0][255] = readline::KeymapEntry {
        r#type: readline::ISMACR,
        function: text.as_mut_ptr().cast(),
    };
    maps[1][readline::ANYOTHERKEY] = function;
    maps[1][1] = function;
    maps[MAX_KEYMAP_DEPTH][255] = function;
    maps[MAX_KEYMAP_DEPTH + 1][1] = function; // beyond the scan depth
    for depth in (0..=MAX_KEYMAP_DEPTH).rev() {
        let child = maps[depth + 1].as_mut_ptr().cast();
        maps[depth][0] = readline::KeymapEntry {
            r#type: readline::ISKMAP,
            function: child,
        };
    }
    let mut leaves = Vec::new();
    collect_map(
        maps[0].as_mut_ptr(),
        [0; MAX_KEYMAP_DEPTH + 1],
        &mut leaves,
        ROOT_EMACS,
        0,
    );
    let mut deep = vec![0; MAX_KEYMAP_DEPTH];
    deep.push(255);
    assert_eq!(
        leaves
            .iter()
            .map(|l| l.key().1.to_vec())
            .collect::<Vec<_>>(),
        vec![vec![0], deep, vec![0, 1], vec![255]]
    );
    text.fill(0);
    assert_eq!(leaves[3].slot, AbiSlot::Macro(vec![0xfe, b'!']));
}

#[test]
fn ordered_merge_preserves_host_unbinds_long_keys_and_fingerprint() {
    let leaf = |root, byte, function| {
        let mut path = [0; MAX_KEYMAP_DEPTH + 1];
        path[0] = byte;
        KeymapLeaf {
            root,
            path,
            len: 1,
            slot: AbiSlot::Function(function),
        }
    };
    let defaults = [
        leaf(ROOT_EMACS, b'a', 1),
        leaf(ROOT_EMACS, b'b', 2),
        leaf(ROOT_EMACS, b'c', 3),
        leaf(ROOT_VI_INSERT, b'a', 1),
    ];
    let live = [
        leaf(ROOT_EMACS, b'b', 20),
        leaf(ROOT_EMACS, b'c', 30),
        leaf(ROOT_EMACS, b'd', 40),
    ];
    let long = vec![b'x'; MAX_KEYMAP_DEPTH + 2];
    let mirror = BTreeMap::from([
        ((ROOT_EMACS, vec![b'a']), None),
        ((ROOT_EMACS, vec![b'b']), Some(AbiSlot::Function(20))),
        ((ROOT_EMACS, vec![b'c']), None),
        ((ROOT_EMACS, long.clone()), Some(AbiSlot::Function(77))),
    ]);
    let state = diff_maps(&defaults, &mirror, &live);
    assert_eq!(state.bindings.len(), 2);
    assert_eq!(state.bindings[0].payload, payload_for(ROOT_EMACS, b"c"));
    assert_eq!(state.bindings[1].payload, payload_for(ROOT_EMACS, b"d"));
    assert_eq!(state.unbinds.len(), 2);
    assert_eq!(state.unbinds[0].keys.len(), long.len());
    assert_eq!(state.unbinds[1].mode, KeymapMode::ViInsert);
    // Rebuild the legacy fingerprint from owned keys in BTreeSet order.
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    for (root, path, slot) in [
        (ROOT_EMACS, vec![b'c'], Some(AbiSlot::Function(30))),
        (ROOT_EMACS, vec![b'd'], Some(AbiSlot::Function(40))),
        (ROOT_EMACS, long, None),
        (ROOT_VI_INSERT, vec![b'a'], None),
    ] {
        (root, path).hash(&mut hash);
        slot.as_ref().hash(&mut hash);
    }
    assert_eq!(state.fingerprint, hash.finish());
}

#[test]
fn octal_spelling_round_trips_every_byte() {
    let _guard = lock_abi();
    for byte in 0u8..=255 {
        let spelling = octal_spelling(&[byte]);
        let translated = translate_keyseq(&spelling).expect("translated byte");
        assert_eq!(translated, vec![byte], "byte {byte:#04x} -> {spelling}");
    }
}

#[test]
fn host_bind_is_visible_to_function_of_keyseq_and_reverted() {
    let _guard = lock_abi();
    let keyseq = "\\C-o";
    let path = translate_keyseq(keyseq).unwrap();
    let named = unsafe {
        let name = CString::new("dump-variables").unwrap();
        readline::rl_named_function(name.as_ptr()).expect("dump-variables")
    };
    let entries = vec![rubash::api::BindEntryView {
        keyseq: keyseq.to_string(),
        bytes: path.clone(),
        kind: rubash::api::BindKindView::Function {
            name: "dump-variables".to_string(),
        },
        keymap: "emacs-standard".to_string(),
        dump: String::new(),
    }];
    assert!(sync_host_keymap(&entries, &[]));
    let seen = unsafe {
        // `rl_function_of_keyseq` takes RAW key bytes (GNU does not
        // translate a bind spelling there).
        let raw = CString::new(path.clone()).unwrap();
        let mut kind: c_int = -1;
        readline::rl_function_of_keyseq(raw.as_ptr(), ptr::null_mut(), &mut kind)
    };
    assert_eq!(seen.map(|function| function as usize), Some(named as usize));
    assert_eq!(
        plugin_state().bindings,
        Vec::new(),
        "the host mirror must not look like a plugin bind"
    );

    // `bind -r`: the tombstone clears the slot for ABI consumers.
    assert!(sync_host_keymap(
        &[],
        &[rubash::api::BindRemovalView {
            keyseq: keyseq.to_string(),
            bytes: path.clone(),
            keymap: "emacs-standard".to_string(),
        }]
    ));
    let cleared = unsafe {
        let raw = CString::new(path.clone()).unwrap();
        readline::rl_function_of_keyseq(raw.as_ptr(), ptr::null_mut(), ptr::null_mut())
    };
    assert!(cleared.is_none(), "the tombstone clears the slot");
    assert!(
        plugin_state().unbinds.is_empty(),
        "host tombstone is not a plugin unbind"
    );

    // Removing the tombstone restores the pristine default.
    assert!(sync_host_keymap(&[], &[]));
    let restored = unsafe {
        let raw = CString::new(path.clone()).unwrap();
        readline::rl_function_of_keyseq(raw.as_ptr(), ptr::null_mut(), ptr::null_mut())
    };
    assert!(restored.is_some(), "default C-o binding restored");
    assert_ne!(
        restored.map(|function| function as usize),
        Some(named as usize)
    );
}

#[test]
fn plugin_macro_is_reported_then_forwarded_once() {
    let _guard = lock_abi();
    let keyseq = "\\C-t";
    let path = translate_keyseq(keyseq).unwrap();
    let pristine = pristine_slot(ROOT_EMACS, &path).cloned();
    unsafe {
        let sequence = CString::new(octal_spelling(&path)).unwrap();
        let text = CString::new("MAGIC").unwrap();
        assert_eq!(
            readline::rl_macro_bind(
                sequence.as_ptr(),
                text.as_ptr(),
                ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
            ),
            0
        );
    }
    let macros = plugin_state().macros;
    let found = macros
        .iter()
        .find(|binding| binding.path == path)
        .expect("plugin macro reported");
    assert_eq!(found.text, "MAGIC");
    assert_eq!(found.keyseq, "\\C-t");

    let pending = plugin_macros_pending();
    assert!(pending.iter().any(|binding| binding.path == path));
    mark_plugin_macros_forwarded(&pending);
    assert!(
        !plugin_macros_pending()
            .iter()
            .any(|binding| binding.path == path),
        "forwarded macro is not offered again"
    );

    // Restore the pristine C-t binding so other tests (and the host
    // keymap build) see the default again.
    unsafe {
        let sequence = CString::new(octal_spelling(&path)).unwrap();
        let function = match pristine {
            Some(AbiSlot::Function(function)) => Some(std::mem::transmute::<
                usize,
                unsafe extern "C" fn(c_int, c_int) -> c_int,
            >(function)),
            _ => None,
        };
        readline::rl_bind_keyseq_in_map(
            sequence.as_ptr(),
            function,
            ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
        );
    }
    if let Ok(mut forwarded) = FORWARDED_MACROS.lock() {
        forwarded.remove(&(ROOT_EMACS, path));
    }
}

#[test]
fn plugin_unbind_is_reported() {
    let _guard = lock_abi();
    let path = translate_keyseq("\\C-b").unwrap();
    unsafe {
        let sequence = CString::new(octal_spelling(&path)).unwrap();
        assert_eq!(
            readline::rl_bind_keyseq_in_map(
                sequence.as_ptr(),
                None,
                ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
            ),
            0
        );
    }
    let unbinds = plugin_state().unbinds;
    assert!(unbinds.iter().any(|unbind| unbind.mode == KeymapMode::Emacs
        && unbind.keys == vec![(KeyModifiers::CONTROL, KeyCode::Char('b'))]));

    // Restore backward-char for the other tests.
    let function = unsafe {
        let name = CString::new("backward-char").unwrap();
        readline::rl_named_function(name.as_ptr()).expect("backward-char")
    };
    unsafe {
        let sequence = CString::new(octal_spelling(&path)).unwrap();
        readline::rl_bind_keyseq_in_map(
            sequence.as_ptr(),
            Some(function),
            ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
        );
    }
}

#[test]
fn pending_input_and_done_are_consumed_once() {
    let _guard = lock_abi();
    set_abi_pending_input('Z' as c_int);
    assert_eq!(take_pending_input(), Some('Z' as c_int));
    assert_eq!(take_pending_input(), None);

    set_abi_done(1);
    assert!(take_done());
    assert!(!take_done());
}

#[test]
fn pending_key_injects_printable_and_control_keys() {
    let _guard = lock_abi();
    let mut editor = Reedline::create();
    editor.run_edit_commands(&[EditCommand::InsertString("ab".to_string())]);
    assert_eq!(apply_pending_key(&mut editor, 'X' as c_int), None);
    assert_eq!(editor.current_buffer_contents(), "abX");
    assert_eq!(apply_pending_key(&mut editor, 0x01), None); // C-a
    assert_eq!(editor.current_insertion_point(), 0);
    let accepted = apply_pending_key(&mut editor, '\r' as c_int);
    assert_eq!(accepted.as_deref(), Some("abX"));
}

/// niubash#851: pending bytes ≥ 0x80 are GNU raw bytes, not
/// drops — a UTF-8 character queued byte by byte (é = C3 A9)
/// lands whole, and an invalid byte flushes lossy instead of
/// vanishing.
#[test]
fn issue851_pending_raw_bytes_reassemble_utf8() {
    let _guard = lock_abi();
    reset_pending_key_state();
    let mut editor = Reedline::create();
    assert_eq!(apply_pending_key(&mut editor, 0xc3), None);
    assert_eq!(
        editor.current_buffer_contents(),
        "",
        "a lone lead byte is held, neither dropped nor inserted half"
    );
    assert_eq!(apply_pending_key(&mut editor, 0xa9), None);
    assert_eq!(editor.current_buffer_contents(), "é");
    assert_eq!(apply_pending_key(&mut editor, 0xff), None);
    assert_eq!(
        editor.current_buffer_contents(),
        "é\u{fffd}",
        "an invalid byte flushes as the replacement character"
    );
    reset_pending_key_state();
}

/// niubash#851: a queued ESC is the meta prefix — the next
/// pending key dispatches as Alt+key (ESC f = forward-word,
/// ESC d = kill-word) instead of the ESC being dropped and the
/// partner key inserting literally.
#[test]
fn issue851_pending_esc_arms_the_meta_prefix() {
    let _guard = lock_abi();
    reset_pending_key_state();
    let mut editor = Reedline::create();
    editor.run_edit_commands(&[EditCommand::InsertString("hello world".to_string())]);
    assert_eq!(apply_pending_key(&mut editor, 0x01), None); // C-a
    assert_eq!(editor.current_insertion_point(), 0);
    assert_eq!(apply_pending_key(&mut editor, 0x1b), None); // ESC
    assert_eq!(apply_pending_key(&mut editor, b'f' as c_int), None); // M-f
    assert_eq!(
        editor.current_insertion_point(),
        5,
        "ESC f must dispatch forward-word, not insert `f`"
    );
    assert_eq!(editor.current_buffer_contents(), "hello world");
    assert_eq!(apply_pending_key(&mut editor, 0x1b), None); // ESC
    assert_eq!(apply_pending_key(&mut editor, b'd' as c_int), None); // M-d
    assert_eq!(
        editor.current_buffer_contents(),
        "hello",
        "ESC d must dispatch kill-word"
    );
    reset_pending_key_state();
}

#[test]
fn mark_survives_a_resume_but_not_a_fresh_line() {
    let _guard = lock_abi();
    let mut editor = Reedline::create();
    editor.run_edit_commands(&[EditCommand::InsertString("abc".to_string())]);
    begin_read(&mut editor, "P> ");
    set_abi_mark(2);
    // The same line resumed by a host-command keypress keeps the mark.
    begin_read(&mut editor, "P> ");
    assert_eq!(abi_mark(), 2);
    // A fresh readline() resets it like rl_initialize.
    finish_accepted("abc", Some(2));
    begin_read(&mut editor, "P> ");
    assert_eq!(abi_mark(), 0);
    finish_abandoned();
}

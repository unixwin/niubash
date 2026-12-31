/// Translate a GNU keyseq spelling into the raw bytes `rl_function_of_keyseq`
/// consumes, through the ABI's own inputrc translator. Production
/// mirroring reads the bind view's canonical bytes since GAP-3
/// (niubash#863); this stays for the ABI test surface, which
/// cross-checks the ABI's own translator against them.
#[cfg(test)]
fn translate_keyseq(keyseq: &str) -> Option<Vec<u8>> {
    let cseq = CString::new(keyseq).ok()?;
    let mut buffer = [0 as c_char; 256];
    let mut length: c_int = 0;
    // SAFETY: the buffer is 256 bytes (GNU MAX_KEYSEQ), and rl_translate_keyseq
    // writes at most that many plus the NUL.
    let rc =
        unsafe { readline::rl_translate_keyseq(cseq.as_ptr(), buffer.as_mut_ptr(), &mut length) };
    if rc != 0 || length <= 0 || length as usize > buffer.len() {
        return None;
    }
    Some(
        buffer[..length as usize]
            .iter()
            .map(|byte| *byte as u8)
            .collect(),
    )
}

/// Spell raw key bytes with octal escapes: every byte round-trips through
/// `rl_translate_keyseq` unchanged, including 0x80..=0xff (which the
/// `\M-` form would fold through the ESC meta prefix) and backslash.
fn octal_spelling(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 5);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "\\{byte:03o}");
    }
    out
}

fn bind_raw_function(root: usize, path: &[u8], function: Option<usize>) -> bool {
    let spelling = octal_spelling(path);
    let Ok(cseq) = CString::new(spelling) else {
        return false;
    };
    let function = function.map(|pointer| {
        // SAFETY: a keymap ISFUNC slot holds an `int (*)(int, int)`; the
        // pointer came from rl_named_function, rl_add_defun or the ABI's
        // own default table.
        unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(c_int, c_int) -> c_int>(pointer)
        }
    });
    // SAFETY: cseq is NUL-terminated; the map is one of the exported roots.
    unsafe { readline::rl_bind_keyseq_in_map(cseq.as_ptr(), function, root_map(root)) == 0 }
}

fn bind_raw_macro(root: usize, path: &[u8], text: &[u8]) -> bool {
    let spelling = octal_spelling(path);
    let payload = octal_spelling(text);
    let (Ok(cseq), Ok(cbody)) = (CString::new(spelling), CString::new(payload)) else {
        return false;
    };
    // SAFETY: both strings are NUL-terminated; rl_macro_bind copies them.
    unsafe { readline::rl_macro_bind(cseq.as_ptr(), cbody.as_ptr(), root_map(root)) == 0 }
}

/// Mirror the engine's `bind` / `bind -x` / macro / inputrc entries into the
/// exported ABI keymaps, and undo entries the host has since rebound or
/// removed.  Only *changed* host slots are written, so a plugin binding on
/// an untouched host key survives; a later host rebind of that key wins,
/// like GNU's last-write rule.
pub fn sync_host_keymap(
    entries: &[rubash::api::BindEntryView],
    removals: &[rubash::api::BindRemovalView],
) -> bool {
    // This Bash defun has no initial key. Make it discoverable even before
    // the first explicit binding is mirrored.
    host_function_pointer(readline::shell::SHELL_EXPAND_AND_REQUOTE_LINE);
    let mut desired: BTreeMap<(usize, Vec<u8>), Option<AbiSlot>> = BTreeMap::new();

    // GAP-3 (niubash#863): the key paths are the bind view's
    // canonical bytes — the engine's own `keyseq_bytes` output —
    // so the ABI mirror reads the same byte entries the editor
    // bridge does instead of re-translating the written spellings
    // through `rl_translate_keyseq` here.
    for removal in removals {
        let root = keymap_name_root(Some(&removal.keymap));
        if !removal.bytes.is_empty() {
            desired.insert((root, removal.bytes.clone()), None);
        }
    }
    for entry in entries {
        let root = keymap_name_root(Some(&entry.keymap));
        if entry.bytes.is_empty() {
            continue;
        }
        let path = entry.bytes.clone();
        let value = match &entry.kind {
            rubash::api::BindKindView::Function { name } => {
                AbiSlot::Function(host_function_pointer(name))
            }
            rubash::api::BindKindView::Execute { .. } => AbiSlot::Function(host_command_pointer()),
            rubash::api::BindKindView::Macro { text } => AbiSlot::Macro(text.as_bytes().to_vec()),
            // A keymap-valued binding (ISKMAP, lib/readline/bind.c:1845)
            // has no host ABI slot of its own: mirror it as the function
            // the engine's dump face renders for that slot
            // (rl_function_dumper), so the host key still reaches
            // readline's own keymap dispatch.
            rubash::api::BindKindView::Keymap { .. } => {
                AbiSlot::Function(host_function_pointer("prefix-meta"))
            }
        };
        desired.insert((root, path), Some(value));
    }

    let Ok(mut mirror) = HOST_MIRROR.lock() else {
        return false;
    };
    let mut changed = false;

    let stale: Vec<(usize, Vec<u8>)> = mirror
        .keys()
        .filter(|key| !desired.contains_key(*key))
        .cloned()
        .collect();
    capture_baseline();
    for (root, path) in stale {
        // The host dropped its opinion about this key (a cleared `bind -r`
        // tombstone, or an entry removed from the registry): put the
        // pristine ABI default back, or unbind a slot the defaults never
        // filled.
        let applied = match pristine_slot(root, &path) {
            Some(AbiSlot::Function(function)) => bind_raw_function(root, &path, Some(*function)),
            Some(AbiSlot::Macro(text)) => bind_raw_macro(root, &path, text),
            None => bind_raw_function(root, &path, None),
        };
        if applied {
            changed = true;
        }
        mirror.remove(&(root, path));
    }

    for (key, value) in desired {
        if mirror.get(&key) == Some(&value) {
            continue;
        }
        let applied = match &value {
            Some(AbiSlot::Function(function)) => bind_raw_function(key.0, &key.1, Some(*function)),
            Some(AbiSlot::Macro(text)) => bind_raw_macro(key.0, &key.1, text),
            None => bind_raw_function(key.0, &key.1, None),
        };
        if applied {
            changed = true;
            mirror.insert(key, value);
        }
    }

    changed
}

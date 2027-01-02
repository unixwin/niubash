/// Diff the live keymaps against the pristine-defaults-plus-host-mirror
/// expectation and return the plugin-owned bindings, removed slots, macros,
/// and a fingerprint.  The fingerprint is stable across calls with no
/// keymap movement, so the REPL can rebuild only when a plugin actually
/// registered or removed something.
pub fn plugin_state() -> PluginState {
    let pristine = baseline();
    let mirror = host_mirror();
    let current = scan_maps();
    diff_maps(pristine, &mirror, &current)
}

fn diff_maps(
    pristine: &[KeymapLeaf],
    mirror: &BTreeMap<SlotKey, Option<AbiSlot>>,
    current: &[KeymapLeaf],
) -> PluginState {
    let mut defaults = pristine.iter().map(KeymapLeaf::entry).peekable();
    let mut live = current.iter().map(KeymapLeaf::entry).peekable();
    let mut host = mirror
        .iter()
        .map(|((root, path), slot)| ((*root, path.as_slice()), slot.as_ref()))
        .peekable();
    let mut state = PluginState::default();
    let mut hash = std::collections::hash_map::DefaultHasher::new();

    // All three inputs are ordered. Consume every occurrence of the
    // smallest key together, including an explicit host unbind (Some(None)).
    // Only changed slots need owned routing data.
    while let Some(key) = [
        defaults.peek().map(|e| e.0),
        live.peek().map(|e| e.0),
        host.peek().map(|e| e.0),
    ]
    .into_iter()
    .flatten()
    .min()
    {
        let default = defaults.next_if(|e| e.0 == key).map(|e| e.1);
        let before = host.next_if(|e| e.0 == key).map(|e| e.1).unwrap_or(default);
        let after = live.next_if(|e| e.0 == key).map(|e| e.1);
        if before == after {
            continue;
        }
        key.hash(&mut hash);
        let (root, path) = key;
        after.hash(&mut hash);

        let Some(keys) = keys_from_path(path) else {
            continue;
        };
        match after {
            Some(AbiSlot::Macro(text)) => state.macros.push(PluginMacroBinding {
                mode: root_mode(root),
                root,
                keyseq: gnu_spelling(path),
                text: String::from_utf8_lossy(text).into_owned(),
                path: path.to_vec(),
            }),
            Some(AbiSlot::Function(_)) => state.bindings.push(PluginKeyBinding {
                mode: root_mode(root),
                keys,
                payload: payload_for(root, path),
            }),
            None => state.unbinds.push(PluginKeyUnbind {
                mode: root_mode(root),
                keys,
            }),
        }
    }

    state.fingerprint = hash.finish();
    state
}

/// Plugin macros that still need to join the engine macro registry (a
/// plugin bound them with `rl_macro_bind` and the host has not forwarded
/// that exact text yet).  The REPL registers each one as an ordinary
/// engine `bind` macro, which both installs it in the editor keymap on the
/// next build and makes it visible to `bind -s` / `bind -p`.
pub fn plugin_macros_pending() -> Vec<PluginMacroBinding> {
    let forwarded = FORWARDED_MACROS
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default();
    plugin_state()
        .macros
        .into_iter()
        .filter(|binding| {
            let text = binding.text.clone().into_bytes();
            forwarded
                .get(&(binding.root, binding.path.clone()))
                .map(Vec::as_slice)
                != Some(text.as_slice())
        })
        .collect()
}

/// Record that `plugin_macros_pending`'s entries were handed to the engine,
/// so a rejected/ignored spelling cannot cause a rebuild loop.
pub fn mark_plugin_macros_forwarded(macros: &[PluginMacroBinding]) {
    if let Ok(mut forwarded) = FORWARDED_MACROS.lock() {
        for binding in macros {
            forwarded.insert(
                (binding.root, binding.path.clone()),
                binding.text.clone().into_bytes(),
            );
        }
    }
}

/// Current plugin-state fingerprint (see [`plugin_state`]).
pub fn fingerprint() -> u64 {
    plugin_state().fingerprint
}

/// Record the keymap generation the editor was just built from.
pub fn mark_installed() {
    if let Ok(mut slot) = INSTALLED_FINGERPRINT.lock() {
        *slot = Some(fingerprint());
    }
}

/// Whether a plugin changed the keymaps since the last editor build.
pub fn is_stale() -> bool {
    let current = fingerprint();
    match INSTALLED_FINGERPRINT.lock() {
        Ok(slot) => slot.is_none_or(|installed| installed != current),
        Err(_) => true,
    }
}

// --- Host keymap -> ABI mirror --------------------------------------------

/// A C-callable body for the host commands the ABI funmap does not name.
/// `rl_function_of_keyseq` consumers see a non-null command with
/// `kind == ISFUNC`; the pointer is inert on purpose (the live editor, not
/// the ABI dispatcher, owns execution).
unsafe extern "C" fn host_command_sentinel(_count: c_int, _key: c_int) -> c_int {
    0
}

static HOST_FUNMAP_REGISTERED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn host_command_pointer() -> usize {
    host_command_sentinel as *const () as usize
}

fn host_function_pointer(name: &str) -> usize {
    if let Ok(cname) = CString::new(name) {
        // SAFETY: rl_named_function only reads the NUL-terminated name.
        let function = unsafe { readline::rl_named_function(cname.as_ptr()) };
        if let Some(function) = function {
            return function as usize;
        }
        // bash adds its own commands (`shell-expand-line`,
        // `glob-complete-word`, …) with rl_add_defun; the ABI funmap does
        // not know them.  Materialize the name once so a plugin that looks
        // up `rl_named_function("shell-expand-line")` gets the same slot as
        // `rl_function_of_keyseq`.
        let register = HOST_FUNMAP_REGISTERED
            .lock()
            .map(|mut names| names.insert(name.to_string()))
            .unwrap_or(false);
        if register {
            unsafe {
                readline::rl_add_defun(cname.as_ptr(), Some(host_command_sentinel), -1);
            }
        }
    }
    host_command_pointer()
}

include!("readline_live_keymap_sync.rs");

include!("readline_live_keymap_dispatch.rs");

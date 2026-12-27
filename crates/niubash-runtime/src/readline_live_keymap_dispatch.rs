// Live keymap lookup, plugin dispatch, and KeybindingSink adapter.
// Included from `readline_live_keymap.rs` (niubash#894 split).

/// The keymap name a plugin macro at `root` should be registered under.
pub fn root_keymap_for_registry(root: usize) -> &'static str {
    root_keymap_name(root)
}

fn look_up(root: usize, path: &[u8]) -> Option<usize> {
    let mut map = root_map(root);
    if map.is_null() || path.is_empty() {
        return None;
    }
    for (index, byte) in path.iter().enumerate() {
        let entry = RawEntry::read(map, *byte as usize);
        if index + 1 == path.len() {
            return (entry.kind == readline::ISFUNC && entry.function != 0)
                .then_some(entry.function);
        }
        if entry.kind != readline::ISKMAP || entry.function == 0 {
            return None;
        }
        map = entry.function as *mut readline::KeymapEntry;
    }
    None
}

/// Dispatch the plugin function for `(root, path)`.  Returns false when the
/// slot has since been unbound or changed to a macro, so the caller can
/// ignore the stale sentinel instead of firing the wrong command.
pub fn dispatch(root: usize, path: &[u8]) -> bool {
    let Some(function) = look_up(root, path) else {
        return false;
    };
    let key = path.last().copied().unwrap_or(0) as c_int;
    // SAFETY: rl_add_defun/rl_bind_key only accept a `rl_command_func_t`
    // (int (*)(int, int)), and the ABI stored exactly that pointer.
    let callback: unsafe extern "C" fn(c_int, c_int) -> c_int = unsafe {
        std::mem::transmute::<usize, unsafe extern "C" fn(c_int, c_int) -> c_int>(function)
    };
    unsafe { callback(1, key) };
    true
}

/// Flat (single-key) plugin bindings for one editor keymap.
pub(crate) fn plugin_flat_bindings(target: NativeKeymapTarget) -> Vec<PluginKeyBinding> {
    let mode = mode_for_target(target);
    plugin_state()
        .bindings
        .into_iter()
        .filter(|binding| binding.mode == mode && binding.keys.len() == 1)
        .collect()
}

/// Single-key plugin unbinds for one editor keymap.
pub(crate) fn plugin_flat_unbinds(target: NativeKeymapTarget) -> Vec<PluginKeyUnbind> {
    let mode = mode_for_target(target);
    plugin_state()
        .unbinds
        .into_iter()
        .filter(|unbind| unbind.mode == mode && unbind.keys.len() == 1)
        .collect()
}

/// Multi-key plugin unbinds for one editor keymap.  The chord layer filters
/// these out after its default/host entries are assembled.
pub(crate) fn plugin_chord_unbinds(
    target: NativeKeymapTarget,
) -> Vec<Vec<(KeyModifiers, KeyCode)>> {
    let mode = mode_for_target(target);
    plugin_state()
        .unbinds
        .into_iter()
        .filter(|unbind| unbind.mode == mode && unbind.keys.len() >= 2)
        .map(|unbind| unbind.keys)
        .collect()
}

/// Multi-key plugin bindings for one editor keymap, as the chord layer's
/// `(keys, event)` pairs.
pub(crate) fn plugin_chords(
    target: NativeKeymapTarget,
) -> Vec<(Vec<(KeyModifiers, KeyCode)>, ReedlineEvent)> {
    let mode = mode_for_target(target);
    plugin_state()
        .bindings
        .into_iter()
        .filter(|binding| binding.mode == mode && binding.keys.len() >= 2)
        .map(|binding| {
            (
                binding.keys,
                ReedlineEvent::ExecuteHostCommand(binding.payload),
            )
        })
        .collect()
}

fn mode_for_target(target: NativeKeymapTarget) -> KeymapMode {
    match target {
        NativeKeymapTarget::Emacs => KeymapMode::Emacs,
        NativeKeymapTarget::ViInsert => KeymapMode::ViInsert,
        NativeKeymapTarget::ViNormal => KeymapMode::ViNormal,
    }
}

/// Apply the flat plugin layer to a host keymap.  Called from the editor
/// build's script layer, before the user's `NIU_BINDKEYS` layer, so a user
/// binding still wins like GNU's last-write rule.
pub(crate) fn add_plugin_keybindings<S: crate::repl::KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
) {
    for unbind in plugin_flat_unbinds(target) {
        let (modifiers, code) = unbind.keys[0];
        keybindings.remove_binding(modifiers, code);
    }
    for binding in plugin_flat_bindings(target) {
        let (modifiers, code) = binding.keys[0];
        keybindings.add_binding(
            modifiers,
            code,
            ReedlineEvent::ExecuteHostCommand(binding.payload),
        );
    }
}

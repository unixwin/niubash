// Exported keymap diffing, plugin keybindings, and host mirror sync.
// Included from `readline_live.rs` (niubash#894 split).

// --- Exported keymap diffs ------------------------------------------------

/// One leaf slot of an exported keymap trie.  Function slots compare by
/// pointer; macro slots compare by their byte text (`rl_macro_bind`
/// allocates a fresh C string on every bind, so pointer identity would
/// report a spurious plugin change after the host mirror rewrote the same
/// macro).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AbiSlot {
    Function(usize),
    Macro(Vec<u8>),
}

#[derive(Clone, Copy)]
struct RawEntry {
    kind: u8,
    function: usize,
}

impl RawEntry {
    fn read(map: *mut readline::KeymapEntry, key: usize) -> Self {
        // SAFETY: every map walked here is a KEYMAP_SIZE entry array owned
        // by the ABI (a built-in keymap or a libc allocation it returned).
        let entry = unsafe { ptr::read(map.add(key)) };
        Self {
            kind: entry.r#type,
            function: entry.function as usize,
        }
    }
}

fn root_map(root: usize) -> *mut readline::KeymapEntry {
    // The exported arrays live for the process lifetime.  Taking their
    // address (never a Rust reference) is the static_mut_refs-safe form.
    match root {
        ROOT_EMACS => ptr::addr_of_mut!(readline::emacs_standard_keymap).cast(),
        ROOT_VI_INSERT => ptr::addr_of_mut!(readline::vi_insertion_keymap).cast(),
        ROOT_VI_MOVEMENT => ptr::addr_of_mut!(readline::vi_movement_keymap).cast(),
        _ => ptr::null_mut(),
    }
}

fn root_mode(root: usize) -> KeymapMode {
    match root {
        ROOT_VI_INSERT => KeymapMode::ViInsert,
        ROOT_VI_MOVEMENT => KeymapMode::ViNormal,
        _ => KeymapMode::Emacs,
    }
}

fn root_keymap_name(root: usize) -> &'static str {
    match root {
        ROOT_VI_INSERT => "vi-insert",
        ROOT_VI_MOVEMENT => "vi-movement",
        _ => "emacs-standard",
    }
}

fn keymap_name_root(name: Option<&str>) -> usize {
    match name {
        Some("vi-insert") => ROOT_VI_INSERT,
        Some("vi") | Some("vi-move") | Some("vi-command") | Some("vi-movement") => ROOT_VI_MOVEMENT,
        // `emacs`, `emacs-standard`, `emacs-meta` and `emacs-ctlx`: the
        // host mirrors all four onto the single editor keymap whose keyseq
        // text carries the ESC / C-x prefix (`engine_keymap_applies`), so
        // the ABI mirror names the same one map.
        _ => ROOT_EMACS,
    }
}

fn macro_text(pointer: usize) -> Vec<u8> {
    if pointer == 0 {
        return Vec::new();
    }
    // SAFETY: an ISMACR slot holds a NUL-terminated libc allocation owned by
    // the ABI keymap; it stays valid until the slot is rebound.
    let bytes = unsafe { CStr::from_ptr(pointer as *const c_char) }.to_bytes();
    bytes.to_vec()
}

/// A byte at the last permitted depth is still a leaf. Store that byte
/// inline too, and use only the live prefix for comparisons (NUL is data).
struct KeymapLeaf {
    root: usize,
    path: [u8; MAX_KEYMAP_DEPTH + 1],
    len: usize,
    slot: AbiSlot,
}

impl KeymapLeaf {
    fn key(&self) -> (usize, &[u8]) {
        (self.root, &self.path[..self.len])
    }

    fn entry(&self) -> ((usize, &[u8]), &AbiSlot) {
        (self.key(), &self.slot)
    }
}

impl RawEntry {
    fn leaf(self) -> Option<AbiSlot> {
        if self.function == 0 {
            return None;
        }
        match self.kind {
            readline::ISFUNC => Some(AbiSlot::Function(self.function)),
            readline::ISMACR => Some(AbiSlot::Macro(macro_text(self.function))),
            _ => None,
        }
    }
}

/// Emit leaves in (root, raw byte path) order. A prefix's ANYOTHERKEY
/// shadow belongs to the prefix itself, so it precedes all descendants.
/// The root has no prefix. This keeps the walk linear even on launches
/// that never enter the editor, while still capturing macros by value.
fn collect_map(
    map: *mut readline::KeymapEntry,
    mut path: [u8; MAX_KEYMAP_DEPTH + 1],
    out: &mut Vec<KeymapLeaf>,
    root: usize,
    depth: usize,
) {
    if map.is_null() || depth > MAX_KEYMAP_DEPTH {
        return;
    }
    if depth != 0 {
        if let Some(slot) = RawEntry::read(map, readline::ANYOTHERKEY).leaf() {
            out.push(KeymapLeaf {
                root,
                path,
                len: depth,
                slot,
            });
        }
    }
    for key in 0..readline::ANYOTHERKEY {
        let entry = RawEntry::read(map, key);
        if entry.function == 0 {
            continue;
        }
        path[depth] = key as u8;
        if entry.kind == readline::ISKMAP {
            collect_map(
                entry.function as *mut readline::KeymapEntry,
                path,
                out,
                root,
                depth + 1,
            );
        } else if let Some(slot) = entry.leaf() {
            out.push(KeymapLeaf {
                root,
                path,
                len: depth + 1,
                slot,
            });
        }
    }
}

fn scan_maps() -> Vec<KeymapLeaf> {
    let roots = [ROOT_EMACS, ROOT_VI_INSERT, ROOT_VI_MOVEMENT];
    let mut out = Vec::with_capacity(roots.len() * readline::ANYOTHERKEY);
    for root in roots {
        collect_map(root_map(root), [0; MAX_KEYMAP_DEPTH + 1], &mut out, root, 0);
    }
    out
}

/// Host bindings can exceed the scanner's depth bound. Keep their full
/// paths even when there can be no matching leaf in the scanned maps.
type SlotKey = (usize, Vec<u8>);

static BASELINE: OnceLock<Vec<KeymapLeaf>> = OnceLock::new();
static INSTALLED_FINGERPRINT: Mutex<Option<u64>> = Mutex::new(None);
/// Host-owned keymap slots (engine `bind` / `bind -x` / macros / inputrc),
/// as last written into the ABI arrays.  `None` is an explicit host unbind
/// (`bind -r`), which is distinct from "the host has no opinion" (absent).
static HOST_MIRROR: Mutex<BTreeMap<SlotKey, Option<AbiSlot>>> = Mutex::new(BTreeMap::new());
/// Plugin macro binds already forwarded into the engine macro registry, so
/// the REPL does not re-register the same entry every prompt.
static FORWARDED_MACROS: Mutex<BTreeMap<SlotKey, Vec<u8>>> = Mutex::new(BTreeMap::new());

/// Capture the post-`rl_initialize` keymap state.  Must run before any rc
/// file, `enable -f`, or plugin can register a defun; the diff against this
/// snapshot is what distinguishes a plugin binding from a host default.
pub fn capture_baseline() {
    let _ = baseline();
}

fn baseline() -> &'static [KeymapLeaf] {
    // main captures eagerly, before rc and plugin writes. Retain the
    // original lazy fallback for library callers that omit that step.
    BASELINE.get_or_init(scan_maps)
}

fn pristine_slot(root: usize, path: &[u8]) -> Option<&'static AbiSlot> {
    let leaves = baseline();
    let index = leaves
        .binary_search_by(|leaf| leaf.key().cmp(&(root, path)))
        .ok()?;
    Some(&leaves[index].slot)
}

fn host_mirror() -> BTreeMap<(usize, Vec<u8>), Option<AbiSlot>> {
    HOST_MIRROR
        .lock()
        .map(|mirror| mirror.clone())
        .unwrap_or_default()
}

/// One plugin-owned key binding as the editor sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginKeyBinding {
    pub mode: KeymapMode,
    /// Reedline key units for the binding.  A Meta sequence is folded into
    /// one `ALT` combination; everything else keeps the GNU path length.
    pub keys: Vec<(KeyModifiers, KeyCode)>,
    /// `ReedlineEvent::ExecuteHostCommand` payload that dispatches it.
    pub payload: String,
}

/// One plugin-removed slot: the host mirror must drop the key the plugin
/// unbound rather than leave a stale editor binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginKeyUnbind {
    pub mode: KeymapMode,
    pub keys: Vec<(KeyModifiers, KeyCode)>,
}

/// One plugin macro (`rl_macro_bind`): the editor has no macro storage of
/// its own, so the host routes these into the engine's macro registry, the
/// same data plane a rc `bind '"\C-t": "text"'` uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMacroBinding {
    pub mode: KeymapMode,
    pub root: usize,
    pub path: Vec<u8>,
    /// Macro payload as GNU stores it in the keymap (post-translation raw
    /// bytes; decoded lossily for the engine's UTF-8 macro table).
    pub text: String,
    /// GNU keyseq spelling the engine registry stores (`\C-t`, `\e[A`).
    pub keyseq: String,
}

#[derive(Debug, Clone, Default)]
pub struct PluginState {
    pub fingerprint: u64,
    pub bindings: Vec<PluginKeyBinding>,
    pub unbinds: Vec<PluginKeyUnbind>,
    pub macros: Vec<PluginMacroBinding>,
}

fn hex_path(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len() * 2);
    for byte in path {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn parse_path(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut path = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).ok()?;
        path.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(path)
}

fn payload_for(root: usize, path: &[u8]) -> String {
    format!(
        "{READLINE_ABI_HOST_COMMAND_PREFIX}{root} {}",
        hex_path(path)
    )
}

/// Parse a sentinel payload back into `(root, path)`.
pub fn parse_payload(payload: &str) -> Option<(usize, Vec<u8>)> {
    let rest = payload.strip_prefix(READLINE_ABI_HOST_COMMAND_PREFIX)?;
    let mut fields = rest.split_whitespace();
    let root = fields.next()?.parse().ok()?;
    let path = parse_path(fields.next()?)?;
    if fields.next().is_some() || path.is_empty() {
        return None;
    }
    Some((root, path))
}

/// Map a GNU raw key byte to the Reedline key the terminal delivers for it.
fn key_from_byte(byte: u8) -> (KeyModifiers, KeyCode) {
    use KeyModifiers as M;
    match byte {
        0x1b => (M::NONE, KeyCode::Esc),
        0x09 => (M::NONE, KeyCode::Tab),
        0x0d => (M::NONE, KeyCode::Enter),
        0x7f => (M::NONE, KeyCode::Backspace),
        0x00 => (M::CONTROL, KeyCode::Char('@')),
        0x01..=0x1a => (M::CONTROL, KeyCode::Char((b'a' + byte - 1) as char)),
        0x1c => (M::CONTROL, KeyCode::Char('\\')),
        0x1d => (M::CONTROL, KeyCode::Char(']')),
        0x1e => (M::CONTROL, KeyCode::Char('^')),
        0x1f => (M::CONTROL, KeyCode::Char('_')),
        0x20..=0x7e => (M::NONE, KeyCode::Char(byte as char)),
        other => (
            M::NONE,
            KeyCode::Char(char::from_u32(other as u32).unwrap_or('\u{fffd}')),
        ),
    }
}

/// Convert a raw GNU key path to Reedline key units.  A two-byte ESC path is
/// one Meta combination — that is how reedline's input layer delivers it.
fn keys_from_path(path: &[u8]) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    if path.is_empty() {
        return None;
    }
    if path.len() == 2 && path[0] == 0x1b {
        let (modifiers, code) = key_from_byte(path[1]);
        return Some(vec![(modifiers | KeyModifiers::ALT, code)]);
    }
    Some(path.iter().map(|byte| key_from_byte(*byte)).collect())
}

/// Render a raw GNU key path back into the inputrc/bind spelling the engine
/// registry speaks.  `rl_untranslate_keyseq` owns the per-byte encoding
/// (`\C-x`, `\e`, `\M-~`), so the spelling round-trips through the ABI's own
/// `rl_translate_keyseq`.
fn gnu_spelling(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len() * 4);
    for byte in path {
        // SAFETY: rl_untranslate_keyseq returns a static C buffer valid
        // until the next call; it is copied out immediately.
        let pointer = unsafe { readline::rl_untranslate_keyseq(*byte as c_int) };
        if pointer.is_null() {
            continue;
        }
        let text = unsafe { CStr::from_ptr(pointer) };
        out.push_str(&text.to_string_lossy());
    }
    out
}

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

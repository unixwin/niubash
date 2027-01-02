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

include!("readline_live_keymap_diff.rs");

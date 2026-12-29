/// Estimate visible width of a string in terminal columns, ignoring ANSI
/// escape sequences. Wide glyphs (CJK, emoji) count as two columns.
fn strip_ansi_width(s: &str) -> usize {
    let mut width = 0;
    let mut in_escape = false;
    for ch in s.chars() {
        if ch == '\x1b' {
            in_escape = true;
            continue;
        }
        if in_escape {
            if ch.is_ascii_alphabetic() {
                in_escape = false;
            }
            continue;
        }
        width += char_width(ch);
    }
    width
}

/// Display width of one character in terminal columns: 2 for East Asian wide
/// and fullwidth glyphs plus emoji, 1 otherwise. Covers the ranges that
/// actually appear in wizard text; unlisted code points fall back to 1.
pub(crate) fn char_width(ch: char) -> usize {
    let c = ch as u32;
    let wide = matches!(c,
        0x1100..=0x115F // Hangul Jamo
            | 0x2E80..=0x303E // CJK radicals, Kangxi, CJK punctuation
            | 0x3041..=0x33FF // Hiragana, Katakana, CJK compat, wide punct
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xA000..=0xA4CF // Yi
            | 0xAC00..=0xD7A3 // Hangul syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFE30..=0xFE4F // CJK compatibility forms
            | 0xFF00..=0xFF60 // Fullwidth forms
            | 0xFFE0..=0xFFE6
            | 0x1F004 | 0x1F0CF
            | 0x1F18E | 0x1F191..=0x1F19A
            | 0x1F200..=0x1F320 // Enclosed ideographs, emoji
            | 0x1F32D..=0x1F335
            | 0x1F337..=0x1F37C
            | 0x1F37E..=0x1F393
            | 0x1F3A0..=0x1F3CA
            | 0x1F3CF..=0x1F3D3
            | 0x1F3E0..=0x1F3F0
            | 0x1F3F4
            | 0x1F3F8..=0x1F43E
            | 0x1F440
            | 0x1F442..=0x1F4FC
            | 0x1F4FF..=0x1F53D
            | 0x1F54B..=0x1F54E
            | 0x1F550..=0x1F567
            | 0x1F57A
            | 0x1F595..=0x1F596
            | 0x1F5A4
            | 0x1F5FB..=0x1F64F
            | 0x1F680..=0x1F6C5
            | 0x1F6CC
            | 0x1F6D0..=0x1F6D2
            | 0x1F6EB..=0x1F6EC
            | 0x1F910..=0x1F93E
            | 0x1F940..=0x1F970
            | 0x1F973..=0x1F976
            | 0x1F97A
            | 0x1F97C..=0x1F9A2
            | 0x1F9B0..=0x1F9B9
            | 0x1F9C0..=0x1F9C2
            | 0x1F9D0..=0x1F9FF
            | 0x20024..=0x20042 // Heavy width variants used by logos
    );
    if wide {
        2
    } else {
        1
    }
}

/// Terminal display width of a string, ANSI escapes excluded.
pub(crate) fn display_width(s: &str) -> usize {
    strip_ansi_width(s)
}

/// Pad `s` with spaces to `width` display columns (no-op when already wider).
/// Format specs like `{:<14}` pad by character count and misalign columns
/// once CJK text is involved; wizard label columns use this instead.
pub(crate) fn pad_display(s: &str, width: usize) -> String {
    let len = display_width(s);
    if len >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - len))
    }
}

/// RAII guard for crossterm raw mode.
struct RawMode;

impl RawMode {
    fn enter() -> Self {
        let _ = terminal::enable_raw_mode();
        let mut stdout = io::stdout();
        let _ = execute!(stdout, cursor::Hide);
        RawMode
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = execute!(stdout, cursor::Show);
        let _ = terminal::disable_raw_mode();
    }
}

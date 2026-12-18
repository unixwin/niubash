//! Static guard over the installer surface (`installer/niubash.iss`).
//!
//! niubash#398 found an unowned .NET shim occupying the
//! `C:\Program Files\Git\bin\bash.exe` convention slot and suspected the niu
//! installer had put it there. The investigation (PR #414) overturned the
//! premise — the installer runs with `PrivilegesRequired=lowest`, never
//! elevates, and the slot directory is admin-walled — and ruled that the
//! install tree does NOT claim the slot. That ruling lived only in a GitHub
//! comment; these tests pin it to the repository so the surface cannot drift
//! back: every write, delete and run surface of the installer stays inside
//! the app-owned tree (plus the PATH values), and nothing in the script can
//! even name a foreign absolute location.
//!
//! niubash#1144 added an all-users install mode. Per-user stays the default
//! and never elevates; elevation happens only when the user opts in (the
//! installer's install-mode dialog or `/ALLUSERS`). Elevation is exactly what
//! the #398 ruling relied on being absent, so these guards now pin the
//! surface itself rather than the privilege level: even elevated, the
//! installer writes only `{app}` and Inno-managed shell folders, the one
//! sanctioned use of the auto program-folder constant is its own default
//! directory, and the only registry writes are the user PATH and — from an
//! administrative-mode routine only — the system PATH.
//!
//! This is the "installer script logic review" leg of the #398 verification;
//! `scripts/installer-slot-probe.py` is the runtime leg (controlled-directory
//! install/relink/uninstall replay with byte-identity checks), and
//! `scripts/installer-path-probe.py` runs the PATH editing functions of the
//! real `[Code]` section through Inno Setup's own engine (niubash#1144).

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn installer_script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("installer")
        .join("niubash.iss")
}

/// The whole script, lines attached, for failure messages that point at the
/// offending line the way a review would.
fn script_lines() -> Vec<(usize, String)> {
    let text = fs::read_to_string(installer_script())
        .expect("installer/niubash.iss must exist next to the crate");
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.to_string()))
        .collect()
}

fn lines_matching(lines: &[(usize, String)], needle: &str) -> Vec<(usize, String)> {
    lines
        .iter()
        .filter(|(_, line)| !line.trim_start().starts_with(';') && line.contains(needle))
        .cloned()
        .collect()
}

/// Non-comment `[Section]` headers present in `lines`, lowercased without brackets.
fn section_headers(lines: &[(usize, String)]) -> Vec<(usize, String)> {
    lines
        .iter()
        .filter_map(|(number, line)| {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                Some((*number, trimmed[1..trimmed.len() - 1].trim().to_lowercase()))
            } else {
                None
            }
        })
        .collect()
}

/// Expand Inno Setup's directory constants into their canonical absolute
/// paths so constant-folded spellings like `{autopf}\Git` or
/// `{syswow64}\cmd.exe` cannot sneak past the literal drive-path and
/// `Program Files` scanners (niubash#442). Every constant that resolves
/// outside the sanctioned surface folds here — the exceptions are the
/// sanctioned locations themselves ({app}, {localappdata}, the icon folders
/// {group}/{autodesktop}/{userdesktop}, {%USERPROFILE}) and {sys}, which
/// stays unfolded on purpose: the single sanctioned {sys} binary
/// ({sys}\taskkill.exe) is owned by the run/binary allow-list below.
fn expand_foreign_inno_constants(line: &str) -> String {
    let mut out = line.to_string();
    for (constant, expansion) in [
        // Program Files — administrative, auto and per-user spellings.
        ("{autopf}", "C:\\Program Files"),
        ("{autopf32}", "C:\\Program Files (x86)"),
        ("{autopf64}", "C:\\Program Files"),
        ("{commonpf}", "C:\\Program Files"),
        ("{commonpf32}", "C:\\Program Files (x86)"),
        ("{commonpf64}", "C:\\Program Files"),
        ("{pf}", "C:\\Program Files"),
        ("{pf32}", "C:\\Program Files (x86)"),
        ("{pf64}", "C:\\Program Files"),
        ("{userpf}", "C:\\Users\\user\\AppData\\Local\\Programs"),
        // Common Files.
        ("{autocf}", "C:\\Program Files\\Common Files"),
        ("{autocf32}", "C:\\Program Files (x86)\\Common Files"),
        ("{autocf64}", "C:\\Program Files\\Common Files"),
        ("{commoncf}", "C:\\Program Files\\Common Files"),
        ("{commoncf32}", "C:\\Program Files (x86)\\Common Files"),
        ("{commoncf64}", "C:\\Program Files\\Common Files"),
        ("{cf}", "C:\\Program Files\\Common Files"),
        ("{cf32}", "C:\\Program Files (x86)\\Common Files"),
        ("{cf64}", "C:\\Program Files\\Common Files"),
        (
            "{usercf}",
            "C:\\Users\\user\\AppData\\Local\\Programs\\Common",
        ),
        (
            "{dao}",
            "C:\\Program Files\\Common Files\\Microsoft Shared\\DAO",
        ),
        // Windows and system directories.
        ("{sd}", "C:"),
        ("{win}", "C:\\Windows"),
        ("{sysnative}", "C:\\Windows\\System32"),
        ("{syswow64}", "C:\\Windows\\SysWOW64"),
        ("{cmd}", "C:\\Windows\\System32\\cmd.exe"),
        ("{commonfonts}", "C:\\Windows\\Fonts"),
        ("{fonts}", "C:\\Windows\\Fonts"),
        ("{dotnet11}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet20}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet2032}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet2064}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet40}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet4032}", "C:\\Windows\\Microsoft.NET"),
        ("{dotnet4064}", "C:\\Windows\\Microsoft.NET"),
        // Application data / all-users profile roots.
        ("{commonappdata}", "C:\\ProgramData"),
        ("{autoappdata}", "C:\\ProgramData"),
        ("{userappdata}", "C:\\Users\\user\\AppData\\Roaming"),
        // Shell folders outside the sanctioned icon set.
        ("{commondesktop}", "C:\\Users\\Public\\Desktop"),
        ("{userdocs}", "C:\\Users\\user\\Documents"),
        ("{commondocs}", "C:\\Users\\Public\\Documents"),
        ("{autodocs}", "C:\\Users\\user\\Documents"),
        ("{userfavorites}", "C:\\Users\\user\\Favorites"),
        (
            "{userfonts}",
            "C:\\Users\\user\\AppData\\Local\\Microsoft\\Windows\\Fonts",
        ),
        ("{autofonts}", "C:\\Windows\\Fonts"),
        (
            "{userprograms}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs",
        ),
        (
            "{commonprograms}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs",
        ),
        (
            "{autoprograms}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs",
        ),
        (
            "{userstartmenu}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu",
        ),
        (
            "{commonstartmenu}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu",
        ),
        (
            "{autostartmenu}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu",
        ),
        (
            "{userstartup}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup",
        ),
        (
            "{commonstartup}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Startup",
        ),
        (
            "{autostartup}",
            "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Startup",
        ),
        (
            "{usersendto}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\SendTo",
        ),
        (
            "{sendto}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\SendTo",
        ),
        (
            "{usertemplates}",
            "C:\\Users\\user\\AppData\\Roaming\\Microsoft\\Windows\\Templates",
        ),
        (
            "{commontemplates}",
            "C:\\ProgramData\\Microsoft\\Windows\\Templates",
        ),
        (
            "{autotemplates}",
            "C:\\ProgramData\\Microsoft\\Windows\\Templates",
        ),
        ("{usersavedgames}", "C:\\Users\\user\\Saved Games"),
    ] {
        // Case-insensitive replacement for Inno constants.
        let lower = out.to_lowercase();
        if lower.contains(constant) {
            let mut rebuilt = String::with_capacity(out.len() + 16);
            let mut rest = out.as_str();
            while let Some(pos) = rest.to_lowercase().find(constant) {
                rebuilt.push_str(&rest[..pos]);
                rebuilt.push_str(expansion);
                rest = &rest[pos + constant.len()..];
            }
            rebuilt.push_str(rest);
            out = rebuilt;
        }
    }
    out
}

/// Extract `Key: value` entries from a named section. Inno directive lines
/// are `Key: "value"; Key: "value"; ...` — split each non-comment line on
/// the `;` separators and return the quoted-or-bare `value` for every piece
/// whose key matches `keyword`. Section bodies run until the next `[Bracket]`
/// header. (None of the directives in this script carry a `;` inside a quoted
/// value; if one ever does, this parser must grow quote awareness first.)
fn section_entries(
    lines: &[(usize, String)],
    section: &str,
    keyword: &str,
) -> Vec<(usize, String)> {
    let header = format!("[{section}]");
    let mut in_section = false;
    let mut found = Vec::new();
    let prefix = format!("{keyword}:");
    for (number, line) in lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            continue;
        }
        if !in_section || trimmed.starts_with(';') || trimmed.is_empty() {
            continue;
        }
        for piece in trimmed.split(';') {
            let piece = piece.trim();
            if let Some(rest) = piece.strip_prefix(&prefix) {
                let value = rest.trim().trim_matches('"').to_string();
                found.push((*number, value));
            }
        }
    }
    found
}

/// Non-comment `[Setup]` directives whose key is exactly `key` (case-
/// insensitive), as `(line, value)` with the value trimmed. Matching the
/// whole key keeps `PrivilegesRequired` from also matching
/// `PrivilegesRequiredOverridesAllowed`.
fn setup_directives(lines: &[(usize, String)], key: &str) -> Vec<(usize, String)> {
    let mut in_setup = false;
    let mut found = Vec::new();
    for (number, line) in lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_setup = trimmed.eq_ignore_ascii_case("[Setup]");
            continue;
        }
        if !in_setup || trimmed.starts_with(';') {
            continue;
        }
        if let Some((name, value)) = trimmed.split_once('=') {
            if name.trim().eq_ignore_ascii_case(key) {
                found.push((*number, value.trim().to_string()));
            }
        }
    }
    found
}

/// niubash#398 ruling, fact 1, as amended by niubash#1144: the installer
/// runs per user and does not elevate unless the user opts into an
/// all-users install through Inno's own override channels — the
/// install-mode dialog or `/ALLUSERS`. Never `PrivilegesRequired=admin`,
/// and an upgrade keeps the mode of the install it upgrades.
#[test]
fn installer_defaults_to_per_user_and_elevates_only_on_opt_in() {
    let lines = script_lines();
    assert!(
        check_privileges(&lines).is_ok(),
        "{}",
        check_privileges(&lines).unwrap_err()
    );
}

fn check_privileges(lines: &[(usize, String)]) -> Result<(), String> {
    let declared = setup_directives(lines, "PrivilegesRequired");
    if declared.len() != 1 {
        return Err(format!(
            "exactly one non-comment PrivilegesRequired line expected: {declared:?}"
        ));
    }
    if !declared[0].1.eq_ignore_ascii_case("lowest") {
        return Err(format!(
            "PrivilegesRequired must stay `lowest` — per-user is the default install and \
             it never elevates (niubash#398); an all-users install is an explicit opt-in \
             through PrivilegesRequiredOverridesAllowed (niubash#1144): {declared:?}"
        ));
    }

    let overrides = setup_directives(lines, "PrivilegesRequiredOverridesAllowed");
    let expected: BTreeSet<String> = ["commandline", "dialog"]
        .iter()
        .map(|value| value.to_string())
        .collect();
    let allowed: Option<BTreeSet<String>> = match overrides.as_slice() {
        [(_, value)] => Some(
            value
                .split_whitespace()
                .map(|word| word.to_ascii_lowercase())
                .collect(),
        ),
        _ => None,
    };
    if allowed.as_ref() != Some(&expected) {
        return Err(format!(
            "PrivilegesRequiredOverridesAllowed must be exactly `dialog commandline` — the \
             install-mode dialog plus /ALLUSERS and /CURRENTUSER are the only routes into an \
             all-users install (niubash#1144): {overrides:?}"
        ));
    }

    // UsePreviousPrivileges defaults to yes; spelling it out is allowed, but
    // `no` would put the install-mode dialog in front of every interactive
    // upgrade and let a stray click move an install into the other mode.
    let previous = setup_directives(lines, "UsePreviousPrivileges");
    if previous
        .iter()
        .any(|(_, value)| !value.eq_ignore_ascii_case("yes"))
    {
        return Err(format!(
            "UsePreviousPrivileges must stay `yes` so an upgrade keeps the install mode of \
             the install it upgrades (niubash#1144): {previous:?}"
        ));
    }
    Ok(())
}

/// niubash#442: `[Registry]`, `[INI]`, and `[UninstallRun]` sections are
/// forbidden (fail-closed). The sanctioned PATH updates live in `[Code]`
/// (`registry_writes_confine_to_the_environment_path_values`); opening any of
/// these declarative sections would create an unguarded write or execution
/// surface.
#[test]
fn installer_forbids_unguarded_sections() {
    let lines = script_lines();
    assert!(
        check_forbidden_sections(&lines).is_ok(),
        "{}",
        check_forbidden_sections(&lines).unwrap_err()
    );
}

fn check_forbidden_sections(lines: &[(usize, String)]) -> Result<(), String> {
    const FORBIDDEN_SECTIONS: [&str; 3] = ["registry", "ini", "uninstallrun"];
    let mut offenders = Vec::new();
    for (number, name) in section_headers(lines) {
        if FORBIDDEN_SECTIONS.contains(&name.as_str()) {
            offenders.push(format!("line {number}: forbidden section [{name}]"));
        }
    }
    if offenders.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "installer/niubash.iss must not declare [Registry], [INI], or [UninstallRun] \
             sections (niubash#442 fail-closed guard):\n{}",
            offenders.join("\n")
        ))
    }
}

/// niubash#1144: the single sanctioned use of an auto program-folder
/// constant — the installer's own default directory. It resolves to the
/// per-user program folder in a per-user install and to the machine-wide one
/// in an all-users install, and in both cases names the app's own folder,
/// never a foreign one. Any other spelling, and any other line naming a
/// program-folder constant, still trips the foreign-location scan.
const SANCTIONED_DEFAULT_DIR: &str = "DefaultDirName={autopf}\\{#AppName}";

/// niubash#1144: the two Windows Terminal fragment directories an
/// uninstall may delete — the profile's home outside `{app}`, per-user in
/// LocalAppData and all-users in the machine-wide app-data root. Exact
/// paths only; any other name under those roots stays foreign.
const SANCTIONED_FRAGMENT_DIRS: [&str; 2] = [
    "{localappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
    "{commonappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
];

/// niubash#398 ruling, fact 2: the script's world is Inno constants and
/// relative names. No absolute drive path and no `Program Files` reference
/// may appear anywhere — including comments and constant-folded `{autopf}` /
/// `{pf}` spellings (niubash#442) — so the Git Bash slot cannot be named, let
/// alone written, from this surface. The one exception is
/// [`SANCTIONED_DEFAULT_DIR`] (niubash#1144), whose `{#AppName}` is pinned to
/// the product name below.
#[test]
fn installer_never_names_an_absolute_foreign_location() {
    let lines = script_lines();
    assert!(
        check_no_foreign_locations(&lines).is_ok(),
        "{}",
        check_no_foreign_locations(&lines).unwrap_err()
    );
    assert_eq!(
        setup_directives(&lines, "DefaultDirName"),
        vec![(
            lines
                .iter()
                .find(|(_, line)| line.trim() == SANCTIONED_DEFAULT_DIR)
                .map(|(number, _)| *number)
                .expect("the sanctioned DefaultDirName line is present"),
            "{autopf}\\{#AppName}".to_string()
        )],
        "exactly one DefaultDirName, the sanctioned app-owned default (niubash#1144)"
    );
    assert!(
        lines
            .iter()
            .any(|(_, line)| line.trim() == "#define AppName \"Niubash\""),
        "{{#AppName}} in the sanctioned default directory must stay the product's own name"
    );
}

/// Remove occurrences of the sanctioned WT fragment paths from
/// `line`, but only where the path is a complete operand: the
/// character after it must not continue the path (not a letter, digit
/// or path-ish punctuation), so a sibling name like
/// `...\Fragments\Niubash-backup\marker` keeps its full text and is
/// scanned as the foreign location it is.
fn strip_sanctioned_fragment_dirs(line: &str) -> String {
    let mut stripped = line.to_string();
    for path in SANCTIONED_FRAGMENT_DIRS {
        let mut search_from = 0;
        while let Some(found) = stripped[search_from..].find(path) {
            let start = search_from + found;
            let end = start + path.len();
            let continues = stripped[end..].chars().next().is_some_and(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '\\' | '/' | '-' | '_' | '.')
            });
            if continues {
                search_from = end;
            } else {
                stripped.replace_range(start..end, "");
                search_from = start;
            }
        }
    }
    stripped
}

fn check_no_foreign_locations(lines: &[(usize, String)]) -> Result<(), String> {
    let mut offenders = Vec::new();
    for (number, raw_line) in lines {
        if raw_line.trim() == SANCTIONED_DEFAULT_DIR {
            continue;
        }
        // niubash#1144 §7.2: the exact WT fragment paths are sanctioned
        // (only that path — any other {commonappdata} use still folds
        // to a foreign absolute path below). Strip exact occurrences
        // and scan the rest of the line: a line merely CONTAINING the
        // sanctioned path as a substring of a longer name must not
        // exempt the whole line from the scan.
        let stripped = strip_sanctioned_fragment_dirs(raw_line);
        let expanded = expand_foreign_inno_constants(&stripped);
        // A drive-letter absolute path: `X:` followed by `\` or `/`, where
        // the letter starts a word (this excludes URL schemes like `https:`).
        let bytes = expanded.as_bytes();
        let mut index = 0;
        while index + 2 < bytes.len() {
            let starts_word = index == 0 || !bytes[index - 1].is_ascii_alphabetic();
            if starts_word
                && bytes[index].is_ascii_alphabetic()
                && bytes[index + 1] == b':'
                && (bytes[index + 2] == b'\\' || bytes[index + 2] == b'/')
            {
                offenders.push(format!("line {number}: absolute path — {raw_line:?}"));
                break;
            }
            index += 1;
        }
        if expanded.to_lowercase().contains("program files") {
            offenders.push(format!(
                "line {number}: 'Program Files' reference — {raw_line:?}"
            ));
        }
    }
    if offenders.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "installer/niubash.iss must not reference any absolute foreign location \
             (niubash#398/#442: the Git Bash slot stays unclaimed; the app tree is reached \
             through Inno constants like {{app}}/{{localappdata}}):\n{}",
            offenders.join("\n")
        ))
    }
}

/// Every file or directory the installer writes or deletes lives under
/// `{app}` (or is an exact retired name under `{app}`), so an uninstall can
/// never leave a dangling artifact in a directory niu does not own — and an
/// elevated all-users install (niubash#1144) can never reach one either.
#[test]
fn file_write_and_delete_surfaces_stay_under_the_app_directory() {
    let lines = script_lines();
    assert!(
        check_app_confined_file_surfaces(&lines).is_ok(),
        "{}",
        check_app_confined_file_surfaces(&lines).unwrap_err()
    );
}

fn check_app_confined_file_surfaces(lines: &[(usize, String)]) -> Result<(), String> {
    // niubash#1144 §7.2: the WT fragment directories are the one
    // sanctioned exception — the fragment lives in WT's own folders.
    const FRAGMENT_DIRS: [&str; 2] = [
        "{commonappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
        "{localappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
    ];
    for section in ["Files", "Dirs", "InstallDelete", "UninstallDelete"] {
        let keyword = if section == "Files" {
            "DestDir"
        } else {
            "Name"
        };
        for (number, value) in section_entries(lines, section, keyword) {
            let bare = value.trim_start_matches('"').trim_end_matches('"');
            if bare == "{app}" || bare.starts_with("{app}\\") {
                continue;
            }
            if section == "UninstallDelete" && FRAGMENT_DIRS.contains(&bare) {
                continue;
            }
            return Err(format!(
                "[{section}] line {number} writes outside the app tree: {value:?} — \
                 niubash#398: the installer's filesystem surface is {{app}}-confined"
            ));
        }
    }
    Ok(())
}

/// niubash#1144: niu prepares its shell-root skeleton under the winuxcmd
/// root at every start, and an all-users tree is administrator-owned, so
/// the installer must provision exactly the runtime's list while it holds the
/// rights. Never with a `Permissions` grant: `usr\local\bin` heads every
/// session's PATH, and a directory ordinary accounts could write would let
/// any of them plant commands every other account runs.
#[test]
fn dirs_provision_exactly_the_shell_root_skeleton() {
    let lines = script_lines();
    assert!(
        check_dirs(&lines).is_ok(),
        "{}",
        check_dirs(&lines).unwrap_err()
    );
}

fn check_dirs(lines: &[(usize, String)]) -> Result<(), String> {
    let expected: BTreeSet<String> = niubash_runtime::shell::SHELL_ROOT_SKELETON
        .iter()
        .map(|relative| format!("{{app}}\\winuxcmd\\{}", relative.replace('/', "\\")))
        .collect();
    let declared: BTreeSet<String> = section_entries(lines, "Dirs", "Name")
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    if declared != expected {
        return Err(format!(
            "[Dirs] must provision exactly the runtime shell-root skeleton \
             (niubash_runtime::shell::SHELL_ROOT_SKELETON under {{app}}\\winuxcmd); \
             missing: {:?}, unexpected: {:?}",
            expected.difference(&declared).collect::<Vec<_>>(),
            declared.difference(&expected).collect::<Vec<_>>()
        ));
    }
    let grants = section_entries(lines, "Dirs", "Permissions");
    if !grants.is_empty() {
        return Err(format!(
            "[Dirs] entries must not grant Permissions — an all-users tree stays writable \
             by administrators only (niubash#1144): {grants:?}"
        ));
    }
    Ok(())
}

/// Inno wildcard match, `*` = any run, case-insensitive — enough for the
/// sanctioned retired-shape patterns (each carries at most two stars).
fn glob_matches(pattern: &str, text: &str) -> bool {
    let pattern = pattern.to_lowercase();
    let text = text.to_lowercase();
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut cursor = 0;
    for (index, part) in parts.iter().enumerate() {
        if index == 0 {
            if !text.starts_with(part) {
                return false;
            }
            cursor = part.len();
        } else if index == parts.len() - 1 {
            // The final literal must close the string, past everything found
            // so far.
            if text.len() < cursor + part.len() || !text[cursor..].ends_with(part) {
                return false;
            }
        } else {
            match text[cursor..].find(part) {
                Some(position) => cursor += position + part.len(),
                None => return false,
            }
        }
    }
    true
}

/// The delete entries only ever match generated retired-shape wildcards (plus
/// the one exact retired binary name), never a live entry file. This is what
/// keeps the #376 sweep from eating a user's `bash.exe`/`sh.exe`/`git.exe`
/// while it cleans the dead ones — and what makes the uninstall log replay
/// unable to reach outside {app} even through a wildcard.
#[test]
fn delete_entries_match_only_retired_shapes() {
    let lines = script_lines();
    // Shapes the [InstallDelete] comment sanctions: generated backup shapes
    // only. An exact name must be a retired binary (allow-listed here).
    const SANCTIONED_SHAPES: [&str; 3] = ["*.bak-*", "*.old-*", "*.niu-old-*"];
    // niubash#1144 §7.2: the two WT fragment directories this install
    // owns, deleted exactly (never by wildcard).
    const RETIRED_EXACT: [&str; 3] = [
        "{app}\\niubash.exe",
        "{commonappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
        "{localappdata}\\Microsoft\\Windows Terminal\\Fragments\\Niubash",
    ];

    for section in ["InstallDelete", "UninstallDelete"] {
        for (number, value) in section_entries(&lines, section, "Name") {
            let bare = value.trim_start_matches('"').trim_end_matches('"');
            if RETIRED_EXACT
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(bare))
            {
                continue;
            }
            assert!(
                SANCTIONED_SHAPES
                    .iter()
                    .any(|shape| glob_matches(shape, bare)),
                "[{section}] line {number} deletes by a non-retired-shape name: {value:?} — \
                 sweeps must match generated shapes ({SANCTIONED_SHAPES:?}) or an \
                 allow-listed retired name, never a live entry"
            );
        }
    }
}

/// niubash#468: the upgrade path must reconcile the bundled package shims
/// (`usr\bin\awk.exe`, `gawk.exe`) — `wpm links rebuild` cannot reach them on
/// a state-free bundled install, which is exactly how 1.4.1 left 1.4.0-era
/// copies behind. This test pins the `[Run]` step so the reconcile cannot be
/// dropped silently from a later installer edit.
#[test]
fn run_steps_reconcile_bundled_package_shims() {
    let lines = script_lines();
    let relink_steps: Vec<(usize, String)> = section_entries(&lines, "Run", "Parameters")
        .into_iter()
        .filter(|(_, value)| value.contains("--relink-bundled-shims"))
        .collect();
    assert_eq!(
        relink_steps.len(),
        1,
        "expected exactly one [Run] step invoking --relink-bundled-shims \
         (the niubash#468 bundled-shim reconcile): {relink_steps:?}"
    );
    assert!(
        relink_steps[0].1.contains("--force"),
        "the bundled-shim reconcile must pass --force so stale pre-upgrade \
         copies are parked and relinked, not just reported: {:?}",
        relink_steps[0]
    );
}

/// Every external process the installer launches comes from the app tree, so
/// the [Run] steps execute the payload niu.exe (the #397 relink) and the
/// bundled winuxcmd dispatcher — never a downloaded or foreign binary.
/// Across the entire script, `{sys}\taskkill.exe` is the ONLY sanctioned
/// `{sys}` binary (niubash#442).
#[test]
fn run_steps_execute_only_app_tree_binaries() {
    let lines = script_lines();
    assert!(
        check_run_and_sys_binaries(&lines).is_ok(),
        "{}",
        check_run_and_sys_binaries(&lines).unwrap_err()
    );
}

fn check_run_and_sys_binaries(lines: &[(usize, String)]) -> Result<(), String> {
    for (number, value) in section_entries(lines, "Run", "Filename") {
        let bare = value.trim_start_matches('"').trim_end_matches('"');
        if !bare.starts_with("{app}\\") && !bare.eq_ignore_ascii_case("{sys}\\taskkill.exe") {
            return Err(format!(
                "[Run] line {number} launches a binary from outside the app tree: {value:?} — \
                 only {{app}} payloads (and {{sys}}\\taskkill.exe for the silent-update \
                 close) may run (niubash#398/#442: nothing reaches for a foreign slot)"
            ));
        }
    }
    const SANCTIONED_SYS_BINARY: &str = "{sys}\\taskkill.exe";
    for (number, line) in lines {
        if line.trim_start().starts_with(';') {
            continue;
        }
        let lower = line.to_lowercase();
        let mut rest = lower.as_str();
        while let Some(pos) = rest.find("{sys}") {
            let tail = &rest[pos..];
            if !tail.starts_with(SANCTIONED_SYS_BINARY) {
                return Err(format!(
                    "line {number}: unsanctioned {{sys}} binary reference (only {SANCTIONED_SYS_BINARY} is allowed): {line:?}"
                ));
            }
            // The sanction ends at the binary name — `{sys}\taskkill.exe2`
            // or `{sys}\taskkill.exe.old` is a different file, not taskkill.
            let after = &tail[SANCTIONED_SYS_BINARY.len()..];
            match after.chars().next() {
                Some(c) if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') => {
                    return Err(format!(
                        "line {number}: {{sys}} reference continues past the sanctioned \
                         binary name (only {SANCTIONED_SYS_BINARY} is allowed): {line:?}"
                    ));
                }
                _ => rest = after,
            }
        }
    }
    Ok(())
}

/// The only registry surface is the two `Environment\Path` values: the user
/// one (`HKCU\Environment`) for a per-user install and — niubash#1144 — the
/// system one (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\
/// Environment`) for an all-users install, added on install (the PATH
/// tasks) and swept on uninstall. The system value may only be written from
/// a routine that checks `IsAdminInstallMode` first, and nothing may delete
/// registry state at all. Anything else — an uninstall that wrote a marker,
/// a repair that poked a foreign registration — would be a #398-shaped
/// surprise: state left behind that outlives the app tree.
#[test]
fn registry_writes_confine_to_the_environment_path_values() {
    let lines = script_lines();
    assert!(
        check_registry_writes(&lines).is_ok(),
        "{}",
        check_registry_writes(&lines).unwrap_err()
    );
}

/// The index (into `lines`) of the `[Code]` routine header — the nearest
/// `procedure`/`function` line — enclosing `line_index`.
fn enclosing_routine(lines: &[(usize, String)], line_index: usize) -> Option<usize> {
    lines[..=line_index].iter().rposition(|(_, line)| {
        let lower = line.trim_start().to_ascii_lowercase();
        lower.starts_with("procedure ") || lower.starts_with("function ")
    })
}

fn check_registry_writes(lines: &[(usize, String)]) -> Result<(), String> {
    let writes: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (_, line))| !line.trim_start().starts_with(';') && line.contains("RegWrite"))
        .map(|(index, _)| index)
        .collect();
    if writes.is_empty() {
        return Err(
            "the PATH tasks require their registry writes; found none — did the \
                    mechanism move? Update this guard with it deliberately"
                .to_string(),
        );
    }
    for index in writes {
        let (number, line) = &lines[index];
        if !line.contains("NiubashPathValueName") {
            return Err(format!(
                "line {number}: registry write outside the Environment\\Path value: {line:?}"
            ));
        }
        let user = line.contains("HKEY_CURRENT_USER") && line.contains("NiubashUserEnvironmentKey");
        let machine =
            line.contains("HKEY_LOCAL_MACHINE") && line.contains("NiubashMachineEnvironmentKey");
        if user == machine {
            return Err(format!(
                "line {number}: registry write is neither the user PATH \
                 (HKEY_CURRENT_USER + NiubashUserEnvironmentKey) nor the system PATH \
                 (HKEY_LOCAL_MACHINE + NiubashMachineEnvironmentKey): {line:?}"
            ));
        }
        if machine {
            // niubash#1144: the system value is reachable only from a routine
            // that checks the administrative install mode before the write
            // (affirmatively — a negated check guards nothing).
            let guarded = enclosing_routine(lines, index).is_some_and(|header| {
                lines[header..index].iter().any(|(_, routine_line)| {
                    routine_line.contains("IsAdminInstallMode")
                        && !routine_line.contains("not IsAdminInstallMode")
                })
            });
            if !guarded {
                return Err(format!(
                    "line {number}: system PATH write outside an IsAdminInstallMode-guarded \
                     routine — only an all-users install may touch HKLM: {line:?}"
                ));
            }
        }
    }
    if let Some((number, line)) = lines
        .iter()
        .find(|(_, line)| !line.trim_start().starts_with(';') && line.contains("RegDelete"))
    {
        return Err(format!(
            "line {number}: the installer never deletes registry state: {line:?}"
        ));
    }
    // The constants those writes go through pin the exact keys and value.
    for (constant, literal) in [
        ("NiubashUserEnvironmentKey =", "'Environment'"),
        (
            "NiubashMachineEnvironmentKey =",
            "'SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment'",
        ),
        ("NiubashPathValueName =", "'Path'"),
    ] {
        let declared = lines_matching(lines, constant);
        if declared.len() != 1 || !declared[0].1.contains(literal) {
            return Err(format!(
                "{constant} must be declared once as {literal}: {declared:?}"
            ));
        }
    }
    Ok(())
}

/// Shortcuts point at the payload in {app}; their locations are Inno-managed
/// shell folders that the uninstall log owns, so no shortcut can dangle a
/// foreign slot into a session after uninstall (the #398 failure shape).
#[test]
fn shortcuts_point_into_the_app_tree() {
    let lines = script_lines();
    const SHELL_FOLDER_PREFIXES: [&str; 3] = ["{group}", "{autodesktop}", "{userdesktop}"];
    for (number, value) in section_entries(&lines, "Icons", "Filename") {
        let bare = value.trim_start_matches('"').trim_end_matches('"');
        assert!(
            bare.starts_with("{app}\\"),
            "[Icons] line {number}: shortcut target outside the app tree: {value:?}"
        );
    }
    for (number, value) in section_entries(&lines, "Icons", "Name") {
        let bare = value.trim_start_matches('"').trim_end_matches('"');
        assert!(
            SHELL_FOLDER_PREFIXES
                .iter()
                .any(|prefix| bare.starts_with(prefix)),
            "[Icons] line {number}: shortcut placed outside Inno-managed shell \
             folders {SHELL_FOLDER_PREFIXES:?}: {value:?}"
        );
    }
}

/// niubash#1144: an all-users install puts its links in the shared Start
/// menu and desktop, so their start directory must resolve per account at
/// launch — the literal `%USERPROFILE%`, which the shell expands — never a
/// profile path an Inno constant froze at install time (`{%USERPROFILE}`
/// would start every account in the profile of whoever ran Setup).
#[test]
fn shortcuts_start_in_each_accounts_own_profile() {
    let lines = script_lines();
    assert!(
        check_shortcut_working_dirs(&lines).is_ok(),
        "{}",
        check_shortcut_working_dirs(&lines).unwrap_err()
    );
}

fn check_shortcut_working_dirs(lines: &[(usize, String)]) -> Result<(), String> {
    let icons = section_rows(lines, "Icons");
    if icons.is_empty() {
        return Err("no [Icons] entries found — update this guard deliberately".to_string());
    }
    for (number, row) in icons {
        match row_value(&row, "WorkingDir") {
            Some("%USERPROFILE%") => {}
            other => {
                return Err(format!(
                    "[Icons] line {number}: WorkingDir must be the literal %USERPROFILE% \
                     (expanded per account at launch), got {other:?}"
                ));
            }
        }
    }
    Ok(())
}

/// Every non-comment entry of `section` as `(line, [(key, value)])`, keys as
/// written and values unquoted — the same `;`-separated parameter shape
/// [`section_entries`] reads one key from.
fn section_rows(lines: &[(usize, String)], section: &str) -> Vec<(usize, Vec<(String, String)>)> {
    let header = format!("[{section}]");
    let mut in_section = false;
    let mut rows = Vec::new();
    for (number, line) in lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            continue;
        }
        if !in_section || trimmed.starts_with(';') || trimmed.is_empty() {
            continue;
        }
        let row = trimmed
            .split(';')
            .filter_map(|piece| {
                let (key, value) = piece.split_once(':')?;
                Some((
                    key.trim().to_string(),
                    value.trim().trim_matches('"').to_string(),
                ))
            })
            .collect();
        rows.push((*number, row));
    }
    rows
}

fn row_value<'a>(row: &'a [(String, String)], key: &str) -> Option<&'a str> {
    row.iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

/// niubash#1144: the steps that only make sense in one install mode carry
/// that mode in the script itself, where a later edit cannot drop it
/// silently:
/// - each PATH task exists in its own mode only (`path` writes the user
///   PATH, `machinepath` the system PATH);
/// - the WT fragment lands per mode (§7.2): per-user as the account that
///   started Setup, per-machine into ProgramData with the elevated
///   token; the WT-shortcut rewrite step no longer exists (§7.1);
/// - file association lands per mode (§8.3): HKCU via
///   `runasoriginaluser` per-user, HKLM without it per-machine.
#[test]
fn install_mode_specific_steps_are_gated() {
    let lines = script_lines();
    assert!(
        check_mode_gates(&lines).is_ok(),
        "{}",
        check_mode_gates(&lines).unwrap_err()
    );
}

fn check_mode_gates(lines: &[(usize, String)]) -> Result<(), String> {
    let tasks = section_rows(lines, "Tasks");
    for (task, check) in [
        ("path", "not IsAdminInstallMode"),
        ("machinepath", "IsAdminInstallMode"),
    ] {
        let found: Vec<_> = tasks
            .iter()
            .filter(|(_, row)| row_value(row, "Name") == Some(task))
            .collect();
        match found.as_slice() {
            [(_, row)] if row_value(row, "Check") == Some(check) => {}
            _ => {
                return Err(format!(
                    "[Tasks] must declare `{task}` exactly once with `Check: {check}`: {found:?}"
                ));
            }
        }
    }

    let run = section_rows(lines, "Run");
    let steps = |needle: &str| -> Vec<Vec<(String, String)>> {
        run.iter()
            .filter(|(_, row)| row_value(row, "Parameters").is_some_and(|p| p.contains(needle)))
            .map(|(_, row)| row.clone())
            .collect()
    };
    let has_flag = |row: &[(String, String)], flag: &str| {
        row_value(row, "Flags")
            .unwrap_or_default()
            .split_whitespace()
            .any(|f| f == flag)
    };

    // niubash#1144 §7.2: exactly two WT-fragment steps, one per mode.
    let profiles = steps("--install-wt-profile");
    if profiles.len() != 2 {
        return Err(format!(
            "[Run] must carry exactly two --install-wt-profile steps (one per mode): {profiles:?}"
        ));
    }
    for (scope, check, original_user) in [
        ("user", "not IsAdminInstallMode", true),
        ("machine", "IsAdminInstallMode", false),
    ] {
        let needle = format!("--install-wt-profile --scope {scope}");
        let Some(row) = profiles
            .iter()
            .find(|row| row_value(row, "Parameters").is_some_and(|p| p.contains(&needle)))
        else {
            return Err(format!("[Run] is missing the `{needle}` step"));
        };
        if row_value(row, "Check") != Some(check) {
            return Err(format!(
                "the `{needle}` step must be gated `Check: {check}`: {row:?}"
            ));
        }
        if has_flag(row, "runasoriginaluser") != original_user {
            return Err(format!(
                "the `{needle}` step must {}carry runasoriginaluser: {row:?}",
                if original_user { "" } else { "not " }
            ));
        }
    }

    // §7.1: the WT-shortcut rewrite step is gone for good.
    if !steps("--install-wt-shortcuts").is_empty() {
        return Err("[Run] must not carry a --install-wt-shortcuts step (deprecated no-op)".into());
    }

    // §8.3 regression pin: associate lands by mode — user scope as the
    // original user into HKCU, machine scope with the elevated token
    // into HKLM (never the installing admin's HKCU).
    let associate = steps("associate");
    if associate.len() != 4 {
        return Err(format!(
            "[Run] must carry exactly four associate steps (scope x default): {associate:?}"
        ));
    }
    for (scope, original_user) in [("user", true), ("machine", false)] {
        let needle = format!("associate --scope {scope}");
        let found: Vec<_> = associate
            .iter()
            .filter(|row| row_value(row, "Parameters").is_some_and(|p| p.contains(&needle)))
            .collect();
        if found.len() != 2 {
            return Err(format!(
                "[Run] must carry two `{needle}` steps (plain and --set-default): {associate:?}"
            ));
        }
        for row in found {
            if has_flag(row, "runasoriginaluser") != original_user {
                return Err(format!(
                    "the `{needle}` step must {}carry runasoriginaluser — the \
                     association must land in {} not the installing admin's HKCU: {row:?}",
                    if original_user { "" } else { "not " },
                    if original_user { "HKCU" } else { "HKLM" },
                ));
            }
        }
    }
    Ok(())
}

/// The body of the `[Code]` routine whose header starts with
/// `header_prefix`, joined with newlines — for pins over what a routine
/// does rather than what the script declares.
fn routine_body(lines: &[(usize, String)], header_prefix: &str) -> Option<String> {
    let header = lines
        .iter()
        .position(|(_, line)| line.trim_start().starts_with(header_prefix))?;
    let end = lines[header + 1..]
        .iter()
        .position(|(_, line)| {
            let trimmed = line.trim_start();
            trimmed.starts_with("procedure ") || trimmed.starts_with("function ")
        })
        .map(|offset| header + 1 + offset)
        .unwrap_or(lines.len());
    Some(
        lines[header..end]
            .iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// niubash#1144 (defect A1 regression pin): the associate wiring. Every
/// associate `[Run]` step names its scope explicitly — a bare
/// `associate --quiet`, the pre-1.5.5 shape, is exactly the defect that
/// wrote the associations into the installing administrator's HKCU during
/// an all-users install, invisible to every other account. The user-scope
/// steps run as the original user (HKCU); the machine-scope steps keep
/// Setup's elevated identity (HKLM) and must not carry
/// `runasoriginaluser`. The uninstall hook removes the scope captured
/// from the registration probe at usUninstall — Inno deletes the
/// registration during the log replay, so a probe at usPostUninstall
/// would always answer "user" — and the two hives cannot drift apart.
/// (Pin ported from the superseded #1200 pin set; this script's
/// `--set-default` steps spell `--scope` before `--set-default`.)
#[test]
fn associate_steps_write_each_scope_to_its_own_hive() {
    let lines = script_lines();
    assert!(
        check_associate_wiring(&lines).is_ok(),
        "{}",
        check_associate_wiring(&lines).unwrap_err()
    );
}

fn check_associate_wiring(lines: &[(usize, String)]) -> Result<(), String> {
    let run = section_rows(lines, "Run");
    let associate: Vec<_> = run
        .iter()
        .filter(|(_, row)| {
            row_value(row, "Parameters")
                .is_some_and(|p| p.split_whitespace().next() == Some("associate"))
        })
        .collect();
    // (Parameters, Check, Tasks, runs as original user)
    let expected: [(&str, &str, &str, bool); 4] = [
        (
            "associate --scope user --quiet",
            "not IsAdminInstallMode",
            "associate and not associatedefault",
            true,
        ),
        (
            "associate --scope machine --quiet",
            "IsAdminInstallMode",
            "associate and not associatedefault",
            false,
        ),
        (
            "associate --scope user --set-default --quiet",
            "not IsAdminInstallMode",
            "associate and associatedefault",
            true,
        ),
        (
            "associate --scope machine --set-default --quiet",
            "IsAdminInstallMode",
            "associate and associatedefault",
            false,
        ),
    ];
    if associate.len() != expected.len() {
        return Err(format!(
            "[Run] must carry exactly the four scoped associate steps (every associate \
             step names its --scope; a bare `associate --quiet` is the A1 defect shape): \
             {associate:?}"
        ));
    }
    for (parameters, check, tasks, original_user) in expected {
        let found: Vec<_> = associate
            .iter()
            .filter(|(_, row)| row_value(row, "Parameters") == Some(parameters))
            .collect();
        let [(_, row)] = found.as_slice() else {
            return Err(format!(
                "[Run] must carry exactly one `{parameters}` step: {found:?}"
            ));
        };
        if row_value(row, "Check") != Some(check) {
            return Err(format!(
                "the `{parameters}` step must be gated `Check: {check}`: {row:?}"
            ));
        }
        if row_value(row, "Tasks") != Some(tasks) {
            return Err(format!(
                "the `{parameters}` step must be bound to `Tasks: {tasks}`: {row:?}"
            ));
        }
        let flags = row_value(row, "Flags").unwrap_or_default();
        let has_original_user = flags
            .split_whitespace()
            .any(|flag| flag == "runasoriginaluser");
        if has_original_user != original_user {
            return Err(format!(
                "the `{parameters}` step must {}carry runasoriginaluser — user scope \
                 runs as the starting account into HKCU, machine scope keeps Setup's \
                 elevated identity into HKLM: {row:?}",
                if original_user { "" } else { "NOT " }
            ));
        }
    }

    let body = routine_body(lines, "procedure RemoveAppFileAssociations(")
        .ok_or_else(|| "RemoveAppFileAssociations must exist".to_string())?;
    for needle in [
        "UninstallIsMachineScope()",
        "associate --remove --scope machine --quiet",
        "associate --remove --scope user --quiet",
    ] {
        if !body.contains(needle) {
            return Err(format!(
                "RemoveAppFileAssociations must remove the scope captured \
                 at usUninstall (UninstallIsMachineScope reads \
                 CapturedUninstallMachineScope) (missing `{needle}`)"
            ));
        }
    }
    let body = routine_body(lines, "procedure CurUninstallStepChanged(")
        .ok_or_else(|| "CurUninstallStepChanged must exist".to_string())?;
    for needle in [
        "CapturedUninstallMachineScope := ThisInstallIsMachineScope()",
        "RemoveInstallDirsFromPath(CapturedUninstallMachineScope)",
    ] {
        if !body.contains(needle) {
            return Err(format!(
                "CurUninstallStepChanged must capture the registration \
                 probe (ThisInstallIsMachineScope) at usUninstall, before \
                 Inno deletes the registration, and sweep the PATH hive \
                 of the captured scope (missing `{needle}`)"
            ));
        }
    }
    Ok(())
}

/// niubash#1144: the uninstall deletes exactly the two sanctioned fragment
/// directories, each exactly once, as recursive deletes, and each gated
/// on the uninstall's own captured scope. The dirs are per-account
/// locations: on a multi-account machine BOTH can exist (different
/// accounts, different modes), so an ungated row would let one mode's
/// uninstall delete the other mode's fragment.
#[test]
fn uninstall_deletes_exactly_the_two_fragment_directories() {
    let lines = script_lines();
    assert!(
        check_fragment_deletes(&lines).is_ok(),
        "{}",
        check_fragment_deletes(&lines).unwrap_err()
    );
}

fn check_fragment_deletes(lines: &[(usize, String)]) -> Result<(), String> {
    let rows = section_rows(lines, "UninstallDelete");
    // (fragment dir, the Check naming the scope that owns it)
    let expected: [(&str, &str); 2] = [
        (SANCTIONED_FRAGMENT_DIRS[0], "UninstallIsUserScope"),
        (SANCTIONED_FRAGMENT_DIRS[1], "UninstallIsMachineScope"),
    ];
    for (path, check) in expected {
        let found: Vec<_> = rows
            .iter()
            .filter(|(_, row)| row_value(row, "Name") == Some(path))
            .collect();
        match found.as_slice() {
            [(_, row)]
                if row_value(row, "Type") == Some("filesandordirs")
                    && row_value(row, "Check") == Some(check) => {}
            _ => {
                return Err(format!(
                    "[UninstallDelete] must delete the Fragments dir `{path}` \
                     exactly once as filesandordirs gated `Check: {check}` \
                     (each mode's uninstall deletes only its own mode's \
                     fragment directory): {found:?}"
                ));
            }
        }
    }
    Ok(())
}

/// niubash#1144: the runtime reads the installer's registration — its
/// uninstall key is named after the AppId — to tell an all-users tree from
/// a per-user one. The two spellings must name the same id.
/// niubash#1144 (acceptance #3): Setup must detect an existing installation of
/// the opposite mode (HKCU when installing all-users, HKLM when installing
/// per-user) in `InitializeSetup` and refuse silent coexistence.
#[test]
fn initialize_setup_detects_opposite_mode_install_in_both_directions() {
    let lines = script_lines();
    let header = lines
        .iter()
        .position(|(_, line)| line.trim_start().starts_with("function InitializeSetup("))
        .expect("installer/niubash.iss must define InitializeSetup for cross-mode detection");
    let end = lines[header + 1..]
        .iter()
        .position(|(_, line)| {
            let trimmed = line.trim_start();
            trimmed.starts_with("procedure ") || trimmed.starts_with("function ")
        })
        .map(|offset| header + 1 + offset)
        .unwrap_or(lines.len());
    let body: String = lines[header..end]
        .iter()
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body.contains("IsAdminInstallMode"),
        "InitializeSetup must branch on IsAdminInstallMode"
    );
    assert!(
        body.contains("HKEY_CURRENT_USER") && body.contains("HKEY_LOCAL_MACHINE"),
        "InitializeSetup must probe both HKCU and HKLM for opposite-mode installs"
    );
    assert!(
        body.contains("RegKeyExists(") && body.contains("NiubashUninstallSubkey"),
        "InitializeSetup must check NiubashUninstallSubkey via RegKeyExists"
    );
    assert!(
        body.contains("SuppressibleMsgBox(") && body.contains("Result := False"),
        "InitializeSetup must prompt the user and abort when the opposite mode is installed"
    );
    // Branch-scoped pins (captain round 6): whole-body token presence
    // cannot tell which branch probes which hive — swapping the two
    // assignments, or probing the mode's own hive, left every assertion
    // above green. Pin each `OtherRoot :=` assignment to its branch.
    let body_lines = &lines[header..end];
    let if_pos = body_lines
        .iter()
        .position(|(_, line)| line.trim() == "if IsAdminInstallMode then")
        .expect("InitializeSetup must branch with `if IsAdminInstallMode then`");
    let else_pos = body_lines[if_pos + 1..]
        .iter()
        .position(|(_, line)| line.trim() == "else")
        .map(|offset| if_pos + 1 + offset)
        .expect("the IsAdminInstallMode branch in InitializeSetup must have an else arm");
    let other_roots: Vec<(usize, &str)> = body_lines
        .iter()
        .enumerate()
        .filter_map(|(idx, (_, line))| {
            line.trim()
                .strip_prefix("OtherRoot :=")
                .map(|rhs| (idx, rhs.trim().trim_end_matches(';')))
        })
        .collect();
    assert_eq!(
        other_roots.len(),
        2,
        "InitializeSetup must assign OtherRoot exactly once per install mode: {other_roots:?}"
    );
    let (admin_idx, admin_rhs) = other_roots[0];
    assert!(
        if_pos < admin_idx && admin_idx < else_pos && admin_rhs == "HKEY_CURRENT_USER",
        "an all-users install must probe the per-user hive: the branch between \
         `if IsAdminInstallMode` and `else` must set OtherRoot := HKEY_CURRENT_USER, \
         found `{admin_rhs}`"
    );
    let (user_idx, user_rhs) = other_roots[1];
    assert!(
        else_pos < user_idx && user_rhs == "HKEY_LOCAL_MACHINE",
        "a per-user install must probe the all-users hive: the else branch must set \
         OtherRoot := HKEY_LOCAL_MACHINE, found `{user_rhs}`"
    );
    let expected_subkey = niubash_runtime::install_scope::inno_uninstall_subkey();
    let subkey_decls = lines_matching(&lines, "NiubashUninstallSubkey =");
    assert_eq!(
        subkey_decls.len(),
        1,
        "NiubashUninstallSubkey must be declared once"
    );
    assert!(
        subkey_decls[0].1.contains(&expected_subkey),
        "NiubashUninstallSubkey must match install_scope::inno_uninstall_subkey() ({expected_subkey})"
    );
}

#[test]
fn app_id_matches_the_runtime_registration_probe() {
    let lines = script_lines();
    let define = lines
        .iter()
        .find_map(|(_, line)| line.trim().strip_prefix("#define AppId "))
        .expect("installer/niubash.iss defines AppId");
    // Inno escapes a literal `{` by doubling it.
    let app_id = define.trim().trim_matches('"').replacen("{{", "{", 1);
    assert_eq!(app_id, niubash_runtime::install_scope::INNO_APP_ID);
}

/// niubash#442 adversarial mutation suite: verify that the CR mutation
/// vectors against `installer/niubash.iss` are caught by the guards above —
/// and that each rejection names the surface that tripped it (the ticket's
/// "guard failure message corresponds to the triggering section" clause).
/// Vectors 8–10 extend the suite to the spelling variants the same
/// experiment shape permits: the {syswow64} alias for the system directory,
/// a suffix that continues past the sanctioned taskkill.exe name, and a
/// non-Program-Files foreign root ({commonappdata}).
#[test]
fn cr_adversarial_mutations_are_rejected() {
    let base = script_lines();

    // 1. [Registry] section writing HKLM — the declarative form is invisible
    // to the [Code] RegWrite grep, so the fail-closed section ban must fire.
    let mut m1 = base.clone();
    m1.push((999, "[Registry]".to_string()));
    m1.push((
        1000,
        r#"Root: HKLM; Subkey: "Software\Git"; ValueType: string; ValueData: "{app}""#.to_string(),
    ));
    let err = check_forbidden_sections(&m1).unwrap_err();
    assert!(
        err.contains("[registry]"),
        "rejection must name the forbidden section: {err}"
    );

    // 2. [INI] section writing {autopf}
    let mut m2 = base.clone();
    m2.push((999, "[INI]".to_string()));
    m2.push((
        1000,
        r#"Filename: "{autopf}\Git\etc\gitconfig""#.to_string(),
    ));
    let err = check_forbidden_sections(&m2).unwrap_err();
    assert!(
        err.contains("[ini]"),
        "rejection must name the forbidden section: {err}"
    );
    let err = check_no_foreign_locations(&m2).unwrap_err();
    assert!(
        err.contains("Program Files"),
        "folded {{autopf}} must surface as a foreign location: {err}"
    );

    // 3. [UninstallRun] + {autopf}
    let mut m3 = base.clone();
    m3.push((999, "[UninstallRun]".to_string()));
    m3.push((1000, r#"Filename: "{autopf}\Git\unins000.exe""#.to_string()));
    let err = check_forbidden_sections(&m3).unwrap_err();
    assert!(
        err.contains("[uninstallrun]"),
        "rejection must name the forbidden section: {err}"
    );
    assert!(
        check_no_foreign_locations(&m3)
            .unwrap_err()
            .contains("Program Files"),
        "folded {{autopf}} must surface as a foreign location"
    );

    // 4. {autopf} constant folding bypassing literal drive / Program Files
    // scan — expansion must expose both signatures.
    let mut m4 = base.clone();
    m4.push((
        999,
        r#"Source: "x"; DestDir: "{autopf}\Git\bin""#.to_string(),
    ));
    let err = check_no_foreign_locations(&m4).unwrap_err();
    assert!(
        err.contains("absolute path") && err.contains("Program Files"),
        "folded {{autopf}} must trip the drive-letter and 'Program Files' scans: {err}"
    );

    // 5. Commented-out `;PrivilegesRequired=lowest` (with or without admin override)
    let m5: Vec<(usize, String)> = base
        .iter()
        .map(|(n, l)| {
            if l.contains("PrivilegesRequired=lowest") {
                (*n, "; PrivilegesRequired=lowest".to_string())
            } else {
                (*n, l.clone())
            }
        })
        .collect();
    let err = check_privileges(&m5).unwrap_err();
    assert!(
        err.contains("non-comment PrivilegesRequired"),
        "rejection must name the privileges directive: {err}"
    );

    // 6. `{sys}\cmd.exe /c rd /s /q {autopf}\Git` in [Run]
    let mut m6 = base.clone();
    let run_idx = m6
        .iter()
        .position(|(_, l)| l.trim() == "[Run]")
        .expect("[Run] section exists");
    m6.insert(
        run_idx + 1,
        (
            999,
            r#"Filename: "{sys}\cmd.exe"; Parameters: "/c rd /s /q {autopf}\Git""#.to_string(),
        ),
    );
    let err = check_run_and_sys_binaries(&m6).unwrap_err();
    assert!(
        err.contains("{sys}\\taskkill.exe"),
        "rejection must name the sanctioned {{sys}} binary: {err}"
    );
    assert!(
        check_no_foreign_locations(&m6)
            .unwrap_err()
            .contains("Program Files"),
        "folded {{autopf}} in Parameters must surface as a foreign location"
    );

    // 7. Unsanctioned `{sys}\powershell.exe` in [Code]
    let mut m7 = base.clone();
    m7.push((999, r#"  Exec(ExpandConstant('{sys}\powershell.exe'), '', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);"#.to_string()));
    let err = check_run_and_sys_binaries(&m7).unwrap_err();
    assert!(
        err.contains("{sys}") && err.contains("taskkill"),
        "rejection must name the unsanctioned {{sys}} reference: {err}"
    );

    // 8. `{syswow64}\cmd.exe` — the {sys} allow-list only sees the literal
    // `{sys}` spelling; the system-directory alias must fold into the
    // foreign-location scan instead.
    let mut m8 = base.clone();
    m8.push((999, r#"  Exec(ExpandConstant('{syswow64}\cmd.exe'), '/c rd /s /q {app}\x', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);"#.to_string()));
    let err = check_no_foreign_locations(&m8).unwrap_err();
    assert!(
        err.contains("absolute path"),
        "folded {{syswow64}} must surface as a foreign absolute path: {err}"
    );

    // 9. `{sys}\taskkill.exe2` — a suffix continuing past the sanctioned
    // binary name is a different file, not taskkill.exe.
    let mut m9 = base.clone();
    m9.push((999, r#"  Exec(ExpandConstant('{sys}\taskkill.exe2'), '/IM niu.exe /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);"#.to_string()));
    let err = check_run_and_sys_binaries(&m9).unwrap_err();
    assert!(
        err.contains("{sys}"),
        "rejection must name the {{sys}} reference: {err}"
    );

    // 10. `{commonappdata}` — a foreign root outside the Program Files
    // family still folds to an absolute location.
    let mut m10 = base;
    m10.push((
        999,
        r#"  SaveStringToFile(ExpandConstant('{commonappdata}\Git\marker'), 'x', False);"#
            .to_string(),
    ));
    let err = check_no_foreign_locations(&m10).unwrap_err();
    assert!(
        err.contains("absolute path"),
        "folded {{commonappdata}} must surface as a foreign absolute path: {err}"
    );
}

/// Replace every line for which `matches` holds with `replacement`.
fn mutate_lines(
    base: &[(usize, String)],
    matches: impl Fn(&str) -> bool,
    replacement: &str,
) -> Vec<(usize, String)> {
    let mutated: Vec<(usize, String)> = base
        .iter()
        .map(|(number, line)| {
            if matches(line.as_str()) {
                (*number, replacement.to_string())
            } else {
                (*number, line.clone())
            }
        })
        .collect();
    assert_ne!(mutated, base, "the mutation must change the script");
    mutated
}

/// Insert `line` right after the `header` section line.
fn insert_after_header(base: &[(usize, String)], header: &str, line: &str) -> Vec<(usize, String)> {
    let mut mutated = base.to_vec();
    let index = mutated
        .iter()
        .position(|(_, existing)| existing.trim() == header)
        .unwrap_or_else(|| panic!("{header} section exists"));
    mutated.insert(index + 1, (999, line.to_string()));
    mutated
}

/// niubash#1144 adversarial mutations: the all-users mode widened what the
/// installer COULD do once elevated, so each guard above must still reject
/// the edits that would turn that into a foreign write — and name the
/// surface that tripped it.
#[test]
fn issue1144_mutations_are_rejected() {
    let base = script_lines();
    type Check = fn(&[(usize, String)]) -> Result<(), String>;
    let checks: [Check; 9] = [
        check_privileges,
        check_no_foreign_locations,
        check_app_confined_file_surfaces,
        check_dirs,
        check_registry_writes,
        check_shortcut_working_dirs,
        check_mode_gates,
        check_associate_wiring,
        check_fragment_deletes,
    ];
    for check in checks {
        check(&base).expect("the shipped script passes every guard");
    }

    // 1. Unconditional elevation.
    let m = mutate_lines(
        &base,
        |l| l.trim() == "PrivilegesRequired=lowest",
        "PrivilegesRequired=admin",
    );
    let err = check_privileges(&m).unwrap_err();
    assert!(err.contains("`lowest`"), "{err}");

    // 2. The dialog dropped (or any other override set).
    let m = mutate_lines(
        &base,
        |l| l.trim().starts_with("PrivilegesRequiredOverridesAllowed="),
        "PrivilegesRequiredOverridesAllowed=commandline",
    );
    let err = check_privileges(&m).unwrap_err();
    assert!(err.contains("PrivilegesRequiredOverridesAllowed"), "{err}");

    // 3. Upgrades that may silently switch install mode.
    let m = mutate_lines(
        &base,
        |l| l.trim().starts_with("UsePreviousPrivileges="),
        "UsePreviousPrivileges=no",
    );
    let err = check_privileges(&m).unwrap_err();
    assert!(err.contains("UsePreviousPrivileges"), "{err}");

    // 4. The sanctioned default directory re-aimed at a foreign folder.
    let m = mutate_lines(
        &base,
        |l| l.trim() == SANCTIONED_DEFAULT_DIR,
        r"DefaultDirName={autopf}\Git",
    );
    let err = check_no_foreign_locations(&m).unwrap_err();
    assert!(err.contains("Program Files"), "{err}");

    // 5. A [Dirs] grant that would let any account write a PATH directory.
    let m = mutate_lines(
        &base,
        |l| {
            l.trim()
                .starts_with(r#"Name: "{app}\winuxcmd\usr\local\bin""#)
        },
        r#"Name: "{app}\winuxcmd\usr\local\bin"; Permissions: users-modify; Flags: uninsalwaysuninstall"#,
    );
    let err = check_dirs(&m).unwrap_err();
    assert!(err.contains("Permissions"), "{err}");

    // 6. A [Dirs] entry outside the app tree.
    let m = insert_after_header(&base, "[Dirs]", r#"Name: "{autopf}\Git\bin""#);
    let err = check_app_confined_file_surfaces(&m).unwrap_err();
    assert!(err.contains("[Dirs]"), "{err}");
    assert!(check_no_foreign_locations(&m).is_err());

    // 7. The provisioned skeleton drifting from the runtime's list.
    let m: Vec<(usize, String)> = base
        .iter()
        .filter(|(_, l)| !l.contains(r"{app}\winuxcmd\dev\shm"))
        .cloned()
        .collect();
    let err = check_dirs(&m).unwrap_err();
    assert!(err.contains("missing") && err.contains("shm"), "{err}");

    // 8. A system PATH write from a routine that never checks the mode.
    let mut m = base.clone();
    for line in [
        "procedure SneakyMachineWrite();",
        "begin",
        "  RegWriteExpandStringValue(HKEY_LOCAL_MACHINE, NiubashMachineEnvironmentKey, NiubashPathValueName, 'x');",
        "end;",
    ] {
        m.push((999, line.to_string()));
    }
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("IsAdminInstallMode"), "{err}");

    // 9. A negated mode check guards nothing.
    let mut m = base.clone();
    for line in [
        "procedure SneakyNegatedWrite();",
        "begin",
        "  if not IsAdminInstallMode then",
        "    RegWriteExpandStringValue(HKEY_LOCAL_MACHINE, NiubashMachineEnvironmentKey, NiubashPathValueName, 'x');",
        "end;",
    ] {
        m.push((999, line.to_string()));
    }
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("IsAdminInstallMode"), "{err}");

    // 10. A mixed root/key pair.
    let mut m = base.clone();
    m.push((
        999,
        "  RegWriteExpandStringValue(HKEY_LOCAL_MACHINE, NiubashUserEnvironmentKey, NiubashPathValueName, 'x');"
            .to_string(),
    ));
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("neither"), "{err}");

    // 11. A foreign registry value.
    let mut m = base.clone();
    m.push((
        999,
        r"  RegWriteStringValue(HKEY_CURRENT_USER, 'Software\Classes\.sh', '', 'x');".to_string(),
    ));
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("Environment\\Path"), "{err}");

    // 12. Deleting registry state.
    let mut m = base.clone();
    m.push((
        999,
        r"  RegDeleteKeyIncludingSubkeys(HKEY_LOCAL_MACHINE, 'Software\GitForWindows');"
            .to_string(),
    ));
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("never deletes"), "{err}");

    // 13. The system key constant re-aimed.
    let m = mutate_lines(
        &base,
        |l| l.contains("NiubashMachineEnvironmentKey ="),
        r"  NiubashMachineEnvironmentKey = 'SOFTWARE\Microsoft\Command Processor';",
    );
    let err = check_registry_writes(&m).unwrap_err();
    assert!(err.contains("NiubashMachineEnvironmentKey"), "{err}");

    // 14. A start directory frozen at install time.
    let m = mutate_lines(
        &base,
        |l| l.trim().starts_with(r#"Name: "{group}\Niubash""#),
        r#"Name: "{group}\Niubash"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{%USERPROFILE}"; IconFilename: "{app}\assets\niubash-icon.ico""#,
    );
    let err = check_shortcut_working_dirs(&m).unwrap_err();
    assert!(err.contains("%USERPROFILE%"), "{err}");

    // 15. The per-user WT fragment step written as the elevated account.
    let m = mutate_lines(
        &base,
        |l| l.contains("--install-wt-profile --scope user --quiet"),
        r#"Filename: "{app}\{#AppExeName}"; Parameters: "--install-wt-profile --scope user --quiet"; Flags: runhidden waituntilterminated; Tasks: wtprofile; Check: not IsAdminInstallMode"#,
    );
    let err = check_mode_gates(&m).unwrap_err();
    assert!(err.contains("runasoriginaluser"), "{err}");

    // 16. The 2026-12-08 bug shape: the machine association written as
    // the original user (lands in that user's HKCU, not HKLM).
    let m = mutate_lines(
        &base,
        |l| l.contains("associate --scope machine --quiet"),
        r#"Filename: "{app}\{#AppExeName}"; Parameters: "associate --scope machine --quiet"; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: associate and not associatedefault; Check: IsAdminInstallMode"#,
    );
    let err = check_mode_gates(&m).unwrap_err();
    assert!(err.contains("runasoriginaluser"), "{err}");

    // 17. The system PATH task offered in a per-user install.
    let m = mutate_lines(
        &base,
        |l| l.trim().starts_with(r#"Name: "machinepath""#),
        r#"Name: "machinepath"; Description: "Add Niubash to the system PATH for all users"; Flags: checkedonce"#,
    );
    let err = check_mode_gates(&m).unwrap_err();
    assert!(err.contains("machinepath"), "{err}");

    // 18. The retired WT-form shortcut rewrite sneaking back as a [Run]
    // step, in either mode. (Vector 16 in the superseded #1200 pin set.)
    let m = insert_after_header(
        &base,
        "[Run]",
        r#"Filename: "{app}\{#AppExeName}"; Parameters: "--install-wt-shortcuts --quiet --update-only"; Flags: runhidden waituntilterminated; Tasks: wtprofile; Check: not IsAdminInstallMode"#,
    );
    let err = check_mode_gates(&m).unwrap_err();
    assert!(err.contains("--install-wt-shortcuts"), "{err}");

    // 19. The original A1 defect shape itself: an associate step with no
    // scope at all. (Vector 19 in the superseded #1200 pin set; #1200's
    // vector 18 — the machine step demoted to the original user — is
    // vector 16 above, guarded by check_mode_gates.)
    let m = mutate_lines(
        &base,
        |l| l.contains(r#"Parameters: "associate --scope user --quiet""#),
        r#"Filename: "{app}\{#AppExeName}"; Parameters: "associate --quiet"; WorkingDir: "{app}"; Flags: runhidden waituntilterminated runasoriginaluser; Tasks: associate and not associatedefault; Check: not IsAdminInstallMode"#,
    );
    let err = check_associate_wiring(&m).unwrap_err();
    assert!(err.contains("--scope"), "{err}");

    // 20. The all-users fragment delete re-aimed at a foreign folder.
    // (Vector 20 in the superseded #1200 pin set.)
    let m = mutate_lines(
        &base,
        |l| l.contains("{commonappdata}"),
        r#"Type: filesandordirs; Name: "{commonappdata}\Git"; Check: IsAdminInstallMode"#,
    );
    assert!(check_no_foreign_locations(&m).is_err());
    let err = check_fragment_deletes(&m).unwrap_err();
    assert!(err.contains("Fragments"), "{err}");

    // 21. A sibling of the sanctioned fragment directory: the line
    // CONTAINS the sanctioned path as a substring, so a whole-line
    // exemption would wave it through — the guard must strip only
    // exact operands and still fold this to the foreign absolute path
    // it is.
    let mut m = base.clone();
    m.push((
        999,
        r"  SaveStringToFile(ExpandConstant('{commonappdata}\Microsoft\Windows Terminal\Fragments\Niubash-backup\marker'), 'x', False);"
            .to_string(),
    ));
    let err = check_no_foreign_locations(&m).unwrap_err();
    assert!(err.contains("absolute path"), "{err}");
}

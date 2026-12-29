fn display(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The `niu doctor` install-scope row (niubash#1144). Shared with the tests
/// so the wording each scope prints stays pinned.
fn install_scope_row(scope: crate::install_scope::InstallScope, root: &Path) -> String {
    use crate::install_scope::InstallScope;
    match scope {
        InstallScope::AllUsers => format!(
            " install scope       all users — {}; self-update asks for administrator \
             approval, and changes inside this tree need an elevated shell",
            display(root)
        ),
        InstallScope::CurrentUser => {
            format!(" install scope       current user — {}", display(root))
        }
        InstallScope::Unregistered => format!(
            " install scope       not installer-registered — {} (portable archive, Scoop, \
             Microsoft Store, or a development build)",
            display(root)
        ),
    }
}

/// The dual-layer doctor rows of niubash#1144 §4.5, pure form.
#[allow(clippy::too_many_arguments)]
fn dual_layer_rows(
    user_root: Option<&Path>,
    machine_root: &Path,
    niu_root: Option<&str>,
    machine_links_ready: bool,
    scope_priority_raw: Option<&str>,
    user_association_registered: bool,
    machine_association_registered: bool,
) -> Vec<String> {
    let mut rows = vec![
        " install mode        machine-wide".to_string(),
        format!(" machine root        {}", display(machine_root)),
    ];
    match user_root {
        Some(root) => rows.push(format!(" user root           {}", display(root))),
        None => rows.push(" user root           (unavailable)".to_string()),
    }
    rows.push(format!(
        " NIU_ROOT            {}",
        niu_root.unwrap_or("(user root)")
    ));
    rows.push(
        " scope availability  machine scope available to elevated shells; \
         user scope is the default"
            .to_string(),
    );
    rows.push(if machine_links_ready {
        " machine links       healthy".to_string()
    } else {
        " machine links       damaged — an administrator must repair or reinstall".to_string()
    });
    if crate::dual_layer::ScopePriority::parse(scope_priority_raw).is_err() {
        rows.push(format!(
            " WPM_SCOPE_PRIORITY  invalid value {:?} — ignored (use 'user' or 'machine')",
            scope_priority_raw.unwrap_or_default()
        ));
    }
    rows.push(format!(
        " associations        user scope: {}; machine scope: {}",
        if user_association_registered {
            "registered"
        } else {
            "not registered"
        },
        if machine_association_registered {
            "registered"
        } else {
            "not registered"
        },
    ));
    // §8.5 defensive net. Doctor reports association state; the
    // first-run offer's shown-marker does not apply here.
    if crate::dual_layer::association_hint_needed(
        crate::install_scope::InstallScope::AllUsers,
        machine_association_registered,
        user_association_registered,
        false,
    ) {
        rows.push(" hint: run 'niu associate' to add Niubash to your Open-with menu".to_string());
    } else if !machine_association_registered && user_association_registered {
        rows.push(
            " hint: this machine has no machine-wide association; an administrator \
             can run 'niu associate --scope machine'"
                .to_string(),
        );
    }
    rows
}

/// One `niu doctor` advisory row for a bundled-shim shape violation
/// (niubash#810): `usr\bin\<name>` is a standalone binary where the
/// bundled component ships a winuxcmd shim, so the name misses the
/// forwarder's argv adapters (`awk` keeps emitting CRLF while `gawk`
/// works). Shared with the tests so the printed repair hint stays pinned.
fn bundled_shim_violation_row(name: &str, why: &str) -> String {
    format!(
        "bundled shim {name:<12} {why} — run `niu --relink-bundled-shims --force` \
         (old bytes kept as {name}.bak-<date>)"
    )
}

/// The `bundled tools` advisory row (without the leading two-space indent;
/// the caller prepends the info marker). Honest either way: the names of
/// what the release actually ships, or an explicit "none". On non-Windows
/// platforms (#194) the winuxcmd opt/ layout the bundle lives in does not
/// exist, so an empty bundle reads as n/a, not as an empty install.
fn bundled_tools_row(bundled: &[&str], platform: Platform) -> String {
    if !bundled.is_empty() {
        format!(
            " bundled tools       {} (shipped with the release, not system installs)",
            bundled.join(" ")
        )
    } else if platform.checks_windows_command_layer() {
        " bundled tools       none — this install ships no pre-installed packages".to_string()
    } else {
        " bundled tools       n/a — bundled tools ship in the Windows release layout".to_string()
    }
}

/// Severity of a doctor row that carries text produced by a helper (the
/// report loop owns the colored/plain markers; helpers stay pure so the
/// row wording is unit-testable without capturing stdout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowTone {
    Ok,
    Warn,
    Info,
}

/// Which external provider answers elevation on this machine
/// (niubash#429, decision A). Niubash itself never elevates: the Rubash
/// `sudo` builtin is opt-in only and UAC belongs to one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ElevationProvider {
    /// Microsoft sudo: in-box `sudo.exe`, ships from Windows build 26045
    /// (Windows 11 24H2).
    MsSudo,
    /// gsudo on PATH (the WPM package).
    Gsudo,
    /// Neither provider detected.
    None,
}

/// First Windows build carrying Microsoft sudo in-box (Windows 11 24H2).
const MS_SUDO_MIN_BUILD: u32 = 26045;

/// Classify the elevation channel from the raw probes. Microsoft sudo
/// wins when both providers exist — it is the in-box channel, and gsudo
/// stays reachable by its own name either way. The build floor is part
/// of the test: a stray `sudo.exe` on an older build is not Microsoft
/// sudo and must not be reported as one.
fn elevation_provider(
    build: Option<u32>,
    ms_sudo_on_path: bool,
    gsudo_on_path: bool,
) -> ElevationProvider {
    if ms_sudo_on_path && matches!(build, Some(b) if b >= MS_SUDO_MIN_BUILD) {
        ElevationProvider::MsSudo
    } else if gsudo_on_path {
        ElevationProvider::Gsudo
    } else {
        ElevationProvider::None
    }
}

/// The `elevation channel` advisory row (without the leading two-space
/// indent; the caller prepends the tone marker). Non-Windows platforms
/// reuse the shared n/a wording (#194): the MS-sudo/gsudo layer is a
/// Windows component, and the row must never read as "no provider
/// found" there.
fn elevation_channel_row(provider: ElevationProvider, platform: Platform) -> (RowTone, String) {
    if !platform.checks_windows_command_layer() {
        return (
            RowTone::Info,
            format!(" elevation channel   {WINDOWS_COMPONENT_NA}"),
        );
    }
    match provider {
        ElevationProvider::MsSudo => (
            RowTone::Ok,
            " elevation channel   Microsoft sudo detected (build >= 26045, sudo.exe on PATH) \
             — elevation is delegated to Windows; niu's builtin sudo stays off \
             (opt-in: NIU_ENABLE_RUBASH_SUDO=1)"
                .to_string(),
        ),
        ElevationProvider::Gsudo => (
            RowTone::Ok,
            " elevation channel   gsudo detected on PATH — elevation is delegated to \
             gsudo; niu's builtin sudo stays off (opt-in: NIU_ENABLE_RUBASH_SUDO=1)"
                .to_string(),
        ),
        ElevationProvider::None => (
            RowTone::Warn,
            " elevation channel   none found — install Microsoft sudo (Windows 11 24H2, \
             build >= 26045) or gsudo (`wpm install gsudo`) for elevated commands; \
             niu's builtin sudo is opt-in only (NIU_ENABLE_RUBASH_SUDO=1)"
                .to_string(),
        ),
    }
}

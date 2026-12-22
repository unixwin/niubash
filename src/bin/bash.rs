//! Thin Windows-compatible bash entry point for Niubash installations.
//!
//! AI invoker entry — forwards to the host shell (niu).
//!
//! The shim intentionally forwards the command line and standard handles
//! without interpreting shell syntax. It lets Unix scripts resolve
//! `/usr/bin/bash` to the installed Niubash executable.
//!
//! niubash#464: this binary is Niubash's own. The forwarding shim used to
//! be built from the rubash repository and staged into the package as a
//! guest; the behavior contract (the locate chain below, the
//! `NIU_INVOKED_AS` forward, the console rails) is unchanged, but the
//! bytes now come from the product that ships them, and the packager
//! stages one canonical copy (`winuxcmd\usr\bin\niu-shim.exe`) that
//! `niu --relink-shells` copies to a face wherever a hardlink cannot
//! exist. The console handling reuses the host's own rails
//! (`niubash_runtime::console_guard`) instead of a private copy, so the
//! niubash#379/#451/#455 fixes cannot drift apart again.

use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// niubash#1151: clear HANDLE_FLAG_INHERIT on this shim's own std
/// handles before the forward spawn (see the call site in `main`).
#[cfg(windows)]
fn clear_std_handle_inheritance() {
    use windows_sys::Win32::Foundation::{
        SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for n in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let h = unsafe { GetStdHandle(n) };
        if !h.is_null() && h != INVALID_HANDLE_VALUE {
            unsafe {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn main() {
    // niubash#379/#451: a plainly-spawned shim gets a *visible* console
    // window before this code runs — the auto-allocation the niu.exe
    // hardlink faces also hit. When the invocation is provably
    // non-interactive (-c/script/piped stdin), release a console that
    // exists for this process alone so the forward runs windowless;
    // interactive launches keep it so the forwarded shell has a real
    // console to inherit.
    if !interactive_launch_wanted() {
        niubash_runtime::console_guard::release_orphan_console();
    }
    let Some(shell) = locate_shell() else {
        let _ = writeln!(
            io::stderr(),
            "bash shim: cannot locate niu.exe; set NIU_SHELL to its path",
        );
        std::process::exit(127);
    };

    // GNU shell.c:733-737 keys the POSIX-mode contract off argv[0]: a
    // shell invoked as `sh' (or `ash') starts in POSIX mode, and a
    // leading `-' marks a login shell. One shim binary serves every
    // installed name (bash.exe, sh.exe, ...), so Windows argv[0] cannot
    // carry the contract through Command::new — the child would see the
    // resolved host path and `sh -c 'set -o | grep -w posix'` reported
    // off with `$0` = niu. Forward the invocation name through
    // NIU_INVOKED_AS instead; the host applies the same shell.c rules
    // (posix on for sh/ash, login marker) AND binds `$0` to the face:
    // GNU set_shell_name (shell.c:1778-1806) derives dollar_vars[0] from
    // the same argv[0], so `sh -c 'echo $0'` prints `sh` and
    // `bash -c 'echo $0'` prints `bash` (rubash#590; #504 forwarded only
    // the sh/ash faces). Replacing — never scrubbing — the variable
    // keeps the isolation #504 introduced: it describes how one process
    // was invoked, and a stale value inherited from an outer `sh' run
    // must not switch a nested `sh -c 'bash -c ...'` into POSIX mode
    // (bash.c: the child shell keys off its own argv[0], which this
    // forward re-creates faithfully).
    // niubash#1151: this shim's own std handles arrive inheritable, and
    // the forward below spawns the host with Stdio::inherit() — std
    // duplicates those handles for the child (the copies the host
    // legitimately receives as its stdio), but bInheritHandles=TRUE
    // also passes stray copies at their raw values, which the host
    // cannot recognize as std handles and so cannot de-inherit
    // (rubash#4331 covers only the host's own stdio). A long-lived
    // grandchild of any command the host runs then keeps the caller's
    // pipe open after the host exits. Clear the flag on our own std
    // handles first: std still duplicates them for the forward, so the
    // host's stdio is unchanged.
    #[cfg(windows)]
    clear_std_handle_inheritance();
    let launch_shell = resolve_launch_path(&shell);
    let mut command = Command::new(&launch_shell);
    niubash_runtime::console_guard::suppress_orphan_console(&mut command);
    match forwarded_invocation_name(env::args_os().next().as_deref()) {
        Some(invoked_as) => {
            command.env("NIU_INVOKED_AS", invoked_as);
        }
        None => {
            command.env_remove("NIU_INVOKED_AS");
        }
    }
    command
        .args(env::args_os().skip(1))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    // POSIX hosts replace the shim with the shell instead of spawning a
    // child and relaying its status. GNU bash is the process its caller
    // started: `$$` is the pid the caller sees in `$!`, signals sent to
    // that pid reach the shell, and a shell killed by a signal reports
    // 128+N to `wait` (the spawn-and-relay shape reported 1 and kept a
    // second process alive for every `bash`/`sh` invocation). `exec`
    // only returns on failure.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let error = command.exec();
        let _ = writeln!(
            io::stderr(),
            "bash shim: failed to start {}: {error}",
            launch_shell.display()
        );
        std::process::exit(126);
    }

    // Windows has no exec: spawn the host and relay its exit status.
    #[cfg(not(unix))]
    let status = command.status();

    #[cfg(not(unix))]
    match status {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "bash shim: failed to start {}: {error}",
                launch_shell.display()
            );
            std::process::exit(126);
        }
    }
}

/// niubash#451: the same "plausibly interactive" gate the host applies
/// before releasing an auto-allocated console. Bare `shim` on a terminal
/// stdin keeps the console (the desktop/shortcut face); `-i`/`-l`/
/// `--interactive`/`--login` in the leading option group does too. The
/// auto-allocated console binds its handles onto stdio, so a terminal
/// check on stdout would lie — the gate deliberately errs toward keeping.
#[cfg(windows)]
fn interactive_launch_wanted() -> bool {
    use std::io::IsTerminal as _;
    let rest: Vec<std::ffi::OsString> = env::args_os().skip(1).collect();
    if rest.is_empty() {
        return io::stdin().is_terminal();
    }
    for arg in &rest {
        let Some(arg) = arg.to_str() else { break };
        if !arg.starts_with('-') || arg == "-" || arg == "--" {
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if matches!(long, "interactive" | "login") {
                return true;
            }
            continue;
        }
        let flags = &arg[1..];
        if flags.bytes().all(|b| b.is_ascii_alphabetic()) && flags.contains(['i', 'l']) {
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
fn interactive_launch_wanted() -> bool {
    false
}

/// Resolve a bare executable filename (empty lexical parent, e.g. `NIU_SHELL=niu`)
/// against the current working directory before `Command::new`, so launching an
/// accepted same-installation bare `NIU_SHELL` does not fall back to `PATH` (#1353).
fn resolve_launch_path(shell: &Path) -> PathBuf {
    if !shell.is_absolute() && shell.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        if let Ok(cwd) = env::current_dir() {
            return cwd.join(shell);
        }
    }
    shell.to_path_buf()
}

/// The shell executable names the locate chain looks for.
#[cfg(windows)]
const SHELL_EXE_NAMES: [&str; 1] = ["niu.exe"];
#[cfg(not(windows))]
const SHELL_EXE_NAMES: [&str; 1] = ["niu"];

fn locate_shell() -> Option<PathBuf> {
    let current = env::current_exe().ok();
    let niu_shell = env::var_os("NIU_SHELL").map(PathBuf::from);
    let shell_env = env::var_os("SHELL").map(PathBuf::from);
    let path_env = env::var_os("PATH");
    locate_shell_with(
        niu_shell.as_deref(),
        current.as_deref(),
        shell_env.as_deref(),
        path_env.as_deref(),
    )
}

/// Reject an inherited `NIU_SHELL` that points to a *different* packaged
/// Niubash installation than the one owning this shim (for example, when
/// Windows Terminal is launched from installation A and opens installation B's
/// `winuxcmd/bin/bash.exe` profile), while keeping same-installation nested
/// runs and unpackaged dev layouts working.
fn inherited_niu_shell_matches_installation(candidate: &Path, current_exe: Option<&Path>) -> bool {
    let Some(current) = current_exe else {
        return true;
    };
    let current_root = niubash_runtime::shell_links::find_installation_root(current);
    let current_is_packaged = SHELL_EXE_NAMES
        .iter()
        .any(|name| current_root.join(name).is_file())
        && current_root.join("winuxcmd").is_dir();
    if !current_is_packaged {
        return true;
    }
    // Canonicalize relative NIU_SHELL paths before resolving their installation
    // root; otherwise a bare relative path like `niu` has an empty parent and
    // fails to match the packaged shim's installation root (#1353).
    let norm = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let resolved_candidate = norm(candidate);
    let candidate_root = niubash_runtime::shell_links::find_installation_root(&resolved_candidate);
    norm(&candidate_root) == norm(&current_root)
}

fn locate_shell_with(
    niu_shell: Option<&Path>,
    current_exe: Option<&Path>,
    shell_env: Option<&Path>,
    path_env: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(path) = niu_shell {
        if is_executable_file(path)
            && !same_as_exe(path, current_exe)
            && inherited_niu_shell_matches_installation(path, current_exe)
        {
            return Some(path.to_path_buf());
        }
    }

    if let Some(current) = current_exe {
        let mut directory = current.parent().map(Path::to_path_buf);
        while let Some(path) = directory {
            for name in SHELL_EXE_NAMES {
                let candidate = path.join(name);
                if is_executable_file(&candidate) && !same_as_exe(&candidate, current_exe) {
                    return Some(candidate);
                }
            }
            directory = path.parent().map(Path::to_path_buf);
        }
    }

    if let Some(path) = shell_env {
        if is_executable_file(path) && !same_as_exe(path, current_exe) {
            return Some(path.to_path_buf());
        }
    }

    SHELL_EXE_NAMES
        .iter()
        .find_map(|name| find_on_path_in(name, path_env, current_exe))
}

/// The invocation name worth forwarding to the host shell, if any.
/// Returns the raw `argv[0]` basename with `.exe` stripped (leading `-'
/// preserved, mirroring GNU shell.c's set_shell_name) when the stem
/// names a shell face the host must reproduce: `sh'/`ash' (the POSIX
/// contract, rubash#504) and `bash'/`rbash' (rubash#590 — GNU
/// set_shell_name binds dollar_vars[0] to the same argv[0], so `$0` must
/// read the invocation face, and shell.c:1258-1299 shell_is_restricted
/// keys `rbash' off it). Any other name forwards nothing, and the caller
/// scrubs any inherited NIU_INVOKED_AS instead.
fn forwarded_invocation_name(argv0: Option<&std::ffi::OsStr>) -> Option<String> {
    let argv0 = argv0?.to_str()?;
    let basename = argv0.rsplit(['/', '\\']).next()?;
    // Windows spellings can carry ".EXE"; strip the suffix case-insensitively.
    let stem = match basename.len().checked_sub(4) {
        Some(cut) if basename[cut..].eq_ignore_ascii_case(".exe") => &basename[..cut],
        _ => basename,
    };
    let stripped = stem.strip_prefix('-').unwrap_or(stem);
    if matches!(
        stripped.to_ascii_lowercase().as_str(),
        "sh" | "ash" | "bash" | "rbash"
    ) {
        Some(stem.to_string())
    } else {
        None
    }
}

fn find_on_path_in(
    name: &str,
    path_env: Option<&std::ffi::OsStr>,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    path_env.and_then(|path| {
        env::split_paths(path)
            .map(|directory| directory.join(name))
            .find(|candidate| is_executable_file(candidate) && !same_as_exe(candidate, current_exe))
    })
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn same_as_exe(path: &Path, current_exe: Option<&Path>) -> bool {
    let Some(current) = current_exe else {
        return false;
    };
    let Ok(candidate) = path.canonicalize() else {
        return false;
    };
    current
        .canonicalize()
        .ok()
        .is_some_and(|current| current == candidate)
}

#[cfg(test)]
#[path = "../bash_shim_tests.rs"]
mod tests;

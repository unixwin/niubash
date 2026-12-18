//! niu entry point (the niubash shell)
//!
//! Usage:
//!   niu                  → interactive REPL
//!   niu -c "command"     → execute one command, print exit code, exit
//!   niu -C "command"     → execute one REPL-style command, then exit
//!   niu script.sh        → execute a script file
//!   niu --help | -h      → usage
//!   niu --version        → version (niubash / rubash / winuxcmd)
//!   niu setup            → re-run the interactive setup wizard
//!   niu plugin discover → read-only overview of external plugin sources
//!   niu plugin source <cmd> → manage external plugin-manager sources
//!   niu --completion-probe "line" [cursor] → print REPL completions
//!   niu --install-wt-profile → write the Windows Terminal profile fragment
//!   niu --install-wt-shortcuts → deprecated no-op (niubash#1144 §7.1)
//!   niu update / --self-update → download and run the latest installer
//!   self-update / update-niubash → REPL commands for Niubash self-update

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rubash::invocation::ShellInvocation;

// niubash#775 / ruline#8: the ruline ABI crate's lib target is named
// `readline` (package `readline-abi`), so Rust code imports it under that
// name. Referring to it here is what puts its rlib on the link line;
// `build.rs` then anchors and exports the whole C surface listed in
// `scripts/readline-abi-exports.txt`.
use readline::rl_initialize;

/// #125/#140: std `println!`/`print!` panic on any stdout write error, and
/// this binary builds with `panic = "abort"`, so a reader closing the pipe
/// (`niu --version | head -1`; Windows reports os error 232 = ERROR_NO_DATA
/// rather than EPIPE) aborts the launcher mid-output. Shadow both macros
/// file-wide with writers that follow the engine's closed-pipe rule
/// (`is_closed_output_io_error`: BrokenPipe or raw os error 232) — write
/// what fits, then exit 0 quietly, matching the SIGPIPE termination GNU
/// exhibits when its stdout reader goes away. `eprint!`/`eprintln!` get the
/// same treatment minus the exit: a dead stderr must not abort either, but
/// the launcher's own exit status still belongs to the command that ran.
fn write_stdout_lossy(text: &str) {
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => {}
        Err(error)
            if error.kind() == std::io::ErrorKind::BrokenPipe
                || error.raw_os_error() == Some(232) =>
        {
            std::process::exit(0)
        }
        Err(_) => {}
    }
}

fn write_stderr_lossy(text: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr
        .write_all(text.as_bytes())
        .and_then(|()| stderr.flush());
}

macro_rules! print {
    ($($arg:tt)*) => {
        crate::write_stdout_lossy(&format!($($arg)*))
    };
}
macro_rules! println {
    () => {
        crate::write_stdout_lossy("\n")
    };
    ($($arg:tt)*) => {
        crate::write_stdout_lossy(&format!("{}\n", format_args!($($arg)*)))
    };
}
macro_rules! eprint {
    ($($arg:tt)*) => {
        crate::write_stderr_lossy(&format!($($arg)*))
    };
}
macro_rules! eprintln {
    () => {
        crate::write_stderr_lossy("\n")
    };
    ($($arg:tt)*) => {
        crate::write_stderr_lossy(&format!("{}\n", format_args!($($arg)*)))
    };
}

mod piped_stdout;
mod self_update;
mod skill;
// GNU variables.c FUNCNEST: 0/unset means no limit, so recursion depth is
// bounded only by the real stack. Debug frames in the engine's call chain
// run ~150KB each; 512MiB (reserved, not committed) covers func4.sub's
// FUNCNEST=0 recursion to f=201 with headroom — mirrors rubash's main.rs.
const NIU_MAIN_STACK_SIZE: usize = 512 * 1024 * 1024;

// Rubash moves long-lived internal files (including the cwd anchor) to
// high descriptors, normally 255 downwards (fd/unix.rs, rubash#3640).
// Linux fs/file.c:expand_fdtable can wait for a full RCU grace period
// when the first expansion comes AFTER the worker shares the table.
// Grow it once while it is private. No descriptor survives this call.
#[cfg(target_os = "linux")]
fn prepare_worker_fd_table() {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: sysconf takes a constant and no pointers. Leave small limits
    // and failed queries alone. Capacity is only a hint, never a requirement.
    let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    if limit <= 64 {
        return;
    }
    let slot = limit.min(256) as libc::c_int - 1;
    // Use a private pipe. Closing a duplicate of an inherited file could
    // release the process's record locks on that file.
    let Ok((reader, _writer)) = std::io::pipe() else {
        return;
    };
    // SAFETY: reader is live. F_DUPFD_CLOEXEC only allocates a vacant
    // descriptor, even if the caller has already supplied fd 255.
    let fd = unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_DUPFD_CLOEXEC, slot) };
    if fd >= 0 {
        // SAFETY: a successful fcntl above returned a new owned descriptor.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
    }
}

fn main() -> ExitCode {
    // niubash#352: start the NIU_TRACE_STARTUP clock here, not at
    // `Shell::new`, so the trace attributes the whole wrapper prologue
    // below (it is silent and nearly free unless the variable is set).
    niubash_runtime::startup_trace::tick("main: entry");
    // Restore the console (raw mode, cursor) on the panic path before the
    // default hook reports; with `panic = "abort"` this is the last code
    // that runs because no Drop guards execute.
    niubash_runtime::panic_restore::install_panic_hook();
    // niubash#775: initialize the in-process readline ABI exactly once, before
    // any `enable -f` loadable builtin can be `dlopen`ed. `rl_initialize`
    // builds the default keymaps/funmaps and allocates `rl_line_buffer`, so a
    // plugin that reads the exported globals sees an initialized editor
    // state rather than null pointers. The runtime then mirrors the live
    // Reedline buffer/point into those globals at every host boundary and
    // dispatches plugin key bindings from the same keymap arrays.
    //
    // SAFETY: the exported ABI is initialized once from the main thread
    // before the shell's worker thread starts; the call only touches the
    // crate's own process-wide state.
    unsafe { rl_initialize() };
    // Snapshot the default keymaps before any rc file or plugin can register
    // a defun: the live-routing layer diffs against this baseline to tell a
    // plugin binding apart from a host default (niubash#775).
    niubash_runtime::readline_live::capture_baseline();
    niubash_runtime::startup_trace::tick("main: readline ABI ready");
    #[cfg(target_os = "linux")]
    prepare_worker_fd_table();
    let code = std::thread::Builder::new()
        .name("niu-main".to_string())
        .stack_size(NIU_MAIN_STACK_SIZE)
        .spawn(run_main)
        .expect("spawn niubash main thread")
        .join()
        .unwrap_or_else(|_| ExitCode::from(1));
    // niubash#245: before the process tears down its threads, let the
    // piped-stdout pump (when installed) forward everything still in
    // flight — the main-return path of every non-interactive run drains
    // here so normal runs never lose buffered output.
    piped_stdout::finish();
    code
}

/// niubash#379: does this invocation plausibly want its console? False only
/// when the run is provably non-interactive — anything else keeps the
/// window (a false positive just preserves today's behavior).
///
/// - bare `niu` on a terminal stdin: the desktop/shortcut face — the user
///   opened this window on purpose (an agent's bare `niu` over pipes reads
///   stdin instead, non-terminal);
/// - `-i`/`--interactive`/`-l`/`--login` in the leading option run: an
///   explicit request for an interactive session.
///
/// The option run is walked with the SAME `classify_leading_option_word`
/// rules `launcher_dispatch_index` uses (GNU `parse_shell_options`): a
/// value-taking option consumes its next argv word, so in
/// `niu --rcfile <rc> -i` / `niu -o vi -i` the trailing `-i` is an option
/// (interactive), not an operand — while in `niu --rcfile -i` the `-i` IS
/// the rcfile value and never counts. A `-c`/`-s` word, an operand, or
/// `--` ends the run: words after that are positional, never flags
/// (`niu script.sh -i` stays non-interactive).
fn interactive_launch_wanted(args: &[String]) -> bool {
    use std::io::IsTerminal;
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    if rest.is_empty() {
        return std::io::stdin().is_terminal();
    }
    let mut index = 1usize;
    while let Some(arg) = args.get(index) {
        if arg == "-" || arg == "--" {
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if matches!(long, "interactive" | "login") {
                return true;
            }
        } else if arg.starts_with('-') {
            let flags = &arg[1..];
            if flags.bytes().all(|b| b.is_ascii_alphabetic()) && flags.contains(['i', 'l']) {
                return true;
            }
        }
        match classify_leading_option_word(arg) {
            LeadingOptionWord::EngineRoute => break,
            LeadingOptionWord::Consumes(consumed) => index += 1 + consumed,
        }
    }
    false
}

/// niubash#578: collect the process argv through `args_os`, never
/// `env::args()`. `env::args()` PANICS on the first non-Unicode word —
/// a `-c` string or script name carrying raw bytes outside UTF-8 (on
/// Windows: an unpaired UTF-16 surrogate or legacy-code-page bytes from
/// the invoking host) killed the shell at startup with a Rust panic
/// banner and rc 101, before any shell error surface could engage. The
/// bundled `bash` face forwards argv with `args_os` losslessly; the
/// host honors that contract by collecting losslessly here and
/// converting lossily ONLY at this boundary, per word, because the CLI
/// parser below consumes `String`s. A non-UTF-8 word therefore reaches
/// its consumer under its lossy rendering: a script name that does not
/// decode is looked up under the lossy name and fails as an ordinary
/// shell error (rc 127/2 class), and a non-UTF-8 argv[0] shows its
/// lossy form in `$0` and diagnostics — the loss is silent but bounded
/// to the affected word, and it can never crash the process.
fn collect_process_argv() -> Vec<String> {
    std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

/// niubash#578: argv[0] through the same lossless-first collection as
/// [`collect_process_argv`] (a non-Unicode face name must not panic the
/// `--dump-po-strings` source-name lookup either).
fn process_argv0() -> String {
    std::env::args_os()
        .next()
        .map(|arg| arg.to_string_lossy().into_owned())
        .unwrap_or_else(|| "niu".to_string())
}

fn run_main() -> ExitCode {
    niubash_runtime::startup_trace::tick("main: worker thread");
    // Collected once, through args_os (niubash#578 — see
    // collect_process_argv), and shared by every consumer below.
    let mut args: Vec<String> = collect_process_argv();

    // niubash#379: before anything else runs, drop a console Windows
    // auto-allocated for this process alone — a console-less invoker that
    // plainly spawns `niu -c`/`niu script.sh` gets a visible window that
    // outlives the whole command. Interactive launches keep theirs.
    if !interactive_launch_wanted(&args) {
        niubash_runtime::console_guard::release_orphan_console();
    }

    // niubash#755: keep the early overlap for the bare terminal REPL.
    // For option-bearing invocations, wait for ShellInvocation to distinguish
    // an editor from commands and scripts with interactive startup files.
    if args.len() < 2 && niubash_runtime::terminal::stdio_is_interactive() {
        niubash_runtime::completion::external::warm_embedded_definitions();
    }

    // niubash#245: guard a piped stdout for non-interactive executions
    // BEFORE anything can write (Rust caches the stdio handle on first
    // use, so the interposition must land first). A reader that closes
    // the pipe must terminate niu — one diagnostic, status 1 — instead
    // of letting an unbounded producer loop on per-write failures.
    // rubash#873 companion: consume the engine's background-wrapper spawn
    // handshake (`--internal-bg-wrapper=<nonce>` argv flag + the matching
    // __RUBASH_BACKGROUND_WRAPPER env nonce) before any launcher dispatch
    // sees argv. The rubash engine inside niu spawns wrapper respawns for
    // background jobs addressed to this very binary; its spawn site
    // attaches the niu-CLI-specific flag only when the host CLI declared
    // itself a consumer (this call), so skipping it would leak the flag
    // into our GNU-aligned option parser —
    // `bash: --internal-bg-wrapper=<nonce>: invalid option` + usage, rc 2 —
    // and kill every wrapper respawn (niubash master CI,
    // tests/background_spawn_args.rs). The call also arms the in-process
    // wrapper role when both channels agree, keeping the #737
    // dies-with-the-wrapper cascade live for niu the way rubash's own
    // main() has it. For plain invocations this is just the env scrub.
    // niubash#1129 / rubash#4296: opt in to the engine's detached
    // procsub finish. niu's process IS the shell's process -- when a
    // niu session ends, this process exits -- so the exit sweep may
    // hand a persistent output procsub's deferred body to a detached
    // re-exec of this binary (the `--internal-procsub-body` dispatch
    // below, which this same main answers) instead of running the
    // body synchronously on the exiting thread, where a body like
    // `sleep 3600` froze the shell's exit (and, interactively, its
    // whole input surface) without bound. This opt-in is unlike the
    // rubash#1175/#2345 pair, which stay off for niu: those change
    // how session children are spawned mid-session, while this one
    // only changes who runs a body the shell has already finished
    // feeding, after the shell itself is done.
    rubash::builtins::exec::enable_detached_procsub_finish();
    rubash::script_driver::consume_background_wrapper_handshake(&mut args);
    piped_stdout::install_for_argv(&args);

    // Initialize logging (only error level by default)
    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Error)
        .parse_env("RUST_LOG")
        .init();

    // Install Ctrl+C handler (best-effort)
    niubash_runtime::ctrl_c::install();
    niubash_runtime::console_guard::prefer_utf8_code_page();
    niubash_runtime::console_guard::enable_vt_output();

    // Expose the host binary path so rubash's bash shim can forward to niu.
    // Invoked through a `bash`/`sh` hardlink, `current_exe()` is that face; the
    // contract these variables carry is the shell itself, so report the real
    // `niu.exe` of this installation while `$BASH`/`$SHELL` keep following the
    // invoked name (GNU: $BASH names the shell that is running).
    if let Ok(invoked) = std::env::current_exe() {
        let shell = niubash_runtime::shell_links::resolved_shell_path(&invoked);
        if let Some(path) = shell.to_str() {
            std::env::set_var("NIU_SHELL", path);
        }
    }
    niubash_runtime::startup_trace::tick("main: process guards");

    if let Some(name) = args
        .get(1)
        .and_then(|arg| arg.strip_prefix("--internal-"))
        .filter(|name| matches!(*name, "yes" | "head" | "wc"))
    {
        run_internal_pipeline_utility(name, &args[2..]);
    }

    // niubash#1129 / rubash#4296: detached finisher for one persistent
    // output process substitution body handed off by an exiting niu
    // shell (see the opt-in above and rubash's
    // `Executor::close_all_persistent_output_process_substitutions`).
    // argv is `--internal-procsub-body <carrier> <body-file>` and the
    // parent wired this process's fd 0 to the carrier file; the body
    // runs as this process's one command string and both scratch
    // files are removed afterwards. Handled before any launcher or
    // engine dispatch sees argv, like the --internal-* utilities
    // above -- the GNU option parser would refuse the flag.
    if args.get(1).map(String::as_str) == Some("--internal-procsub-body") {
        run_internal_procsub_body(&args);
    }

    // `--cwd-state <file>`: restore the recorded directory before anything
    // else runs — niu's own startup, a relative script path, and
    // `source_non_interactive_env` must all see the directory the caller
    // last left behind. The scan only ever strips a prefix group of its own
    // flags, so positional parameters and bash-style options are untouched.
    let mut args = match extract_cwd_state_options(&args) {
        Ok(args) => args,
        Err(error) => {
            // deep-audit A4-10: render the anyhow chain ({:#}), not
            // just the outermost context — see the run() site below.
            eprintln!("niu: {error:#}");
            return ExitCode::from(1);
        }
    };
    // rubash#362 (niubash#362): an over-long `-c` script from a respawned
    // async `&` child arrives named by __RUBASH_CMD_FILE (the engine's spawn
    // side wrote it to a temp file because the serialized function table
    // overflows the Windows command line). Splice it back into argv here,
    // before the engine reads it and before Shell::new imports the process
    // environment.
    rubash::invocation::materialize_command_file(&mut args);
    restore_cwd_state();
    niubash_runtime::startup_trace::tick("main: argv ready");

    if let Err(e) = run(&args) {
        if is_broken_pipe_error(&e) {
            return ExitCode::from(1);
        }
        // deep-audit A4-10: `{}` prints only the outermost anyhow
        // context, silently discarding every cause the runtime
        // attached (the serde detail under "could not parse …", the
        // io error under a context string) — several CLI failures
        // surfaced as a bare context line with no actionable content.
        // `{:#}` renders the whole chain on one line.
        eprintln!("niu: {:#}", e);
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn run(args: &[String]) -> anyhow::Result<()> {
    if args.len() < 2 {
        return if niubash_runtime::terminal::stdio_is_interactive() {
            run_repl()
        } else {
            run_stdin_script()
        };
    }

    let first = &args[1];
    // GNU shell.c parse_shell_options: every argv word starting with '-' or
    // '+' is shell-option syntax (-c/-i/-o/-O/+B/+o ...), never a script
    // name. Route all of them through the engine's ShellInvocation parser —
    // a rejected option is a usage error, not "No such file or directory".
    if first.starts_with('-') || first.starts_with('+') {
        if !matches!(
            first.as_str(),
            "-h" | "--help"
                | "-V"
                | "--version"
                | "-C"
                | "--repl-command"
                | "--completion-probe"
                | "--install-wt-profile"
                | "--install-wt-shortcuts"
                | "--self-update"
        ) && !is_encoded_command_word(first)
            && !legacy_command_mode_has_post_c_login_flag(args)
        {
            // GNU shell.c parse_shell_options walks argv in one left-to-right
            // pass: option words may stand in any order before the first
            // non-option operand, and the shell does not re-dispatch on the
            // first word alone. A launcher-owned word therefore keeps its
            // meaning wherever it appears among the leading options
            // (niubash#148): `niu --norc -C 'cmd'` used to fall through to
            // the engine parser here, which has no REPL-command -C (GNU -C
            // is noclobber) and then treated the command string as a script
            // path. Words after the launcher flag's own argument keep GNU
            // operand semantics, so `niu -C 'cmd' --norc` still binds
            // --norc as $0 exactly like `bash -c 'cmd' --norc`.
            if let Some(index) = launcher_dispatch_index(args) {
                return dispatch_launcher_word(args, index);
            }
            // P3 invocation alignment: a leading-dash argument the engine parser
            // rejects is a usage error with the GNU surface (shell.c:874-881):
            // "<shell>: <option>: invalid option" + usage block, rc 2
            // (EX_BADUSAGE). The engine (rubash main.rs) reports under the
            // literal "bash" name so the upstream invocation suite normalizes
            // byte-for-byte; keep that convention.
            return match ShellInvocation::parse(&args[1..]) {
                Ok(_) => run_shell_invocation(&args[1..]),
                Err(message) => {
                    eprintln!("bash: {message}");
                    if message.contains("invalid option") {
                        show_shell_usage();
                    }
                    piped_stdout::finish_and_exit(2);
                }
            };
        }
        // The leading word is itself a launcher word (or the legacy
        // `niu -c -l cmd` shape kept above): dispatch on argv[1].
        return dispatch_launcher_word(args, 1);
    }
    if shell_face_name(args).is_none() {
        match first.as_str() {
            "setup" | "configure" => {
                // niubash#195: `--help`/`-h` is a usage request, never a wizard
                // run — always answer in plain text so piped output stays clean.
                if args[2..].iter().any(|arg| arg == "-h" || arg == "--help") {
                    show_setup_usage();
                    return Ok(());
                }
                if let Some(value) = setup_rc_policy_arg(&args[2..])? {
                    return run_setup_rc_policy(&args[2..], &value);
                }
                let git_cred = setup_git_credential_helper_arg(&args[2..]);
                return match setup_preset_arg(&args[2..]) {
                    Some(name) => {
                        niubash_runtime::setup_wizard::apply_preset(&name)?;
                        if git_cred {
                            niubash_runtime::setup_wizard::apply_git_credential_helper()?;
                        }
                        Ok(())
                    }
                    None if git_cred => {
                        niubash_runtime::setup_wizard::apply_git_credential_helper()
                    }
                    None => niubash_runtime::setup_wizard::rerun_wizard(),
                };
            }
            "font" => return niubash_runtime::fonts::run_font_command(),
            "doctor" => return niubash_runtime::doctor::run_doctor(skill::SKILL_FILES),
            "config" => return run_config_command(&args[2..]),
            "help" => return run_help_command(&args[2..]),
            "plugin" => return run_plugin_command(args),
            "skill" => return skill::run_skill_command(args),
            "associate" => return run_associate_command(&args[2..]),
            "path" => return run_path_command(&args[2..]),
            "update" => return self_update::run(&args[2..]),
            // Anything else is a script name, for every face.
            _ => {}
        }
    }
    // Treat as a script file to execute
    {
        let mut shell = niubash_runtime::Shell::new_for_command()?;
        let content = read_script_operand(&shell, first)?;
        shell.set_script_name(first);
        shell.session_mut().inherit_process_stdin();
        // niubash#399: a login-marked argv[0] (`-niu script`) sources the
        // login profile chain here, and an `exit` in any sourced startup
        // file ends the invocation with its status before the script runs.
        if let Some(status) = shell.source_non_interactive_env() {
            finish_startup_exit(&mut shell, status);
        }
        shell.session_mut().set_positional(args[2..].to_vec());
        let code = shell.execute_script(&content)?;
        let code = shell.finish_with_engine_finish(code);
        finish_one_shot(&shell, code);
        Ok(())
    }
}

/// Open a script operand the way GNU open_shell_script does — the ONE
/// script-opening path shared by the direct route (`niu script`) and
/// the ShellInvocation route (`niu -- script`, `niu -i script`), which
/// used to diverge (niubash#591: the invocation route had no $PATH
/// search and no binary refusal). Steps: try the name as given; when
/// that fails and the name has no path separator, search $PATH
/// (shell.c:1572-1601, findcmd.c find_path_file — that is how `bash ls`
/// finds and then refuses the binary /usr/bin/ls); refuse a missing
/// name with EX_NOTFOUND (127), a directory or an unreadable file with
/// 126, and a binary file with EX_BINARY_FILE (126,
/// general.c:718-741 check_binary_file: NUL in the first line(s) or an
/// ELF image). Non-UTF-8 bytes are NOT a refusal: check_binary_file is
/// GNU's only script rejection gate, and the bytes then decode through
/// the engine's script-text decoding (raw-byte markers, rubash#132),
/// exactly as rubash's own main opens operands (niubash#654).
/// A missing/unreadable operand is the SHELL's diagnostic
/// with the shell's statuses, never a raw `(os error N)` + rc 1
/// (niubash#406, niubash#547). Refusals exit the process directly, as
/// both routes always did inline.
///
/// The diagnostic prolog follows GNU error.c:90-118 get_name_for_error:
/// $0 is argv[0] VERBATIM while the operand is still unopened
/// (shell.c:1797-1799 set_shell_name binds dollar_vars[0] to argv0), so
/// an open failure (ENOENT/EACCES) reads `<argv0>: <name>: ...`; once the
/// open has succeeded $0 is the script name, so a directory or binary
/// refusal reads `<name>: <name>: ...`.
fn invocation_argv0() -> String {
    std::env::var("NIU_INVOKED_AS")
        .ok()
        .or_else(|| {
            std::env::args_os()
                .next()
                .map(|arg| arg.to_string_lossy().into_owned())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "niu".to_string())
}

fn read_script_operand(shell: &niubash_runtime::Shell, name: &str) -> anyhow::Result<String> {
    let mut script = script_arg_to_host_path(name);
    if !script.exists() && !name.contains('/') && !name.contains('\\') {
        if let Some(found) = shell.find_script_on_path(name) {
            script = found;
        }
    }
    if !script.exists() {
        // shell.c shell_execve on a name that is neither option,
        // builtin, nor file: ENOENT surface, EX_NOTFOUND (127). The open
        // failed, so $0 is still argv[0] — `bash notthere` answers
        // `<argv0>: notthere: No such file or directory`.
        eprintln!("{}: {name}: No such file or directory", invocation_argv0());
        piped_stdout::finish_and_exit(127);
    }
    if script.is_dir() {
        // niubash#547: a directory operand exists but is not an
        // executable script — GNU answers `Is a directory` with
        // EX_NOTFOUND's sibling 126 (shell_execscript EISDIR arm). The
        // file opened, so $0 is the script name: `bash /` answers
        // `/: /: Is a directory`.
        eprintln!("{name}: {name}: Is a directory");
        piped_stdout::finish_and_exit(126);
    }
    let bytes = match std::fs::read(&script) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("{}: {name}: Permission denied", invocation_argv0());
            piped_stdout::finish_and_exit(126);
        }
        Err(error) => return Err(error.into()),
    };
    // niubash#654: the two GNU gates stay separate — binary
    // determination (check_binary_file) is the only refusal; byte
    // decoding goes through bytes_to_script_text, which carries
    // invalid UTF-8 sequences as raw-byte markers the engine executes
    // (rubash#132). Merging them refused every Latin-1 script with
    // rc 126 while rubash and GNU ran it fine.
    if rubash::script_driver::check_binary_file(&bytes) {
        // GNU shell.c:1685-1692 reports `<shell_name>: <filename>` with
        // the script name already bound to $0 — `bash /bin/sh` answers
        // `/bin/sh: /bin/sh: cannot execute binary file`.
        eprintln!("{name}: {name}: cannot execute binary file");
        piped_stdout::finish_and_exit(126);
    }
    Ok(rubash::script_driver::bytes_to_script_text(&bytes))
}

/// The shell face of this invocation, when `argv[0]` (or the forwarding shim's
/// `NIU_INVOKED_AS`) names one. A shell reached as `bash`/`sh`/`ash`/`rbash`
/// must behave like one: Niubash's product verbs are not shell words, and GNU
/// bash reads the first non-option word as the script to run - `bash setup`
/// runs a file named `setup`, it does not open a wizard (unixwin/niubash#377).
fn shell_face_name(args: &[String]) -> Option<String> {
    let invoked = std::env::var("NIU_INVOKED_AS")
        .ok()
        .or_else(|| args.first().cloned());
    rubash::usage::invocation_help_name(invoked.as_deref())
}

/// How a leading `-`/`+` word interacts with the engine's option run while
/// `launcher_dispatch_index` walks argv left to right.
enum LeadingOptionWord {
    /// The word starts command/stdin mode (`-c`, `-s`, an accepted cluster
    /// containing `c`/`s`, `--`, or the first non-option operand): the rest
    /// of the run belongs to the engine route, so stop scanning.
    EngineRoute,
    /// A leading option word that consumes this many extra argv words beyond
    /// itself (0 for a boolean flag or a long option without a value).
    Consumes(usize),
}

/// Classify a leading option word for the launcher's argv walk. This mirrors
/// GNU `parse_shell_options` / `ShellInvocation::parse` (rubash#697): only
/// `o`/`O` take the NEXT argv word, and they do so inside a clustered flag
/// too, so `-eo pipefail` is `-e` plus `-o` whose value is the following
/// word. A cluster containing `c`/`s` hands the next operand to the engine
/// (`-lc 'cmd'`), and an unknown letter stays a single word the engine
/// rejects (niubash#390).
fn classify_leading_option_word(word: &str) -> LeadingOptionWord {
    match word {
        // End of options: the next word is the script operand.
        "--" => return LeadingOptionWord::EngineRoute,
        "--rcfile" | "--init-file" => return LeadingOptionWord::Consumes(1),
        // Any other GNU long option takes no separate value.
        _ if word.starts_with("--") => return LeadingOptionWord::Consumes(0),
        _ => {}
    }
    let mut chars = word.chars();
    match chars.next() {
        Some('-' | '+') => {}
        // Not an option word: engine route.
        _ => return LeadingOptionWord::EngineRoute,
    }
    let letters: Vec<char> = chars.collect();
    // A lone `-`/`+` is a single word; an accepted cluster is expanded by
    // the engine. Only clusters made entirely of accepted letters consume
    // anything here; an unknown-letter cluster is left for the engine to
    // report, and it consumes no value word at this level.
    if !letters.is_empty()
        && letters
            .iter()
            .all(|letter| rubash::usage::is_short_option_letter(*letter))
    {
        if letters.contains(&'c') || letters.contains(&'s') {
            return LeadingOptionWord::EngineRoute;
        }
        return LeadingOptionWord::Consumes(
            letters
                .iter()
                .filter(|letter| **letter == 'o' || **letter == 'O')
                .count(),
        );
    }
    LeadingOptionWord::Consumes(0)
}

/// Whether `word` names the encoded-command verbatim handoff in any accepted
/// spelling: `--encoded-command` (the canonical GNU-style spelling) or `--ec`
/// (the short alias) matched exactly, plus the PowerShell spelling
/// `-EncodedCommand` matched case-insensitively — like every PowerShell
/// parameter name — so tooling that already emits `pwsh -EncodedCommand
/// <b64>` command lines reaches the same route unchanged (niubash#474). The
/// comparison is against the whole word only, so the single-dash cluster
/// space is untouched: `-ec` keeps its GNU `-e -c` meaning.
fn is_encoded_command_word(word: &str) -> bool {
    word == "--encoded-command" || word == "--ec" || word.eq_ignore_ascii_case("-encodedcommand")
}

/// Index of the launcher-owned word among the leading option words of `args`
/// (argv[1]..), honoring GNU parse_shell_options' single left-to-right walk:
/// engine options that take a separate argument (`-o`, `-O`, `--rcfile`,
/// `--init-file`, and accepted clusters containing `o`/`O`) consume the
/// following word(s), command/stdin words and the first non-option word hand
/// the rest to the engine route, and every other `-`/`+` word is engine
/// shell-option syntax. Returns `None` when the whole leading option run
/// belongs to the engine.
fn launcher_dispatch_index(args: &[String]) -> Option<usize> {
    const LAUNCHER_WORDS: &[&str] = &[
        "-h",
        "--help",
        "-V",
        "--version",
        "-C",
        "--repl-command",
        "--completion-probe",
        "--install-wt-profile",
        "--install-wt-shortcuts",
        "--relink-shells",
        "--relink-bundled-shims",
        "--self-update",
        "--encoded-command",
    ];
    let mut index = 1usize;
    while let Some(arg) = args.get(index) {
        if LAUNCHER_WORDS.contains(&arg.as_str()) || is_encoded_command_word(arg) {
            return Some(index);
        }
        match classify_leading_option_word(arg) {
            LeadingOptionWord::EngineRoute => return None,
            LeadingOptionWord::Consumes(consumed) => index += 1 + consumed,
        }
    }
    None
}

/// Run the launcher word at `args[index]`. `args[1..index]` are the option
/// words that stood before it (applied by the handlers that understand
/// them); `args[index + 1..]` are the word's own arguments.
fn dispatch_launcher_word(args: &[String], index: usize) -> anyhow::Result<()> {
    let word = args[index].as_str();
    let leading_options = &args[1..index];
    let rest = &args[index + 1..];
    // niubash#585 host half (the engine half is rubash#596, printed through
    // the shared `rubash::usage` since rubash#606): GNU keys --help and
    // --version off argv[0]'s basename, so `bash --help` answers with the
    // GNU usage form and `bash --version` with the GNU version banner, byte
    // for byte what the engine binary prints, while every niu-face
    // invocation keeps the product surfaces. -h/-V are deliberately NOT
    // forked (GNU -h is hashall, not help - rubash#596's oracle finding).
    let face_name = shell_face_name(args);
    match word {
        "--help" if face_name.is_some() => {
            rubash::usage::show_shell_help(face_name.as_deref().unwrap_or("bash"), None);
            Ok(())
        }
        "--version" if face_name.is_some() => {
            rubash::usage::show_shell_version(None);
            Ok(())
        }
        "-h" | "--help" => {
            print_usage();
            Ok(())
        }
        "--version" | "-V" => {
            print_version();
            Ok(())
        }
        "--completion-probe" => {
            print_completion_probe(rest)?;
            Ok(())
        }
        "--install-wt-profile" => {
            install_windows_terminal_profile(rest)?;
            Ok(())
        }
        "--install-wt-shortcuts" => {
            install_windows_terminal_shortcuts(rest)?;
            Ok(())
        }
        "--relink-shells" => {
            // The installer, the WinuxCmd link provider and a portable unzip
            // call this after laying the tree down, and after an update
            // replaced niu.exe: the shell faces become hardlinks to the real
            // binary instead of forwarding shims (unixwin/niubash#377).
            relink_shell_faces(rest)?;
            Ok(())
        }
        "--relink-bundled-shims" => {
            // The installer runs this after `wpm links rebuild`: wpm only
            // reconciles names recorded in `.wpm` state, which the bundled
            // install deliberately does not ship, so the package shims
            // (`usr\bin\awk.exe`, `gawk.exe`) would stay on the previous
            // winuxcmd.exe image after an upgrade (unixwin/niubash#468).
            relink_bundled_shims(rest)?;
            Ok(())
        }
        "--self-update" => self_update::run(rest),
        _ if is_encoded_command_word(word) => {
            // Agent/CI channel: the payload arrives base64-encoded, so no
            // shell quoting, heredoc, or `base64.exe` subprocess is involved
            // on the way in. Decode it and re-enter the engine's `-c` route
            // with the leading invocation flags kept in front, so `-e`,
            // `-u`, `-o pipefail`, `-eu`, `--norc`, ... reach the shell
            // exactly as they do for an unencoded `-c` (niubash#390). Words
            // after the payload keep GNU `-c` operand meaning ($0 plus
            // positional parameters), matching the unencoded form.
            let Some(payload) = rest.first() else {
                anyhow::bail!("--encoded-command requires an argument");
            };
            let command = decode_base64_utf8(payload)?;
            let mut invocation_args = Vec::with_capacity(leading_options.len() + rest.len() + 1);
            invocation_args.extend(leading_options.iter().cloned());
            invocation_args.push("-c".to_string());
            invocation_args.push(command);
            invocation_args.extend(rest[1..].iter().cloned());
            // A rejected leading option must use the engine route's GNU
            // surface (shell.c:874-881): "bash: <option>: invalid option"
            // plus the usage block, rc 2 — not the launcher's "niu:" prefix.
            if let Err(message) = ShellInvocation::parse(&invocation_args) {
                eprintln!("bash: {message}");
                if message.contains("invalid option") {
                    show_shell_usage();
                }
                piped_stdout::finish_and_exit(2);
            }
            run_shell_invocation(&invocation_args)
        }
        "-C" | "--repl-command" => run_repl_command(word, leading_options, rest),
        // Only reachable for the legacy `niu -c -l <cmd>` shape: a plain
        // leading -c routes to the engine parser above.
        "-c" => {
            let command_mode = parse_legacy_command_mode(rest)?;
            let mut shell = niubash_runtime::Shell::new_one_shot()?;
            niubash_runtime::startup_trace::tick("-c: Shell::new");
            shell.session_mut().inherit_process_stdin();
            if command_mode.login {
                // niubash#587: the legacy `-c -l` shape used to swallow
                // the login flag whole — no login mark, no profile
                // chain, no env file, silently diverging from the same
                // spelling on the engine route (`-lc`). Converge: mark
                // login (the host classification plus the carrier +
                // login_shell shopt pair, so `$-` gains `l`) and run
                // the same non-interactive startup chain (profile
                // chain, then the env file, #399/#402) before the
                // command string; an `exit` in a startup file ends the
                // invocation with its status. The order matches the
                // engine route: the startup chain runs before
                // BASH_EXECUTION_STRING is set below. rubash#2129: the
                // mark goes through the host door so the funnel's
                // classification (host state) and the engine's carrier
                // projection move together.
                shell.mark_own_login_shell();
                if let Some(status) = shell.source_non_interactive_env() {
                    finish_startup_exit(&mut shell, status);
                }
            }
            shell
                .session_mut()
                .variables()
                .set("BASH_EXECUTION_STRING", command_mode.command);
            // Same -c diagnostic tag as the plain invocation route
            // (niubash#160): `$0: -c: line N:` parser diagnostics.
            shell.session_mut().variables().set("__RUBASH_IS_C", "1");
            if let Some(command_name) = command_mode.command_name {
                shell.set_script_name(command_name);
                shell
                    .session_mut()
                    .set_positional(command_mode.positional_params.to_vec());
            }
            let code = shell.execute_script(command_mode.command)?;
            niubash_runtime::startup_trace::tick("-c: execute_script");
            let code = shell.finish_with_engine_finish(code);
            niubash_runtime::startup_trace::tick("-c: exit trap");
            finish_one_shot(&shell, code);
            Ok(())
        }
        other => anyhow::bail!("unknown launcher word '{other}'"),
    }
}

struct LegacyCommandMode<'a> {
    command: &'a str,
    command_name: Option<&'a str>,
    positional_params: &'a [String],
    login: bool,
}

/// `niu -c [-l|--login] <command> [name [params...]]` — the legacy shape kept
/// for the `-c -l` combination. `rest` starts right after the `-c` word.
fn parse_legacy_command_mode(rest: &[String]) -> anyhow::Result<LegacyCommandMode<'_>> {
    let mut index = 0;
    let mut login = false;
    while matches!(rest.get(index).map(String::as_str), Some("-l" | "--login")) {
        login = true;
        index += 1;
    }
    let Some(command) = rest.get(index) else {
        anyhow::bail!("-c requires an argument");
    };
    let command_name = rest.get(index + 1).map(String::as_str);
    let positional_params = rest.get(index + 2..).unwrap_or(&[]);
    Ok(LegacyCommandMode {
        command,
        command_name,
        positional_params,
        login,
    })
}

fn legacy_command_mode_has_post_c_login_flag(args: &[String]) -> bool {
    matches!(args.get(1).map(String::as_str), Some("-c"))
        && matches!(args.get(2).map(String::as_str), Some("-l" | "--login"))
}

fn run_shell_invocation(args: &[String]) -> anyhow::Result<()> {
    // Read before Shell::new overwrites the process variable (shell name
    // setup writes BASH_ARGV0 back into the environment).
    let inherited_argv0 = std::env::var("BASH_ARGV0").ok().filter(|v| !v.is_empty());
    let invocation =
        ShellInvocation::parse(args).map_err(|error| anyhow::anyhow!("niu: {}", error))?;

    // 1.5.0 PLAN row 11 (niu host wiring for the debugger
    // faces): the invocation layer registers both flags, and
    // this host dispatches them to the engine's frontends —
    // the same session core the rubash binary fronts, so the
    // two binaries cannot drift into two debugger behaviors.
    // `--dap` hands the process stdio to the adapter (the
    // editor launch form); `--debug` with a script operand and
    // no `-c`/interactive form opens the interactive CLI
    // frontend. Every other `--debug` form keeps the
    // recorded-flag + extdebug behavior of the normal route
    // below.
    if invocation.dap {
        piped_stdout::finish_and_exit(rubash::run_dap_stdio(rubash::DapLaunchPreset {
            program: invocation.script.clone(),
            args: invocation.positional_params.clone(),
        }));
    }
    if invocation.debug && invocation.command.is_none() && !invocation.interactive {
        if let Some(script) = &invocation.script {
            piped_stdout::finish_and_exit(rubash::run_debug_cli(rubash::DebugCliPreset {
                program: Some(script.clone()),
                args: invocation.positional_params.clone(),
                startup_file: debug_startup_file(&invocation),
            }));
        }
    }

    if invocation.dump_strings {
        let input = invocation_input(&invocation)?;
        let source_name = invocation_source_name(&invocation);
        print_locale_strings(&input, invocation.dump_po, &source_name);
        return Ok(());
    }
    if invocation.pretty_print {
        let input = invocation_input(&invocation)?;
        if !pretty_print_script(&input) {
            // GNU pretty_print_loop returns EXECUTION_FAILURE when the
            // input stops at a parse error (eval.c:215-253).
            // niubash#656: leave through the drain like every other
            // post-execution exit funnel — a bare `process::exit` skips
            // the piped-stdout pump drain in `main` and raced it,
            // intermittently dropping the already-printed commands on
            // Windows (CI sampled this face red 2 of 4 runs with stdout
            // completely empty while the exit code stayed 1).
            piped_stdout::finish_and_exit(1);
        }
        return Ok(());
    }

    // Single-command non-interactive invocation (unless -i forces the
    // interactive startup files): skip REPL-only initialization — the prompt
    // backend, the completion directory scan, and the completion snapshot.
    // Scripts and interactive commands keep regular startup and hooks but
    // never open an editor. Piped stdin takes the fast
    // constructor only when the invocation is provably non-interactive
    // (niubash#562): no -i and a non-terminal stdio set are exactly the
    // complement of the interactive routes below (the engine's interactive
    // stdin driver keys on `invocation.interactive`, the REPL on
    // `invocation.interactive || stdio_is_interactive()`), so a fast-built
    // stdin shell can never be promoted to either. The login profile chain
    // and BASH_ENV are sourced after construction either way.
    let mut shell = if invocation.read_stdin {
        if !invocation.interactive && !niubash_runtime::terminal::stdio_is_interactive() {
            niubash_runtime::Shell::new_for_stdin_script_fast()?
        } else {
            niubash_runtime::completion::external::warm_embedded_definitions();
            niubash_runtime::Shell::new_for_stdin_script()?
        }
    } else if invocation.command.is_some() && !invocation.interactive {
        niubash_runtime::Shell::new_one_shot()?
    } else if invocation.command.is_some() || invocation.script.is_some() {
        niubash_runtime::Shell::new_for_command()?
    } else {
        // Options alone can still lead to a real REPL.
        niubash_runtime::completion::external::warm_embedded_definitions();
        niubash_runtime::Shell::new()?
    };
    niubash_runtime::startup_trace::tick("invocation: Shell::new");
    shell.no_rc = invocation.no_rc;
    shell.no_profile = invocation.no_profile;
    shell.rc_file = invocation.rc_file.clone().map(PathBuf::from);
    shell.no_editing = invocation.no_editing;
    // B5-06: GNU seeds $0 from $BASH_ARGV0 at shell startup (variables.c:
    // shell_name / argv0 handling in shell.c runs before any startup file),
    // so BASH_ENV and the rc files already observe the caller's value.
    // The constructors above seed the name from argv[0] instead, which
    // CLOBBERS the inherited BASH_ARGV0 variable in the table. Seed the
    // inherited value here, before every route's startup sourcing; the
    // route-specific rebinds that GNU also performs later still win over
    // it (the `-c` name argument via apply_invocation_before_startup and
    // this function's -c arm, the script operand's name in the script arm).
    if let Some(argv0) = &inherited_argv0 {
        shell.set_script_name(argv0);
    }
    shell
        .apply_invocation_before_startup(&invocation)
        .map_err(|error| {
            // shell.c reports a bad -o/-O option name through the line-0
            // diagnostic ("bash: line 0: badopt: invalid shell option name").
            if error.contains("invalid shell option name") {
                eprintln!("bash: line 0: {error}");
                piped_stdout::finish_and_exit(2);
            }
            anyhow::anyhow!("niu: {error}")
        })?;
    shell.session_mut().inherit_process_stdin();

    if let Some(command) = invocation.command {
        // GNU shell.c: -i sets forced_interactive during option parsing, so
        // `bash -i -c 'cmd'` takes run_startup_files' interactive branch
        // (shell.c:1222: rc file) and never reads BASH_ENV; plain `-c` runs
        // the shell.c:1214-1220 non-interactive BASH_ENV branch (the
        // shell.c:1156 sshd bashrc case is compiled out of the reference
        // build — see source_non_interactive_env). A login shell (`-l`,
        // niubash#399) sources the profile chain instead of either, and an
        // `exit` in any of these startup files ends the invocation with its
        // status before the command string runs.
        if invocation.interactive {
            // GNU defaults HISTFILE at shell_initialize, before the
            // startup files (deep-audit A4-01): the REPL route asserts
            // it in enter_interactive, this route must assert it here.
            shell.default_histfile_if_unset();
            // niubash#956: same for the interactive histexpand
            // default — the one-shot routes never pass through
            // enter_interactive, so `$-` missed `H` here.
            shell.assert_interactive_histexpand_default();
            if let Some(status) = shell.run_interactive_startup_rc() {
                finish_startup_exit(&mut shell, status);
            }
        } else if let Some(status) = shell.source_non_interactive_env() {
            finish_startup_exit(&mut shell, status);
        }
        niubash_runtime::startup_trace::tick("invocation: setup done");
        // GNU shell.c: $0 for -c is the word after the command string when
        // one is given — it outranks $BASH_ARGV0 for the command body —
        // and the $BASH_ARGV0 seed otherwise. Both were seeded before the
        // startup files ran (the BASH_ARGV0 seed at Shell construction
        // above, the name via apply_invocation_before_startup); re-assert
        // the name here so the precedence survives any startup-file
        // reassignment of the carrier variables (B5-06).
        if let Some(name) = invocation.command_name.clone() {
            shell.set_script_name(&name);
        }
        shell
            .session_mut()
            .variables()
            .set("BASH_EXECUTION_STRING", &command);
        // __RUBASH_IS_C is already live here: invocation.apply_to_executor_before_startup
        // (rubash invocation.rs:273-275) sets it for every command string,
        // so parser diagnostics take the `$0: -c: line N:` shape (error.c
        // get_name_for_error; niubash#160).
        // niubash#170 theme-preview channel: a `-c` child gated by
        // NIU_PRINT_RENDERED_PS1=1 (spawned by plugins::theme_preview) has
        // just sourced a theme's managed block; print the session's rendered
        // PS1 between the preview markers — the prompt renders before any
        // EXIT trap in a real session, so the print lands before the trap.
        // The child's own exit code still propagates: the preview parent
        // treats a failing block like any other degradation.
        //
        // The gated child also carries the engine's interactive marker
        // (exactly what the piped `niu -i` route sets, main.rs above): a
        // theme loader guards on it — oh-my-bash.sh opens with
        // `case $- in *i*) ;; *) return ;;` — and the preview must render
        // the face an interactive session draws, not the bare script face.
        if std::env::var_os(niubash_runtime::plugins::theme_preview::PRINT_RENDERED_PS1_ENV)
            .is_some_and(|value| value == "1")
        {
            shell
                .session_mut()
                .variables()
                .set("__RUBASH_INTERACTIVE", "1");
        }
        let code = shell.execute_script(&command)?;
        niubash_runtime::startup_trace::tick("invocation: execute_script");
        if std::env::var_os(niubash_runtime::plugins::theme_preview::PRINT_RENDERED_PS1_ENV)
            .is_some_and(|value| value == "1")
        {
            shell.print_rendered_prompt_for_preview();
        }
        let code = shell.finish_with_engine_finish(code);
        niubash_runtime::startup_trace::tick("invocation: exit trap");
        finish_one_shot(&shell, code);
        return Ok(());
    }
    if let Some(script_name) = invocation.script {
        // GNU: `bash -i script` is an interactive shell (forced_interactive)
        // and sources the rc file, not BASH_ENV (shell.c:1214 checks
        // interactive_shell == 0). `bash -l script` sources the login
        // profile chain instead of either (niubash#399), and an `exit` in
        // the sourced file ends the invocation with its status before the
        // script body runs.
        if invocation.interactive {
            // Same HISTFILE default as the -c route (deep-audit A4-01).
            shell.default_histfile_if_unset();
            // niubash#956: same for the interactive histexpand
            // default — this route never passes through
            // enter_interactive either, so `$-` missed `H` here.
            shell.assert_interactive_histexpand_default();
            if let Some(status) = shell.run_interactive_startup_rc() {
                finish_startup_exit(&mut shell, status);
            }
        } else if let Some(status) = shell.source_non_interactive_env() {
            finish_startup_exit(&mut shell, status);
        }
        shell.set_script_name(&script_name);
        // niubash#591: the same script-opening path as the direct route
        // (read_script_operand) — $PATH search for a slash-less name,
        // and directory / permission / binary refusals with GNU's
        // diagnostics and statuses (127 / 126), instead of this route's
        // old read_to_string fall-through (no PATH search; an ELF file
        // parsed as script text, rc 127).
        let content = read_script_operand(&shell, &script_name)?;
        let code = shell.execute_script(&content)?;
        let code = shell.finish_with_engine_finish(code);
        finish_one_shot(&shell, code);
        return Ok(());
    }
    // GNU bash -i with a non-tty stdin still drives readline
    // (parse.y yy_readline_get -> bashline.c bash_readline): prompts and the
    // input echo go to stderr, editing keys are honored, and every command
    // is recorded to engine history. The reedline product REPL cannot run
    // without a terminal, so delegate to the engine's interactive stdin
    // driver instead of enter_interactive()/run_repl.
    if invocation.interactive && !niubash_runtime::terminal::stdio_is_interactive() {
        shell
            .session_mut()
            .variables()
            .set("__RUBASH_INTERACTIVE", "1");
        // This path renders prompts through the engine's interactive stdin
        // driver (which expands executor-env PS1 itself), so the foreign
        // inherited PS1 must be discarded here too, before run_startup_rc
        // (unixwin/niubash#117; same rule as enter_interactive).
        shell.discard_foreign_inherited_prompt();
        // GNU defaults HISTFILE at shell_initialize, before the
        // startup files; the engine stdin driver's load reads whatever
        // HISTFILE holds after them (deep-audit A4-01).
        shell.default_histfile_if_unset();
        // GNU decides "interactive" from the -i flag, never from the shape
        // of stdin (shell.c:672 forced_interactive is set in option parsing,
        // before run_startup_files at shell.c:722 sources ~/.bashrc for an
        // interactive shell). The interactive startup rc — and --rcfile,
        // which the shell already carries — must therefore run on the piped
        // -i path too (niubash#146), still before the interactive history
        // setup, which shell.c:806-811 runs only after the startup files.
        // niubash#683: the same job-control default enter_interactive
        // asserts for the REPL faces applies here — interactive faces
        // default monitor on so `fg`/`bg` report GNU's interactive
        // wording `fg: current: no such job` instead of the
        // non-interactive `no job control` refusal. This route skips
        // enter_interactive, and the invocation application already ran
        // the engine's GNU establishment (invocation.rs face C —
        // jobs.c:4869 makes the letter the probe result, printing the
        // two diagnostics under a pipe-only session), so the carrier is
        // already written and cannot say whether the user transported
        // the option; the argv record can. An explicit `-m`/`+m`/
        // `-o`/`+o monitor` transport keeps GNU's probe verdict
        // untouched; only the untransported case gets the product
        // default. Set BEFORE run_startup_rc so an rc `set ±o monitor`
        // still wins — the rc is the user's word over both the
        // establishment and this default.
        let monitor_transported = invocation
            .shell_flags
            .iter()
            .any(|(name, _)| name == "monitor");
        if !monitor_transported {
            shell.session_mut().options().set("monitor", true);
        }
        if let Some(status) = shell.run_startup_rc() {
            finish_startup_exit(&mut shell, status);
        }
        // 1.5.0 migration: the Session contract's interactive
        // stdin route (it runs the driver's interactive-history
        // preparation itself, then the same driver).
        let outcome = shell
            .session_mut()
            .run_interactive_stdin()
            .map_err(|error| anyhow::anyhow!("session stdin run failed: {error:?}"))?;
        piped_stdout::finish_and_exit(outcome.status);
    }
    // Bash -i forces an interactive shell even when stdin is not a terminal;
    // with no command or script, a terminal (or -i) means the REPL.
    if invocation.interactive || niubash_runtime::terminal::stdio_is_interactive() {
        shell.enter_interactive();
        return niubash_runtime::repl::run_repl(shell);
    }
    // niubash#399: the piped non-interactive stdin route sources the login
    // profile chain (`-l` over a pipe) or the BASH_ENV file, and an `exit`
    // in either ends the invocation with its status before stdin is read.
    if let Some(status) = shell.source_non_interactive_env() {
        finish_startup_exit(&mut shell, status);
    }
    // rubash#586: the engine's stdin-script driver reads the stream on
    // demand (GNU input.c:381-397 gives a non-seekable stdin a 1-byte
    // parser buffer). A read_to_string slurp here feeds every later
    // consumer (exec cat / read / a top-level exec) EOF and pushes the
    // unconsumed tail back as code - data-as-code.
    // 1.5.0 migration: the Session contract's stdin route (the same
    // driver, with the contract's exit/errexit flow classification
    // folded into the returned status).
    let code = shell
        .session_mut()
        .run_stdin()
        .map_err(|error| anyhow::anyhow!("session stdin run failed: {error:?}"))?
        .status;
    // niubash#863 GAP-8: the engine's stdin driver already ran the
    // full finish pass at stream end (script_driver's finish_shell:
    // EXIT trap + stream-end duties with the stream's own status),
    // so the retired host trap-funnel call here was a double finish
    // — its trap step and procsub close could only re-report a trap
    // the driver had already consumed and re-close substitutions
    // the driver's duties had already closed. The one host-only
    // step no engine driver can run is the zshexit hooks; they stay.
    shell.run_zshexit_hooks();
    if code != 0 {
        finish_one_shot(&shell, code);
    }
    Ok(())
}

/// niubash#692: the `--debug` CLI route's startup file — the
/// invocation's explicit `--rcfile`, gated by `--norc` exactly
/// the way every other route gates rc reading through
/// `Shell::no_rc`. Before this mapping existed, the debug
/// dispatch dropped the flag silently: the rc never loaded, so
/// its function and trap definitions never reached the
/// debuggee (the niubash#681 repro was written against this
/// face). The engine sources the file into the debug session
/// ahead of the program (`DebugCliPreset::startup_file`); a
/// missing file surfaces as the source builtin's diagnostic
/// there — visible, never silent. Only the explicit flag is
/// mapped: the debug route keeps the script route's contract
/// for the default rc (a non-interactive script run does not
/// source it), and `--dap` launches keep the editor-owned
/// startup model.
fn debug_startup_file(invocation: &ShellInvocation) -> Option<String> {
    if invocation.no_rc {
        None
    } else {
        invocation.rc_file.clone()
    }
}

/// The input text for the one-shot text faces. Census of the
/// faces fed by this helper (niubash#694) — exactly two callers,
/// both one-shot and file-fed:
///   * `--dump-strings` / `--dump-po-strings` (one arm), and
///   * `--pretty-print`.
/// Per input source:
///   * `-c` command string: argv text, no file access, unchanged.
///   * script operand: read with the execution path's open
///     discipline (`read_invocation_script_operand`) — before
///     #694 this arm's `read_to_string` error rode the anyhow
///     chain out of `main` and landed as a bare rc 1 with no
///     diagnostic, where the execution path (and GNU, for these
///     same faces) answers 127/126 with the file named.
///   * stdin: raw bytes decoded like script bytes — a non-UTF-8
///     stream used to fail the read the same flattened way,
///     where GNU dumps/pretty-prints it fine.
fn invocation_input(invocation: &ShellInvocation) -> anyhow::Result<String> {
    if let Some(command) = &invocation.command {
        return Ok(command.clone());
    }
    if let Some(script_name) = &invocation.script {
        return read_invocation_script_operand(script_name);
    }
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes)?;
    Ok(rubash::script_driver::bytes_to_script_text(&bytes))
}

/// niubash#694: read a script operand for the one-shot text
/// faces with the execution path's open discipline (the
/// `read_script_operand` caliber, niubash#591/#547/#654):
/// $PATH search for a slash-less name, a missing file answered
/// `niu: <file>: No such file or directory` with status 127, a
/// directory or a permission failure answered with status 126,
/// each naming the operand as given. Bytes are decoded through
/// `bytes_to_script_text`, never `read_to_string`, so a
/// non-UTF-8 script dumps and pretty-prints instead of failing
/// its read. Unclassified read errors keep the caller's anyhow
/// path, exactly as the execution path leaves them.
fn read_invocation_script_operand(name: &str) -> anyhow::Result<String> {
    let mut script = script_arg_to_host_path(name);
    if !script.exists() && !name.contains('/') && !name.contains('\\') {
        // A bare executor only to borrow the engine's own $PATH
        // script search — the same lookup `read_script_operand`
        // runs through the live shell.
        let executor = rubash::Executor::new();
        if let Some(found) = executor.find_script_on_path(name) {
            script = found;
        }
    }
    if !script.exists() {
        eprintln!("{}: {name}: No such file or directory", invocation_argv0());
        piped_stdout::finish_and_exit(127);
    }
    if script.is_dir() {
        eprintln!("{name}: {name}: Is a directory");
        piped_stdout::finish_and_exit(126);
    }
    match std::fs::read(&script) {
        Ok(bytes) => Ok(rubash::script_driver::bytes_to_script_text(&bytes)),
        Err(error) => match error.kind() {
            std::io::ErrorKind::NotFound => {
                eprintln!("{}: {name}: No such file or directory", invocation_argv0());
                piped_stdout::finish_and_exit(127);
            }
            std::io::ErrorKind::PermissionDenied => {
                eprintln!("{}: {name}: Permission denied", invocation_argv0());
                piped_stdout::finish_and_exit(126);
            }
            std::io::ErrorKind::IsADirectory => {
                eprintln!("{name}: {name}: Is a directory");
                piped_stdout::finish_and_exit(126);
            }
            _ => Err(error.into()),
        },
    }
}

/// -D / --dump-strings: list every locale string ($"...") without executing,
/// the way GNU bash's dump-strings option does. --dump-po-strings selects the
/// GNU gettext PO output format. The collection and rendering live in the
/// engine library (`rubash::locale::collect_locale_strings` /
/// `render_locale_string_dump`, rubash#1977) — this face used to be a
/// host-only implementation while the rubash binary accepted the flag
/// and dropped it; both binaries now run the one library pass, whose
/// doc carries the GNU recognition rules (parse.y read_token_word,
/// locale.c locale_expand).
fn print_locale_strings(input: &str, po: bool, source_name: &str) {
    let mut strings = Vec::new();
    rubash::locale::collect_locale_strings(input, 1, &mut strings);
    print!(
        "{}",
        rubash::locale::render_locale_string_dump(&strings, po, source_name)
    );
}

/// The `#: name:lineno` anchor GNU bash prints in --dump-po-strings entries
/// (locale.c locale_expand passes yy_input_name()): the script path as given
/// on argv, the literal `-c` for -c input, and the shell's own argv[0] for
/// standard input.
fn invocation_source_name(invocation: &ShellInvocation) -> String {
    if invocation.command.is_some() {
        return "-c".to_string();
    }
    if let Some(script) = &invocation.script {
        return script.clone();
    }
    process_argv0()
}

/// --pretty-print: GNU pretty_print_loop (eval.c:215-253). The loop
/// lives in the engine library (`rubash::parser::ast_print::
/// pretty_print_input`, rubash#1977 / niubash#656) so this host prints
/// exactly what the rubash binary prints; the mirror that used to live
/// here had a 16-field emptiness table — subshell, background,
/// inverted and time commands were judged empty and printed nothing —
/// and no parse-error arm. Returns false when the loop stopped at a
/// parse-error command (GNU's loop returns EXECUTION_FAILURE there);
/// the caller then exits 1. This host has no executor at this
/// dispatch point, so the parser diagnostic itself is not rendered —
/// the printed output still stops at the same command.
fn pretty_print_script(input: &str) -> bool {
    let posix = std::env::var("__RUBASH_POSIX_MODE").as_deref() == Ok("1");
    let outcome = rubash::parser::ast_print::pretty_print_input(input, posix);
    print!("{}", outcome.output);
    use std::io::Write;
    let _ = std::io::stdout().flush();
    outcome.parse_error.is_none()
}

fn script_arg_to_host_path(value: &str) -> PathBuf {
    if cfg!(windows) {
        let normalized = value.replace('\\', "/");
        let bytes = normalized.as_bytes();
        if bytes.len() >= 2
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && (bytes.len() == 2 || bytes.get(2) == Some(&b'/'))
        {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            let rest = if normalized.len() == 2 {
                "/"
            } else {
                &normalized[2..]
            };
            return PathBuf::from(format!("{drive}:{rest}"));
        }
    }

    PathBuf::from(value)
}

fn run_repl() -> anyhow::Result<()> {
    self_update::maybe_print_star_line();
    self_update::maybe_print_update_hint();
    let mut shell = niubash_runtime::Shell::new()?;
    shell.enter_interactive();
    niubash_runtime::repl::run_repl(shell)
}

/// `niu [-C|--repl-command] <command> [name [params...]]`: execute one
/// REPL-style command and exit. `leading_options` are the shell option words
/// that stood before the -C word (niubash#148); they are parsed with the
/// engine's `ShellInvocation` — the same surface the engine route uses — so
/// `niu --norc -C 'cmd'` and `niu -C 'cmd'` see one consistent option model,
/// with rc-affecting fields applied before the startup rc runs.
fn run_repl_command(flag: &str, leading_options: &[String], rest: &[String]) -> anyhow::Result<()> {
    let Some(command) = rest.first() else {
        anyhow::bail!("{flag} requires an argument");
    };
    if let Some(self_update_args) = niubash_runtime::repl::self_update_command_args(command) {
        if let Some(handoff) = niubash_runtime::repl::spawn_self_update(&self_update_args) {
            std::process::exit(handoff.exit_code);
        }
    }
    let mut shell = niubash_runtime::Shell::new_for_command()?;
    niubash_runtime::startup_trace::tick("-C: Shell::new");
    if !leading_options.is_empty() {
        // Same option words, same GNU error surface as the engine route
        // below (shell.c:874-881): a rejected option is a usage error under
        // the engine's "bash" name, rc 2, with the usage block when the
        // word is an invalid option.
        let invocation = match ShellInvocation::parse(leading_options) {
            Ok(invocation) => invocation,
            Err(message) => {
                eprintln!("bash: {message}");
                if message.contains("invalid option") {
                    show_shell_usage();
                }
                piped_stdout::finish_and_exit(2);
            }
        };
        shell.no_rc = invocation.no_rc;
        shell.no_profile = invocation.no_profile;
        shell.rc_file = invocation.rc_file.clone().map(PathBuf::from);
        shell.no_editing = invocation.no_editing;
        shell
            .apply_invocation_before_startup(&invocation)
            .map_err(|error| {
                if error.contains("invalid shell option name") {
                    eprintln!("bash: line 0: {error}");
                    piped_stdout::finish_and_exit(2);
                }
                anyhow::anyhow!("{error}")
            })?;
    }
    shell.enter_interactive();
    shell.session_mut().inherit_process_stdin();
    if let Some(command_name) = rest.get(1) {
        shell.set_script_name(command_name);
        shell.session_mut().set_positional(rest[2..].to_vec());
    }
    if let Some(status) = shell.run_startup_rc() {
        finish_startup_exit(&mut shell, status);
    }
    niubash_runtime::startup_trace::tick("-C: startup rc");
    shell.run_precmd_hooks();
    niubash_runtime::startup_trace::tick("-C: precmd hooks");
    let code = shell.execute_interactive_line(command)?;
    niubash_runtime::startup_trace::tick("-C: execute_interactive_line");
    if code != 0 {
        piped_stdout::finish_and_exit(code);
    }
    Ok(())
}

fn run_stdin_script() -> anyhow::Result<()> {
    // niubash#562: this route is only entered with no arguments and a
    // non-terminal stdio set (see run()), so the shell can never be
    // promoted to the REPL — take the non-interactive fast constructor
    // and skip the REPL-only initialization (prompt backend, completion
    // directory scan, completion snapshot) the full constructor pays.
    let mut shell = niubash_runtime::Shell::new_for_stdin_script_fast()?;
    // B5-06: GNU seeds $0 from $BASH_ARGV0 at startup on the stdin route
    // too (nothing rebinds $0 for a stdin script), and BASH_ENV observes
    // the seeded value. The fast constructor seeds the name from argv[0],
    // clobbering the inherited variable; re-seed before the #431 bind
    // below (which only fills an absent name) and before startup sourcing.
    if let Some(argv0) = std::env::var("BASH_ARGV0").ok().filter(|v| !v.is_empty()) {
        shell.set_script_name(&argv0);
    }
    shell.session_mut().inherit_process_stdin();
    // niubash#548: this reader is niu's own stdin driver, so it owes the
    // marker the engine's driver arms in its run_stdin_script
    // (shell.c:780-786 read_from_stdin): without it `$-` lacks `s` even
    // though every command arrives on stdin (`printf 'echo $-' | niu`
    // printed `hB` where GNU and standalone rubash print `hBs`).
    shell
        .session_mut()
        .variables()
        .set(rubash::script_driver::READ_STDIN_MARKER, "1");
    // unixwin/niubash#431: bind the diagnostic/$0 name the way the engine's
    // own stdin driver does for `-s` (rubash script_driver run_stdin_script):
    // GNU never rebinds $0 for a stdin script (shell.c:1613 is the
    // script-FILE rebind), so the name stays argv[0] verbatim and parser
    // diagnostics read `<argv0>: line N:` — not the engine's bare
    // `bash: <message>` fallback, which also drops the line segment. Only
    // bind when absent: internal respawns carry the parent's name through
    // init.rs exactly as for `-s`.
    if shell
        .session_mut()
        .variables()
        .resolved_value("__RUBASH_SCRIPT_NAME")
        .is_none()
    {
        let argv0 = std::env::args_os()
            .next()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "bash".to_string());
        shell
            .session_mut()
            .variables()
            .set("__RUBASH_SCRIPT_NAME", argv0.as_str());
    }
    // niubash#399: a login-marked argv[0] (`-niu < script`) sources the
    // login profile chain; an `exit` in any sourced startup file ends the
    // invocation with its status before the first script line is read.
    if let Some(status) = shell.source_non_interactive_env() {
        finish_startup_exit(&mut shell, status);
    }
    let mut line = String::new();
    let mut pending = Vec::new();
    // Physical lines fully consumed by the reader so far. GNU's reader_loop
    // keeps one line counter across the whole stdin stream, so a diagnostic
    // in the Nth gathered batch reports the absolute physical line
    // (unixwin/niubash#431: `cat f431.sh | niu` with `(printf a;\nprintf
    // b);\n)` must blame `line 3`, like `bash -s` on the same stream).
    let mut lines_read = 0usize;
    // niubash#576: GNU's reader_loop does NOT stop at the first failing
    // command. Without `-e` in force it reads the stream to EOF, the
    // process status is the LAST batch's status, and the EXIT trap runs
    // exactly once at the end (shell.c read_from_stdin / eval.c
    // reader_loop). Only an unwind stops the stream early — a top-level
    // `exit`, an errexit abort, or a read-time parse error. The previous
    // driver exited the process on ANY nonzero batch: later input never
    // ran and the EXIT trap fired at the failure point. Track the last
    // batch's status and finish once, below.
    let mut last_code = 0;

    loop {
        line.clear();
        // GNU input.c bash_input binds the script reader to fd 0: a
        // permanent `exec 0<file` (redir.c do_redirections) moves the
        // script source to the new input. read_unbuffered_line on the raw
        // fd also avoids StdinLock prefetch stealing bytes from `&`
        // children that inherit fd 0 (redir1.sub, redir.tests heredocs).
        match shell
            .script_fd0_line(&mut line)
            .map(Ok)
            .unwrap_or_else(|| read_unbuffered_line(&mut line))?
        {
            0 => {
                // EOF: flush a gathered-but-incomplete tail as the final
                // batch; its status is the stream's last status.
                if !pending.is_empty() {
                    let offset = lines_read - pending.len();
                    last_code = shell.execute_script_at_line_offset(&pending.join("\n"), offset)?;
                }
                break;
            }
            _ => {}
        }
        lines_read += 1;

        let line = line.trim_end_matches(['\r', '\n']);
        if pending.is_empty() && line.trim().is_empty() {
            continue;
        }
        pending.push(line.to_string());
        let script = pending.join("\n");
        if !niubash_runtime::repl::is_script_input_complete(shell.session(), &script) {
            continue;
        }

        let offset = lines_read - pending.len();
        let code = match shell.stdin_current_shell_child(&script) {
            Some(child) => {
                let mut child_stdin = String::new();
                let _ = read_unbuffered_line(&mut child_stdin)?;
                shell.execute_stdin_current_shell_child(child, &child_stdin)?
            }
            None => shell.execute_script_at_line_offset(&script, offset)?,
        };
        last_code = code;

        // Stop feeding the stream only when the batch UNWOUND — the
        // same stop rule as the engine's own stdin driver (rubash
        // script_driver::run_stdin_script): a recorded top-level jump
        // (Shell::take_script_exit_jump for the batches this shell
        // flattened itself), the engine's raw exit jump for the
        // driver-routed batches (run_source_impl arms the pending
        // for every non-discard unwind, the errexit break included),
        // or a read-time parse error. The errexit stop is never
        // re-derived here: since GAP-1 (rubash#2795) every route
        // reports its own unwind from the engine's verdict — the
        // flattened fast path records the ExitCode unwind (the
        // `exit` jump and the errexit break share that
        // classification, niubash#402), the Session-contract arms
        // (tracked history/alias, and the unclosed arm since GAP-2)
        // fold their classification's stop facts into that same
        // record, and the remaining driver/fast-path batches leave
        // their facts in the executor's pendings — so a nonzero
        // status with no unwind recorded is a failure in an
        // errexit-exempt position (a non-final `&&`/`||` member, a
        // tested or `!`-inverted command:
        // execute_cmd.c:652-656's family), which GNU reads past. The
        // previous host-side clause (status + SHELLOPTS errexit +
        // last_command_inverted) stopped the stream there; it existed
        // only because the Session arm's old Flow fold reported no
        // errexit stop to record. An ordinary nonzero status just
        // becomes the new last status and reading continues.
        //
        // GAP-2 (rubash#2800): the two pending reads are contract
        // values now — Session::take_classification drains the same
        // flags this loop used to take off the executor by hand and
        // returns them on the classification (the raw jump exactly
        // as armed, either unwind class; the parse-error fact
        // alongside). For the Session-routed batches the drain
        // reports empty by construction: their facts were folded
        // into the jump record above at the arm.
        let jumped = shell.take_script_exit_jump();
        let classification = shell.session_mut().take_classification();
        let engine_jumped = classification.exit_jump_raw;
        let parse_error = classification.parse_error;
        if jumped || engine_jumped || parse_error {
            break;
        }
        pending.clear();
    }

    let code = shell.finish_with_engine_finish(last_code);
    finish_one_shot(&shell, code);
    Ok(())
}

fn read_unbuffered_line(output: &mut String) -> std::io::Result<usize> {
    // niubash#577: mirror of the engine's own reader of the same name
    // (rubash script_driver::read_unbuffered_line), which this host copy
    // had drifted from. Accumulate RAW BYTES and decode once per line:
    // the old `output.push(bytes[0] as char)` widened every byte to its
    // Latin-1 code point, so a UTF-8 script fed on bare stdin reached
    // the engine mojibake'd (every multibyte character doubled). The
    // engine's `bytes_to_shell_text` keeps valid UTF-8 and preserves
    // undecodable bytes as raw-byte markers that round-trip byte-exact
    // — the same decode the engine's fd-0 line path applies, so bare
    // stdin, `-s`, and script-file routes hand the engine identical
    // text. A b'\n' can never sit inside a UTF-8 sequence, so the line
    // split is char-boundary safe.
    //
    // The read also goes through the raw OS handle, not io::stdin():
    // the std stdin owns a process-wide BufReader whose fill would
    // prefetch the stream, while GNU input.c reads fd 0 one byte at a
    // time (zread) so a child sharing the descriptor continues at the
    // exact offset this shell consumed.
    let mut line: Vec<u8> = Vec::new();
    let mut read = 0;
    loop {
        match rubash::executor::read_process_stdin_bytes(1)? {
            buf if buf.is_empty() => break,
            buf => {
                read += buf.len();
                line.push(buf[0]);
                if buf[0] == b'\n' {
                    break;
                }
            }
        }
    }
    output.push_str(&rubash::executor::bytes_to_shell_text(&line));
    Ok(read)
}

/// niubash#1129 / rubash#4296: run one deferred procsub body handed
/// off by an exiting niu shell (`--internal-procsub-body <carrier>
/// <body-file>`, dispatched in run_main). The parent wired this
/// process's fd 0 to the carrier file, so the body reads its
/// accumulated input from the real stdin exactly as a `-c` string
/// does, and its stdout/stderr are the inherited real stdio. The
/// body is GNU's forked reader, not a new session: the session-shape
/// carriers an interactive parent exports are scrubbed so the run
/// takes the plain command-string shape regardless of the
/// handing-off shell's session. Both scratch files belong to this
/// process -- the parent deliberately never waits, so a body that
/// never finishes leaves them behind rather than blocking an exit.
fn run_internal_procsub_body(args: &[String]) -> ! {
    let (Some(carrier), Some(body_file)) = (args.get(2), args.get(3)) else {
        piped_stdout::finish_and_exit(2);
    };
    let source = std::fs::read_to_string(body_file).unwrap_or_default();
    let mut executor = rubash::Executor::new_process_exit();
    executor.set_env("__RUBASH_INTERACTIVE", "0");
    executor.set_env("__RUBASH_LOGIN_SHELL", "0");
    // The command-string machinery arms exec replacement for the
    // string's final unit when this process owns its image: the
    // body's last command would replace this process, and the
    // scratch cleanup below -- and the body's own finish pass (its
    // EXIT trap, its own substitutions' sweep) -- would never run.
    // A trailing `:` builtin takes the final slot instead, so the
    // body's last command runs as an ordinary command, exactly as
    // in the synchronous in-process delivery; a body `exit` still
    // ends this process itself. The string's exit status becomes
    // the no-op's, which no one observes -- the parent never waits.
    let source = format!("{source}\n:");
    let code = run_procsub_body_command_string(&mut executor, &source);
    let _ = std::fs::remove_file(carrier);
    let _ = std::fs::remove_file(body_file);
    piped_stdout::finish_and_exit(code);
}

/// The command-string driver for [`run_internal_procsub_body`]:
/// rubash's own binary runs the body through its main-local
/// `run_command_string_with_init`; every step that driver takes
/// through the library is mirrored here (entry escaping, stdin
/// inheritance, command-string mode and final-unit arming, the
/// parse-and-execute frame, the grouped-reader routing, the finish
/// pass). The driver's remaining steps are gated on the process's
/// own interactive/login shape (startup files, interactive
/// defaults, history), which this process -- spawned for exactly
/// one body, session carriers scrubbed -- never takes; rubash's
/// startup chain itself is main-local and not reachable from the
/// library, so a $BASH_ENV file is the one face not reproduced
/// (the synchronous delivery ran the body inside a shell whose
/// startup chain had already run; see the rubash#4296 dossier).
fn run_procsub_body_command_string(executor: &mut rubash::Executor, command: &str) -> i32 {
    use std::sync::atomic::Ordering;
    // rubash#948: -c operand entry escaping (see rubash's
    // script_driver::command_string_entry_text) -- skipped only for
    // a respawned child, whose operand is already transport-spelled.
    let respawned = rubash::executor::RESPAWNED_CHILD.load(Ordering::Relaxed);
    let command = if respawned {
        std::borrow::Cow::Borrowed(command)
    } else {
        std::borrow::Cow::Owned(rubash::script_driver::command_string_entry_text(command))
    };
    executor.inherit_process_stdin();
    let interactive = executor.get_env("__RUBASH_INTERACTIVE").as_deref() == Some("1");
    executor.set_command_string_mode(true);
    // rubash#1497: arm the final-unit exec replacement for this
    // string (consumed by its last reader unit); respawned children
    // run under a different process contract and never arm. The
    // trailing `:` the caller appended takes the armed slot.
    if !respawned {
        executor.set_command_string_final_pending(true);
    }
    let alias_live_at_start = executor.alias_expansion_enabled();
    executor.set_root_line_span_run_armed(true);
    let saved_frame = executor.enter_parse_and_execute_frame();
    let line_offset = executor
        .get_env("__RUBASH_LINE_OFFSET")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let status = if rubash::script_driver::script_uses_history(&command)
        || rubash::script_driver::script_uses_aliases(&command, alias_live_at_start)
        || rubash::script_driver::script_may_toggle_verbose(&command)
    {
        rubash::script_driver::run_script_with_history(executor, &command, None)
    } else {
        rubash::script_driver::echo_verbose_input_lines(executor, &command);
        rubash::script_driver::run_source_with_line_offset(
            executor,
            &command,
            interactive,
            line_offset,
            None,
            None,
        )
    };
    executor.exit_parse_and_execute_frame(saved_frame);
    executor.set_root_line_span_run_armed(false);
    // rubash#2928: a command string has no second read after its
    // last list, so GNU never prints its background death notices --
    // drop them before the finish pass's stream-end flush.
    // Respawned children keep the stream-end behavior.
    if !respawned {
        executor.drop_pending_background_signal_notices();
    }
    executor.set_command_string_mode(false);
    rubash::script_driver::finish_shell(executor, status, interactive)
}

fn run_internal_pipeline_utility(name: &str, args: &[String]) -> ! {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut stdout = stdout.lock();
    match name {
        "yes" => {
            let line = if args.is_empty() {
                "y".to_string()
            } else {
                args.join(" ")
            };
            let chunk = format!("{line}\n").repeat(256);
            loop {
                if stdout.write_all(chunk.as_bytes()).is_err() || stdout.flush().is_err() {
                    std::process::exit(0);
                }
            }
        }
        "head" => {
            let count = internal_head_line_count(args).unwrap_or(10);
            let mut input = std::io::BufReader::new(stdin.lock());
            let mut line = Vec::new();
            for _ in 0..count {
                line.clear();
                match input.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if stdout.write_all(&line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = stdout.flush();
            std::process::exit(0);
        }
        "wc" => {
            let mut input = stdin.lock();
            let mut buffer = [0_u8; 8192];
            let mut lines = 0usize;
            loop {
                match input.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(size) => {
                        lines += buffer[..size].iter().filter(|byte| **byte == b'\n').count()
                    }
                    Err(_) => break,
                }
            }
            let _ = writeln!(stdout, "{lines}");
            std::process::exit(0);
        }
        _ => std::process::exit(127),
    }
}

fn internal_head_line_count(args: &[String]) -> Option<usize> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "-n" {
            return args.get(index + 1)?.parse().ok();
        }
        if let Some(value) = arg.strip_prefix("-n") {
            if !value.is_empty() {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix('-') {
            if !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit()) {
                return value.parse().ok();
            }
        }
        if let Some(value) = arg.strip_prefix("--lines=") {
            return value.parse().ok();
        }
        index += 1;
    }
    None
}

/// GNU shell.c show_shell_usage (shell.c:2056-2103) with extra=0: the usage
/// block the upstream invocation suite expects after an invalid option. The
/// "bash" spelling is the engine convention (rubash main.rs) so the suite's
/// `sed 's|^.*/bash|bash|'` normalization matches byte for byte.
fn show_shell_usage() {
    eprint!(
        "bash [GNU long option] [option] ...
bash [GNU long option] [option] script-file ...
"
    );
    eprintln!("GNU long options:");
    for name in rubash::usage::LONG_OPTIONS {
        eprintln!("	--{name}");
    }
    eprintln!("Shell options:");
    eprintln!("	-ilrsD or -c command or -O shopt_option		(invocation only)");
    eprintln!("	-abefhkmnptuvxBCEHPT or -o option");
}

fn print_usage() {
    println!(
        "Niubash {} \u{2014} a bash-compatible shell that feels at home on Windows.",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    // The GNU invocation face leads (niubash#385): the product help used to
    // bury (or omit) the flags the engine actually parses, so every GNU
    // long/shell option now comes first, in the `bash --help` order and
    // GNU 5.3 wording. Both lists below are generated from the parser-side
    // tables in `rubash::usage` (LONG_OPTIONS is the same table the engine's
    // argv parser walks), so this face cannot advertise a flag the parser
    // rejects, nor forget one it accepts. The binary invoked as `bash`/`sh`
    // answers with the byte-for-byte GNU form instead (show_shell_help).
    println!("Usage:  niu [GNU long option] [option] ...");
    println!("        niu [GNU long option] [option] script-file ...");
    println!("        niu -c <cmd>         Run a command then exit");
    println!("        niu -C <cmd>         Run one REPL-style command then exit");
    println!("        niu setup           Re-run prompt/plugin setup");
    println!("        niu font            Nerd Font detection & install recommendations");
    println!("        niu doctor          Health-check the installation");
    println!("        niu associate       Register .sh/.bash Open-with file associations");
    println!("        niu <script> [args]  Run a script file");
    println!();
    println!("GNU long options:");
    for name in rubash::usage::LONG_OPTIONS {
        if rubash::usage::LONG_OPTIONS_WITH_VALUE.contains(&name) {
            println!("    --{name} <file>");
        } else {
            println!("    --{name}");
        }
    }
    println!();
    println!("Shell options:");
    println!("    -ilrsD or -c command or -O shopt_option		(invocation only)");
    println!("    -abefhkmnptuvxBCEHPT or -o option");
    println!();
    println!("    -c <command> runs the command string (the word after it becomes $0);");
    println!("    -s reads commands from standard input; --init-file and --rcfile each");
    println!("    take <file>, replacing the default startup file (profile chain / rc).");
    println!();
    println!("Script debugging:");
    println!("  niu --debug <script> [args]  Debug a script in the interactive CLI");
    println!("                               (commands come from the controlling terminal)");
    println!("  niu --dap <script> [args]    Serve the Debug Adapter Protocol on stdio");
    println!("  niu --debug --dap <script>   The spelled-out editor launch form");
    println!("  niu --debugger <script>      Source the GNU bashdb starter (GNU parity)");
    println!("  --dap with no script runs a pure DAP server; the client's `launch`");
    println!("  request names the program. `--debug` with -c, -s, or -i keeps the");
    println!("  legacy extdebug-arming behavior (no debugger frontend).");
    println!();
    println!("Type `niu -c \"help set\"` for more information about shell options.");
    println!("Type `niu -c help` for more information about shell builtin commands.");
    println!("Report bugs at <https://github.com/unixwin/niubash/issues>.");
    println!("Niubash home page: <https://github.com/unixwin/niubash>.");
    println!();
    println!("Options:");
    println!("  -h, --help                Show this help");
    println!("  -V, --version             Version and component info");
    println!("  -c <command>              Execute a command ad-hoc");
    println!("  -C, --repl-command <cmd>  Execute one non-interactive REPL command");
    println!("  Verbatim handoff (execute a base64-encoded command, no quoting):");
    println!("      --encoded-command <b64>  canonical spelling");
    println!("      -EncodedCommand <b64>    PowerShell spelling, matched case-insensitively");
    println!("      --ec <b64>               short alias for --encoded-command");
    println!(
        "                               optional `v1:` prefix guards against MSYS path rewrite"
    );
    println!("      --cwd-state <file>       Restore the recorded directory at startup and");
    println!("                               record the final directory back on exit");
    println!();
    println!("Bash-compatible invocation options (GNU semantics, parsed by the engine):");
    // Generated from rubash::usage::SHORT_OPTIONS — the same table the
    // parser's accepted-letter set derives from — so the product help lists
    // every working short option and cannot drift from the parser again
    // (niubash#385; the long list lives in the GNU invocation face above,
    // generated from rubash::usage::LONG_OPTIONS since b40ad8a).
    for option in rubash::usage::SHORT_OPTIONS {
        let mut spec = format!("-{}", option.letter);
        if let Some(value) = option.value_name {
            spec.push_str(" <");
            spec.push_str(value);
            spec.push('>');
        }
        if let Some(long) = option.long_alias {
            spec.push_str(", ");
            spec.push_str(long);
        }
        println!("  {spec:<26}{}", option.description);
    }
    println!("  Invoke the binary as `bash` or `sh` (shim or symlink) for the full");
    println!("  byte-for-byte GNU usage form: `bash --help`.");
    println!();
    println!("  --install-wt-profile      Write the Windows Terminal profile fragment");
    println!("      --scope user|machine  Fragment location (default: install mode)");
    println!("      --set-default         Also set Niubash as the WT default profile");
    println!("      --quiet               Suppress non-error profile output");
    println!("  --install-wt-shortcuts    Deprecated no-op (shortcuts are single-form)");
    println!("  update                    Download and run the latest release installer");
    println!("      --check               Only report the latest release");
    println!("      --dry-run             Download installer without running it");
    println!("  --self-update             Alias for `niu update`");
    println!("  self-update               REPL command: update Niubash and exit this shell");
    println!("  update-niubash            Alias for self-update");
    println!();
    println!("  plugin add <id|owner/repo|url|path>");
    println!("                            Install an external plugin source");
    println!("  plugin list [--json]      Sources, their assets, activation state");
    println!("  plugin enable|disable <t> Activate or deactivate a source or asset");
    println!("  plugin update|sync|restore|rollback|clean");
    println!("                            Lockfile verbs (vim-plug/lazy.nvim-style)");
    println!("  plugin migrate-rc [--diff]");
    println!("                            Read-only migration report for legacy managed");
    println!("                            blocks (never writes the rc)");
    println!("  plugin migrate            One-time conversion of pre-1.5.0 TOML plugin");
    println!("                            data (distros, spec, source registry,");
    println!("                            bootstrap ledger, mirrors) to JSON");
    println!("  plugin discover [--verbose]");
    println!("                            Read-only overview of external plugin sources");
    println!("  plugin source <command>   Full source protocol (add/remove/update/");
    println!("                            rollback/list)");
    println!("  plugin recipe <command>   Recipe index (list/show/add)");
    println!("  plugin distro <command>   Collections (list/import/remove/apply)");
    println!("  plugin mirror <command>   Git fetch mirroring (list/show/set)");
    println!("  plugin ui                 Menu UI (sections by state, same verbs)");
    println!("  plugin tui                Full-screen plugin manager (preview pane, single-key)");
    println!();
    println!("  skill install|status      Install/check the AI agent skill bundle");
    println!("                            ([--target codex|claude|zcode|cursor|all|<dir>])");
    println!("  associate [--scope user|machine] [--set-default|--remove|--status]");
    println!("                            Manage Windows .sh/.bash file associations");
    println!("  path --add-user-bin|--remove-user-bin");
    println!("                            Opt-in user-layer bin on your HKCU PATH");
    println!();
    println!("  --completion-probe <line> [cursor]  Debug: print completion candidates");
    println!();
    println!("Configuration: ~/.niubashrc for interactive startup (primary-only; no automatic legacy migration)");
    println!();
    println!("Environment:");
    println!(
        "  NIU_ENV=<file>          Non-interactive init file sourced by -c, scripts, and stdin"
    );
    println!(
        "                          before running the command (bash BASH_ENV is also honored,"
    );
    println!(
        "                          NIU_ENV takes precedence). Unset by default, keeping -c fast."
    );
    println!("  BASH_ENV=<file>         GNU bash compatible: same as NIU_ENV, lower precedence.");
    println!("  NIU_LANG=<lang>         Setup wizard language (zh / en). Falls back to the");
    println!("                          Windows UI language, then LC_ALL/LANG.");
    println!();
    // Host help topics (niubash#630): the section text is generated from
    // the runtime's single topic table so this face cannot drift from
    // the `niu help` verb or the keymap reminder text.
    for line in niubash_runtime::keymap_registry::help_topics_section().lines() {
        println!("{line}");
    }
    println!();
    // GNU --help convention: the portal lines close the output (bash ends its
    // --help with "bash home page: <…>"). Kept identical to the --version
    // tail so both launcher faces name the same home.
    println!("Home: <https://unixwin.dev>");
    println!("Docs & downloads: <https://unixwin.dev>");
}

fn run_plugin_command(args: &[String]) -> anyhow::Result<()> {
    let Some(subcommand) = args.get(2) else {
        print_plugin_usage();
        return Ok(());
    };

    match subcommand.as_str() {
        "-h" | "--help" => {
            print_plugin_usage();
            Ok(())
        }
        "discover" => run_plugin_discover_command(&args[3..]),
        "source" | "sources" => run_plugin_source_command(&args[3..]),
        // Recipe index (mason-registry pattern): data rows for the whole
        // bash ecosystem; `add` routes through the git driver or prints a
        // package-manager recommendation (download retraction 2026-10-04).
        "recipe" | "recipes" => run_plugin_recipe_command(&args[3..]),
        // Collections (LazyVim extras pattern): data manifests of recipe
        // ids, built-in or imported.
        "distro" | "distros" | "collection" | "collections" => {
            run_plugin_distro_command(&args[3..])
        }
        // Transport-layer git mirroring (§14.8): a configurable insteadOf
        // rewrite base, not a curated source list (git-only since the
        // download retraction — the shell has no HTTP transport left).
        "mirror" | "mirrors" => run_plugin_mirror_command(&args[3..]),
        // Menu-level UI (lazy view IA): sections by state, verbs from the
        // command table, actions through the same runtime calls.
        "ui" => niubash_runtime::plugins::ui::run_ui(),
        // Full-screen TUI (niubash#186): alternate buffer, single-key
        // drive, live preview pane; same inventory and verbs as `ui`.
        "tui" => niubash_runtime::plugins::tui::run_tui(),
        // The external ecosystem is first-class (owner ruling 2026-10-02):
        // vim-plug/lazy.nvim-style verbs over the real manager assets.
        "add" => run_plugin_add_command(&args[3..]),
        "list" => run_plugin_list_command(&args[3..]),
        "enable" => run_plugin_enable_command(&args[3..], true),
        "disable" => run_plugin_enable_command(&args[3..], false),
        // niubash#359: the read-only migration diagnostic — reports the rc's
        // legacy managed blocks, publishes the candidate loader generation,
        // and NEVER writes the rc.
        "migrate-rc" => run_plugin_migrate_rc_command(&args[3..]),
        // 1.5.0 product-TOML deletion: the one-time bridge for pre-1.5.0
        // TOML distro data (distros registry + imported collection
        // manifests). The runtime reads JSON only; this verb reads the
        // TOML forms exactly once and renames them aside.
        "migrate" => run_plugin_migrate_command(&args[3..]),
        "update" => run_plugin_source_update_command(&args[3..]),
        "rollback" => run_plugin_source_rollback_command(&args[3..]),
        "restore" => run_plugin_restore_command(&args[3..]),
        "sync" => run_plugin_sync_command(&args[3..]),
        "clean" => run_plugin_clean_command(&args[3..]),
        // The built-in pack/bundle subcommands retired with the plugin
        // stack (niubash#145).
        "info" | "search" | "themes" | "bundle" | "doctor" | "review" | "use" => {
            anyhow::bail!(
                "plugin '{}' retired with the built-in plugin/theme stack (niubash#145); \
                 see `niu plugin --help` for the external ecosystem",
                subcommand
            )
        }
        // The downloaded-tools channel retired with the download driver
        // (owner ruling 2026-10-04): executable tools install through your
        // system package manager (wpm first on Windows, native managers
        // elsewhere) — `niu plugin add <recipe-id>` prints the commands.
        "tool" | "tools" => anyhow::bail!(
            "plugin tool retired with the download retraction (niu carries zero download \
             responsibility); executable tools install via your package manager — \
             see `niu plugin add <recipe-id>` for the commands, or remove an old \
             download-era install by deleting ~/.niubash/tools/<id>"
        ),
        unknown => anyhow::bail!("unknown plugin subcommand '{}'", unknown),
    }
}

/// `niu plugin discover`: a dry, read-only overview of the external plugin
/// ecosystem. Shows installed sources (with their ready/missing state)
/// and the known plugin managers that are *not* installed yet —
/// without installing, sourcing, or writing anything. Every
/// install stays an explicit command the user runs.
fn run_plugin_discover_command(args: &[String]) -> anyhow::Result<()> {
    for arg in args {
        match arg.as_str() {
            "--verbose" => {}
            unknown => anyhow::bail!("unknown plugin option '{}'", unknown),
        }
    }
    println!(
        "{}",
        niubash_runtime::text_style::bold("Niubash plugin ecosystem")
    );
    println!(
        "{}",
        niubash_runtime::text_style::dim(
            "  read-only overview — nothing is installed, sourced, or changed"
        )
    );
    println!();

    println!(
        "{}",
        niubash_runtime::text_style::cyan("Plugin sources (external plugin managers)")
    );
    let statuses = niubash_runtime::plugins::sources::list_sources();
    if statuses.is_empty() {
        println!("  (none installed)");
    }
    for status in &statuses {
        let marker = match status.state.as_str() {
            "ready" => niubash_runtime::text_style::green("ready"),
            _ => niubash_runtime::text_style::red("missing"),
        };
        let assets = status
            .asset_count
            .map(|count| format!(" ({count} assets)"))
            .unwrap_or_default();
        let gutted_hint = if status.state == "ready" && status.asset_count == Some(0) {
            niubash_runtime::text_style::dim(
                "\n     no assets found in the tree — check the tree contents",
            )
        } else {
            String::new()
        };
        let missing_hint = if status.missing {
            niubash_runtime::text_style::yellow(&format!(
                "\n     tree missing — repair: niu plugin restore {}",
                status.record.id
            ))
        } else {
            String::new()
        };
        println!(
            "  {} {:<12} {:<12} {}{}{}{}",
            marker,
            status.record.id,
            status.record.version,
            status.record.license,
            assets,
            gutted_hint,
            missing_hint
        );
    }
    println!();

    println!("{}", niubash_runtime::text_style::cyan("Available sources"));
    let mut listed = 0usize;
    for adapter in niubash_runtime::plugins::sources::builtin_source_adapters() {
        if statuses
            .iter()
            .any(|status| status.record.id == adapter.id())
        {
            continue;
        }
        let add_hint = match adapter.default_origin() {
            Some(origin) => {
                format!(
                    "niu plugin add {}   ({})",
                    adapter.id(),
                    niubash_runtime::text_style::dim(origin)
                )
            }
            None => format!(
                "niu plugin add {} --path <dir>   ({})",
                adapter.id(),
                niubash_runtime::text_style::dim(
                    adapter.install_note().unwrap_or("local installs only")
                )
            ),
        };
        println!(
            "  {:<16} {:<18} {}",
            adapter.display_name(),
            adapter.license(),
            adapter.summary()
        );
        println!("  {}", niubash_runtime::text_style::dim(&add_hint));
        listed += 1;
    }
    if listed == 0 {
        println!(
            "  {}",
            niubash_runtime::text_style::dim("(every known manager is already installed)")
        );
    }
    println!();
    // niubash#179 L05-1: the wizard's empty-gallery note and the finish
    // screen both promise that `niu plugin discover` browses sources &
    // themes — so discover must actually enumerate the theme layer.
    println!(
        "{}",
        niubash_runtime::text_style::cyan("Themes (from installed sources)")
    );
    let themes = niubash_runtime::plugins::sources::source_theme_entries();
    if themes.is_empty() {
        println!(
            "  {}",
            niubash_runtime::text_style::dim("(none yet — install a source with `niu plugin add`)")
        );
    }
    for theme in &themes {
        println!(
            "  {:<28} {}",
            theme.name,
            niubash_runtime::text_style::dim(&format!(
                "{} ({})  enable: `niu plugin enable {}`",
                theme.adapter_display, theme.source_id, theme.name
            ))
        );
    }
    println!();
    println!(
        "{}",
        niubash_runtime::text_style::dim(
            "Themes render through the bash-compatible PS1 channel; the built-in \
             plugin/theme stack is retired (niubash#145)."
        )
    );
    Ok(())
}

/// `niu plugin source <verb>` — external plugin-manager sources
/// (oh-my-bash loader, bash-it, bpkg) as first-class plugin origins.
/// Design: docs/planning/oh-my-niu-ecosystem.md §11-§12.
fn run_plugin_source_command(args: &[String]) -> anyhow::Result<()> {
    let Some(verb) = args.first() else {
        print_plugin_source_usage();
        return Ok(());
    };
    match verb.as_str() {
        "-h" | "--help" => {
            print_plugin_source_usage();
            Ok(())
        }
        "list" => run_plugin_source_list_command(&args[1..]),
        "add" => run_plugin_source_add_command(&args[1..]),
        "remove" => run_plugin_source_remove_command(&args[1..]),
        "update" => run_plugin_source_update_command(&args[1..]),
        "rollback" => run_plugin_source_rollback_command(&args[1..]),
        unknown => anyhow::bail!("unknown plugin source subcommand '{}'", unknown),
    }
}

fn print_plugin_source_usage() {
    println!("Usage:  niu plugin source <command>");
    println!();
    println!("External plugin-manager sources (oh-my-bash loader, bash-it, bpkg).");
    println!();
    println!("Commands:");
    println!("  list [--json]           List installed sources and their state");
    println!("  add <id|url|path> [--ref <ref>] [--checksum <sha256>]");
    println!("                          Install a source tree. <path> is a");
    println!("                          local directory or .sh/.bash file — snapshot-");
    println!("                          copied in; file:///<path> clones via git");
    println!("                          instead (niubash#300)");
    println!("  remove <id>             Uninstall a source tree and its record");
    println!("  update [<id>] [--ref <ref>] [--checksum <sha256>]");
    println!("                          Update source(s) to the ref tip (no id =");
    println!("                          all); previous state kept");
    println!("  rollback <id>           Restore the previous source state");
}

#[derive(Clone)]
struct PluginSourceArgs {
    /// First positional: adapter id, git url, or local path.
    target: Option<String>,
    ref_name: Option<String>,
    checksum: Option<String>,
    path: Option<String>,
    url: Option<String>,
    id: Option<String>,
    /// `--timeout <seconds>` (niubash#293): per-run fetch budget override.
    timeout: Option<std::time::Duration>,
}

fn parse_plugin_source_args(args: &[String]) -> anyhow::Result<PluginSourceArgs> {
    let mut parsed = PluginSourceArgs {
        target: None,
        ref_name: None,
        checksum: None,
        path: None,
        url: None,
        id: None,
        timeout: None,
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--ref" {
            parsed.ref_name = Some(
                iter.next()
                    .ok_or_else(|| anyhow::anyhow!("--ref requires a value"))?
                    .clone(),
            );
        } else if let Some(value) = arg.strip_prefix("--ref=") {
            parsed.ref_name = Some(value.to_string());
        } else if arg == "--checksum" {
            parsed.checksum = Some(
                iter.next()
                    .ok_or_else(|| anyhow::anyhow!("--checksum requires a value"))?
                    .clone(),
            );
        } else if let Some(value) = arg.strip_prefix("--checksum=") {
            parsed.checksum = Some(value.to_string());
        } else if arg == "--timeout" {
            let value = iter
                .next()
                .ok_or_else(|| anyhow::anyhow!("--timeout requires a value (seconds)"))?;
            parsed.timeout = Some(parse_timeout_seconds(value)?);
        } else if let Some(value) = arg.strip_prefix("--timeout=") {
            parsed.timeout = Some(parse_timeout_seconds(value)?);
        } else if arg == "--path" {
            parsed.path = Some(
                iter.next()
                    .ok_or_else(|| anyhow::anyhow!("--path requires a value"))?
                    .clone(),
            );
        } else if arg == "--url" {
            parsed.url = Some(
                iter.next()
                    .ok_or_else(|| anyhow::anyhow!("--url requires a value"))?
                    .clone(),
            );
        } else if arg == "--id" {
            parsed.id = Some(
                iter.next()
                    .ok_or_else(|| anyhow::anyhow!("--id requires a value"))?
                    .clone(),
            );
        } else if !arg.starts_with('-') {
            if parsed.target.is_some() {
                anyhow::bail!("plugin source accepts at most one positional argument");
            }
            parsed.target = Some(arg.clone());
        } else {
            anyhow::bail!("unknown plugin source option '{}'", arg);
        }
    }
    Ok(parsed)
}

/// Does this target spell a local path (as opposed to a git URL, a GitHub
/// shorthand, or a bare catalog/recipe id)? Windows drive forms, separator
/// forms, cwd-relative forms, and anything that exists on disk count.
fn looks_like_local_path(target: &str) -> bool {
    if target.contains("://") || target.starts_with("git@") {
        return false;
    }
    let path = std::path::Path::new(target);
    target.starts_with("./")
        || target.starts_with("../")
        || target.starts_with('/')
        || target.contains('\\')
        || target.contains(':')
        || path.is_dir()
        || path.is_file()
}

/// Resolve CLI target/flags into an install request. The first positional
/// may be an adapter id (origin then comes from --url/--path), or the origin
/// itself (git url / local directory / local file), with the adapter
/// auto-detected from the fetched tree's layout.
fn resolve_source_install_request(args: PluginSourceArgs) -> anyhow::Result<PluginSourceRequest> {
    let explicit_origin = args.url.clone().or_else(|| args.path.clone());
    let (adapter, origin) = match (&args.target, &explicit_origin) {
        (Some(target), Some(origin)) => {
            // Target names a known adapter kind.
            let known = niubash_runtime::plugins::sources::adapter_for(target).is_some();
            if !known {
                anyhow::bail!(
                    "unknown source kind '{}'; {}",
                    target,
                    supported_sources_hint()
                );
            }
            (Some(target.clone()), origin.clone())
        }
        (Some(target), None) => {
            if target.trim().is_empty() {
                anyhow::bail!(
                    "plugin source add requires <id|owner/repo|url|path> \
                     (an empty target resolves to nothing)"
                );
            }
            // The positional is the origin (git url / GitHub shorthand /
            // local directory or file); a bare adapter id resolves to its
            // catalog origin so `niu plugin add oh-my-bash` just works.
            if niubash_runtime::plugins::sources::adapter_for(target).is_some()
                && !std::path::Path::new(target).exists()
                && !target.contains('/')
                && !target.contains('\\')
                && !target.contains("://")
            {
                if let Some(entry) = niubash_runtime::plugins::catalog::catalog_entry(target) {
                    return Ok(PluginSourceRequest {
                        adapter: Some(entry.id.to_string()),
                        origin: entry.origin.to_string(),
                        ref_name: args.ref_name.clone(),
                        expected_checksum: args.checksum.clone(),
                        id: args.id.clone(),
                        timeout: args.timeout,
                    });
                }
                anyhow::bail!(
                    "source '{target}' needs an origin: add --url <git-url> or --path <dir>"
                );
            }
            // niubash#300: a bare LOCAL PATH is a first-class form —
            // snapshot-copied in like `file://`, no git semantics. One that
            // does not exist must fail honestly here, not as a baffling
            // `git clone` status 128 after the fetch notice —
            // unless the spec already declares that spelling, which is the
            // more accurate diagnosis (the stranded-declaration refusal
            // with the `sync --prune` hint, niubash#174/#176) and fires
            // before any fetch in the add flow.
            if looks_like_local_path(target) && !std::path::Path::new(target).exists() {
                let stable = stable_local_target(target);
                let declared = niubash_runtime::plugins::spec::load_spec()
                    .ok()
                    .flatten()
                    .is_some_and(|spec| {
                        // The user's raw spelling (the shape a stranded
                        // declaration carries) and the stabilized form
                        // both count as "already declared".
                        niubash_runtime::plugins::sync::declared_entry(&spec, target, None, &stable)
                            .is_some()
                            || niubash_runtime::plugins::sync::declared_entry(
                                &spec, &stable, None, &stable,
                            )
                            .is_some()
                    });
                if !declared {
                    anyhow::bail!(
                        "local path '{target}' does not exist — install a directory or a \
                         .sh/.bash file that is present on disk, a git url, or a catalog id \
                         ({} or owner/repo)",
                        supported_sources_hint()
                    );
                }
            }
            (None, target.clone())
        }
        (None, Some(origin)) => (None, origin.clone()),
        (None, None) => {
            anyhow::bail!("plugin source add requires <id|url|path> (or --url/--path with an id)")
        }
    };
    Ok(PluginSourceRequest {
        adapter,
        origin,
        ref_name: args.ref_name,
        expected_checksum: args.checksum,
        id: args.id,
        timeout: args.timeout,
    })
}

struct PluginSourceRequest {
    adapter: Option<String>,
    origin: String,
    ref_name: Option<String>,
    expected_checksum: Option<String>,
    id: Option<String>,
    /// `--timeout <seconds>` (niubash#293): rides into the install request.
    timeout: Option<std::time::Duration>,
}

impl PluginSourceRequest {
    fn to_install_request(&self) -> niubash_runtime::plugins::sources::SourceInstallRequest {
        niubash_runtime::plugins::sources::SourceInstallRequest {
            adapter: self.adapter.clone(),
            origin: self.origin.clone(),
            ref_name: self.ref_name.clone(),
            commit: None,
            expected_checksum: self.expected_checksum.clone(),
            id: self.id.clone(),
            entry: None,
            fetch_budget: self.timeout,
            credential_guard: false,
        }
    }
}

fn supported_sources_hint() -> String {
    let ids: Vec<&str> = niubash_runtime::plugins::sources::builtin_source_adapters()
        .iter()
        .map(|adapter| adapter.id())
        .collect();
    format!("supported plugin-manager sources: {}", ids.join(", "))
}

/// Fetch notice printed before fetching third-party shell code: the
/// fetch itself sources nothing — a source's code runs only once its
/// assets are enabled (the enable verb is the activation step).
fn print_source_fetch_notice(id: &str, request: &PluginSourceRequest) {
    println!(
        "{}: fetching third-party shell code",
        niubash_runtime::text_style::yellow("Note")
    );
    println!("  source:   {}", id);
    println!("  origin:   {}", request.origin);
    if let Some(ref_name) = &request.ref_name {
        println!("  ref:      {}", ref_name);
    }
    println!(
        "  license:  {}",
        niubash_runtime::plugins::sources::adapter_for(id)
            .map(|adapter| adapter.license())
            .unwrap_or("(detected after fetch)")
    );
    if let Some(checksum) = &request.expected_checksum {
        println!(
            "  checksum: {} (install-time pin, checked against the fetch)",
            checksum
        );
    }
    println!(
        "  {}",
        niubash_runtime::text_style::dim(
            "the fetch sources nothing; a source's assets load once you enable them"
        )
    );
}

fn run_plugin_source_add_command(args: &[String]) -> anyhow::Result<()> {
    let parsed = parse_plugin_source_args(args)?;
    let request = resolve_source_install_request(parsed)?;
    let display_id = request
        .adapter
        .clone()
        .unwrap_or_else(|| "(auto-detect)".to_string());
    print_source_fetch_notice(&display_id, &request);
    let record = niubash_runtime::plugins::sources::add_source(request.to_install_request())?;
    println!(
        "{} source '{}' ({}) into {}",
        niubash_runtime::text_style::green("Installed"),
        record.id,
        niubash_runtime::text_style::dim(&record.version),
        niubash_runtime::text_style::dim(&record.path.display().to_string())
    );
    println!(
        "license {} | tree sha256 {}",
        record.license,
        niubash_runtime::plugins::sources::tree_pin_digest(&record)
            .unwrap_or_else(|_| "unavailable".to_string())
    );
    println!("browse its assets with `niu plugin list`; enable with:");
    println!("  niu plugin enable {}", record.id);
    Ok(())
}

fn run_plugin_source_list_command(args: &[String]) -> anyhow::Result<()> {
    let json = args.iter().any(|arg| arg == "--json");
    let statuses = niubash_runtime::plugins::sources::list_sources();
    if json {
        println!("{}", serde_json::to_string_pretty(&statuses)?);
        return Ok(());
    }
    println!(
        "{}",
        niubash_runtime::text_style::bold("Niubash plugin sources")
    );
    println!(
        "{}",
        niubash_runtime::text_style::dim("  (external plugin managers)")
    );
    if statuses.is_empty() {
        println!("(no sources installed; add one with niu plugin source add <id|url|path>)");
        return Ok(());
    }
    for status in statuses {
        let marker = if status.missing {
            niubash_runtime::text_style::red("missing (native fallback active)")
        } else {
            niubash_runtime::text_style::green("ready")
        };
        let assets = status
            .asset_count
            .map(|count| {
                format!(
                    "{} asset{} ({})",
                    count,
                    if count == 1 { "" } else { "s" },
                    status.asset_kinds.join("/")
                )
            })
            .unwrap_or_else(|| "no assets".to_string());
        println!(
            "  {} {:<12} {:<10} {} {}",
            marker,
            status.record.id,
            status.record.version,
            niubash_runtime::text_style::dim(&assets),
            niubash_runtime::text_style::dim(&status.record.path.display().to_string())
        );
        if status.missing {
            println!(
                "     {}",
                niubash_runtime::text_style::yellow(&format!(
                    "tree missing — repair: niu plugin restore {}",
                    status.record.id
                ))
            );
        }
    }
    Ok(())
}

fn run_plugin_source_remove_command(args: &[String]) -> anyhow::Result<()> {
    let Some(id) = args.first() else {
        anyhow::bail!("plugin source remove requires a source id");
    };
    let path = niubash_runtime::plugins::sources::remove_source(id)?;
    println!(
        "{} source '{}' ({})",
        niubash_runtime::text_style::green("Removed"),
        id,
        niubash_runtime::text_style::dim(&path.display().to_string())
    );
    Ok(())
}

fn run_plugin_source_update_command(args: &[String]) -> anyhow::Result<()> {
    let parsed = parse_plugin_source_args(args)?;
    let Some(id) = parsed.target.clone() else {
        // No id: update every git-origin source to its ref's tip (the
        // pre-14.6 meaning of bare `niu plugin sync`).
        let outcomes = niubash_runtime::plugins::sync::update_all_to_ref_tip(parsed.timeout);
        if outcomes.is_empty() {
            println!("(no sources installed)");
            return Ok(());
        }
        let mut failed = Vec::new();
        for outcome in outcomes {
            let marker = match outcome.outcome.as_str() {
                "updated" => niubash_runtime::text_style::green("updated"),
                "skipped" => niubash_runtime::text_style::yellow("skipped"),
                _ => {
                    failed.push(outcome.id.clone());
                    niubash_runtime::text_style::red("failed")
                }
            };
            println!("  {marker} {:<15} {}", outcome.id, outcome.detail);
        }
        // niubash#809 F6: a failed source must fail the verb — printing a
        // red row and exiting 0 swallows the error for scripted callers.
        if !failed.is_empty() {
            anyhow::bail!(
                "update failed for {} ({}); the sources above that did not \
                 fail are up to date",
                failed.join(", "),
                if failed.len() == 1 {
                    "1 source"
                } else {
                    "N sources"
                }
            );
        }
        return Ok(());
    };
    let request = PluginSourceRequest {
        adapter: None,
        // Empty origin means "re-fetch the registered origin".
        origin: parsed
            .url
            .clone()
            .or(parsed.path.clone())
            .unwrap_or_default(),
        ref_name: parsed.ref_name,
        expected_checksum: parsed.checksum,
        id: None,
        timeout: parsed.timeout,
    };
    let summary =
        niubash_runtime::plugins::sources::update_source(&id, request.to_install_request())?;
    println!(
        "{} source '{}' to {}",
        niubash_runtime::text_style::green("Updated"),
        summary.id,
        niubash_runtime::text_style::dim(&summary.version)
    );
    if summary.previous.is_some() {
        println!(
            "{} niu plugin source rollback {}",
            niubash_runtime::text_style::dim("undo:"),
            summary.id
        );
    }
    Ok(())
}

fn run_plugin_source_rollback_command(args: &[String]) -> anyhow::Result<()> {
    let Some(id) = args.first() else {
        anyhow::bail!("plugin source rollback requires a source id");
    };
    let summary = niubash_runtime::plugins::sources::rollback_source(id)?;
    println!(
        "{} source '{}' to {}",
        niubash_runtime::text_style::green("Rolled back"),
        summary.id,
        niubash_runtime::text_style::dim(&summary.version)
    );
    Ok(())
}

/// `niu plugin add <catalog-id | owner/repo | url | path>` — the
/// vim-plug/lazy.nvim front door, declarative since §14.6.3: the entry is
/// appended to `~/.niubash/plugins.json` and `niu plugin sync` installs it
/// (fetch only; activation is a separate enable verb). Catalog ids resolve to
/// their official origin, `owner/repo` expands to GitHub; wild repos and
/// bpkg trees come in the same way (auto-detected layout, per-plugin id).
fn run_plugin_add_command(args: &[String]) -> anyhow::Result<()> {
    // `add -h` is a help request, not an unknown-option error (niubash#176):
    // the verb-level flags render here, the plugin-level usage one level up.
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print_plugin_add_usage();
        return Ok(());
    }
    let parsed = parse_plugin_source_args(args)?;
    // Recipe routing (lazy-study merge): a bare word that is NOT a catalog
    // id but names a recipe routes through the recipe's driver (generic
    // file source with entry / direct binary download / manager-asset
    // chain). Catalog ids — the one-per-machine managers — keep the
    // spec-declaring flow below: the spec stays their source of truth.
    if parsed.target.is_some() && parsed.url.is_none() && parsed.path.is_none() {
        let target = parsed.target.clone().unwrap();
        if niubash_runtime::plugins::catalog::catalog_entry(&target).is_none()
            && niubash_runtime::plugins::recipes::recipe(&target).is_some()
        {
            return run_plugin_recipe_add(&target);
        }
    }
    let mut request = resolve_source_install_request(parsed.clone())?;
    // A local directory wins over the catalog (niubash#176): a cwd that
    // happens to contain an `oh-my-bash/` tree must not be silently
    // re-resolved to the official GitHub origin — the user spelled a local
    // path, and the path is stabilized below so later syncs (run from any
    // directory) resolve the same tree instead of a cwd-relative strand.
    if std::path::Path::new(&request.origin).exists() {
        request.origin = stable_local_target(&request.origin);
    }
    // Catalog shorthand first: `niu plugin add oh-my-bash` knows the origin
    // — but only for spellings that are NOT a local path (guarded above).
    if request.adapter.is_none() && !std::path::Path::new(&request.origin).exists() {
        if let Some(entry) = niubash_runtime::plugins::catalog::catalog_entry(&request.origin) {
            request.adapter = Some(entry.id.to_string());
            request.origin = entry.origin.to_string();
        }
    }
    request.origin = niubash_runtime::plugins::sources::normalize_origin(&request.origin);

    // Spec entry target: the *reproducible origin*, in the user's spelling
    // when that spelling resolves back to the same origin. When an explicit
    // origin was pinned (`--path`/`--url`), the entry MUST carry that
    // origin — a catalog-id spelling would re-resolve to the official
    // GitHub URL at sync time and clone from the network instead of the
    // user's tree. The id stays pinned (the catalog/adapter id), so
    // enable/disable and later syncs match the record directly.
    let mut spec = niubash_runtime::plugins::spec::load_spec()?.unwrap_or_default();
    let explicit_origin = parsed.url.clone().or_else(|| parsed.path.clone());
    let entry_target = explicit_origin.unwrap_or_else(|| {
        parsed
            .target
            .clone()
            .filter(|target| !target.is_empty())
            .unwrap_or_else(|| request.origin.clone())
    });
    // A local path target is stored cwd-independent (niubash#176): the raw
    // relative spelling (`./omb`, a bare dir name) would strand the spec
    // entry the moment sync runs from another directory.
    let entry_target = if std::path::Path::new(&entry_target).exists() {
        stable_local_target(&entry_target)
    } else {
        entry_target
    };
    // The entry id: the user's `--id` when given; else the manager id for
    // one-per-machine managers. Per-install shapes (wild file sources,
    // adopted bpkg trees) leave the id unset — sync derives it from the
    // origin tail and binds it back into the spec on first run.
    let entry_id = request.id.clone().or_else(|| {
        request.adapter.as_deref().and_then(|kind| {
            let adapter = niubash_runtime::plugins::sources::adapter_for(kind)?;
            (!adapter.per_install_id()).then(|| kind.to_string())
        })
    });
    // Persist the explicit kind when it is not already implied by the id:
    // a tree adopted as `bpkg` must re-install through the bpkg adapter on
    // later syncs (and refuse if its manifest stops matching), not silently
    // fall back to wild-file detection.
    let entry_kind = request
        .adapter
        .clone()
        .filter(|kind| !kind.is_empty() && entry_id.as_deref() != Some(kind.as_str()));
    if let Some((existing, installed)) = niubash_runtime::plugins::sync::declared_entry_state(
        &spec,
        &entry_target,
        entry_id.as_deref(),
        &request.origin,
    ) {
        // The removal hint must work for the state it names (niubash#176):
        // a stranded declaration (declared, never installed) has no source
        // to remove — `niu plugin source remove` would just fail, and
        // `niu plugin sync --prune` is the way out (wt83 #174).
        let removal_hint = if installed {
            format!("`niu plugin source remove {existing}` uninstalls")
        } else {
            "the entry is declared but not installed (a stranded declaration) — \
             `niu plugin sync --prune` removes it"
                .to_string()
        };
        anyhow::bail!(
            "'{}' is already declared in {} (entry target '{}'); \
             enable/disable manage it, {removal_hint}",
            existing,
            niubash_runtime::plugins::spec::spec_path().display(),
            entry_target,
        );
    }
    spec.sources
        .push(niubash_runtime::plugins::spec::SpecSource {
            target: entry_target.clone(),
            id: entry_id.clone(),
            kind: entry_kind,
            ref_name: request.ref_name.clone(),
            theme: None,
            enable: Vec::new(),
        });
    niubash_runtime::plugins::spec::save_spec(&spec)?;

    // Fetch notice, then the reconciliation that installs it. The
    // registry snapshot taken first is how "declared (already installed)"
    // stays honest: a record whose (id, installed_at) predates this add was
    // adopted, never fetched — whatever spelling matched it (catalog id,
    // url, path) and whichever path found it (entry resolution or the
    // reconciler's identity adoption).
    let registry_before: Vec<(String, String)> =
        niubash_runtime::plugins::sources::read_source_registry()
            .into_iter()
            .map(|record| (record.id, record.installed_at))
            .collect();
    let display_id = request
        .adapter
        .clone()
        .unwrap_or_else(|| "(auto-detect)".to_string());
    print_source_fetch_notice(&display_id, &request);
    // Failure rollback (wt83 #174): the entry above was persisted so the
    // reconciler could see it; any failure below takes it back out — a
    // failed add must not leave a spec strand no verb can remove.
    let rollback_declaration = |err: anyhow::Error| -> anyhow::Error {
        match niubash_runtime::plugins::sync::remove_declared_entry(
            &entry_target,
            entry_id.as_deref(),
        ) {
            Ok(true) => err.context(format!(
                "the '{entry_target}' spec declaration was rolled back"
            )),
            _ => err,
        }
    };
    // The user's `--checksum` rides into the reconciler's install request
    // (wt83 #173): the fetch refuses a mismatched tree, exactly like
    // `niu plugin source add --checksum` always did. Absent, the fetch
    // lands unchecked.
    let report = match niubash_runtime::plugins::sync::sync_spec(
        niubash_runtime::plugins::sync::SyncOptions {
            prune: false,
            checksum_pin: request
                .expected_checksum
                .clone()
                .map(|checksum| (entry_target.clone(), checksum)),
            // `--timeout <seconds>` (niubash#293): bounds this add's fetch
            // so a dead origin fails (and rolls the declaration back)
            // instead of hanging until the user kills niu.
            timeout: request.timeout,
            ..niubash_runtime::plugins::sync::SyncOptions::default()
        },
    ) {
        Ok(report) => report,
        Err(err) => return Err(rollback_declaration(err)),
    };
    print_sync_rows(&report.rows);
    // The add must fail honestly when the new entry could not install (an
    // unrecognized layout, an empty repo, a refused kind pin): the
    // reconciler records that as a failed row; exiting 0 would hide it.
    if let Some(row) = report.rows.iter().find(|row| {
        row.action == "failed"
            && (Some(row.id.as_str()) == entry_id.as_deref() || row.id == entry_target)
    }) {
        let removed = niubash_runtime::plugins::sync::remove_declared_entry(
            &entry_target,
            entry_id.as_deref(),
        )
        .unwrap_or(false);
        anyhow::bail!(
            "could not install '{}': {}{}",
            row.id,
            row.detail,
            if removed {
                " (spec declaration rolled back)"
            } else {
                ""
            }
        );
    }
    // The completion line must name the source THIS add declared. The
    // post-#359 reconcile reports a row for every declared source (the
    // unchanged loader-materialization rows included), so a plain
    // last-eligible-row scan can land on a bystander (`unchanged
    // bash-completion`) and the add would print a misleading
    // "Declared source '<other>'" — or nothing at all. Name this entry's
    // own row first (the same (id, target) match the failed-install
    // rollback above uses); the last-eligible scan stays as the fallback
    // for reports that never named the entry.
    let names_this_add = |row: &niubash_runtime::plugins::sync::SyncRow| {
        Some(row.id.as_str()) == entry_id.as_deref() || row.id == entry_target
    };
    let eligible = |row: &niubash_runtime::plugins::sync::SyncRow| {
        row.action == "installed" || row.action == "activated" || row.action == "unchanged"
    };
    let new_id = report
        .rows
        .iter()
        .rev()
        .find(|row| eligible(row) && names_this_add(row))
        .or_else(|| report.rows.iter().rev().find(|row| eligible(row)))
        .map(|row| row.id.clone());
    let adopted_existing = new_id
        .as_ref()
        .map(|id| {
            let adopted_by_report = report.adopted.iter().any(|adopted| adopted == id);
            let installed_before = niubash_runtime::plugins::sources::read_source_registry()
                .into_iter()
                .any(|record| {
                    record.id == *id
                        && registry_before
                            .contains(&(record.id.clone(), record.installed_at.clone()))
                });
            adopted_by_report || installed_before
        })
        .unwrap_or(false);
    if let Some(id) = &new_id {
        if let Some(record) = niubash_runtime::plugins::sources::read_source_registry()
            .into_iter()
            .find(|record| record.id == *id)
        {
            if adopted_existing {
                println!(
                    "{} source '{}' — declared in the spec (already installed at {})",
                    niubash_runtime::text_style::green("Declared"),
                    record.id,
                    niubash_runtime::text_style::dim(&record.path.display().to_string())
                );
            } else {
                println!(
                    "{} source '{}' ({}) into {}",
                    niubash_runtime::text_style::green("Installed"),
                    record.id,
                    niubash_runtime::text_style::dim(&record.version),
                    niubash_runtime::text_style::dim(&record.path.display().to_string())
                );
                println!(
                    "license {} | tree sha256 {}",
                    record.license,
                    niubash_runtime::plugins::sources::tree_pin_digest(&record)
                        .unwrap_or_else(|_| "unavailable".to_string())
                );
                if let Some(commit) = &record.commit_sha {
                    println!(
                        "pinned commit {} ({})",
                        niubash_runtime::text_style::dim(commit),
                        niubash_runtime::text_style::dim(
                            "niu plugin restore restores exactly this"
                        )
                    );
                }
            }
            println!(
                "  {}",
                niubash_runtime::text_style::dim(&format!(
                    "activate it (or single assets) with `niu plugin enable {}` \
                     (wild sources pick files: `niu plugin enable {}/<file>.bash`)",
                    record.id, record.id
                ))
            );
        }
    }
    print_undeclared_hints(&report);
    Ok(())
}

/// Print the reconciler's rows in one stable shape.
fn print_sync_rows(rows: &[niubash_runtime::plugins::sync::SyncRow]) {
    for row in rows {
        let marker = match row.action.as_str() {
            "installed" | "activated" | "removed" => {
                niubash_runtime::text_style::green(&row.action)
            }
            "deactivated" | "unchanged" | "merged" | "reconciled" => {
                niubash_runtime::text_style::yellow(&row.action)
            }
            "missing" => niubash_runtime::text_style::yellow(&row.action),
            _ => niubash_runtime::text_style::red(&row.action),
        };
        println!("  {marker} {:<18} {}", row.id, row.detail);
    }
}

fn print_undeclared_hints(report: &niubash_runtime::plugins::sync::SyncReport) {
    if report.undeclared.is_empty() {
        return;
    }
    println!(
        "{}",
        niubash_runtime::text_style::yellow("installed but not declared in the spec:")
    );
    for id in &report.undeclared {
        println!("  {id}  (keep by declaring it, or `niu plugin sync --prune`)");
    }
}

fn run_plugin_recipe_command(args: &[String]) -> anyhow::Result<()> {
    let Some(verb) = args.first() else {
        print_plugin_recipe_usage();
        return Ok(());
    };
    match verb.as_str() {
        "-h" | "--help" | "help" => {
            print_plugin_recipe_usage();
            Ok(())
        }
        "list" => run_plugin_recipe_list_command(&args[1..]),
        "show" => {
            let Some(id) = args.get(1) else {
                anyhow::bail!("plugin recipe show requires a recipe id")
            };
            run_plugin_recipe_show_command(id)
        }
        "add" => {
            let Some(id) = args.get(1) else {
                anyhow::bail!("plugin recipe add requires a recipe id")
            };
            run_plugin_recipe_add(id)
        }
        unknown => anyhow::bail!("unknown plugin recipe subcommand '{unknown}'"),
    }
}

fn print_plugin_recipe_usage() {
    println!("Usage:  niu plugin recipe <command>");
    println!();
    println!("  list [--category <c>] [--json]   Index rows (bash-ecosystem assets)");
    println!("  show <id>                        One recipe: driver, license, state");
    println!("  add <id>                         Install through the recipe's driver");
    println!();
    println!("Categories: manager theme plugin alias completion prompt");
    println!("Drivers:    git (tree source) · package (recipe recommends your");
    println!("            package manager — niu downloads nothing) · info-only");
}

fn run_plugin_recipe_list_command(args: &[String]) -> anyhow::Result<()> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut category: Option<String> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--category" {
            category = iter.next().cloned();
        }
    }
    let rows: Vec<serde_json::Value> = niubash_runtime::plugins::recipes::recipes()
        .iter()
        .filter(|recipe| {
            category
                .as_deref()
                .map_or(true, |wanted| recipe.category.as_str() == wanted)
        })
        .map(|recipe| {
            serde_json::json!({
                "id": recipe.id,
                "category": recipe.category.as_str(),
                "summary": recipe.summary,
                "license": recipe.license,
                "url": recipe.url,
                "driver": match &recipe.driver {
                    Some(niubash_runtime::plugins::recipes::RecipeDriver::Git { .. }) => "git",
                    Some(niubash_runtime::plugins::recipes::RecipeDriver::Download { .. }) => {
                        "package"
                    }
                    None => "",
                },
                "state": format!("{:?}", niubash_runtime::plugins::recipes::recipe_state(&recipe.id)),
            })
        })
        .collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    println!(
        "{}",
        niubash_runtime::text_style::bold("Niubash plugin recipe index")
    );
    println!(
        "{}",
        niubash_runtime::text_style::dim("  data rows — install with `niu plugin add <id>`")
    );
    println!();
    for row in &rows {
        println!(
            "  {:<28} {:<12} {}",
            row["id"].as_str().unwrap_or_default(),
            row["category"].as_str().unwrap_or_default(),
            row["summary"].as_str().unwrap_or_default()
        );
    }
    println!(
        "{}",
        niubash_runtime::text_style::dim(&format!("{} recipes", rows.len()))
    );
    Ok(())
}

fn run_plugin_recipe_show_command(id: &str) -> anyhow::Result<()> {
    use niubash_runtime::plugins::recipes::{RecipeDriver, RecipeState};
    let recipe = niubash_runtime::plugins::recipes::recipe(id).ok_or_else(|| {
        anyhow::anyhow!("unknown recipe '{id}'; browse with `niu plugin recipe list`")
    })?;
    println!("{}", niubash_runtime::text_style::bold(&recipe.id));
    println!("  category  {}", recipe.category.as_str());
    println!("  summary   {}", recipe.summary);
    println!("  license   {}", recipe.license);
    println!("  url       {}", recipe.url);
    match &recipe.driver {
        Some(RecipeDriver::Git {
            kind,
            entry,
            origin,
        }) => {
            println!("  driver    git ({kind})");
            if let Some(origin) = origin {
                println!("  origin    {origin}");
            }
            if let Some(entry) = entry {
                println!("  entry     {entry}");
            }
        }
        Some(RecipeDriver::Download { version, .. }) => {
            println!("  driver    package-manager recommendation ({version})");
            println!(
                "            (niu does not download binaries — download retraction 2026-10-04)"
            );
        }
        None => println!("  driver    (info-only — no niu install driver)"),
    }
    if let Some(manager) = &recipe.manager {
        println!("  manager   {manager} (asset rides on this source)");
    }
    println!(
        "  state     {}",
        match niubash_runtime::plugins::recipes::recipe_state(id) {
            RecipeState::Available => "not installed".to_string(),
            RecipeState::ManagerAsset { manager_state } => format!("manager: {manager_state}"),
            RecipeState::InfoOnly => "info-only".to_string(),
        }
    );
    println!();
    println!("  niu plugin add {id}");
    Ok(())
}

/// Shared install path for `niu plugin add <recipe-id>` and
/// `niu plugin recipe add <id>`: run the driver, then print what happened
/// and the next verbs (health-style "name the repair", study §10.1).
fn run_plugin_recipe_add(id: &str) -> anyhow::Result<()> {
    let report = niubash_runtime::plugins::recipes::install(id)?;
    println!(
        "{}",
        niubash_runtime::text_style::green(&format!("recipe '{}':", report.recipe_id))
    );
    println!("  {}", report.summary);
    if !report.next.is_empty() {
        println!("next:");
        for step in &report.next {
            println!("  {step}");
        }
    }
    Ok(())
}

/// `niu plugin distro <verb>` — collections (LazyVim extras pattern):
/// data manifests of recipe ids; built-in or imported (study §8/§10.2).
fn run_plugin_distro_command(args: &[String]) -> anyhow::Result<()> {
    let Some(verb) = args.first() else {
        print_plugin_distro_usage();
        return Ok(());
    };
    match verb.as_str() {
        "-h" | "--help" | "help" => {
            print_plugin_distro_usage();
            Ok(())
        }
        "list" => {
            use niubash_runtime::plugins::distros::{collections, CollectionOrigin};
            let listings = collections();
            println!(
                "{}",
                niubash_runtime::text_style::bold("Niubash plugin collections")
            );
            println!(
                "{}",
                niubash_runtime::text_style::dim(
                    "  apply installs recipes; activation stays an explicit step"
                )
            );
            println!();
            for listing in &listings {
                let origin = match &listing.origin {
                    CollectionOrigin::Builtin => "built-in".to_string(),
                    CollectionOrigin::Imported { origin, .. } => {
                        format!("imported: {origin}")
                    }
                };
                println!(
                    "  {:<14} {:<10} {}",
                    listing.collection.name, origin, listing.collection.description
                );
                let entries: Vec<&str> = listing
                    .collection
                    .entry
                    .iter()
                    .map(|entry| entry.recipe.as_str())
                    .collect();
                println!(
                    "  {}",
                    niubash_runtime::text_style::dim(&entries.join(", "))
                );
            }
            Ok(())
        }
        "import" => {
            let Some(origin) = args.get(1) else {
                anyhow::bail!("plugin distro import requires a git repo or a directory")
            };
            let collection = niubash_runtime::plugins::distros::import(origin)?;
            println!(
                "{} collection '{}' ({} recipes) — apply with `niu plugin distro apply {}`",
                niubash_runtime::text_style::green("Imported"),
                collection.name,
                collection.entry.len(),
                collection.name
            );
            Ok(())
        }
        "remove" => {
            let Some(name) = args.get(1) else {
                anyhow::bail!("plugin distro remove requires a collection name")
            };
            niubash_runtime::plugins::distros::remove(name)?;
            println!(
                "{} collection '{name}'",
                niubash_runtime::text_style::green("Removed")
            );
            Ok(())
        }
        "apply" => {
            let Some(name) = args.get(1) else {
                anyhow::bail!("plugin distro apply requires a collection name")
            };
            run_plugin_distro_apply(name)
        }
        unknown => anyhow::bail!("unknown plugin distro subcommand '{unknown}'"),
    }
}

fn run_plugin_distro_apply(name: &str) -> anyhow::Result<()> {
    let outcome = niubash_runtime::plugins::distros::apply(name)?;
    println!(
        "{}",
        niubash_runtime::text_style::green(&format!("collection '{}':", outcome.name))
    );
    for report in &outcome.reports {
        println!("  - {}", report.summary);
    }
    // Collected failures (lazy.nvim Spec:log pattern): name the entry and
    // the error; the rest of the collection still landed.
    for (recipe, error) in &outcome.failures {
        println!(
            "  {} {}: {}",
            niubash_runtime::text_style::red("failed"),
            recipe,
            error
        );
    }
    let landed = outcome.reports.iter().any(|report| !report.next.is_empty());
    if landed {
        println!("next:");
        // Deduplicate the per-entry next verbs (enable chains overlap).
        let mut seen: Vec<&String> = Vec::new();
        for report in &outcome.reports {
            for step in &report.next {
                if !seen.contains(&step) {
                    seen.push(step);
                    println!("  {step}");
                }
            }
        }
        println!(
            "{}",
            niubash_runtime::text_style::dim("restart niu after enabling")
        );
    } else if outcome.failures.is_empty() {
        println!("  everything already active");
    }
    if !outcome.failures.is_empty() {
        anyhow::bail!(
            "{} of {} collection entries failed",
            outcome.failures.len(),
            outcome.reports.len() + outcome.failures.len()
        );
    }
    Ok(())
}

fn print_plugin_distro_usage() {
    println!("Usage:  niu plugin distro <command>");
    println!();
    println!("  list                        Built-in + imported collections");
    println!("  import <repo|path>          Import a collection (niu-collection.json)");
    println!("  remove <name>               Remove an imported collection");
    println!("  apply <name>                Install every recipe in the collection");
    println!();
    println!("Built-ins: minimal (completions only) · recommended (oh-my-bash + theme +");
    println!("completions) · full (both frameworks + hooks + fzf + starship)");
}

/// `niu plugin mirror` — the China-network git mirroring control face
/// (§14.8, git-only since the download retraction 2026-10-04). The
/// pipeline is configurable, not curated: the user pastes their own
/// mirror URL, `set` makes every plugin git fetch go through it via
/// insteadOf, and the lockfile keeps canonical GitHub origins.
fn run_plugin_mirror_command(args: &[String]) -> anyhow::Result<()> {
    use niubash_runtime::plugins::mirrors;
    let Some(verb) = args.first() else {
        print_plugin_mirror_usage();
        return Ok(());
    };
    match verb.as_str() {
        "-h" | "--help" | "help" => {
            print_plugin_mirror_usage();
            Ok(())
        }
        "list" | "show" => {
            match mirrors::load_mirror_config() {
                Err(err) => {
                    println!(
                        "{} mirrors.json unreadable: {err}",
                        niubash_runtime::text_style::yellow("!")
                    );
                    println!(
                        "  fix or delete {} (git fetches currently go direct)",
                        mirrors::mirrors_path().display()
                    );
                }
                Ok(_) => {
                    let resolved = mirrors::resolve_active_mirror();
                    if resolved.is_none() {
                        println!(
                            "{} direct connection (no mirror)",
                            niubash_runtime::text_style::green("mirror:")
                        );
                    } else {
                        println!(
                            "{} custom mirror active",
                            niubash_runtime::text_style::green("mirror:")
                        );
                        if let Some(base) = resolved.git_instead_of_base.as_deref() {
                            println!("  git         {base} (insteadOf https://github.com/)");
                        } else {
                            println!(
                                "  {} active = custom but no git_instead_of set — fetches go direct",
                                niubash_runtime::text_style::yellow("!")
                            );
                        }
                        let unknown = mirrors::load_mirror_config()
                            .ok()
                            .flatten()
                            .and_then(|config| config.active)
                            .is_some_and(|active| active != "none" && active != "custom");
                        if unknown {
                            println!(
                                "{} unknown 'active' value — degrading to direct",
                                niubash_runtime::text_style::yellow("!")
                            );
                        }
                    }
                    println!("  config      {}", mirrors::mirrors_path().display());
                }
            }
            println!();
            println!("Set one with:    niu plugin mirror set <mirror-url>");
            println!("Go direct with: niu plugin mirror set none");
            Ok(())
        }
        "set" => {
            let mut plaintext = false;
            let mut target: Option<&String> = None;
            for arg in &args[1..] {
                if arg == "--allow-plaintext" {
                    plaintext = true;
                } else if arg.starts_with('-') {
                    anyhow::bail!("unknown plugin mirror set option '{arg}'");
                } else if target.is_some() {
                    anyhow::bail!("plugin mirror set accepts at most one mirror url");
                } else {
                    target = Some(arg);
                }
            }
            let Some(target) = target else {
                anyhow::bail!(
                    "plugin mirror set requires a mirror url, or 'none' for direct \
                     (--allow-plaintext confirms an http:// mirror)"
                )
            };
            if target == "none" {
                mirrors::set_direct()?;
                println!(
                    "{} git fetches now go direct",
                    niubash_runtime::text_style::green("Set:")
                );
                return Ok(());
            }
            // niubash#298: a plaintext http:// mirror ships every git fetch
            // (credentials, cookies, tree contents) unencrypted and
            // unauthenticated — setting one requires the explicit
            // --allow-plaintext confirm, in interactive and scripted runs
            // alike.
            if target.to_ascii_lowercase().starts_with("http://") && !plaintext {
                anyhow::bail!(
                    "refusing to set a plaintext http:// mirror without confirmation: \
                     '{target}' ships every fetch unencrypted (and unauthenticated — a \
                     network actor can rewrite the trees git downloads). Re-run with \
                     `niu plugin mirror set {target} --allow-plaintext` if you accept \
                     this on a network you control; prefer an https:// mirror."
                );
            }
            let base = mirrors::set_custom_git_mirror(target)?;
            println!(
                "{} git mirror {base}",
                niubash_runtime::text_style::green("Set:")
            );
            println!(
                "  plugin git fetches now rewrite https://github.com/ through it (insteadOf);"
            );
            println!(
                "  the spec and registry keep canonical GitHub origins (edit {} to change).",
                mirrors::mirrors_path().display()
            );
            println!(
                "  {}",
                niubash_runtime::text_style::dim(
                    "community mirrors may disappear at any time — double-check the one you pasted"
                )
            );
            if plaintext && target.to_ascii_lowercase().starts_with("http://") {
                println!(
                    "  {}",
                    niubash_runtime::text_style::yellow(
                        "WARNING: plaintext http:// mirror — fetches are unencrypted and \
                         unauthenticated; a network actor can rewrite the trees git downloads."
                    )
                );
            }
            Ok(())
        }
        unknown => anyhow::bail!("unknown plugin mirror subcommand '{unknown}'"),
    }
}

/// `niu config` — a read-only view of effective settings and their single
/// source (`env`, `inputrc`, or `default`). Since 1.5.0 there is no
/// `~/.niubash/config.toml`: GNU-shaped knobs live in rc `bind`/`set`/
/// `shopt` or `$INPUTRC`/`~/.inputrc`, and niu-proprietary knobs live in
/// `NIU_*` environment variables. `migrate` is the one-time bridge for an
/// old config.toml.
/// The `niu help` verb (niubash#630): host-side help topics, kept in a
/// niu-side topic table — this is deliberately NOT the shell's `help`
/// builtin (whose bytes are GNU's) and does not touch the engine's
/// generated topic table. `niu help` lists the topics; `niu help
/// <topic>` renders one. The topic name comes from the single
/// constant in the runtime so the reminder text, the `--help` topics
/// section and this dispatch can never disagree.
fn run_help_command(args: &[String]) -> anyhow::Result<()> {
    use niubash_runtime::keymap_registry;
    match args.first().map(String::as_str) {
        None => {
            println!("Usage: niu help <topic>\n");
            println!("{}", keymap_registry::help_topics_section());
            Ok(())
        }
        Some(topic) if topic == keymap_registry::KEYMAP_HELP_TOPIC => {
            // niubash#843: no home directory → no state path → the
            // "no snapshot yet" rendering.
            let state = keymap_registry::state_path()
                .and_then(|path| keymap_registry::load_state_from(&path));
            print!("{}", keymap_registry::render_keymap_help(state.as_ref()));
            Ok(())
        }
        Some(other) => {
            eprintln!("niu: help: no topic '{other}'\n");
            eprintln!("{}", keymap_registry::help_topics_section());
            std::process::exit(2);
        }
    }
}

fn run_config_command(args: &[String]) -> anyhow::Result<()> {
    use niubash_runtime::config::{setting_row, setting_rows};
    match args.first().map(String::as_str) {
        None | Some("list" | "show") => {
            println!("Effective settings (source: env, inputrc, or default):");
            for row in setting_rows() {
                println!("  {}", row.render());
            }
            println!();
            println!(
                "Key bindings are read from rc `bind` lines and $INPUTRC/~/.inputrc; \
                 they are not a niu setting."
            );
            Ok(())
        }
        Some("get") => {
            let Some(key) = args.get(1) else {
                anyhow::bail!("config get requires a key (`niu config list` shows them)")
            };
            let Some(row) = setting_row(key) else {
                anyhow::bail!("unknown config key '{key}' (`niu config list` shows the valid keys)")
            };
            println!("{}", row.render());
            Ok(())
        }
        Some("set") => {
            anyhow::bail!(
                "`niu config set` was removed in 1.5.0: niu no longer writes a config file.\n\
                 GNU-shaped settings: put `bind ...`, `set ...`, or `shopt ...` in ~/.niubashrc\n\
                 (or the readline variable/binding in $INPUTRC / ~/.inputrc).\n\
                 niu settings: export NIU_COMPLETION_STYLE, NIU_COMPLETION_INTERACTION,\n\
                 NIU_COMMAND_NOT_FOUND_HINT, or NIU_RC_POLICY in the environment or ~/.niubashrc.\n\
                 Migrating an old ~/.niubash/config.toml: run `niu config migrate`."
            )
        }
        Some("-h" | "--help" | "help") => {
            print_config_usage();
            Ok(())
        }
        Some("migrate") => run_config_migrate(),
        Some(unknown) => {
            anyhow::bail!("unknown config subcommand '{unknown}' (try: niu config help)")
        }
    }
}

/// `niu config migrate` — the one-time bridge from the retired
/// `~/.niubash/config.toml`. The runtime never reads that file; this verb
/// translates it, appends a marked rc block, and renames the old file.
fn run_config_migrate() -> anyhow::Result<()> {
    use niubash_runtime::config::{legacy_config_path, migrate_legacy_config};
    let Some(report) = migrate_legacy_config()? else {
        println!(
            "No legacy config.toml found at {} — nothing to migrate.",
            legacy_config_path().display()
        );
        return Ok(());
    };
    if report.lines.is_empty() {
        println!(
            "No translatable settings in {}; the file was renamed to {}.",
            report.legacy_path.display(),
            report
                .backup_path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "(unknown)".to_string())
        );
    } else {
        println!(
            "Migrated {} setting(s) from {} to {}:",
            report.lines.len(),
            report.legacy_path.display(),
            report.rc_path.display()
        );
        for line in &report.lines {
            println!("  {line}");
        }
        if let Some(backup) = &report.backup_path {
            println!("Old file renamed to {}.", backup.display());
        }
        if !report.rc_changed {
            println!("The rc block was already up to date; nothing was appended twice.");
        }
    }
    if !report.skipped.is_empty() {
        println!("Skipped {} unrecognized value(s):", report.skipped.len());
        for skipped in &report.skipped {
            println!("  {skipped}");
        }
    }
    println!();
    println!(
        "Start a new session (or `source {}`) to apply.",
        report.rc_path.display()
    );
    if report
        .lines
        .iter()
        .any(|line| line.contains("NIU_RC_POLICY"))
    {
        println!(
            "note: NIU_RC_POLICY is read from the environment at startup; the rc line \
             applies to sessions started from a shell that has it exported."
        );
    }
    Ok(())
}

fn print_config_usage() {
    use niubash_runtime::config::{
        COMPLETION_INTERACTION_KEY, COMPLETION_STYLE_KEY, EDITOR_MODE_KEY, KEYSEQ_TIMEOUT_KEY,
        RC_POLICY_KEY,
    };
    println!("Usage:  niu config <command>");
    println!();
    println!("Read-only view of effective settings. Since 1.5.0 niu has no");
    println!("~/.niubash/config.toml: GNU-shaped knobs come from rc `bind`/`set`/");
    println!("`shopt` or $INPUTRC/~/.inputrc, and niu-proprietary knobs come from");
    println!("NIU_* environment variables.");
    println!();
    println!("  list               Show every effective value and its source");
    println!("  get <key>          Print one effective value and its source");
    println!("  migrate            One-time: translate an old config.toml into");
    println!("                     rc lines, then rename the old file");
    println!();
    println!("Sources: env | inputrc | default.");
    println!();
    println!("Settings:");
    println!("  {COMPLETION_STYLE_KEY}       NIU_COMPLETION_STYLE (gnu|ide|column|list|inline)");
    println!("  {COMPLETION_INTERACTION_KEY} NIU_COMPLETION_INTERACTION (insert|cycle)");
    println!("  command-not-found-hint      NIU_COMMAND_NOT_FOUND_HINT (off|wpm)");
    println!("  {RC_POLICY_KEY}     NIU_RC_POLICY (primary-only|bashrc-fallback)");
    println!("  {EDITOR_MODE_KEY}           $INPUTRC/~/.inputrc `set editing-mode vi|emacs`");
    println!("  {KEYSEQ_TIMEOUT_KEY}        $INPUTRC/~/.inputrc `set keyseq-timeout <ms>`");
    println!();
    println!("Changing a value:");
    println!("  GNU-shaped: add `bind ...`, `set ...`, or `shopt ...` to ~/.niubashrc,");
    println!("              or a readline variable/binding to $INPUTRC / ~/.inputrc.");
    println!("  niu-shaped: export NIU_* in the environment or ~/.niubashrc.");
    println!("  Old file:   run `niu config migrate` (one time).");
}

fn print_plugin_mirror_usage() {
    println!("Usage:  niu plugin mirror <command>");
    println!();
    println!("Transport-layer git mirroring for plugin git fetches (the lockfile");
    println!("keeps canonical origins — the mirror only affects the network");
    println!("request). Configure any mirror of your choice; community mirror");
    println!("services are unsupported and may disappear. niu has no HTTP");
    println!("download transport (download retraction 2026-10-04): mirrors are");
    println!("git-only.");
    println!();
    println!("  list                    Show the active mirror and config path");
    println!("  set <mirror-url>        Route git fetches through an insteadOf");
    println!("                          mirror (url gets a trailing '/' if missing)");
    println!("  set none                Go back to direct connection");
    println!();
    println!("A plaintext http:// mirror is refused without --allow-plaintext (it");
    println!("ships every fetch unencrypted and unauthenticated — niubash#298).");
    println!();
    println!("Config file (edit directly for exact control):");
    println!("  {{");
    println!("    \"schema\": \"niubash:mirrors@0.1.0\",");
    println!("    \"active\": \"custom\",");
    println!("    \"github\": {{ \"git_instead_of\": \"https://your-git-mirror/\" }}");
    println!("  }}");
}

/// `niu plugin list [--json]` — sources, their assets, and activation
/// state (the first-class inventory of the external ecosystem).
fn run_plugin_list_command(args: &[String]) -> anyhow::Result<()> {
    let json = args.iter().any(|arg| arg == "--json");
    let overview = niubash_runtime::plugins::assets::asset_overview();
    if json {
        println!("{}", serde_json::to_string_pretty(&overview)?);
        return Ok(());
    }
    println!(
        "{}",
        niubash_runtime::text_style::bold("Niubash plugin ecosystem")
    );
    if overview.is_empty() {
        println!(
            "(no sources installed; browse with `niu plugin discover`, \
             install with `niu plugin add <id|owner/repo|url|path>`)"
        );
        return Ok(());
    }
    for report in overview {
        let status = &report.status;
        let marker = match status.state.as_str() {
            "ready" => niubash_runtime::text_style::green("ready"),
            _ => niubash_runtime::text_style::red("missing"),
        };
        println!(
            "  {} {:<15} {:<12} {}",
            marker,
            status.record.id,
            status.record.version,
            niubash_runtime::text_style::dim(&status.record.license)
        );
        if status.missing {
            println!(
                "     {}",
                niubash_runtime::text_style::yellow(&format!(
                    "tree missing — repair with `niu plugin restore {}`",
                    status.record.id
                ))
            );
            continue;
        }
        // Group assets by kind with the enabled marker.
        let mut lines: Vec<String> = Vec::new();
        for row in &report.assets {
            let mark = if row.enabled { "*" } else { " " };
            // §14.6.1 honest presentation: wild candidates carry their tag
            // (installer/test-like, script, fragment, bpkg script) right in
            // the listing — a tagged file is visible as such, never hidden.
            let tag = row
                .asset
                .tag
                .as_deref()
                .filter(|tag| !tag.is_empty())
                .map(|tag| format!(" [{tag}]"))
                .unwrap_or_default();
            lines.push(format!("{}{}{}", mark, row.asset.name, tag));
            if lines.len() >= 40 {
                break;
            }
        }
        // niubash#179 L05-3: a *gutted* tree (directory present, contents
        // emptied) still reads "ready" here — say so plainly.
        if lines.is_empty() {
            println!(
                "     {}",
                niubash_runtime::text_style::dim(&format!(
                    "no assets found in the tree — check the tree contents"
                ))
            );
        }
        if !lines.is_empty() {
            println!(
                "     {}",
                niubash_runtime::text_style::dim(&lines.join("  "))
            );
        }
        if !report.activated {
            println!(
                "     {}",
                niubash_runtime::text_style::dim(&format!(
                    "not wired into ~/.niubashrc — `niu plugin enable {}`",
                    status.record.id
                ))
            );
        }
    }
    println!(
        "{}",
        niubash_runtime::text_style::dim(
            "* = enabled · themes/plugins/aliases/completions are the manager's own assets"
        )
    );
    Ok(())
}

/// `niu plugin enable|disable <target>` — source id, asset name, or
/// `<source>/<asset>` qualified name.
fn run_plugin_enable_command(args: &[String], enable: bool) -> anyhow::Result<()> {
    // deep-audit A4-05: `-h`/`--help` is a help request, not an operand —
    // without this guard the verb answered "no source or asset named
    // '-h'", while `add -h` prints usage (the niubash#176 pattern).
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!(
            "Usage:  niu plugin {} <source>[/<asset>]\n\n{} all of a source's assets, or one asset with \
             <source>/<asset> (e.g. oh-my-bash/git.plugin.sh). The change lands in \
             ~/.niubash/plugins.json and the generated loader on the next `niu plugin sync`.",
            if enable { "enable" } else { "disable" },
            if enable { "Enable" } else { "Disable" }
        );
        return Ok(());
    }
    let Some(target) = args.first() else {
        anyhow::bail!(
            "plugin {} requires a source id, asset name, or <source>/<asset>",
            if enable { "enable" } else { "disable" }
        );
    };
    // Tools first (download-driver channel): their enable unit is a PATH
    // managed block; everything else is the asset layer.
    let outcome = if enable {
        niubash_runtime::plugins::recipes::enable(target)?
    } else {
        niubash_runtime::plugins::recipes::disable(target)?
    };
    println!(
        "{} {}",
        if enable {
            niubash_runtime::text_style::green("Enabled:")
        } else {
            niubash_runtime::text_style::green("Disabled:")
        },
        outcome.summary
    );
    println!(
        "  {} {}",
        niubash_runtime::text_style::dim("undo:"),
        outcome.undo
    );
    println!(
        "  {}",
        niubash_runtime::text_style::dim(
            "restart niu (or reload ~/.niubashrc) for the change to take effect"
        )
    );
    // niubash#359 transition note: the rc's legacy managed block keeps the
    // generated loader off until the user removes it (double-execution
    // guard) — say so once, read-only.
    if let Some(notice) = niubash_runtime::plugins::loader::migration_notice_if_needed() {
        println!("  {}", niubash_runtime::text_style::yellow(&notice));
    }
    Ok(())
}

/// `niu plugin migrate-rc` (niubash#359, design §4.1): the read-only
/// migration diagnostic. Scans the user rc for legacy managed blocks,
/// publishes the candidate loader generation from the current manifest,
/// and prints the removal guidance. `--diff` additionally writes the
/// suggested post-migration rc under `~/.niubash/candidates/`. The user rc
/// itself is NEVER modified — the removal is always the user's own edit.
/// `niu plugin migrate` — the one-time bridge from the pre-1.5.0 TOML
/// plugin data. The runtime never reads those files; this verb converts
/// every remaining TOML control face — the distros registry and imported
/// collection manifests, the plugin spec, the source registry, the
/// bootstrap-failure ledger, and the mirror config — to JSON and
/// renames the old files aside (never deletes them).
fn run_plugin_migrate_command(args: &[String]) -> anyhow::Result<()> {
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("usage: niu plugin migrate");
                println!();
                println!("  one-time: converts pre-1.5.0 TOML plugin data — the distro");
                println!("  registry (~/.niubash/distros/registry.toml) and every imported");
                println!("  niu-collection.toml, the plugin spec (~/.niubash/plugins.toml),");
                println!("  the source registry (~/.niubash/sources/registry.toml), the");
                println!(
                    "  bootstrap-failure ledger (~/.niubash/sources/bootstrap-failures.toml),"
                );
                println!("  and the mirror config (~/.niubash/mirrors.toml) — to their JSON");
                println!("  forms and renames the old files to");
                println!("  <name>.migrated-<timestamp>. Nothing reads the TOML forms");
                println!("  afterwards; safe to re-run (a second run is a no-op).");
                return Ok(());
            }
            unknown => anyhow::bail!("unknown plugin migrate option '{unknown}'"),
        }
    }
    use niubash_runtime::plugins::distros::migrate_legacy_distros;
    use niubash_runtime::plugins::mirrors::migrate_legacy_mirrors;
    use niubash_runtime::plugins::sources::migrate_legacy_source_registry;
    use niubash_runtime::plugins::spec::migrate_legacy_spec;
    use niubash_runtime::plugins::sync::migrate_legacy_bootstrap_failures;
    let distro_report = migrate_legacy_distros()?;
    let spec_report = migrate_legacy_spec()?;
    let source_report = migrate_legacy_source_registry()?;
    let bootstrap_report = migrate_legacy_bootstrap_failures()?;
    let mirror_report = migrate_legacy_mirrors()?;
    if distro_report.is_none()
        && spec_report.is_none()
        && source_report.is_none()
        && bootstrap_report.is_none()
        && mirror_report.is_none()
    {
        println!("No legacy TOML plugin data found — nothing to migrate.");
        return Ok(());
    }
    if let Some(report) = &distro_report {
        if !report.collections.is_empty() {
            println!(
                "Migrated {} imported collection(s) to JSON manifests:",
                report.collections.len()
            );
            for name in &report.collections {
                println!("  {name}");
            }
        }
        if let Some(backup) = &report.registry_backup {
            println!(
                "Distro registry converted to JSON; old file renamed to {}.",
                backup.display()
            );
        }
        for backup in &report.manifest_backups {
            println!("Old manifest renamed to {}.", backup.display());
        }
        if !report.skipped.is_empty() {
            println!(
                "Skipped {} legacy manifest(s) that could not be converted:",
                report.skipped.len()
            );
            for skipped in &report.skipped {
                println!("  {skipped}");
            }
            println!("Fix or remove those files by hand, then re-run `niu plugin migrate`.");
        }
    }
    if let Some(report) = &spec_report {
        if let Some(backup) = &report.backup {
            println!(
                "Plugin spec converted to JSON; old file renamed to {}.",
                backup.display()
            );
        }
        if !report.sources.is_empty() {
            println!(
                "Spec source(s) carried over from the legacy spec: {}",
                report.sources.join(", ")
            );
        }
        if !report.skipped.is_empty() {
            println!("Skipped the legacy plugin spec, which could not be converted:");
            for skipped in &report.skipped {
                println!("  {skipped}");
            }
            println!("Fix or remove that file by hand, then re-run `niu plugin migrate`.");
        }
    }
    if let Some(report) = &source_report {
        if !report.sources.is_empty() {
            println!(
                "Source record(s) carried over from the legacy registry: {}",
                report.sources.join(", ")
            );
        }
        if let Some(backup) = &report.registry_backup {
            println!(
                "Source registry converted to JSON; old file renamed to {}.",
                backup.display()
            );
        }
    }
    if let Some(report) = &bootstrap_report {
        if !report.carried.is_empty() {
            println!(
                "Bootstrap failure(s) carried over from the legacy ledger: {}",
                report.carried.join(", ")
            );
        }
        if let Some(backup) = &report.backup {
            println!(
                "Bootstrap-failure ledger converted to JSON; old file renamed to {}.",
                backup.display()
            );
        }
    }
    if let Some(report) = &mirror_report {
        if let Some(backup) = &report.backup {
            if report.kept_existing {
                println!(
                    "Existing mirrors.json kept; legacy mirror config renamed to {}.",
                    backup.display()
                );
            } else {
                println!(
                    "Mirror config converted to JSON; old file renamed to {}.",
                    backup.display()
                );
            }
        }
        if !report.skipped.is_empty() {
            println!("Skipped the legacy mirror config, which could not be converted:");
            for skipped in &report.skipped {
                println!("  {skipped}");
            }
            println!("Fix or remove that file by hand, then re-run `niu plugin migrate`.");
        }
    }
    Ok(())
}

fn run_plugin_migrate_rc_command(args: &[String]) -> anyhow::Result<()> {
    let mut want_candidate = false;
    for arg in args {
        match arg.as_str() {
            "--diff" => want_candidate = true,
            "-h" | "--help" => {
                println!("usage: niu plugin migrate-rc [--diff]");
                println!();
                println!("  read-only: scans ~/.niubashrc for legacy managed plugin blocks,");
                println!("  publishes the candidate loader generation from the current");
                println!("  manifest, and prints what to remove BY HAND. --diff also writes");
                println!("  the suggested post-migration rc to ~/.niubash/candidates/.");
                println!("  This command never modifies your rc.");
                return Ok(());
            }
            unknown => anyhow::bail!("unknown plugin migrate-rc option '{}'", unknown),
        }
    }
    let rc_path = niubash_runtime::plugins::assets::rc_file();
    println!(
        "{}",
        niubash_runtime::text_style::bold("niu plugin migrate-rc")
    );
    println!(
        "  {}",
        niubash_runtime::text_style::dim("read-only diagnostic — your rc is never written")
    );
    println!();
    let report = niubash_runtime::plugins::loader::migrate_rc(&rc_path, want_candidate)?;
    if report.loader_held_off() && report.blocks.is_empty() {
        // CR F2: the guard trips on lines the id-anchored scan does not
        // attribute — name them, never print "clean" over a held-off
        // loader.
        println!(
            "  {} the startup guard holds the loader OFF for these marker lines:",
            niubash_runtime::text_style::yellow("guard:")
        );
        for trip in &report.guard_trips {
            println!("    line {:>4}  {}", trip.line, trip.text);
        }
    } else if report.blocks.is_empty() {
        println!(
            "  {} no legacy managed blocks in {} ({} lines)",
            niubash_runtime::text_style::green("clean:"),
            rc_path.display(),
            report.rc_lines
        );
    } else {
        println!(
            "  {} legacy managed block(s) in {}:",
            niubash_runtime::text_style::yellow("found:"),
            rc_path.display()
        );
        for block in &report.blocks {
            let shape = if block.end_missing {
                "begin marker with NO end marker (malformed — still executes)"
            } else if block.exact {
                "exact managed markers"
            } else {
                "hand-edited (near) markers"
            };
            let ownership = if block.spec_declared {
                "declared — the loader generation carries its activation"
            } else {
                "NOT declared — declare it first (`niu plugin sync --adopt` or \
                 `niu plugin add`), or removing the block deactivates it"
            };
            println!(
                "    lines {:>4}-{:>4}  source '{}' ({}; {})",
                block.start_line, block.end_line, block.id, shape, ownership
            );
        }
    }
    println!();
    if report.loader_published {
        println!(
            "  {} loader generation published: {}",
            niubash_runtime::text_style::green("loader:"),
            niubash_runtime::plugins::loader::loader_path().display()
        );
    } else {
        println!(
            "  {} loader generation already current: {}",
            niubash_runtime::text_style::green("loader:"),
            niubash_runtime::plugins::loader::loader_path().display()
        );
    }
    if report.loader_ids.is_empty() {
        println!("    (no sources declared — the loader is empty)");
    } else {
        println!("    sections: {}", report.loader_ids.join(", "));
    }
    if let Some(candidate) = &report.candidate_rc_path {
        println!();
        println!(
            "  {} suggested post-migration rc (review, then apply BY HAND):",
            niubash_runtime::text_style::cyan("diff:")
        );
        println!("    {}", candidate.display());
    }
    if !report.blocks.is_empty() || report.loader_held_off() {
        println!();
        println!("  next steps — niu never edits your rc, the removal is yours:");
        println!(
            "    1. delete the marked line ranges above from {} by hand",
            rc_path.display()
        );
        println!("       (or review {} and copy it over yourself)", {
            report
                .candidate_rc_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "the ranges".to_string())
        });
        println!("    2. restart niu — the generated loader takes over automatically");
    }
    Ok(())
}

/// `niu plugin restore [id]` — lockfile repair (lazy.nvim `:Lazy restore`):
/// rebuild every (or one) source tree exactly as pinned in the registry.
fn run_plugin_restore_command(args: &[String]) -> anyhow::Result<()> {
    if let Some(id) = args.first() {
        let outcome = niubash_runtime::plugins::sources::restore_source(id)?;
        println!(
            "{} source '{}': {}",
            niubash_runtime::text_style::green("Restored"),
            outcome.id,
            niubash_runtime::text_style::dim(&outcome.detail)
        );
        return Ok(());
    }
    let records = niubash_runtime::plugins::sources::read_source_registry();
    if records.is_empty() {
        println!("(no sources installed)");
        return Ok(());
    }
    for record in records {
        match niubash_runtime::plugins::sources::restore_source(&record.id) {
            Ok(outcome) => println!(
                "  {} {} ({})",
                niubash_runtime::text_style::green("restored"),
                outcome.id,
                niubash_runtime::text_style::dim(&outcome.detail)
            ),
            Err(err) => println!(
                "  {} {} ({})",
                niubash_runtime::text_style::yellow("skipped"),
                record.id,
                niubash_runtime::text_style::dim(&err.to_string())
            ),
        }
    }
    Ok(())
}

/// `niu plugin sync` — reconcile the declarative spec with the machine
/// (§14.6.3; lazy.nvim `:Lazy sync`): install declared-but-missing sources,
/// materialize the generated loader from the spec idempotently (the user
/// rc is never written, niubash#359), and suggest cleanup for installed
/// sources the spec no longer declares (`--prune` is the explicit confirm).
/// `--timeout <seconds>` (`niu plugin sync` / `niu plugin add`, niubash#293):
/// the per-source fetch budget override for this run. Parsed from either
/// `--timeout 90` or `--timeout=90`; zero and non-numeric values are refused.
fn parse_timeout_seconds(raw: &str) -> anyhow::Result<std::time::Duration> {
    let value = raw.trim();
    let secs: u64 = value
        .parse()
        .map_err(|_| anyhow::anyhow!("--timeout expects whole seconds (got '{value}')"))?;
    if secs == 0 {
        anyhow::bail!("--timeout must be at least 1 second");
    }
    Ok(std::time::Duration::from_secs(secs))
}

/// `--bootstrap` is a silent compatibility no-op for existing rc files
/// (niubash#359): the legacy rc startup line must succeed silently with
/// zero side effects — no network, install, directory creation, registry
/// read or repair, adoption, or loader generation. It is therefore the
/// EARLIEST branch of this verb: the flag is scanned for before any
/// other argument is validated, so no mixture of management flags (or
/// even a malformed one) can route the legacy invocation back into the
/// mutating sync path or turn it into an error at every shell launch.
fn run_plugin_sync_command(args: &[String]) -> anyhow::Result<()> {
    if args.iter().any(|arg| arg == "--bootstrap") {
        return Ok(());
    }
    let mut prune = false;
    let mut adopt = false;
    let mut timeout: Option<std::time::Duration> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--prune" => prune = true,
            "--adopt" => adopt = true,
            "--timeout" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--timeout requires a value (seconds)"))?;
                timeout = Some(parse_timeout_seconds(value)?);
            }
            unknown => {
                if let Some(value) = unknown.strip_prefix("--timeout=") {
                    timeout = Some(parse_timeout_seconds(value)?);
                } else {
                    anyhow::bail!("unknown plugin sync option '{}'", unknown);
                }
            }
        }
    }
    let report =
        niubash_runtime::plugins::sync::sync_spec(niubash_runtime::plugins::sync::SyncOptions {
            prune,
            adopt,
            checksum_pin: None,
            timeout,
        })?;
    // niubash#196/#359: a hand-written theme variable outside the managed
    // blocks is not the supported channel — the theme belongs in the spec.
    // Since the read-only redesign sync writes NO rc at all, the
    // hand-written line is no longer overwritten: it now simply runs AFTER
    // the generated loader, so it wins at startup. Say which channel is
    // supported and what the hand line does, and let the user choose.
    let stray = niubash_runtime::plugins::assets::stray_theme_assignment_lines();
    if !stray.is_empty() {
        eprintln!(
            "niu plugin sync: found hand-written theme assignment(s) outside the managed \
             blocks: {}. The supported channel is {} as `\"theme\": \"...\"` on the source \
             entry; your hand-written line runs after the generated plugin loader, so it \
             wins at startup — keep it only if you intend that override.",
            stray.join("; "),
            niubash_runtime::plugins::spec::spec_path().display()
        );
    }
    if !report.spec_present {
        // Imperative mode (no spec): the 1.3.0 dead end printed an advice
        // line its own verb could not fulfill. List what is installed and
        // the exact migration one-liner, plus the hand-write alternative.
        println!(
            "(no spec at {} — imperative mode)",
            niubash_runtime::plugins::spec::spec_path().display()
        );
        for id in &report.undeclared {
            println!("  {id}  (installed; undeclared)");
        }
        if !report.undeclared.is_empty() {
            println!("declare everything installed in one move (snapshots the live selection):");
            println!("  niu plugin sync --adopt");
            println!("or hand-write the spec, then sync:");
            println!(
                "  {}",
                niubash_runtime::text_style::dim(&format!(
                    "{{\n  \"schema\": \"{}\",\n  \"sources\": [\n    {{ \"target\": \"oh-my-bash\", \"enable\": [\"git\", \"npm\"], \"theme\": \"agnoster\" }}\n  ]\n}}",
                    niubash_runtime::plugins::spec::PLUGIN_SPEC_SCHEMA
                ))
            );
            println!(
                "  {}",
                niubash_runtime::text_style::dim(
                    "a single source can also be declared with `niu plugin add <target>`"
                )
            );
        }
        return Ok(());
    }
    for id in &report.adopted {
        println!(
            "{} {} {}",
            niubash_runtime::text_style::green("declared"),
            id,
            niubash_runtime::text_style::dim("(installed; adopted into the spec)")
        );
    }
    if !report.adopted.is_empty() {
        println!(
            "{}",
            niubash_runtime::text_style::dim(&format!(
                "adopted {} source(s) into {} — a plain `niu plugin sync` is now a no-op",
                report.adopted.len(),
                niubash_runtime::plugins::spec::spec_path().display()
            ))
        );
    }
    if report.rows.is_empty() && report.undeclared.is_empty() && report.adopted.is_empty() {
        println!("(spec declares nothing — every source listed is undeclared)");
        return Ok(());
    }
    print_sync_rows(&report.rows);
    print_undeclared_hints(&report);
    // niubash#809 F6: a sync whose rows carry failures must exit non-zero —
    // `add` already bailed on its failed row (wt83 #174); a silent rc 0
    // swallows the failure for scripted callers. One exception, the
    // pre-existing prune contract: a `--prune` pass that REMOVED the
    // failing source's declaration remediated the failure in the same
    // verb (the stranded-declaration cleanup), so the end state is clean
    // and the exit is success.
    let remediated: Vec<&str> = report
        .rows
        .iter()
        .filter(|row| row.action == "removed")
        .map(|row| row.id.as_str())
        .collect();
    let failed: Vec<&str> = report
        .rows
        .iter()
        .filter(|row| row.action == "failed" && !remediated.contains(&row.id.as_str()))
        .map(|row| row.id.as_str())
        .collect();
    if !failed.is_empty() {
        anyhow::bail!(
            "sync failed for {} — see the failed rows above; nothing else was \
             changed by those sources",
            failed.join(", ")
        );
    }
    if report.clean {
        println!(
            "{}",
            niubash_runtime::text_style::dim("spec and machine are in sync")
        );
    }
    // niubash#359 transition note: a legacy managed block in the user rc
    // keeps the generated loader off until the user removes it.
    if let Some(notice) = niubash_runtime::plugins::loader::migration_notice_if_needed() {
        println!("  {}", niubash_runtime::text_style::yellow(&notice));
    }
    Ok(())
}

/// `niu plugin clean` — remove staging leftovers and report orphaned trees;
/// `--orphans` is the explicit confirm that deletes them (vim-plug
/// `:PlugClean`, niubash#299: orphans are listed, never silently removed).
fn run_plugin_clean_command(args: &[String]) -> anyhow::Result<()> {
    let mut delete_orphans = false;
    for arg in args {
        match arg.as_str() {
            "--orphans" => delete_orphans = true,
            unknown => anyhow::bail!("unknown plugin clean option '{unknown}'"),
        }
    }
    let outcomes = niubash_runtime::plugins::sources::clean_sources(delete_orphans);
    if outcomes.is_empty() {
        println!("nothing to clean");
        return Ok(());
    }
    let mut orphans = 0usize;
    for outcome in &outcomes {
        let marker = match outcome.outcome.as_str() {
            "removed" => niubash_runtime::text_style::green("removed"),
            "orphan" => {
                orphans += 1;
                niubash_runtime::text_style::yellow("orphan")
            }
            _ => niubash_runtime::text_style::red("failed"),
        };
        println!("  {marker} {:<25} {}", outcome.id, outcome.detail);
    }
    if orphans > 0 && !delete_orphans {
        println!(
            "{}",
            niubash_runtime::text_style::yellow(&format!(
                "{orphans} orphaned director{} found — review the list above, then run \
                 `niu plugin clean --orphans` to delete",
                if orphans == 1 { "y" } else { "ies" }
            ))
        );
    }
    Ok(())
}

/// Normalize a local path target into a cwd-independent absolute form
/// (niubash#176): the spec is reconciled from any directory later, so a
/// relative spelling (`./omb`, a bare dir name in the cwd) is stored as a
/// lexically normalized absolute path instead of raw. `std::fs::canonicalize`
/// is avoided on purpose — on Windows it emits `\\?\`-prefixed paths that
/// would leak into the spec and every comparison against it.
fn stable_local_target(target: &str) -> String {
    let path = std::path::Path::new(target);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => return target.to_string(),
        }
    };
    let mut normalized = std::path::PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => {
                normalized.push(other.as_os_str());
            }
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

fn print_plugin_add_usage() {
    println!("Usage:  niu plugin add <id|owner/repo|url|path> [options]");
    println!();
    println!("Declare a source in the spec (~/.niubash/plugins.json) and install it");
    println!("(fetch only; activation is a separate `niu plugin enable` step).");
    println!();
    println!("Target forms:");
    println!("  <id>                    A curated catalog id (oh-my-bash, bash-it,");
    println!("                          bash-completion) — resolves to the official origin");
    println!("  <owner/repo>            GitHub shorthand — expands to");
    println!("                          https://github.com/<owner/repo>.git");
    println!("  <url>                   A git url (https://, git@, or");
    println!("                          file:///<path> — file:// clones via git)");
    println!("  <path>                  A local directory (snapshot-copied in) or a");
    println!("                          single .sh/.bash file (its own one-file source");
    println!("                          tree); the copy is registered as-is —");
    println!("                          niubash#300, the bare-path form is first-class");
    println!();
    println!("Options:");
    println!("  --id <name>            Pin the source id (else derived/bound at sync)");
    println!("  --ref <ref>            Fetch this ref (first fetch only)");
    println!("  --checksum <sha256>    Refuse the fetch on a tree-checksum mismatch");
    println!("  --path <dir>           Pin the origin to a local directory");
    println!("  --url <git-url>        Pin the origin to a git url");
    println!("  --timeout <seconds>    Fetch budget for this add (default 120s; the");
    println!("                         clone is killed at the budget, the spec");
    println!("                         declaration rolls back, nothing hangs)");
    println!();
    println!("After adding:");
    println!("  niu plugin enable <target> Pick assets (or the whole source)");
    println!("  niu plugin sync --prune    Remove a stranded declaration");
}

fn print_plugin_usage() {
    println!("Usage:  niu plugin <command>");
    println!();
    println!("External plugin ecosystem, first-class: any sourceable bash — the");
    println!("known managers (oh-my-bash, bash-it, bash-completion, bpkg trees)");
    println!("and arbitrary wild plugins (single files, gist-style .bash, any");
    println!("repo). The declarative spec ~/.niubash/plugins.json is the source");
    println!("of truth; these verbs are sugar over it plus `niu plugin sync`.");
    println!("Sources install as-is; activation is an explicit enable step.");
    println!();
    println!("Commands:");
    println!("  add <id|owner/repo|url|path> [--id <name>] [--ref <ref>]");
    println!("                           [--checksum <sha256>] [--path <dir>]");
    println!("                           [--url <git-url>]");
    println!("                           Declare + install a source (catalog id,");
    println!("                           GitHub shorthand, git url — file:// works,");
    println!("                           or a local dir / .sh file copied in as a");
    println!("                           snapshot; the entry lands in the");
    println!("                           spec; recipe ids route through their driver)");
    println!("  list [--json]            Sources, their assets, activation state");
    println!("  enable <target>          Activate a source or asset (wild sources");
    println!("                           pick files: <id>/<file>.bash)");
    println!("  disable <target>         Deactivate a source or asset");
    println!("  sync [--prune] [--adopt] [--timeout <seconds>]");
    println!("                           Reconcile the spec: install declared,");
    println!("                           materialize rc blocks, suggest cleanup");
    println!("                           (--prune removes undeclared sources;");
    println!("                           --adopt declares installed sources into");
    println!("                           the spec, snapshotting the live state)");
    println!("  sync --bootstrap         Silent compatibility no-op; no installs,");
    println!("                           syncs, or rc writes (legacy rc lines)");
    println!("  update [<id>]            Update source(s) to the ref tip (no id =");
    println!("                           all); the lockfile pin moves");
    println!("  restore [<id>]           Rebuild tree(s) from the lockfile pin");
    println!("  rollback <id>            Restore the previous source state");
    println!("  clean [--orphans]        Remove staging leftovers; list orphan dirs");
    println!("                           (--orphans deletes them, niubash#299)");
    println!("  discover [--verbose]     Dry ecosystem overview (read-only)");
    println!("  migrate-rc [--diff]      Read-only diagnostic: scan the rc for legacy");
    println!("                           `# >>> niu source` managed blocks that keep");
    println!("                           the loader off; never edits the rc");
    println!("  migrate                  One-time conversion of pre-1.5.0 TOML plugin");
    println!("                           data (distros, spec, source registry)");
    println!("                           to JSON; old files renamed aside");
    println!("  ui                       Menu UI (sections by state, same verbs)");
    println!();
    println!("  recipe <command>         Recipe index: list [--category <c>]");
    println!("                           [--json], show <id>, add <id>");
    println!("  distro <command>         Collections: list, import <repo|path>,");
    println!("                           remove <name>, apply <name>");
    println!("  mirror <command>         Git fetch mirroring: list,");
    println!("                           set <url|none> (insteadOf, git-only)");
    println!();
    println!("  source <command>         Full source protocol (add/remove/update/");
    println!("                           rollback/list)");
    println!();
    println!("Spec (single source of truth, edit it directly):");
    println!("  {{ \"sources\": [ {{");
    println!("    \"target\": \"oh-my-bash\",    # catalog id | owner/repo | url | path");
    println!("    \"id\": \"bash-preexec\",      # optional (wild sources: bound at first sync)");
    println!("    \"kind\": \"bpkg\",            # optional adapter pin (adopted bpkg trees)");
    println!("    \"ref\": \"v1.2\",             # optional (first fetch only)");
    println!("    \"enable\": [\"git\", \"npm\"],  # manager-native selection");
    println!("    \"theme\": \"agnoster\"         # optional (OSH_THEME/…; absent = unmanaged)");
    println!("  }} ] }}");
    println!();
    println!("Examples:");
    println!("  niu plugin add oh-my-bash        # catalog shorthand");
    println!("  niu plugin add rcaloras/bash-preexec   # wild GitHub plugin");
    println!("  niu plugin enable bash-preexec/bash-preexec.sh   # pick the file");
    println!("  niu plugin add bpkg --path <dir> # adopt a bpkg-installed tree");
    println!("  niu plugin sync                  # reconcile spec <-> machine");
    println!("  niu plugin sync --adopt          # declare installed sources into");
    println!("                           # the spec (imperative -> declarative;");
    println!("                           # snapshots the live enable/theme)");
    println!("  niu plugin sync --bootstrap      # legacy rc compatibility no-op");
}

/// Parse `--rc-policy <value>` / `--rc-policy=<value>` from `niu setup`
/// arguments (niubash#359). Returns `Ok(None)` when the flag is absent. A
/// bare `--rc-policy` with no value is a usage error.
fn setup_rc_policy_arg(args: &[String]) -> anyhow::Result<Option<String>> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--rc-policy" {
            return match iter.next() {
                Some(value) => Ok(Some(value.clone())),
                None => {
                    anyhow::bail!("--rc-policy requires a value: primary-only or bashrc-fallback")
                }
            };
        }
        if let Some(value) = arg.strip_prefix("--rc-policy=") {
            return Ok(Some(value.to_string()));
        }
    }
    Ok(None)
}

/// `niu setup --rc-policy <primary-only|bashrc-fallback>` (niubash#359):
/// the policy is read from `NIU_RC_POLICY` at startup. The command never
/// edits `~/.niubashrc` — the rc is user-owned shell code, so the pick is
/// printed as an export line for the user to apply by hand (in the rc or
/// in the terminal environment). Creating a primary rc to hold the line
/// would also suppress the very fallback being selected, so no file is
/// created either. A marked policy block left in the rc by an earlier
/// release is reported and left byte-identical, never removed.
fn run_setup_rc_policy(args: &[String], value: &str) -> anyhow::Result<()> {
    use niubash_runtime::config::{advise_rc_policy, RcPolicy, RcPolicyAdvice};
    let Some(policy) = RcPolicy::parse(value) else {
        anyhow::bail!("unknown rc policy '{value}' — valid values: primary-only, bashrc-fallback");
    };
    // `--rc-policy` names a policy, it is not a wizard run: refuse to
    // silently drop a co-present `--preset` or `--git-credential-helper`.
    if setup_preset_arg(args).is_some() {
        anyhow::bail!("--rc-policy and --preset are separate runs: pick one");
    }
    if setup_git_credential_helper_arg(args) {
        anyhow::bail!("--rc-policy and --git-credential-helper are separate runs: pick one");
    }
    match advise_rc_policy(policy) {
        RcPolicyAdvice::Instruction(line) => {
            println!("NIU_RC_POLICY = {}", policy.as_str());
            println!("  niu never edits ~/.niubashrc (niubash#359) — apply the pick yourself:");
            println!("  add this line to ~/.niubashrc, or export it in your terminal");
            println!("  environment (or Windows user environment / shell profile):");
            println!("    {line}");
            println!("  the variable is read at startup; a new session picks it up.");
        }
        RcPolicyAdvice::StaleBlock { path, replace_with } => {
            println!("NIU_RC_POLICY = {}", policy.as_str());
            println!(
                "  An earlier niu release persisted a pick as a marked block in {};",
                path.display()
            );
            println!("  it was left untouched — niu no longer edits your rc (niubash#359).");
            match replace_with {
                Some(line) => {
                    println!("  To make this pick yours, replace those marked lines with:");
                    println!("    {line}");
                }
                None => {
                    println!("  To revoke the pick, delete those marked lines by hand.");
                }
            }
        }
        RcPolicyAdvice::Default => {
            println!("NIU_RC_POLICY = primary-only (the built-in default)");
            println!("  ~/.niubashrc is the only personal rc; ~/.bashrc is never considered.");
            println!("  Nothing to persist: the default needs no export line.");
        }
    }
    match policy {
        RcPolicy::PrimaryOnly => {}
        RcPolicy::BashrcFallback => {
            println!("  only while ~/.niubashrc is genuinely absent, ~/.bashrc fills the slot.");
            println!("  WARNING: a .bashrc is arbitrary shell code — sourcing it executes");
            println!("  it in this shell. niu cannot review or sandbox it, and did not read it.");
        }
    }
    Ok(())
}

/// Parse `--preset <name>` / `--preset=<name>` from `niu setup` arguments.
/// Unknown flags are ignored so the interactive wizard keeps working.
fn setup_preset_arg(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--preset" {
            return iter.next().cloned();
        }
        if let Some(name) = arg.strip_prefix("--preset=") {
            return Some(name.to_string());
        }
    }
    None
}

/// Parse `--git-credential-helper` from `niu setup` arguments (Scheme A).
fn setup_git_credential_helper_arg(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--git-credential-helper")
}

/// Plain-text usage for `niu setup` (niubash#195): `--help` must render
/// readably everywhere — pipes, redirects, and CI logs included — so it
/// never emits the ANSI logo art, on a tty or off one.
fn show_setup_usage() {
    println!(
        "niu {} — run the interactive setup wizard",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("Usage:");
    println!("  niu setup                       Re-run the interactive setup wizard");
    println!("  niu setup --preset <name>       Apply a preset non-interactively");
    println!("                                  (e.g. recommended, minimal)");
    println!("  niu setup --git-credential-helper");
    println!("                                  Opt in to global git credential.helper");
    println!("                                  wiring for standalone niu-git (Windows;");
    println!("                                  skips if already configured)");
    println!("  niu setup --rc-policy <policy>  Print the NIU_RC_POLICY export line for a policy");
    println!("                                  without running the wizard: primary-only");
    println!("                                  (default) | bashrc-fallback — ~/.bashrc");
    println!("                                  fills the slot only while ~/.niubashrc");
    println!("                                  is absent. If no rc exists, the export");
    println!("                                  line is printed instead (creating one");
    println!("                                  would suppress the fallback).");
    println!("  niu setup --help                Show this help (plain text)");
    println!();
    println!("The wizard creates ~/.niubashrc only when it is missing (create-only:");
    println!("an existing rc is never modified — a proposed configuration is parked");
    println!("in ~/.niubash/candidates/ instead) and writes the plugin spec");
    println!("(~/.niubash/plugins.json).");
}

fn print_associate_usage() {
    println!("Usage:  niu associate [options]");
    println!();
    println!("Manage Windows file associations for .sh and .bash (never modifies");
    println!("Explorer UserChoice). Default scope is the invoking user");
    println!("(HKCU\\Software\\Classes); --scope machine writes HKLM\\Software\\Classes");
    println!("of a per-machine installation from an elevated shell:");
    println!();
    println!("  niu associate                Add Niubash to Open-with for .sh and .bash");
    println!("  niu associate --set-default  Also set Niubash as .sh default if unset");
    println!("  niu associate --remove       Remove associations owned by this install");
    println!("  niu associate --status       Show .sh/.bash association status, both scopes");
    println!("  niu associate --scope user|machine");
    println!("                               Select the scope (default: user; no short form)");
    println!("  niu associate --quiet        Suppress non-error output");
    println!("  niu associate --help         Show this help");
}

fn print_path_usage() {
    println!("Usage:  niu path [options]");
    println!();
    println!("Opt-in external visibility for your per-user layer (niubash#1144 §4.3).");
    println!("Inside niu, your commands shadow machine commands via session PATH");
    println!("injection; these options only affect external shells:");
    println!();
    println!("  niu path --add-user-bin      Append %LOCALAPPDATA%\\Niubash\\root\\bin");
    println!("                               to your HKCU\\Environment\\Path");
    println!("  niu path --remove-user-bin   Remove that entry again");
}

fn run_path_command(args: &[String]) -> anyhow::Result<()> {
    let mut add = false;
    let mut remove = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                print_path_usage();
                return Ok(());
            }
            "--add-user-bin" => add = true,
            "--remove-user-bin" => remove = true,
            unknown => anyhow::bail!("unknown path option '{unknown}'"),
        }
    }
    if add == remove {
        anyhow::bail!("specify exactly one of --add-user-bin or --remove-user-bin");
    }
    if add {
        let bin = niubash_runtime::dual_layer::add_user_bin_to_user_path()?;
        println!(
            "Added {} to your user PATH (HKCU\\Environment\\Path)",
            bin.display()
        );
    } else {
        let bin = niubash_runtime::dual_layer::remove_user_bin_from_user_path()?;
        println!(
            "Removed {} from your user PATH (HKCU\\Environment\\Path)",
            bin.display()
        );
    }
    Ok(())
}

fn run_associate_command(args: &[String]) -> anyhow::Result<()> {
    use niubash_runtime::associate::AssociationScope;
    let mut set_default = false;
    let mut remove = false;
    let mut status = false;
    let mut quiet = false;
    let mut scope = AssociationScope::User;

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_associate_usage();
                return Ok(());
            }
            "--set-default" => set_default = true,
            "--remove" | "--uninstall" => remove = true,
            "--status" => status = true,
            "--quiet" => quiet = true,
            "--scope" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--scope requires user|machine"))?;
                scope = match value.as_str() {
                    "user" => AssociationScope::User,
                    "machine" => AssociationScope::Machine,
                    other => anyhow::bail!("unknown associate scope '{other}'"),
                };
            }
            unknown => anyhow::bail!("unknown associate option '{unknown}'"),
        }
    }

    if (remove && (set_default || status)) || (status && set_default) {
        anyhow::bail!("--set-default, --remove, and --status are mutually exclusive");
    }

    if status {
        // §8.4: both scopes, and which one currently wins (HKCU over HKLM).
        let user = niubash_runtime::associate::status_current_exe_scoped(AssociationScope::User)?;
        let machine =
            niubash_runtime::associate::status_current_exe_scoped(AssociationScope::Machine)?;
        println!("[user scope — HKCU\\Software\\Classes]");
        println!("{}", user.render());
        println!("[machine scope — HKLM\\Software\\Classes]");
        println!("{}", machine.render());
        // The winning scope is decided by registration PRESENCE: an
        // HKCU ProgID overrides the HKLM one for this user even when a
        // different install owns it. Ownership is reported separately
        // so the two are never conflated.
        let (winner, winner_status) = if user.registered_install_root.is_some() {
            ("user", &user)
        } else if machine.registered_install_root.is_some() {
            ("machine", &machine)
        } else {
            ("none", &user)
        };
        if winner == "none" {
            println!("effective for you       : no scope registered");
        } else if winner_status.this_install_registered {
            println!("effective for you       : {winner} scope wins (this install)");
        } else {
            println!(
                "effective for you       : {winner} scope wins (another install: {})",
                winner_status
                    .registered_install_root
                    .as_deref()
                    .unwrap_or("unknown")
            );
        }
        return Ok(());
    }

    if remove {
        let outcome = niubash_runtime::associate::remove_current_exe_scoped(scope)?;
        if !quiet {
            match outcome {
                niubash_runtime::associate::AssociationRemoveOutcome::Removed { install_root } => {
                    println!(
                        "Removed Niubash file associations for {install_root} ({} scope)",
                        scope.label()
                    );
                }
                niubash_runtime::associate::AssociationRemoveOutcome::NotRegistered => {
                    println!("No Niubash file association was registered.");
                }
                niubash_runtime::associate::AssociationRemoveOutcome::OwnedByOther {
                    owner_root,
                } => {
                    println!(
                        "Skipped removal: Niubash.Script is owned by another install ({owner_root})"
                    );
                }
            }
        }
        return Ok(());
    }

    let summary = niubash_runtime::associate::register_current_exe_scoped(scope, set_default)?;
    if !quiet {
        println!(
            "Registered {} for .sh and .bash (InstallRoot = {})",
            niubash_runtime::associate::NIUBASH_PROG_ID,
            summary.install_root
        );
        if set_default {
            let overriding_user_choice = summary
                .sh_user_choice
                .as_deref()
                .filter(|uc| *uc != niubash_runtime::associate::NIUBASH_PROG_ID);
            if summary.sh_default_set {
                if let Some(uc) = overriding_user_choice {
                    println!(
                        "Set Classes\\.sh default ProgID to {}, but Explorer UserChoice is '{uc}' (read-only) and still takes precedence; change it in Windows Settings -> Default apps.",
                        niubash_runtime::associate::NIUBASH_PROG_ID
                    );
                } else {
                    println!(
                        "Set .sh default ProgID to {}",
                        niubash_runtime::associate::NIUBASH_PROG_ID
                    );
                }
            } else if let Some(existing) = summary.sh_existing_default {
                if let Some(uc) = overriding_user_choice {
                    println!(
                        "Preserved existing .sh default ProgID: {existing} (Explorer UserChoice: {uc}, read-only)"
                    );
                } else {
                    println!("Preserved existing .sh default ProgID: {existing}");
                }
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn install_windows_terminal_profile(rest: &[String]) -> anyhow::Result<()> {
    use niubash_runtime::windows_terminal::FragmentScope;
    let mut set_default = false;
    let mut quiet = false;
    let mut scope: Option<FragmentScope> = None;

    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--set-default" => set_default = true,
            "--quiet" => quiet = true,
            "--scope" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--scope requires user|machine"))?;
                scope = Some(match value.as_str() {
                    "user" => FragmentScope::User,
                    "machine" => FragmentScope::Machine,
                    other => anyhow::bail!("unknown --install-wt-profile scope '{other}'"),
                });
            }
            unknown => anyhow::bail!("unknown --install-wt-profile option '{}'", unknown),
        }
    }

    // niubash#1144 §7.2: the profile is a fragment now, never a
    // settings.json upsert. Default scope follows the install mode.
    let commandline = std::env::current_exe()?;
    let scope = scope.unwrap_or_else(|| {
        let install_root = commandline.parent().unwrap_or(&commandline);
        if niubash_runtime::install_scope::InstallScope::of(install_root)
            == niubash_runtime::install_scope::InstallScope::AllUsers
        {
            FragmentScope::Machine
        } else {
            FragmentScope::User
        }
    });
    let icon = shortcut_icon_path(&commandline);
    let fragment = niubash_runtime::windows_terminal::install_niubash_fragment(
        &commandline,
        icon.as_deref(),
        scope,
    )?;
    if set_default {
        // The only remaining settings.json write: the current user's
        // defaultProfile.
        niubash_runtime::windows_terminal::set_default_niubash_profile()?;
    }

    if !quiet {
        println!("Wrote Windows Terminal fragment: {}", fragment.display());
    }

    Ok(())
}

/// Windows Terminal profile management is Windows-only; fail explicitly
/// instead of silently succeeding on Unix.
#[cfg(not(windows))]
fn install_windows_terminal_profile(_rest: &[String]) -> anyhow::Result<()> {
    anyhow::bail!("--install-wt-profile is only supported on Windows")
}

/// niubash#1144 §7.1 (D3): `--install-wt-shortcuts` is a deprecated
/// no-op for two minor versions — shortcuts are single-form now and are
/// owned by the installer; this flag touches nothing, prints a one-line
/// deprecation notice (unless `--quiet`), and exits 0.
fn install_windows_terminal_shortcuts(rest: &[String]) -> anyhow::Result<()> {
    if !rest.iter().any(|arg| arg == "--quiet") {
        println!(
            "niu: --install-wt-shortcuts is deprecated; shortcuts are installed in a single form by the installer and are no longer rewritten"
        );
    }
    Ok(())
}

/// The icon a generated shortcut shows. A `.lnk` icon can only reference
/// `.ico` / exe resources (the WT profile's PNG list does not apply here),
/// so prefer the bundled ico and fall back to the niu.exe embedded icon —
/// the WT-form link must still wear the Niubash icon, not the WT one.
#[cfg(windows)]
fn shortcut_icon_path(commandline: &std::path::Path) -> Option<PathBuf> {
    let app_dir = commandline.parent()?;
    [
        app_dir.join("assets").join("niubash-icon.ico"),
        app_dir.join("niubash-icon.ico"),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .or_else(|| Some(commandline.to_path_buf()))
}

fn print_completion_probe(rest: &[String]) -> anyhow::Result<()> {
    let Some(line) = rest.first() else {
        anyhow::bail!("--completion-probe requires an input line");
    };
    let cursor_pos = if let Some(raw) = rest.get(1) {
        raw.parse::<usize>()
            .map_err(|_| anyhow::anyhow!("invalid cursor position '{}'", raw))?
    } else {
        line.len()
    };
    let mut shell = niubash_runtime::Shell::new()?;
    // Issue #307: the probe is the agent-facing completion surface, so it
    // sources NIU_ENV first (bash-compatible BASH_ENV fallback; NIU_ENV wins —
    // the same precedence `-c` applies through `source_non_interactive_env`).
    // `complete` compspecs and NIU_COMPDEFS declarations from an agent init
    // file must be visible to the probe; sourced before the interactive rc so
    // the rc stays the more specific override. The probe is a synthetic
    // surface niu spawns itself under its own name (never a login shell), so
    // a startup-file exit-jump has no invocation to terminate here.
    let _ = shell.source_non_interactive_env();
    let _ = shell.run_startup_rc();
    // The library probe surface carries the whole REPL-mirroring
    // sequence itself (niubash#831): it (re)loads the rc-declared
    // completion functions (NIU_COMPDEFS) after both startup files
    // so declarations in NIU_ENV / BASH_ENV land in the registry,
    // syncs the completer state even on a one-shot shell, and drives
    // the completer through one completion attempt (GAP-7,
    // niubash#863) — candidate generation re-enters the engine
    // through the guard (compdef hooks run shell functions), exactly
    // as at a live Tab.
    for value in shell.completion_probe(line, cursor_pos.min(line.len())) {
        println!("{value}");
    }
    Ok(())
}

fn print_version() {
    // niubash#140: println! panics when stdout is a pipe the reader already
    // closed (os error 232), so `niu --version | true` aborted the launcher.
    // Write through an explicit handle and swallow the error, matching the
    // engine-side #125 policy (is_broken_pipe_error below).
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(
        out,
        "Niubash {} \u{2014} bash-compatible shell for Windows, Linux, macOS, and Android",
        env!("CARGO_PKG_VERSION")
    );
    let _ = writeln!(out, "  rubash   {}", rubash_revision_label());
    if let Some(v) = niubash_runtime::winuxcmd::version() {
        let _ = writeln!(out, "  winuxcmd {}", v);
    }
    // Same portal lines as the --help tail (GNU home-page convention);
    // keep the two faces identical.
    let _ = writeln!(out, "Home: <https://unixwin.dev>");
    let _ = writeln!(out, "Docs & downloads: <https://unixwin.dev>");
}

/// Format the embedded rubash revision. The `git ` prefix is only truthful
/// when build.rs resolved a real commit; a build without git access resolves
/// to "unknown" and must not be advertised as a branch name.
fn rubash_revision_label() -> String {
    let revision = option_env!("NIU_RUBASH_REV").unwrap_or("unknown");
    if revision == "unknown" {
        revision.to_string()
    } else {
        format!("git {revision}")
    }
}

fn is_broken_pipe_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(is_broken_pipe_io_error)
            || cause.to_string().contains("os error 232")
            || cause.to_string().contains("管道正在被关闭")
    })
}

fn is_broken_pipe_io_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
}

/// Decode RFC 4648 standard base64 into UTF-8 for `--encoded-command`.
/// Padding is optional and ASCII whitespace is ignored, so callers can pass
/// pre-wrapped payloads untouched. An optional `v1:` prefix is stripped: it
/// marks the payload as version-1 so MSYS path conversion can never mangle a
/// leading `/` when the command line travels through Git Bash.
fn decode_base64_utf8(input: &str) -> anyhow::Result<String> {
    let input = input.strip_prefix("v1:").unwrap_or(input);
    let bytes = decode_base64(input)?;
    String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("--encoded-command: payload is not valid UTF-8"))
}

fn decode_base64(input: &str) -> anyhow::Result<Vec<u8>> {
    fn sextet(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() || byte == b'=' {
            continue;
        }
        let Some(value) = sextet(byte) else {
            anyhow::bail!(
                "--encoded-command: invalid base64 character {:?}",
                byte as char
            );
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// `--cwd-state <file>` / `--cwd-state-verbose`: the directory memory an
/// agent host uses to make one-shot invocations behave like one shell.
///
/// The option is deliberately explicit rather than a default: `niu -c` without
/// it keeps the inherited working directory byte-for-byte, because CI drivers
/// and interactive callers rely on the start directory being predictable. The
/// state file is a small JSON object (`{"cwd": "...", "updatedAt": <unix ms>}`)
/// so a host can read, display, or reset it with ordinary tooling. A bare
/// path written by hand (`echo D:/work > state`) is tolerated on read.
///
/// The option lives in a process global rather than being threaded through
/// `run`: the flags are argv-scoped at startup and every recorded exit path
/// needs the same answer, so threading them through nine signatures would buy
/// nothing. `-C/--repl-command` and the interactive REPL restore but never
/// record: a REPL's exit path must not be rewritten by a host-side switch.
struct CwdStateOption {
    /// State file to restore from and record into.
    path: Option<PathBuf>,
    /// Report restore/record lines on stderr for debugging the contract.
    verbose: bool,
}

static CWD_STATE: std::sync::OnceLock<CwdStateOption> = std::sync::OnceLock::new();

fn cwd_state() -> Option<&'static CwdStateOption> {
    CWD_STATE.get()
}

/// Split the cwd-state options off the front of argv.
///
/// The options form a *prefix* group: the scan stops at the first token that
/// is not one of them, so the positional parameters of `niu -c <cmd> <name> ...`
/// can never be mistaken for an option, and run's bash-style
/// `ShellInvocation` parser never sees the flags at all.
fn extract_cwd_state_options(args: &[String]) -> anyhow::Result<Vec<String>> {
    let mut options = CwdStateOption {
        path: None,
        verbose: false,
    };
    let mut rest: Vec<String> = Vec::with_capacity(args.len());
    if let Some(program) = args.first() {
        rest.push(program.clone());
    }

    let mut index = 1;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--cwd-state" => {
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| anyhow::anyhow!("--cwd-state requires a file path argument"))?;
                options.path = Some(resolve_state_path(value));
                index += 2;
            }
            "--cwd-state-verbose" => {
                options.verbose = true;
                index += 1;
            }
            _ => break,
        }
    }

    rest.extend_from_slice(&args[index..]);
    let _ = CWD_STATE.set(options);
    Ok(rest)
}

/// Pin the state path to the directory niu was started in.
///
/// A relative path has to keep naming the same file for both halves of the
/// contract: the record is written after the command ran, and `execute_script`
/// has already moved the process into the shell's final directory by then, so
/// resolving late would record into a different file than the one restored
/// from.
fn resolve_state_path(value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        return path;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path,
    }
}

/// Move into the directory a previous invocation recorded.
///
/// Every failure is silent by design: a missing, unreadable, or stale state
/// file must never turn into a command failure. The inherited working
/// directory is the documented fallback, and the next record replaces the
/// stale value, so the state heals itself without a cleanup step.
fn restore_cwd_state() {
    let Some(options) = cwd_state() else {
        return;
    };
    let Some(state) = options.path.as_deref() else {
        return;
    };
    let Some(directory) = read_cwd_state(state) else {
        return;
    };
    match std::env::set_current_dir(&directory) {
        Ok(()) => {
            if options.verbose {
                eprintln!("niu: cwd-state: restored {}", directory.display());
            }
        }
        Err(error) => {
            if options.verbose {
                eprintln!(
                    "niu: cwd-state: cannot enter {}: {error}",
                    directory.display()
                );
            }
        }
    }
}

/// Read one state file: the JSON form first, then a hand-written bare path.
fn read_cwd_state(state: &Path) -> Option<PathBuf> {
    let content = std::fs::read_to_string(state).ok()?;
    let content = content.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(content) {
        if let Some(cwd) = value.get("cwd").and_then(|cwd| cwd.as_str()) {
            let path = PathBuf::from(cwd);
            return path.is_dir().then_some(path);
        }
    }
    let path = PathBuf::from(content);
    path.is_dir().then_some(path)
}

/// niubash#402: the startup rc executed `exit`. Run the EXIT trap with the
/// rc's status and terminate the invocation before the command line, script,
/// or stdin driver runs (GNU jump_to_top_level unwinds reader_loop). `exit 0`
/// also terminates, so this always exits — unlike [`finish_one_shot`].
fn finish_startup_exit(shell: &mut niubash_runtime::Shell, status: i32) -> ! {
    let code = shell.finish_exit_trap(status);
    // niubash#863 GAP-8: the finish's remaining stream-end duties
    // through the engine guard, with the engine session-history
    // write gated off — a startup exit precedes any session whose
    // history the engine list owns (the interactive route's store
    // is the host provider's; the non-interactive routes have no
    // session-end write), so the gate is Skip on this route too.
    // The retired funnel's procsub close rides this step.
    shell.finish_stream_end_duties(code, niubash_runtime::SessionHistoryWrite::Skip);
    record_cwd_state(shell);
    piped_stdout::finish_and_exit(code);
}

/// Record the shell's final directory, then exit with `code`.
///
/// Records even when the command failed: this is `; pwd > state`, not
/// `&& pwd > state` — one failed command must not drop the directory.
/// Write failures are reported but never change the exit code.
///
/// A nonzero code exits immediately (bash's exit_jump skips the normal
/// teardown). rc 0 returns to the caller so `main` unwinds normally — and
/// the unwind is load-bearing: `RubashHistoryProvider::drop`, the
/// session-end HISTFILE write (niubash#265), only runs on a normal return.
/// #272 routed every one-shot exit through `std::process::exit`, which
/// skips `Drop`, silently stranding that write: a one-shot
/// `history -c` left the file holding the pre-clear list
/// (host_contract::history_and_fc_use_the_host_history_provider).
fn finish_one_shot(shell: &niubash_runtime::Shell, code: i32) {
    record_cwd_state(shell);
    piped_stdout::finish();
    if code != 0 {
        std::process::exit(code);
    }
}

fn record_cwd_state(shell: &niubash_runtime::Shell) {
    let Some(options) = cwd_state() else {
        return;
    };
    let Some(state) = options.path.as_deref() else {
        return;
    };
    let directory = shell.current_host_cwd();
    if let Some(parent) = state.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let record = serde_json::json!({
        "cwd": directory.to_string_lossy(),
        "updatedAt": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u128::from(d.as_millis()))
            .unwrap_or(0),
    });
    let body = record.to_string();
    // Atomic temp+rename; on Windows rename-over-existing can lose a race
    // with a concurrent reader, so retry twice and fall back to a direct
    // write. A failed record is bookkeeping trouble, not a command failure.
    let tmp = state.with_extension("tmp");
    let mut write_ok = std::fs::write(&tmp, body.as_bytes()).is_ok();
    if write_ok {
        write_ok = (0..2).any(|attempt| match std::fs::rename(&tmp, state) {
            Ok(()) => true,
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(5 * (attempt + 1)));
                false
            }
        });
    }
    if !write_ok {
        write_ok = std::fs::write(state, body.as_bytes()).is_ok();
    }
    let _ = std::fs::remove_file(&tmp);
    if !write_ok {
        eprintln!("niu: cwd-state: failed to record {}", directory.display());
    } else if options.verbose {
        eprintln!("niu: cwd-state: recorded {}", directory.display());
    }
}

#[cfg(test)]
mod encoded_command_tests {
    use super::*;

    #[test]
    fn base64_decodes_padded_unpadded_and_wrapped_payloads() {
        assert_eq!(
            decode_base64_utf8("ZWNobyBoZWxsbw==").unwrap(),
            "echo hello"
        );
        assert_eq!(
            decode_base64_utf8("v1:ZWNobyBoZWxsbw==").unwrap(),
            "echo hello"
        );
        assert_eq!(decode_base64_utf8("YWJj").unwrap(), "abc");
        assert_eq!(decode_base64_utf8("YQ==").unwrap(), "a");
        assert_eq!(decode_base64_utf8("YQ").unwrap(), "a");
        assert_eq!(
            decode_base64_utf8(" ZWN obw =").unwrap(),
            "echo", // stray whitespace and '=' are ignored anywhere
        );
        assert!(decode_base64_utf8("ZWNoby*").is_err());
        // 0xFF 0xFF: never valid UTF-8, rejected with the payload diagnostic.
        assert!(decode_base64_utf8("//8=").is_err());
    }

    #[test]
    fn spelling_table_is_exactly_the_alias_family() {
        assert!(is_encoded_command_word("--encoded-command"));
        assert!(is_encoded_command_word("--ec"));
        // The PowerShell spelling folds case like a PowerShell parameter.
        assert!(is_encoded_command_word("-EncodedCommand"));
        assert!(is_encoded_command_word("-encodedcommand"));
        assert!(is_encoded_command_word("-ENCODEDCOMMAND"));
        assert!(is_encoded_command_word("-EnCoDeDcOmMaNd"));
        // The GNU-style spellings stay case-sensitive, and single-dash
        // words are never the alias: `-ec` keeps its GNU `-e -c` meaning.
        assert!(!is_encoded_command_word("--Encoded-Command"));
        assert!(!is_encoded_command_word("--EC"));
        assert!(!is_encoded_command_word("-ec"));
        assert!(!is_encoded_command_word("-encoded-command"));
    }
}

#[cfg(test)]
mod launcher_dispatch_tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        let mut args = vec!["niu".to_string()];
        args.extend(words.iter().map(|word| word.to_string()));
        args
    }

    fn index_of(words: &[&str]) -> Option<usize> {
        launcher_dispatch_index(&argv(words))
    }

    #[test]
    fn finds_a_launcher_word_after_plain_flags() {
        assert_eq!(index_of(&["-e", "--encoded-command", "payload"]), Some(2));
        assert_eq!(index_of(&["--norc", "-u", "--encoded-command"]), Some(3));
    }

    #[test]
    fn encoded_command_aliases_are_launcher_words() {
        // niubash#474: `-EncodedCommand` (PowerShell spelling,
        // case-insensitive) and `--ec` resolve wherever the canonical
        // spelling is found, including behind value-taking option words.
        assert_eq!(index_of(&["--ec", "payload"]), Some(1));
        assert_eq!(index_of(&["-EncodedCommand", "payload"]), Some(1));
        assert_eq!(index_of(&["-encodedcommand", "payload"]), Some(1));
        assert_eq!(index_of(&["-ENCODEDCOMMAND", "payload"]), Some(1));
        assert_eq!(index_of(&["-e", "--ec", "payload"]), Some(2));
        assert_eq!(index_of(&["-o", "pipefail", "-EncodedCommand"]), Some(3));
    }

    #[test]
    fn encoded_command_aliases_keep_cluster_and_operand_boundaries() {
        // `--ec` is the alias; single-dash `-ec` stays the GNU `-e -c`
        // cluster and hands the next word to the engine as the command.
        assert_eq!(index_of(&["-ec", "--ec", "x"]), None);
        assert_eq!(index_of(&["-lc", "-EncodedCommand", "x"]), None);
        assert_eq!(index_of(&["--", "--ec"]), None);
        assert_eq!(index_of(&["script.sh", "-EncodedCommand"]), None);
        // Double-dash GNU long spellings stay case-sensitive:
        // `--Encoded-Command` is left for the engine to reject.
        assert_eq!(index_of(&["--Encoded-Command", "x"]), None);
    }

    #[test]
    fn value_taking_clusters_consume_their_next_word() {
        // `-eo pipefail` is `-e` plus `-o` whose value is the NEXT word
        // (rubash#697): the launcher word after it is still findable.
        assert_eq!(
            index_of(&["-eo", "pipefail", "--encoded-command", "payload"]),
            Some(3)
        );
        assert_eq!(
            index_of(&["-euo", "pipefail", "--encoded-command"]),
            Some(3)
        );
        // `-o`/`-O` take their value as before.
        assert_eq!(index_of(&["-o", "pipefail", "--encoded-command"]), Some(3));
        assert_eq!(index_of(&["-O", "extglob", "--encoded-command"]), Some(3));
    }

    #[test]
    fn command_and_stdin_clusters_route_to_the_engine() {
        // A cluster containing `c`/`s` hands the next operand to the engine,
        // so a launcher-looking word after it is that command's argument.
        assert_eq!(index_of(&["-lc", "--encoded-command", "x"]), None);
        assert_eq!(index_of(&["-ec", "--encoded-command", "x"]), None);
        assert_eq!(index_of(&["-s", "--encoded-command"]), None);
    }

    #[test]
    fn operands_and_end_of_options_route_to_the_engine() {
        assert_eq!(index_of(&["script.sh", "--encoded-command"]), None);
        assert_eq!(index_of(&["--", "--encoded-command"]), None);
    }

    #[test]
    fn unknown_option_words_still_let_the_launcher_word_through() {
        // The engine route reports the invalid option; the launcher word is
        // still found so the handler can surface the same usage error.
        assert_eq!(index_of(&["-Z", "--encoded-command"]), Some(2));
    }

    fn wants_interactive(words: &[&str]) -> bool {
        interactive_launch_wanted(&argv(words))
    }

    #[test]
    fn interactive_flags_in_the_leading_option_run_keep_the_console() {
        assert!(wants_interactive(&["-i"]));
        assert!(wants_interactive(&["-l"]));
        assert!(wants_interactive(&["--interactive"]));
        assert!(wants_interactive(&["--login"]));
        assert!(wants_interactive(&["-lc", "echo hi"]));
    }

    #[test]
    fn interactive_flag_after_a_value_taking_option_still_counts() {
        // niubash#455's second rail: `--rcfile <rc> -i` is the per-asset
        // gate's own spawn shape — the -i is an option, not part of the
        // rcfile value, so the run is interactive and keeps its console.
        assert!(wants_interactive(&["--rcfile", "probe.rc", "-i"]));
        assert!(wants_interactive(&["--init-file", "probe.rc", "-i"]));
        assert!(wants_interactive(&["-o", "vi", "-i"]));
        assert!(wants_interactive(&["-eo", "pipefail", "-i"]));
        // ...but the value word itself is never scanned: `-i` AS the
        // rcfile operand is GNU's meaning too (a file literally named -i).
        assert!(!wants_interactive(&["--rcfile", "-i"]));
        assert!(!wants_interactive(&["-o", "-i"]));
    }

    #[test]
    fn option_run_ends_before_positional_words() {
        // Words after a `-c`/`-s` route or the first operand are the
        // engine's positional parameters, never option flags — a stray
        // `-i` there must not read as interactive.
        assert!(!wants_interactive(&["-c", "echo hi", "-i"]));
        assert!(!wants_interactive(&["script.sh", "-i"]));
        assert!(!wants_interactive(&["--", "-i"]));
    }

    #[test]
    fn plainly_non_interactive_invocations_release() {
        assert!(!wants_interactive(&["-c", "echo hi"]));
        assert!(!wants_interactive(&["script.sh"]));
        assert!(!wants_interactive(&["setup"]));
        assert!(!wants_interactive(&["-e", "-u", "script.sh"]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The dump face's implementation lives in the engine library
    // (rubash#1977); these tests pin the library entry through the
    // same call shapes the host used when it owned the code.
    use rubash::locale::{collect_locale_strings, render_locale_string_dump};

    fn dumped_bodies(input: &str) -> Vec<String> {
        let mut strings = Vec::new();
        collect_locale_strings(input, 1, &mut strings);
        strings.into_iter().map(|(_, body)| body).collect()
    }

    /// GNU bash 5.3.0 (`--dump-strings`, probed case-by-case): locale
    /// strings dump only where the word lexer sees `$"`, never in comment
    /// text, here-doc bodies, single-quoted text, double-quoted spans or
    /// backtick bodies; assignment RHS and command substitutions do.
    #[test]
    fn dump_strings_recognition_matches_gnu_word_lexer() {
        assert_eq!(dumped_bodies("echo $\"plain\""), vec!["plain"]);
        assert_eq!(dumped_bodies("echo a$\"mid\"dle"), vec!["mid"]);
        assert_eq!(dumped_bodies("x=$\"assign.rhs\""), vec!["assign.rhs"]);
        assert_eq!(dumped_bodies("echo $\"one\" $\"two\""), vec!["one", "two"]);
        assert_eq!(dumped_bodies("echo $\"a\"$\"b\""), vec!["a", "b"]);
        assert!(dumped_bodies("# comment with $\"in.comment\" text").is_empty());
        assert!(dumped_bodies("echo '$\"single.quoted\" not locale'").is_empty());
        assert!(dumped_bodies("echo \"$\"dqp\" tail\"").is_empty());
        assert!(dumped_bodies("echo \"a$\"b\"c\"").is_empty());
        assert!(dumped_bodies("echo `echo $\"in.backtick\"`").is_empty());
        assert!(dumped_bodies("echo \\$\"escaped.dollar\"").is_empty());
        assert_eq!(
            dumped_bodies("cat <<EOF\nheredoc body with $\"in.heredoc\"\nEOF\necho $\"after\""),
            vec!["after"]
        );
    }

    /// GNU prints the raw body text between the quotes, verbatim: escapes
    /// stay escaped (`locale.c locale_expand` printf("\"%s\"\n", temp)).
    #[test]
    fn dump_strings_keeps_escapes_raw() {
        assert_eq!(
            dumped_bodies("echo $\"esc \\\"q1\\\" q2\""),
            vec!["esc \\\"q1\\\" q2"]
        );
        assert_eq!(
            dumped_bodies("echo $\"tail.backslash\\\\\""),
            vec!["tail.backslash\\\\"]
        );
        // A real newline inside the string stays in the dumped body.
        assert_eq!(dumped_bodies("echo $\"multi\nline\""), vec!["multi\nline"]);
    }

    /// Command substitutions are re-lexed (parse.y:4100), whichever quoting
    /// context hides them; backtick bodies are not.
    #[test]
    fn dump_strings_recurses_into_command_substitutions() {
        assert_eq!(
            dumped_bodies("echo $(echo $\"in.comsub\")"),
            vec!["in.comsub"]
        );
        assert_eq!(
            dumped_bodies("echo pre$(echo $\"midcomsub\")post"),
            vec!["midcomsub"]
        );
        assert_eq!(
            dumped_bodies("echo \"$(echo $\"quotedcomsub\")\""),
            vec!["quotedcomsub"]
        );
        assert_eq!(
            dumped_bodies("echo $(( $(echo $\"arithcomsub\") + 1 ))"),
            vec!["arithcomsub"]
        );
    }

    /// locale.c mk_msgstr: `"` and `\` backslash-escaped, embedded newlines
    /// split as `\n` + quote close/reopen with an empty first msgid, entry
    /// anchored by `#: name:lineno` (line = the `$"` line).
    #[test]
    fn dump_po_strings_matches_gnu_format() {
        let render = |input: &str| {
            let mut strings = Vec::new();
            collect_locale_strings(input, 1, &mut strings);
            render_locale_string_dump(&strings, true, "probe.sh")
        };
        assert_eq!(
            render("echo $\"plain\""),
            "#: probe.sh:1\nmsgid \"plain\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"esc \\\"q1\\\" q2\""),
            "#: probe.sh:1\nmsgid \"esc \\\\\\\"q1\\\\\\\" q2\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"multi\nline\""),
            "#: probe.sh:1\nmsgid \"\"\n\"multi\\n\"\n\"line\"\nmsgstr \"\"\n"
        );
        // One entry per string, anchored on its own line.
        assert_eq!(
            render("echo $\"one\" $\"two\"\necho $\"three\""),
            "#: probe.sh:1\nmsgid \"one\"\nmsgstr \"\"\n\
             #: probe.sh:1\nmsgid \"two\"\nmsgstr \"\"\n\
             #: probe.sh:2\nmsgid \"three\"\nmsgstr \"\"\n"
        );
        assert_eq!(
            render("echo $\"\""),
            "#: probe.sh:1\nmsgid \"\"\nmsgstr \"\"\n"
        );
    }

    /// GNU yy_input_name() convention: the script path as given, the literal
    /// `-c` for -c input, the shell's own argv[0] for standard input.
    #[test]
    fn invocation_source_name_follows_gnu_convention() {
        let mut invocation = ShellInvocation::parse(&[]).unwrap();
        assert_eq!(invocation_source_name(&invocation), process_argv0());
        invocation.command = Some("echo hi".to_string());
        assert_eq!(invocation_source_name(&invocation), "-c");
        invocation.command = None;
        invocation.script = Some("D:/repo/probe.sh".to_string());
        assert_eq!(invocation_source_name(&invocation), "D:/repo/probe.sh");
    }

    /// niubash#692: the --debug dispatch must hand the invocation's
    /// explicit --rcfile to the engine preset — dropping it was the
    /// defect — and --norc must gate it like every other route.
    #[test]
    fn debug_startup_file_maps_rcfile_unless_norc() {
        let mut invocation = ShellInvocation::parse(&[]).unwrap();
        assert_eq!(debug_startup_file(&invocation), None);
        invocation.rc_file = Some("rc.sh".to_string());
        assert_eq!(debug_startup_file(&invocation), Some("rc.sh".to_string()));
        invocation.no_rc = true;
        assert_eq!(debug_startup_file(&invocation), None);
    }
}

/// Point every `bash.exe`/`sh.exe` name of this installation at the running
/// `niu.exe`, replacing forwarding shims where hardlinks are available.
fn relink_shell_faces(rest: &[String]) -> anyhow::Result<()> {
    let mut force = false;
    let mut quiet = false;
    for arg in rest {
        match arg.as_str() {
            "--force" => force = true,
            "--quiet" => quiet = true,
            other => anyhow::bail!("--relink-shells: unknown argument '{other}'"),
        }
    }

    let niu = std::env::current_exe()
        .map_err(|error| anyhow::anyhow!("cannot determine the running shell binary: {error}"))?;
    let root = niubash_runtime::shell_links::find_installation_root(&niu);
    let report = niubash_runtime::shell_links::link_shell_faces(&root, &niu, force);

    if !quiet {
        println!(
            "niu: shell links under {}: {} created, {} already current, {} on the forwarding shim, {} skipped, {} failed",
            root.display(),
            report.created.len(),
            report.already_current.len(),
            report.shimmed.len(),
            report.skipped.len(),
            report.failed.len()
        );
        for (path, reason) in &report.skipped {
            println!("  skipped {}: {reason}", path.display());
        }
    }
    if !report.failed.is_empty() {
        for (path, error) in &report.failed {
            eprintln!("niu: failed to link {}: {error}", path.display());
        }
        anyhow::bail!("{} shell link(s) could not be created", report.failed.len());
    }
    Ok(())
}

/// Point every bundled package-shim name (`usr\bin\awk.exe`, `gawk.exe`)
/// back at the current `winuxcmd.exe`, the reconcile `wpm links rebuild`
/// cannot reach on a state-free bundled install (niubash#468). The installer
/// calls this from `[Run]`; startup activation calls the same function.
fn relink_bundled_shims(rest: &[String]) -> anyhow::Result<()> {
    let mut force = false;
    let mut quiet = false;
    for arg in rest {
        match arg.as_str() {
            "--force" => force = true,
            "--quiet" => quiet = true,
            other => anyhow::bail!("--relink-bundled-shims: unknown argument '{other}'"),
        }
    }

    let exe = niubash_runtime::winuxcmd::find_winuxcmd()
        .ok_or_else(|| anyhow::anyhow!("winuxcmd.exe not found; cannot reconcile bundled shims"))?;
    let root = niubash_runtime::winuxcmd::installation_root(&exe);
    let mut report = niubash_runtime::winuxcmd::reconcile_bundled_shims(&root, force);
    let env_report = niubash_runtime::winuxcmd::reconcile_env_faces(&root, force);
    report.created.extend(env_report.created);
    report.already_current.extend(env_report.already_current);
    report.shimmed.extend(env_report.shimmed);
    report.backed_up.extend(env_report.backed_up);
    report.skipped.extend(env_report.skipped);
    report.failed.extend(env_report.failed);

    if !quiet {
        println!(
            "niu: bundled shims under {}: {} created, {} already current, {} backed up, {} skipped, {} failed",
            root.join("usr").join("bin").display(),
            report.created.len(),
            report.already_current.len(),
            report.backed_up.len(),
            report.skipped.len(),
            report.failed.len()
        );
        for (path, reason) in &report.skipped {
            println!("  skipped {}: {reason}", path.display());
        }
        for backup in &report.backed_up {
            println!("  backed up {}", backup.display());
        }
    }
    if !report.failed.is_empty() {
        for (path, error) in &report.failed {
            eprintln!("niu: failed to link {}: {error}", path.display());
        }
        anyhow::bail!(
            "{} bundled shim link(s) could not be created",
            report.failed.len()
        );
    }
    Ok(())
}

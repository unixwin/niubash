//! The retained engine seam (niubash#1121).
//!
//! The host drives the engine through `rubash::api`, the Session
//! contract. A handful of faces the host still needs have no
//! contract form yet, and this module is the one place in
//! niubash-runtime that reaches them. Every reach the contract does
//! not sanction (the tier-C executor door, `Session::executor` /
//! `executor_mut`, and the engine's `executor`, `script_driver`,
//! `builtins` and `history` modules) lives here, behind a narrow
//! host-shaped function; the tier-B bridges the API ledger does
//! sanction are listed at the end of the census. Three properties
//! follow:
//!
//! - The retained set is enumerable in one file, the census below,
//!   instead of being spread across the shell, the REPL, the
//!   completer, the config reader and the signal layer.
//! - Engine-internal types stop at this boundary. The executor's
//!   error enum is classified into [`AstOutcome`] and the `bind -x`
//!   read-back is copied into [`BindXReadback`], so callers match
//!   host values, never engine internals.
//! - Retiring a row is a one-file change. When the missing face
//!   lands (unixwin/rubash#4249 Phase 1 tracks each one), the body
//!   here switches to it and the callers do not move.
//!
//! The structure ratchet in this module's tests
//! (`retained_engine_reaches_stay_behind_the_seam`) keeps it that
//! way: it fails the test suite when any other source file of this
//! crate names one of those engine modules or calls the executor
//! door, and when the `niu` binary calls the executor door at all.
//! A new reach belongs here, with a census row; a reach whose
//! contract face has landed is migrated and its row deleted.
//!
//! # Census
//!
//! Audited for niubash#1121 against rubash master `acc2eab7`. The
//! contract-covered faces of the issue's first section moved
//! earlier: #1130 put alias definitions and the interactive reader
//! batch on `Session::run` and the classification drains on
//! `Session::take_classification`; #1134 put the history provider
//! on its contract spelling and the readline-variable read on
//! `Session::bind_view`. Every row below was checked against the
//! published `Session` surface and has no contract form yet.
//!
//! ## Through the executor door
//!
//! - [`poll_pending_traps`] wraps `Executor::execute_ast` over an
//!   empty program, i.e. the engine's command-boundary signal poll
//!   with nothing to run. Callers: `Shell::dispatch_prompt_interrupt`,
//!   `Shell::dispatch_widget_interrupt` and
//!   `Shell::dispatch_prompt_hangup`. The contract has no poll face
//!   (`Session::run` is specified over source text, not over the
//!   signal queue); retired by the pending-trap poll of
//!   rubash#4249 Phase 1.
//! - [`execute_host_ast`] wraps `Executor::execute_ast` over a parse
//!   the host rewrote (the Windows drive-letter and winuxcmd-shim
//!   normalizations run between parse and execute). Callers: the
//!   host-rewrite routes of `Shell::execute_line_with_options` and
//!   `Shell::execute_script_inner`. `Session::run` takes source text
//!   by design and parse-transform-execute is the contract's recorded
//!   gap (API ledger §3.2), so this row retires only when the engine
//!   owns the rewrites or publishes a face for a host-transformed
//!   parse.
//! - [`run_bind_x_command`] wraps `Executor::run_bind_x_command`,
//!   the `bind -x` READLINE_* protocol (bashline.c:4593). Caller:
//!   `Shell::run_bind_x_command`. Retired by the scattered-executor
//!   row of rubash#4249 Phase 1, as are the next three.
//! - [`hangup_death_pending`] wraps `Executor::hangup_death_pending`,
//!   the non-consuming read of the untrapped-SIGHUP death mark. Caller:
//!   `Shell::hangup_death_pending` (the REPL's hangup routes and the
//!   stopped-jobs exit deferral).
//! - [`find_script_on_path`] wraps `Executor::find_script_on_path`,
//!   the script-operand PATH search (shell.c:1587-1601
//!   open_shell_script). Caller: `Shell::find_script_on_path` (the
//!   `niu` script-operand reader).
//! - [`script_fd0_line`] wraps `Executor::script_fd0_line`, the
//!   script reader following a permanent `exec 0<file` (input.c
//!   bash_input). Caller: `Shell::script_fd0_line` (the `niu` stdin
//!   batch feeder).
//!
//! ## Outside the executor door
//!
//! - [`builtin_command_names`] wraps
//!   `Executor::builtin_command_names`, the canonical builtin table.
//!   Caller: command-name completion. Retired by the builtin-list
//!   export of rubash#4249 Phase 1.
//! - `inject_console_ctrl_c` (Windows only) wraps
//!   `script_driver::inject_console_ctrl_c`, the engine mailbox note
//!   for a console Ctrl+C. Callers: the console control handler, the
//!   console-close funnel, the prompt SIGINT queue and
//!   `ForegroundWatch` (all in `ctrl_c`), every one on a thread that
//!   holds no `Session`. `Session::interrupt` needs `&mut Session` (a
//!   `Session` is `!Send`) and queues a self-signal instead of this
//!   note, and a `CancelToken` fires no trap and synthesizes no 130.
//!   Retired by the `Send + Sync` interrupt handle of rubash#4249
//!   Phase 1.
//! - [`inject_console_ctrl_z`] (Windows only, niubash#877) wraps
//!   `script_driver::inject_console_ctrl_z`, the engine's accept face
//!   for a console ^Z. It returns whether a stoppable foreground wait
//!   took the stop request, which is exactly the fact the host's input
//!   watch cannot compute: the engine owns those waits (the virtual
//!   `sleep`, the sliced external waits, `fg`'s wait), and an
//!   engine-side gate is the only one that can see an in-process
//!   stoppable wait. A host-side gate would reduce to queueing a bare
//!   SIGTSTP, which the engine's drains judge against the shell's trap
//!   table — the wrong addressee (GNU gives the terminal's SIGTSTP to
//!   the foreground job, never to the shell; jobs.c:2390/2400,
//!   jobs.c:4949-4957, jobs.c:4077). Caller: `ForegroundWatch` in
//!   `ctrl_c`, on a thread that holds no `Session`. Same retirement as
//!   the Ctrl+C row (the `Send + Sync` interrupt handle of
//!   rubash#4249 Phase 1).
//! - [`inject_console_ctrl_quit`] (Windows only, niubash#1215) wraps
//!   `script_driver::inject_console_ctrl_quit`, the engine's accept face
//!   for a console Ctrl+\ (rubash#4607, the SIGQUIT twin of the ^Z face
//!   above). It returns whether a quit-eligible foreground wait held an
//!   open quit window and took the quit request — the job dies with
//!   `$? = 131` and a `Quit` notice, the shell survives — which is again
//!   exactly the fact the host's input watch cannot compute: the engine
//!   owns those waits and the terminal-ownership fact behind them, and a
//!   `false` (shell holds the terminal, or SIGQUIT is ignored) is GNU's
//!   interactive SIG_IGN — the press is a no-op, never a self-signal.
//!   Caller: `ForegroundWatch` in `ctrl_c`, on a thread that holds no
//!   `Session`. Same retirement as the Ctrl+C row.
//! - [`bind`] re-exports the `bind` builtin's spec parsers and
//!   plain-form formatters, its default function table and funmap,
//!   and the offline inputrc reader. Callers: the inputrc reader
//!   (`config`), the host funmap (`readline_commands`), and the
//!   REPL's dump faces and `[keymap]` rule parser (`repl`). The
//!   contract publishes the bind view (`Session::bind_view`) and the
//!   assembly faces, not these helpers; when rubash#4249 Phase 1
//!   publishes them, the re-export below names the contract instead.
//! - Script-route admission: [`heredoc_delimiter_unclosed`],
//!   [`has_unclosed_input_syntax`], [`script_uses_history`] and
//!   [`script_uses_aliases`] wrap the engine's own predicates deciding
//!   which non-interactive scripts must take `Session::run` instead of
//!   a host-rewrite route. Caller: `Shell::execute_script_inner`. The
//!   API ledger's tier-A home for this family is
//!   `Session::needs_more_input` plus helpers in the contract's syntax
//!   module, but that face answers a different question
//!   (stdin-completeness, with compound tracking and a terminal
//!   channel, so a stray `)` reads as complete); swapping it in would
//!   reroute scripts. They stay engine reads until the helpers are
//!   published.
//! - [`history_size_limit`] wraps `SessionHistory::size_limit`,
//!   GNU's HISTSIZE / HISTFILESIZE value rule (variables.c sv_histsize).
//!   Caller: the host history settings snapshot. No contract form
//!   exists yet; it moves with the contract's history faces.
//!
//! ## Not confined here: tier-B bridges
//!
//! The API ledger rules these families tier B, shared host/engine
//! surfaces that stay in the engine's modules by design rather than
//! bypasses of the contract, so their consumers name them in place:
//! the parser and lexer families the host-rewrite routes parse with
//! (`tokenize`, `parse`, `Ast`, `CommandNode`, `Token`),
//! `invocation::ShellInvocation` (the argument type of
//! `Session::apply_invocation_before_startup`), the `special_paths`
//! registry (completion, highlighting), the `history_expand` engine
//! and `expand::tilde` (readline commands), and the `usage` printers.
//! The `niu` binary's own driver-layer reaches in `main.rs`
//! (invocation, usage, locale, the procsub finish runner's bare
//! executor) belong to the binary and are recorded in API ledger §2.

use std::path::PathBuf;

use rubash::api::Session;
use rubash::executor::ExecuteError;
use rubash::parser::Ast;

/// How one AST execution through the seam ended: the host-owned
/// classification of the engine's execution error, so no module
/// outside the seam matches the engine's error enum. One variant
/// per error class the host routes distinctly; everything else
/// collapses into [`AstOutcome::Failed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AstOutcome {
    /// The program ran to its end; `$?` is the session's last
    /// status.
    Completed,
    /// A top-level unwind with this status: an `exit` jump, the
    /// errexit break, or an untrapped termsig death (128 + signal).
    ExitCode(i32),
    /// A top-level `return` unwound the program with this status.
    Return(i32),
    /// A fatal word-expansion error aborted the program with this
    /// status.
    ExpansionFailure(i32),
    /// A fatal function-definition error unwound the program with
    /// this status.
    FatalFunctionError(i32),
    /// The rubash#1639 DISCARD verdict: an untrapped SIGINT killed
    /// the foreground job and the input was discarded.
    SigintUnwind,
    /// The command was not found; the host prints the diagnostic.
    CommandNotFound(String),
    /// Any other engine error, rendered as the engine displays it.
    /// `broken_pipe` marks a write to a closed pipe (ERROR_NO_DATA
    /// 232 or EPIPE), which the host keeps quiet.
    Failed { message: String, broken_pipe: bool },
}

impl AstOutcome {
    fn classify(result: Result<(), ExecuteError>) -> AstOutcome {
        match result {
            Ok(()) => AstOutcome::Completed,
            Err(ExecuteError::ExitCode(code)) => AstOutcome::ExitCode(code),
            Err(ExecuteError::Return(code)) => AstOutcome::Return(code),
            Err(ExecuteError::ExpansionFailure(code)) => AstOutcome::ExpansionFailure(code),
            Err(ExecuteError::FatalFunctionError(code)) => AstOutcome::FatalFunctionError(code),
            Err(ExecuteError::SigintUnwind) => AstOutcome::SigintUnwind,
            Err(ExecuteError::CommandNotFound(command)) => AstOutcome::CommandNotFound(command),
            Err(error) => AstOutcome::Failed {
                broken_pipe: is_broken_pipe(&error),
                message: error.to_string(),
            },
        }
    }
}

/// A write that failed because the reader went away: the std kind,
/// Windows ERROR_NO_DATA (232), or an engine message carrying either
/// spelling of it.
fn is_broken_pipe(error: &ExecuteError) -> bool {
    match error {
        ExecuteError::IoError(error) => {
            error.kind() == std::io::ErrorKind::BrokenPipe || error.raw_os_error() == Some(232)
        }
        _ => {
            let message = error.to_string();
            message.contains("os error 232") || message.contains("管道正在被关闭")
        }
    }
}

/// Give the engine one command-boundary poll with nothing to run:
/// an empty program, so nothing executes, nothing is recorded, and
/// no DEBUG trap or hook observes a synthetic command; only the poll
/// at the tail of the executor's AST walk runs, dispatching whatever
/// signal deliveries are pending (a trapped action runs, an untrapped
/// termsig death unwinds as [`AstOutcome::ExitCode`]).
pub(crate) fn poll_pending_traps(session: &mut Session) -> AstOutcome {
    let empty = Ast {
        commands: Vec::new(),
    };
    execute_host_ast(session, &empty)
}

/// Execute a parse the host produced (and rewrote) through the
/// engine's own list walker.
pub(crate) fn execute_host_ast(session: &mut Session, ast: &Ast) -> AstOutcome {
    AstOutcome::classify(session.executor_mut().execute_ast(ast))
}

/// What a `bind -x` command left behind, read back under GNU's
/// protocol (bashline.c:4692-4703): the host copy of the engine's
/// read-back, carrying the fields the editor consumes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BindXReadback {
    /// READLINE_LINE after the command; `None` when it was left
    /// unset.
    pub line: Option<String>,
    /// READLINE_POINT after the command, a CHARACTER offset into the
    /// read-back line; `None` when it was left unset.
    pub point: Option<usize>,
    /// The command was unwound by an untrapped SIGINT (niubash#977):
    /// the host discards the edit line.
    pub interrupted: bool,
}

/// Run a `bind -x` command for a keypress: READLINE_LINE /
/// READLINE_POINT / READLINE_MARK are bound for the command's
/// duration (`point` and `mark` are character offsets into `line`)
/// and read back afterwards.
pub(crate) fn run_bind_x_command(
    session: &mut Session,
    command: &str,
    line: &str,
    point: usize,
    mark: usize,
) -> BindXReadback {
    let outcome = session
        .executor_mut()
        .run_bind_x_command(command, line, point, mark);
    BindXReadback {
        line: outcome.line,
        point: outcome.point,
        interrupted: outcome.interrupted,
    }
}

/// Whether the last submission recorded an untrapped hangup death
/// (rubash#2233). Non-consuming: the engine's finish takes the mark.
pub(crate) fn hangup_death_pending(session: &Session) -> bool {
    session.executor().hangup_death_pending()
}

/// The `$PATH` search for a script operand that is not found as
/// given and carries no path separator.
pub(crate) fn find_script_on_path(session: &Session, name: &str) -> Option<PathBuf> {
    session.executor().find_script_on_path(name)
}

/// The next command-source line when fd 0 has been retargeted:
/// `None` while fd 0 is still the process's real stdin (the caller
/// reads it itself), `Some(n)` for a line of `n` bytes appended to
/// `output`, `Some(0)` at end of input.
pub(crate) fn script_fd0_line(session: &mut Session, output: &mut String) -> Option<usize> {
    session.executor_mut().script_fd0_line(output)
}

/// The engine's canonical builtin command names.
pub(crate) fn builtin_command_names() -> &'static [&'static str] {
    rubash::executor::Executor::builtin_command_names()
}

/// Note a console Ctrl+C in the engine's signal mailbox so its
/// in-process waits (the virtual `sleep`, sliced external waits)
/// see the interrupt. Callable from any thread.
#[cfg(windows)]
pub(crate) fn inject_console_ctrl_c() {
    rubash::script_driver::inject_console_ctrl_c();
}

/// Offer a console Ctrl+Z to the engine's stop face and report whether
/// it took it (niubash#877; the engine half is rubash#3467). The
/// engine owns the stoppable foreground waits, so only it can answer
/// "was a job armed to receive this": `true` means the request landed
/// on a foreground job's wait and the caller must consume the key
/// record, `false` means the shell itself held the terminal and the
/// record must stay queued for the re-offer/hold. A host-side gate
/// cannot answer this — in-process stoppable waits (`sleep`, the
/// virtual pipeline stages) are invisible outside the engine.
#[cfg(windows)]
pub(crate) fn inject_console_ctrl_z() -> bool {
    rubash::script_driver::inject_console_ctrl_z()
}

/// Offer a console Ctrl+\ (`0x1c`, the terminal's SIGQUIT) to the engine's
/// foreground-quit face and report whether it took it (niubash#1215; the
/// engine half is rubash#4607, the Ctrl+\ twin of the Ctrl+Z face above,
/// mirroring rubash#3467's console_stop). GNU never lets an interactive
/// shell die from Ctrl+\ (`sig.c:333` sets SIGQUIT to SIG_IGN for the
/// shell itself): the terminal delivers SIGQUIT to the foreground job's
/// process group, so a foreground child dies (`$? = 131`, `Quit` notice)
/// while the shell survives. The engine owns the quit-eligible foreground
/// waits (external children, the virtual `sleep`, `fg`'s wait), so only it
/// can answer "was a job armed to receive this": `true` means an
/// interactive foreground wait held an open quit window, the request
/// landed on that wait's job and the caller must consume the key record;
/// `false` means the shell itself held the terminal (prompt idle) or
/// SIGQUIT is ignored (`trap '' QUIT`) and the press is a no-op (GNU's
/// interactive SIG_IGN). The request never enters the shell's self-signal
/// mailbox, so a QUIT trap never fires for it and a `false` answer is
/// safe to drop. A host-side gate cannot answer this — in-process waits
/// are invisible outside the engine. Unix always answers `false`: the
/// kernel delivers SIGQUIT to the foreground process group itself.
#[cfg(windows)]
pub(crate) fn inject_console_ctrl_quit() -> bool {
    rubash::script_driver::inject_console_ctrl_quit()
}

/// The engine's heredoc arm of the read-time EOF gate: a heredoc
/// delimiter word whose quote never closes.
pub(crate) fn heredoc_delimiter_unclosed(script: &str) -> bool {
    rubash::script_driver::heredoc_delimiter_unclosed_quote(script).is_some()
}

/// The engine's generic arm of the read-time EOF gate: an unclosed
/// quote, backtick, `${` or `$(` in the session's posix mode.
pub(crate) fn has_unclosed_input_syntax(script: &str, posix: bool) -> bool {
    rubash::lexer::has_unclosed_input_syntax_posix(script, posix)
}

/// Whether the script turns history on (`set -H`, `set -o history`
/// and kin), so it needs the engine's line-group reader.
pub(crate) fn script_uses_history(script: &str) -> bool {
    rubash::script_driver::script_uses_history(script)
}

/// Whether the script needs read-time alias expansion: aliases live
/// at reader start, or the text defines or enables them.
pub(crate) fn script_uses_aliases(script: &str, alias_live_at_start: bool) -> bool {
    rubash::script_driver::script_uses_aliases(script, alias_live_at_start)
}

/// A HISTSIZE / HISTFILESIZE value as a limit: `None` (no limit) for
/// an unset, empty, negative or non-numeric value.
pub(crate) fn history_size_limit(value: Option<&str>) -> Option<usize> {
    rubash::history::SessionHistory::size_limit(value)
}

/// The `bind` builtin's helper family the host's readline layer
/// consumes (census row above). One `use` names the engine module;
/// the host's call sites name `engine_seam::bind`.
pub(crate) mod bind {
    pub(crate) use rubash::builtins::bind::{
        format_invalid_keymap, format_macro_plain, format_variable_plain, parse_inputrc_with_env,
        parse_positional_binding, parse_unix_command_spec, strip_set_keyword, BindSpecError,
        BindingSpec, InputrcEnv, DEFAULT_FUNCTION_BINDINGS, READLINE_FUNCTIONS,
    };
}

#[cfg(test)]
#[path = "engine_seam_tests.rs"]
mod engine_seam_tests;

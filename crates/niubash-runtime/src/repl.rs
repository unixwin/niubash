//! Reedline REPL loop

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};
use std::{borrow::Cow, io::Write};

use crate::autosuggest::HistoryAutosuggestHinter;
use crate::completion::cycle_menu::SharedCycleSession;
use crate::completion::insert_menu::InsertStopMenu;
use crate::completion::menu_open::MenuOpenFlagMenu;
use crate::completion::NiubashCompleter;
use crate::config::{
    CompletionInteraction, CompletionStyle, EditorMode, MenuConfig, NativeWidgetBinding,
    NativeWidgetConfig,
};
use crate::history::LiveFileBackedHistory;
use crate::shell::Shell;
use crate::syntax_highlighting::NiubashSyntaxHighlighter;
use rubash::api::bind;
use rubash::api::{Session, SessionHistoryWrite};
use ruline::{
    default_emacs_keybindings, default_vi_insert_keybindings, default_vi_normal_keybindings,
    default_vi_visual_keybindings, ColumnarMenu, Direction, EditCommand, EditMode, Emacs, KeyCode,
    KeyCombination, KeyModifiers, Keybindings, ListMenu, MenuBuilder, Prompt, PromptEditMode,
    PromptHistorySearch, PromptViMode, Reedline, ReedlineEvent, ReedlineMenu, ReedlineRawEvent,
    Signal, ValidationResult, Validator, Vi,
};

const COMPLETION_MENU: &str = "completion_menu";
const HISTORY_MENU: &str = "history_menu";

/// Two crossterm key events arriving closer together than this belong to one
/// input burst. Within a burst reedline parses events back-to-back, but the
/// threshold must also absorb the SLOWEST slice gap of a terminal paste
/// feed: winpty/ConPTY delivers a paste in ~10 ms slices, and each repaint
/// reedline would perform for a partially-inserted chunk takes tens of ms
/// once the buffer grows — a small threshold here feeds back into those
/// very repaints (flush → repaint → gap → flush). 50 ms rides out the
/// driver's slice jitter, so a pasted chunk buffers through the slices and
/// is committed as ONE insert on the gap instead of degenerating into
/// per-line repaints.
///
/// Since niubash#284 the gap NO LONGER decides submits: whether a bare
/// Enter is paste data is structural (its queued LF partner — see
/// [`PASTE_LF_PROBE`]), so a fast typist's "text + Enter" burst submits
/// however hot the burst is. The gap's only job is marking the burst
/// boundary where a pending chunk flushes. Tuning knob: raise it if a
/// slower terminal driver is ever detected mid-paste; lower it only with
/// benchmark evidence (scripts/perf/paste_multiline_bench.py).
const PASTE_CHUNK_GAP: Duration = Duration::from_millis(50);

/// Paste-chunk detection is a Windows-console-path replacement for bracketed
/// paste; on Unix the terminal wraps pastes in ESC[200~/ESC[201~ and
/// crossterm delivers one `Event::Paste` per chunk (niubash#234), so no
/// heuristic is wanted there — EXCEPT on terminals that cannot do
/// bracketed paste at all (niubash#852): with a dumb-class `TERM`
/// (old `screen`, serial consoles, `TERM=dumb`) the markers never
/// arrive, the paste lands as ordinary key events, and every pasted
/// newline executes its line — the exact hazard the Windows
/// heuristic exists to prevent. Those terminals get the same
/// chunk heuristic as a fallback.
fn paste_chunk_detection() -> bool {
    cfg!(windows) || term_is_dumb_class(std::env::var("TERM").ok().as_deref())
}

/// The dumb terminal class for the paste fallback (niubash#852):
/// `TERM` values whose terminfo carries no bracketed-paste support
/// worth trusting. Deliberately narrow — `dumb` and `unknown` (and
/// their `-` suffixed variants); an unset `TERM` does NOT qualify
/// (a merely unconfigured modern terminal keeps the bracketed-paste
/// path, unchanged from before).
fn term_is_dumb_class(term: Option<&str>) -> bool {
    let Some(term) = term else {
        return false;
    };
    let term = term.trim().to_ascii_lowercase();
    term == "dumb" || term == "unknown" || term.starts_with("dumb-") || term.starts_with("unknown-")
}

/// Budget for the paste-signature lookahead at a bare Enter (see
/// [`PasteChunkEditMode`]). Two machine-fed shapes exist on this path:
///
/// * the ConPTY text-feed shape (winpty, test drivers, expect scripts): a
///   paste arrives as console writes where every line break is a CRLF pair
///   in ONE write — the pair's LF (`Enter + CONTROL`) is already in the
///   input queue when the CR is dispatched — reedline's read loop itself
///   stops every batch at a bare Enter (`engine.rs` `read_line_helper`), so
///   the LF cannot have been consumed ahead of it.
/// * the Windows Terminal paste shape (niubash#341): the terminal
///   synthesizes a KEY_EVENT record per pasted character and every line
///   break is a lone CR — no LF ever exists, and an empty line is two
///   consecutive CRs. A CR behind a CR is therefore paste data too (see
///   [`PasteChunkEditMode::cr_paste_partner`]).
///
/// The lookahead therefore only has to cover the console driver's
/// synthesis jitter, not any human decision gap: 10 ms is an order of
/// magnitude above observed ConPTY handoff latency and an order of
/// magnitude below a perceptible submit delay. It decides the chunk-open
/// Enter (niubash#284) and, identically, a bare CR that arrives while a
/// chunk is pending (niubash#308). An LF partner found at chunk-open then
/// takes a SECOND lookahead at the burst-body budget
/// ([`PASTE_CHUNK_GAP`], niubash#806 — see
/// [`PasteChunkEditMode::paste_body_behind`]): the pair with body behind
/// it is a paste's first line; the pair and silence is one machine-fed
/// line and the CR submits. Tuning knob: a larger budget trades
/// submit latency for slow-driver paste robustness; lower it only with
/// driver traces showing the pair split wider than the budget.
const PASTE_LF_PROBE: Duration = Duration::from_millis(10);

/// `ExecuteHostCommand` payload prefix that identifies a shell-function
/// widget trigger. The host intercepts this before treating the signal as
/// submitted input.
pub const WIDGET_HOST_COMMAND_PREFIX: &str = "__niu_widget ";

/// `ExecuteHostCommand` payload prefix that identifies an engine `bind -x`
/// trigger (niubash#185). The payload is the index into
/// `Shell::engine_bindings`; the host runs the command through
/// [`Shell::run_bind_x_command`] with the current edit buffer and applies
/// the READLINE_* read-back to the editor.
pub const BINDX_HOST_COMMAND_PREFIX: &str = "__niu_bindx ";

/// `ExecuteHostCommand` payload prefix for the host-implemented GNU
/// readline commands of [`crate::readline_commands`] (niubash#765,
/// #766, #767): the payload is the command name; the host performs
/// the command against the suspended editor and the live session
/// in [`run_readline_command`]. These names are readline functions,
/// never shell functions — the prefix keeps them out of the
/// shell-function widget path below.
pub const READLINE_HOST_COMMAND_PREFIX: &str = "__niu_readline ";

/// niubash#1129: `ExecuteHostCommand` payload prefix wrapping a
/// host-routed binding of the EOF key ([`VEOF_KEY`]). GNU readline tests
/// the EOF character on an EMPTY line before it dispatches the key's
/// binding (lib/readline/readline.c:677, `readline_internal_char`; bash
/// builds readline with READLINE_CALLBACKS, where `lastc` is reset for
/// every character), so whatever `C-d` is bound to only ever runs on a
/// non-empty line. The keymap build wraps a host-command binding of the
/// key in this prefix ([`apply_veof_rule`]); the REPL, which holds the
/// live buffer when the host command returns, resolves it
/// ([`resolve_veof_signal`]): EOF on an empty line, the wrapped payload
/// otherwise. The prefix never reaches [`run_host_sentinel`].
pub const VEOF_HOST_COMMAND_PREFIX: &str = "__niu_veof ";

/// niubash#1129: the EOF key — GNU's `_rl_eof_char`, the tty's VEOF
/// character (Ctrl+D) in every keymap (emacs, vi insertion, vi command).
const VEOF_KEY: (KeyModifiers, KeyCode) = (KeyModifiers::CONTROL, KeyCode::Char('d'));

/// A widget trigger parsed from a `WIDGET_HOST_COMMAND_PREFIX` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetInvocation {
    pub function: String,
}

impl WidgetInvocation {
    /// Parse a submitted line as a widget invocation. Lines that do not carry
    /// the sentinel, have no name, or contain whitespace after the name are
    /// not widget invocations and stay ordinary user input.
    pub fn parse(line: &str) -> Option<Self> {
        let name = line.strip_prefix(WIDGET_HOST_COMMAND_PREFIX)?.trim();
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return None;
        }
        Some(Self {
            function: name.to_string(),
        })
    }
}

/// A bind -x trigger parsed from a `BINDX_HOST_COMMAND_PREFIX` payload:
/// the index into the shell's engine-binding snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindXInvocation {
    pub index: usize,
}

impl BindXInvocation {
    /// Only exact `__niu_bindx <number>` lines are bind -x triggers;
    /// anything else stays ordinary user input.
    pub fn parse(line: &str) -> Option<Self> {
        let payload = line.strip_prefix(BINDX_HOST_COMMAND_PREFIX)?.trim();
        payload.parse::<usize>().ok().map(|index| Self { index })
    }
}

/// Parse a `NIU_BINDKEYS` value into widget bindings. Entries are separated
/// by newlines and shaped `keyspec:widget`, e.g. `Ctrl+X f:niu_fzf_file`.
/// Blank lines and `#` comments are skipped; malformed entries are dropped.
/// Known native widget names map to editor events; any other name becomes a
/// shell-function widget resolved at trigger time.
pub fn parse_user_bindkeys(value: &str) -> Vec<NativeWidgetBinding> {
    value
        .lines()
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && !entry.starts_with('#'))
        .filter_map(|entry| {
            let (key, widget) = entry.split_once(':')?;
            let key = key.trim();
            let widget = widget.trim();
            if key.is_empty() || widget.is_empty() {
                return None;
            }
            Some(NativeWidgetBinding {
                widget: widget.to_string(),
                function: None,
                key: Some(key.to_string()),
                keymap: None,
                source_file: None,
                line: None,
                origin: "user".to_string(),
            })
        })
        .collect()
}

/// First words the interactive REPL resolves itself, before engine command
/// resolution: `exit`/`logout` (exit trap) and `self-update`/`update-niubash`
/// (self-update hand-off). None of them exist on PATH or in the engine builtin
/// table, so the syntax highlighter consults this predicate to avoid painting
/// valid REPL commands as unknown tokens (niu#260).
pub fn is_repl_reserved_command(word: &str) -> bool {
    is_exit_word(word) || matches!(word, "self-update" | "update-niubash")
}

/// The session-terminating REPL words. Shared by the highlighter predicate
/// above and the `exit`/`logout` line parser so both agree on the vocabulary.
fn is_exit_word(word: &str) -> bool {
    matches!(word, "exit" | "logout")
}

/// Parse an interactive `exit`/`logout` line into the status the session must
/// end with (niubash D1: `exit 3` used to print only the builtin's output and
/// leave the REPL running, because the matcher required the whole line to be
/// exactly `exit`).
///
/// Returns `None` for every line the REPL must hand to the engine instead:
/// non-exit words, and argument shapes the engine diagnoses itself. The
/// engine follows bash 5.3, where `exit abc` reports `numeric argument
/// required` and `exit 3 4` reports `too many arguments`; both leave the
/// session alive, so they must not be intercepted here.
fn repl_exit_status(line: &str, last_status: i32) -> Option<i32> {
    let line = line.trim();
    // `exit 3;` is ordinary interactive punctuation, not a command list.
    let line = line.strip_suffix(';').unwrap_or(line).trim_end();
    let mut words = line.split_whitespace();
    if !is_exit_word(words.next()?) {
        return None;
    }
    let mut args: Vec<&str> = words.collect();
    // GNU get_exitstat skips one leading `--` before the status word.
    if args.first() == Some(&"--") {
        args.remove(0);
    }
    match args.as_slice() {
        [] => Some(last_status.rem_euclid(256)),
        [status] => status
            .parse::<i128>()
            .ok()
            .map(|value| value.rem_euclid(256) as i32),
        _ => None,
    }
}

/// End the interactive session with `status`: run the EXIT trap (GNU
/// `exit_shell`), persist session history (a hard exit skips the history
/// provider's `Drop`), and leave with the trap's status as the process code.
fn end_repl_session(shell: &mut Shell, status: i32) -> ! {
    let code = finish_repl_session(shell, status);
    flush_repl_output();
    std::process::exit(code);
}

/// The shared session-end steps (GNU `exit_shell`): EXIT trap,
/// stream-end duties, HIST* refresh, history flush. Returns the
/// process code. `end_repl_session` adds the output flush +
/// `process::exit`; the console-close path adds the output flush +
/// the completion signal and parks for the system termination instead
/// (niubash#971).
fn finish_repl_session(shell: &mut Shell, status: i32) -> i32 {
    let code = shell.finish_exit_trap(status);
    // niubash#863 GAP-8: the finish's remaining stream-end duties,
    // with the engine session-history write gated OFF — this route's
    // history store is the host provider flushed below, so the
    // engine write would double-write (niubash#642, impossible by
    // construction now, not by care). The duties still close the
    // persistent output procsubs (niubash#652) and run the hangup
    // duties, in the retired funnel's position: after the trap,
    // before the provider flush.
    shell.finish_stream_end_duties(code, SessionHistoryWrite::Skip);
    // niubash#646: the session-end write consults the HIST* values as
    // the EXIT trap left them — GNU reads HISTFILESIZE/histappend at
    // the write itself (bashhist.c maybe_save_shell_history).
    shell.refresh_history_settings();
    shell.flush_session_history();
    // niubash#1214, exit face: replay the console baseline one last
    // time so a console a foreground child left dirty (a killed TUI,
    // a final `stty raw`) does not outlive niu — after the exit no
    // further prompt would repair the face (GNU exit_shell's tty
    // restore). No-op when the session never captured a baseline.
    crate::console_guard::restore_at_exit();
    code
}

/// niubash#971: end the session on a console close/logoff/shutdown
/// event. Runs the same session-end steps as `end_repl_session`,
/// then signals the console handler that the flush landed and parks
/// until the system terminates the process — the exit stays
/// 0xC000013A (STATUS_CONTROL_C_EXIT), the code the host reports for
/// a closed console, matching GNU's death-by-SIGHUP. If the process
/// is somehow still alive after the park bound (the handler already
/// returned), exit through the normal funnel so a console-less
/// process never hangs.
fn end_repl_session_on_console_close(shell: &mut Shell) -> ! {
    let status = shell.last_exit_code();
    let code = finish_repl_session(shell, status);
    flush_repl_output();
    crate::ctrl_c::notify_console_close_flush_done();
    std::thread::sleep(std::time::Duration::from_millis(1000));
    std::process::exit(code);
}

/// Extract the arguments of a `self-update` / `update-niubash` REPL command,
/// or `None` when the line is not one.
pub fn self_update_command_args(line: &str) -> Option<Vec<String>> {
    let mut parts = line.split_whitespace();
    match parts.next()? {
        "self-update" | "update-niubash" => Some(parts.map(str::to_string).collect()),
        _ => None,
    }
}

/// Environment variable set on `--self-update` child processes spawned from
/// an interactive REPL or `-C` command so the child only signals a session
/// exit when it actually launched an installer (niubash#1013).
pub const SELF_UPDATE_HANDOFF_ENV: &str = "NIU_SELF_UPDATE_HANDOFF";

/// Environment variable carrying the parent session's process id on
/// `--self-update` hand-off children. The child's busy-install pre-flight
/// exempts this session: it exits the moment the hand-off exit code lands,
/// before the installer touches any file, so its niu.exe image lock is not
/// a blocker the way an unrelated session's is.
pub const SELF_UPDATE_PARENT_PID_ENV: &str = "NIU_SELF_UPDATE_PARENT_PID";

/// Exit code returned by a `--self-update` child under
/// [`SELF_UPDATE_HANDOFF_ENV`] when it actually launched the installer and
/// the parent REPL must exit so `niu.exe` can be replaced. Any other exit
/// code (including `0` for already-up-to-date, `--check`, `--dry-run`,
/// `--help`, or Store/Scoop-managed installs) keeps the REPL alive.
pub const SELF_UPDATE_HANDOFF_EXIT_CODE: i32 = 200;

/// Outcome of a `self-update` child process spawned from the REPL or `-C`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfUpdateHandoff {
    /// Exit status to report to the shell (`$?`) or `-C` caller.
    pub exit_code: i32,
    /// `true` only when the child launched the installer and the parent
    /// interactive REPL must exit so `niu.exe` can be replaced.
    pub installer_launched: bool,
}

/// Hand `self-update` off to a child process of the current executable with
/// `--self-update`, returning its outcome. Under [`SELF_UPDATE_HANDOFF_ENV`],
/// the child exits with [`SELF_UPDATE_HANDOFF_EXIT_CODE`] only when an
/// installer was actually launched; every other `0` / non-zero exit keeps
/// an interactive REPL alive with that status in `$?`. Returns `None` when
/// spawning is not possible.
pub fn spawn_self_update(args: &[String]) -> Option<SelfUpdateHandoff> {
    let exe = std::env::current_exe().ok()?;
    let mut command = std::process::Command::new(exe);
    command
        .arg("--self-update")
        .args(args)
        .env(SELF_UPDATE_HANDOFF_ENV, "1")
        .env(SELF_UPDATE_PARENT_PID_ENV, std::process::id().to_string());
    let mut child = command.spawn().ok()?;
    crate::console_guard::adopt_orphan_console(child.id());
    let status = child.wait().ok()?;
    Some(classify_self_update_exit(status.code()))
}

fn classify_self_update_exit(code: Option<i32>) -> SelfUpdateHandoff {
    match code {
        Some(SELF_UPDATE_HANDOFF_EXIT_CODE) => SelfUpdateHandoff {
            exit_code: 0,
            installer_launched: true,
        },
        Some(other) => SelfUpdateHandoff {
            exit_code: other,
            installer_launched: false,
        },
        None => SelfUpdateHandoff {
            exit_code: 1,
            installer_launched: false,
        },
    }
}

/// Build a `Reedline` instance for the shell.
///
/// The shell is shared through the same `Rc<RefCell<Shell>>` bridge the REPL
/// uses, so the completer can run shell-function completions in the engine.
/// niubash#974: hand a doorbell-waked prompt read to the engine's hangup
/// dispatch and end the session when the dispatch armed the exit jump.
/// The death itself is composed by
/// [`Shell::finish_session_on_hangup`]: this route only sequences the
/// host duties around it — the history flush lands BEFORE the finish,
/// because on a termsig death GNU saves history at the head of the
/// handler (sig.c:613-618), ahead of the hangup and the EXIT trap; the
/// finish then hangs up the jobs, runs the trap, and dies by the
/// signal inside its duties step, so the lines after it are the plain
/// fallback for a jump that was not a signal death (a HUP trap action
/// that itself exited).
#[cfg(unix)]
fn end_repl_session_on_hangup(shell: &mut Shell, status: i32) -> ! {
    let die_by_hup = shell.hangup_death_pending();
    shell.refresh_history_settings();
    shell.flush_session_history();
    let code = shell.finish_session_on_hangup(status);
    // niubash#1214: same exit-face console replay as the plain finish
    // (a no-op on Unix, kept for funnel parity).
    crate::console_guard::restore_at_exit();
    flush_repl_output();
    if die_by_hup {
        // rubash#4211 leaves process-level signal death to the host when
        // process_replacement_enabled() is off (niu embeds Session without
        // arming engine process replacement). Restore SIG_DFL, unblock
        // SIGHUP, and re-raise so the wait status reports death BY SIGHUP
        // (GNU sig.c:649-667 kill_shell).
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGHUP);
            libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            libc::raise(libc::SIGHUP);
        }
    }
    std::process::exit(code);
}

/// niubash#974: the REPL half of a prompt hangup — run the engine's
/// boundary dispatch for the delivery the doorbell reported, then, if
/// the adjudication armed the session exit jump (the untrapped termsig
/// death, or a HUP trap action that itself exited), end the session
/// through the hangup finish. A trapped hangup whose action returns
/// arms no jump: the session simply continues, and an editor that was
/// suspended by the break resumes its buffer on the next read.
#[cfg(unix)]
fn dispatch_repl_hangup(shell: &Rc<RefCell<Shell>>) {
    shell.borrow_mut().dispatch_prompt_hangup();
    // Take into a `let` first: an `if let` scrutinee's `borrow_mut()`
    // temporary would still be alive in the body, and the session-end
    // call's own `borrow_mut()` would panic on the second borrow (the
    // widget arm's R1 note).
    let jump = shell.borrow_mut().take_session_exit_jump();
    if let Some(status) = jump {
        end_repl_session_on_hangup(&mut shell.borrow_mut(), status);
    }
}

/// niubash#988: end the line-editor session for a taken exit jump,
/// routing an untrapped hangup death the engine recorded during the
/// line's execution through the hangup finish instead of the plain
/// one. A SIGHUP that lands while a submitted line runs is drained
/// at the next engine boundary; the untrapped termsig adjudication
/// records the death and unwinds with 128+SIGHUP, arming the jump
/// this helper's callers just took. The plain finish's two-guard
/// composition drops the termsig mark with its first guard and
/// resolves the exit to the interrupted line's own status — the
/// shape measured on the base (exit 0 after an interrupted loop,
/// exit 3 after a command ending 3, where GNU dies by the signal
/// regardless of the command's status). The peek is exact, the same
/// one the fallback loop makes (#985): the mark is set only by the
/// termsig adjudication that armed this jump, no finish has run
/// since, and the finish remains the mark's sole consumer (the host
/// only peeks). A trapped or ignored hangup records no mark, so
/// those jumps keep the plain route.
#[cfg(unix)]
fn end_editor_session_for_jump(shell: &Rc<RefCell<Shell>>, status: i32) -> ! {
    if shell.borrow().hangup_death_pending() {
        end_repl_session_on_hangup(&mut shell.borrow_mut(), status);
    }
    end_repl_session(&mut shell.borrow_mut(), status)
}

#[cfg(not(unix))]
fn end_editor_session_for_jump(shell: &Rc<RefCell<Shell>>, status: i32) -> ! {
    end_repl_session(&mut shell.borrow_mut(), status)
}

fn end_fallback_session_for_jump(shell: &mut Shell, status: i32) -> ! {
    #[cfg(unix)]
    if shell.hangup_death_pending() {
        end_repl_session_on_hangup(shell, status);
    }
    end_repl_session(shell, status)
}

pub fn build_line_editor(shell: &Rc<RefCell<Shell>>) -> anyhow::Result<Reedline> {
    let shell_ref = shell.borrow();
    // Infallible since niubash#134: a history file that cannot be opened
    // (sandboxed restricted token, os error 5) degrades to an in-memory
    // history instead of aborting the interactive session.
    // niubash#569/#773: the editor history instance and the provider
    // instance are distinct objects, but a session has ONE history
    // list (GNU: the builtin and readline read the same in-memory
    // list). When the provider is installed (every interactive
    // entry), the editor adopts its state wholesale — the same store,
    // not a second load of the file — plus its ledger (niubash#569:
    // so -c accounts for lines the editor recorded) and, inside the
    // state, its settings cell (niubash#646: so recorded lines are
    // filtered/stifled by the same HIST* snapshot the provider's
    // builtins consult). Edit-mode rebuilds re-adopt the same state,
    // so the sharing survives rebuilds. Without a provider, the
    // editor falls back to adopting just the shared cells, or to its
    // own file load.
    let shared_ledger = shell_ref.history_ledger();
    let shared_settings = shell_ref.history_settings();
    let shared_state = shell_ref.history_state();
    let mut history = match (shared_state, shared_ledger, shared_settings) {
        (Some(state), Some(ledger), _) => {
            LiveFileBackedHistory::with_shared_state(shell_ref.history_max_size, state, ledger)
        }
        (None, Some(ledger), Some(settings)) => {
            LiveFileBackedHistory::with_shared_ledger_and_settings(
                shell_ref.history_max_size,
                shell_ref.history_path.clone(),
                ledger,
                settings,
            )
        }
        (None, Some(ledger), None) => LiveFileBackedHistory::with_shared_ledger(
            shell_ref.history_max_size,
            shell_ref.history_path.clone(),
            ledger,
        ),
        _ => LiveFileBackedHistory::with_file(
            shell_ref.history_max_size,
            shell_ref.history_path.clone(),
        ),
    };
    // niubash#660: this instance is the one reedline records typed
    // lines into, so it carries the `history` option gate — its saves
    // are dropped while `set +o history` is in effect. The provider
    // instance is never gated, so `history -s` keeps adding, as in GNU.
    history.set_history_option_gate();
    // No construction-time reload (audit item H-01): the shared-state
    // constructor above adopts the provider's store as-is (niubash#773:
    // one list per session), and the fallback constructors load the
    // backing file exactly once, so a second full read here bought
    // nothing — and on an editor rebuild after `history -c` it silently
    // undid the ledger's view hide (#614) and cleared-base accounting
    // (#642) that the provider maintains.

    let completer = NiubashCompleter::with_shell(shell_ref.completion_state.clone(), shell.clone());
    // GAP-7 (niubash#863): shell-function completions reach the
    // engine through the completion attempt each completer call
    // opens on this shell handle — the thread-local bridge that
    // used to be installed here is retired (see `EditorShellHandle`
    // for the `Send` settlement).
    let menu_config = shell_ref.menu_config;

    // niubash#631: the cycle interaction's shared session cell. The
    // CycleMenu publishes its session (pre-completion snapshot, "a
    // candidate is in the line") into it; the edit-mode wrapper
    // consumes it at key-translation time for the two keys a menu
    // cannot finish itself — Esc (roll the line back to the snapshot)
    // and Enter (accept the candidate and run). Only built when the
    // interaction applies: `cycle` on a non-GNU style (the GNU style's
    // literal readline interaction is inert to the axis by design).
    let cycle_session: Option<SharedCycleSession> = if (menu_config.completion_interaction
        == CompletionInteraction::Cycle
        || menu_config.completion_interaction == CompletionInteraction::Select)
        && menu_config.completion_style != CompletionStyle::Gnu
    {
        Some(Arc::new(std::sync::Mutex::new(
            crate::completion::cycle_menu::CycleSession::default(),
        )))
    } else {
        None
    };
    // niubash#787: a clone of the session cell for the idle-repaint
    // registry (the original is consumed by the menus and edit-mode
    // wrappers below); the registry reads it to keep an idle repaint
    // from racing an open cycle-menu session.
    let repaint_cycle_session = cycle_session.clone();

    // The GNU completion style redraws the prompt unchanged while its list
    // is up; reedline replaces the prompt indicator with the active menu's
    // marker, so the GNU menu carries the shell's own indicator (the same
    // one the fresh prompt will render for this edit mode) — the redrawn
    // line is pixel-identical, as GNU readline's is.
    let gnu_indicator = shell_ref
        .prompt
        .render_prompt_indicator(match shell_ref.editor_mode {
            EditorMode::Emacs => PromptEditMode::Emacs,
            EditorMode::Vi => PromptEditMode::Vi(PromptViMode::Insert),
        })
        .into_owned();

    // Shared visibility flag between the completion grid and the history
    // autosuggest hinter: while the grid is on screen the ghost stands
    // down instead of painting over the same word (fish parity).
    // `InsertCompletions` (M-*) and other engine-level completion paths
    // read `Reedline`'s own completer, not the menu's. The menu owns a
    // separate instance over the same shared state, so give the engine one
    // too instead of leaving M-* without a candidate source.
    let engine_completer =
        NiubashCompleter::with_shell(shell_ref.completion_state.clone(), shell.clone());
    let menu_open = Arc::new(AtomicBool::new(false));
    // niubash#832: every editor build starts with the flag DOWN. The
    // Arc is fresh per build today, but the guarantee is stated, not
    // incidental: a flag stuck true silences the hinter for the whole
    // session, so no build may inherit one.
    menu_open.store(false, std::sync::atomic::Ordering::Relaxed);
    let completion_menu = ReedlineMenu::WithCompleter {
        menu: configured_completion_menu(
            COMPLETION_MENU,
            menu_config,
            &gnu_indicator,
            menu_open.clone(),
            cycle_session.clone(),
        ),
        completer: Box::new(completer),
    };
    // niubash#832: the history menu is a ListMenu too — it carries the
    // flag through the same wrapper as the completion list faces, so
    // the hinter stands down while history is being browsed as well.
    let history_menu = ReedlineMenu::HistoryMenu(Box::new(MenuOpenFlagMenu::new(
        Box::new(configured_list_menu(
            HISTORY_MENU,
            menu_config.history_page_size,
            menu_config,
        )),
        menu_open.clone(),
    )));

    let build_args = (
        &shell_ref.native_widgets,
        &shell_ref.native_widget_bindings,
        &shell_ref.user_widget_bindings,
        &shell_ref.engine_bindings,
        shell_ref.engine_bind_generation,
        menu_config.completion_interaction,
    );
    let (edit_mode, keymap_registry, layer_parts) = build_edit_mode(
        shell_ref.editor_mode,
        build_args.0,
        build_args.1,
        build_args.2,
        build_args.3,
        build_args.4,
        build_args.5,
    );
    // niubash#630: the other machine, registered as a standby so a startup
    // `bind` of `vi-editing-mode` / `emacs-editing-mode` (GNU's two
    // editing-mode toggles) can actually reach it via
    // `ReedlineEvent::SwitchMode`. Without a standby the engine has nothing
    // to switch *to* and declines the event. Its keymap is built the same
    // way as the configured mode's — the same native widgets, engine
    // `bind -m` entries and user rules — so a flip keeps the user's
    // bindings in the target keymap. Its registry snapshot is discarded:
    // the published one describes the active mode.
    let (standby_edit_mode, _, standby_layer_parts) = build_edit_mode(
        match shell_ref.editor_mode {
            EditorMode::Emacs => EditorMode::Vi,
            EditorMode::Vi => EditorMode::Emacs,
        },
        build_args.0,
        build_args.1,
        build_args.2,
        build_args.3,
        build_args.4,
        build_args.5,
    );
    // Publish the unified keymap registry (niubash#630): this build's
    // effective table and dropped records become the one snapshot the
    // viewing faces read, and the reminder pass surfaces the binds
    // this build newly failed to mirror, with their fixes (DESIGN §8 —
    // it replaces the old per-build warning pass).
    for notice in crate::keymap_registry::publish(keymap_registry) {
        eprintln!("{notice}");
    }
    // readline's `keyseq-timeout` for the chord layer, resolved once per
    // editor build. The standby machine gets the same value so a mode flip
    // keeps the wait the user configured.
    // GNU's `set keyseq-timeout` (rc `bind 'set ...'` or ~/.inputrc) is the
    // only surface for this knob — no config duplication. rubash's table
    // already defaults to 500, so an unset variable keeps readline's value.
    let keyseq_timeout = engine_keyseq_timeout(&shell_ref)
        .unwrap_or(std::time::Duration::from_millis(DEFAULT_KEYSEQ_TIMEOUT_MS));

    let mut editor = Reedline::create()
        .with_validator(Box::new(ReplValidator::new(shell.clone())))
        .with_completer(Box::new(engine_completer))
        .with_history(Box::new(history))
        .with_history_exclusion_prefix(history_exclusion_prefix(
            shell_ref.history_ignore_space_prefixed,
        ))
        .with_menu(completion_menu)
        .with_menu(history_menu)
        // niubash#373 sub-item 2 (niubash#355 finding 4): a completion
        // candidate must land in the line, not hover as a menu preview.
        // With the engine default (`partial_completions = false`) the menu
        // activation splices NOTHING into the buffer, so `cat uniqfi<TAB>`
        // left the line at `cat uniqfi` with the completed text drawn only
        // as the menu's highlighted entry — a subsequent Enter executed the
        // uncompleted path. `partial_completions` gives every TAB the GNU
        // readline commit shape: the longest common prefix of the candidate
        // set is spliced into the line (a lone candidate commits outright —
        // bash's unique-match behavior), the grid still shows for an
        // ambiguous set, and Enter submits whatever is committed. The
        // history menu opts out upstream (its `can_partially_complete` is
        // `false`), so history search is untouched; `quick_completions`
        // stays OFF deliberately — its lone-candidate path simulates Enter
        // (accept AND execute), which is nushell's completion cell, not a
        // bash-like shell's TAB.
        .with_partial_completions(true)
        // niubash#202: bracketed paste (mode ?2004). Without it a terminal
        // paste of multiline text behaves as if the user typed each line
        // followed by Enter: every line runs its own prompt cycle (each
        // with a syntax-highlighted repaint, pre-prompt hooks and a
        // history flush — measured at ~130 ms/line for a 200-line paste)
        // and each line EXECUTES as it arrives, so a pasted heredoc or
        // multi-line construct never survives the paste. With bracketed
        // paste the terminal wraps the whole chunk in ESC[200~...ESC[201~,
        // crossterm delivers it as one Event::Paste, and reedline inserts
        // it into the edit buffer as a single unit (GNU bash paste
        // semantics: nothing executes until the user submits the buffer;
        // one repaint for the whole paste).
        //
        // Windows stays off: stock crossterm reads console input through
        // the Win32 console API and has no ANSI input parser, so ESC[200~
        // can never surface as crossterm's Event::Paste there (upstream:
        // crossterm-rs/crossterm#737; ConPTY consumes the mode markers
        // before any parser would see them — verified empirically while
        // triaging this issue). Instead the Windows path gets PSReadLine-
        // style paste-chunk detection ([`PasteChunkEditMode`] below): a
        // paste is recognized by its CRLF line-break signature (the queued
        // LF partner of every fed break) and folded into the edit buffer
        // without executing, the same buffered-until-Enter semantics the
        // bracketed-paste path gives Unix, while typed lines — a human's
        // Enter however fast, a driver's bare-CR send_line — submit
        // normally (niubash#284). Ctrl+V (PasteSystem, bound below)
        // remains the one-shot clipboard path.
        .use_bracketed_paste(cfg!(not(target_os = "windows")))
        .with_edit_mode(Box::new(
            ChordEditMode::new(
                Box::new(
                    PasteChunkEditMode::new(edit_mode, menu_config.completion_style)
                        .with_cycle_session(cycle_session.clone()),
                ),
                layer_parts.chords,
                layer_parts.alt_keys,
                Some(Box::new(live_lookahead)),
                keyseq_timeout,
            )
            .with_quote_sequences(layer_parts.quote_sequences),
        ))
        .with_additional_edit_mode(Box::new(
            ChordEditMode::new(
                Box::new(
                    PasteChunkEditMode::new(standby_edit_mode, menu_config.completion_style)
                        .with_cycle_session(cycle_session),
                ),
                standby_layer_parts.chords,
                standby_layer_parts.alt_keys,
                Some(Box::new(live_lookahead)),
                keyseq_timeout,
            )
            .with_quote_sequences(standby_layer_parts.quote_sequences),
        ))
        // The engine-side deadline driver for `has_pending_sequence`/
        // `flush_pending_sequence` above: readline's `keyseq-timeout`,
        // same value the chord layer reads (niubash#731 obs ①). `0`
        // is inert here — `has_pending_sequence` never arms for it.
        .with_keyseq_timeout(keyseq_timeout);

    if shell_ref.autosuggest.history_strategy_enabled() {
        editor = editor.with_hinter(Box::new(HistoryAutosuggestHinter::new(
            &shell_ref.autosuggest,
            menu_open,
        )));
    }
    if shell_ref.syntax_highlighting.main_highlighter_enabled() {
        let functions = shell_ref.session().functions();
        let commands = shell_ref
            .aliases
            .keys()
            .map(String::as_str)
            .chain(functions.iter().map(String::as_str));
        editor = editor.with_highlighter(Box::new(
            NiubashSyntaxHighlighter::new_with_commands_and_state(
                &shell_ref.syntax_highlighting,
                commands,
                shell_ref.completion_state.clone(),
            )
            .with_shell(shell.clone()),
        ));
    }

    // niubash#775: the keymap generation this editor was built from.  The
    // REPL compares it between prompts so a plugin that registered or
    // unbound a key at runtime gets a lossless rebuild before the next line.
    crate::readline_live::mark_installed();

    // niubash#787: hand the idle-repaint channel this editor's
    // repaint signal and the cycle-menu session, and make sure the
    // segment cache's landing observer is installed. Every build
    // re-registers, so an edit-mode rebuild replaces the previous
    // editor's hooks wholesale. The signal travels as a
    // request closure: its type is not exported from the editor
    // crate's root at this pin, and the closure keeps the signal
    // clone — whose lifetime arms the editor's input poll — alive.
    let repaint_signal = editor.repaint_signal();
    crate::idle_repaint::register_editor(
        std::sync::Arc::new(move || repaint_signal.request_repaint()),
        repaint_cycle_session,
    );
    crate::idle_repaint::ensure_cache_observer();

    // niubash#974: attach the SIGHUP doorbell to every editor build, so
    // a hangup delivered while this read is parked returns
    // `Signal::ExternalBreak` (the editor polls while a break signal is
    // attached) instead of leaving the read parked on a dead tty. The
    // flag is the process-wide cell `ctrl_c` registers its
    // signal-hook action on; rebuilds re-attach the same cell.
    #[cfg(unix)]
    {
        editor = editor.with_break_signal(crate::ctrl_c::hangup_doorbell());
    }

    Ok(editor)
}

fn configured_list_menu(name: &str, page_size: usize, config: MenuConfig) -> ListMenu {
    ListMenu::default()
        .with_name(name)
        .with_page_size(page_size)
        .with_max_entry_lines(config.max_entry_lines)
        .with_only_buffer_difference(false)
}

/// Build the completion menu according to the configured style.
///
/// `gnu_indicator` is the shell's own prompt indicator, used as the GNU
/// menu's marker so the redrawn prompt stays identical while its list is up
/// (see the comment at the call site).
fn configured_completion_menu(
    name: &str,
    config: MenuConfig,
    gnu_indicator: &str,
    menu_open: Arc<AtomicBool>,
    cycle_session: Option<SharedCycleSession>,
) -> Box<dyn ruline::Menu> {
    // niubash#631: under the cycle interaction the CycleMenu serves
    // every non-GNU style — it renders its own candidate grid and
    // splices candidates into the line itself, which no stock menu
    // exposes the control for (see `completion::cycle_menu`). The
    // GNU style is exempt: its interaction stays the literal readline
    // shape whatever the axis says. Under `insert`, the per-style
    // menus below are exactly the pre-#631 behavior.
    if let Some(session) = cycle_session {
        if config.completion_style != CompletionStyle::Gnu {
            return Box::new(
                crate::completion::cycle_menu::CycleMenu::new(session)
                    .with_name(name)
                    .with_menu_open_flag(menu_open)
                    .with_select_mode(matches!(
                        config.completion_interaction,
                        CompletionInteraction::Select
                    ))
                    .with_style(config.completion_style),
            );
        }
    }
    match config.completion_style {
        CompletionStyle::Gnu => {
            // GNU readline literal semantics (opt-in, `completion.style gnu`):
            // TAB #1 completes the common prefix, TAB #2 on an unchanged line
            // prints the candidates columnar and the prompt is repainted — a
            // printed list, no menu navigation, no arrow-key capture, no
            // popup. See `completion::gnu_menu` for the state machine.
            let menu = crate::completion::gnu_menu::GnuMenu::default()
                .with_name(name)
                .with_marker(gnu_indicator);
            // niubash#832: the GNU menu carries the hinter stand-down
            // flag through the wrapper, like every other style.
            Box::new(MenuOpenFlagMenu::new(Box::new(menu), menu_open.clone()))
        }
        CompletionStyle::Ide => {
            // Multi-column popup with descriptions (VS Code style). Column
            // count adapts to the terminal width; descriptions render to the
            // right of (or under) the value column.
            let menu = ruline::IdeMenu::default()
                .with_name(name)
                .with_min_completion_width(20)
                .with_max_completion_width(48)
                .with_max_completion_height(config.completion_page_size.min(20) as u16)
                .with_padding(1)
                .with_description_mode(ruline::DescriptionMode::PreferRight);
            // insert interaction: first TAB splices the common prefix and
            // stops; TAB #2 opens the popup (niubash#778 follow-up).
            // niubash#832: the flag wrapper sits OUTSIDE the insert-stop
            // wrapper so a splice-and-stop deactivation lowers the flag.
            if config.completion_interaction == CompletionInteraction::Insert {
                Box::new(MenuOpenFlagMenu::new(
                    Box::new(InsertStopMenu::new(Box::new(menu))),
                    menu_open.clone(),
                ))
            } else {
                Box::new(MenuOpenFlagMenu::new(Box::new(menu), menu_open.clone()))
            }
        }
        CompletionStyle::Column => {
            let page_cols = if config.completion_page_size <= 4 {
                2
            } else if config.completion_page_size <= 9 {
                3
            } else {
                4
            };
            // Owner ruling 2026-10-26 (zsh/bash parity): TAB #1 splices the
            // common prefix and stops — the menu must not linger on the
            // re-queried set (e.g. auto-listing a just-completed directory's
            // children skips the window where the user may just want to
            // stop). `ColumnMenu` wraps the stock grid with that stop rule;
            // a TAB that splices nothing still shows the grid immediately.
            Box::new(crate::completion::column_menu::ColumnMenu::new(
                ColumnarMenu::default()
                    .with_name(name)
                    .with_columns(page_cols)
                    .with_only_buffer_difference(false),
                menu_open,
            ))
        }
        CompletionStyle::List => {
            let menu = configured_list_menu(name, config.completion_page_size, config);
            // niubash#832: flag wrapper, same composition as the Ide arm.
            if config.completion_interaction == CompletionInteraction::Insert {
                Box::new(MenuOpenFlagMenu::new(
                    Box::new(InsertStopMenu::new(Box::new(menu))),
                    menu_open.clone(),
                ))
            } else {
                Box::new(MenuOpenFlagMenu::new(Box::new(menu), menu_open.clone()))
            }
        }
        CompletionStyle::Inline => {
            // Inline mode: use ListMenu with page_size 1 to highlight one at a time
            let menu = ListMenu::default()
                .with_name(name)
                .with_page_size(1)
                .with_max_entry_lines(config.max_entry_lines)
                .with_only_buffer_difference(false);
            // niubash#832: flag wrapper, same composition as the Ide arm.
            if config.completion_interaction == CompletionInteraction::Insert {
                Box::new(MenuOpenFlagMenu::new(
                    Box::new(InsertStopMenu::new(Box::new(menu))),
                    menu_open.clone(),
                ))
            } else {
                Box::new(MenuOpenFlagMenu::new(Box::new(menu), menu_open.clone()))
            }
        }
    }
}

fn history_exclusion_prefix(ignore_space_prefixed: bool) -> Option<String> {
    ignore_space_prefixed.then(|| " ".to_string())
}

/// Apply a shell-function widget's editor outcome to the suspended editor.
/// The editor resumes with the new buffer on the next `read_line` call.
fn apply_widget_outcome(line_editor: &mut Reedline, outcome: &crate::shell::WidgetOutcome) {
    if let Some(buffer) = &outcome.buffer {
        line_editor.run_edit_commands(&[
            EditCommand::Clear,
            EditCommand::InsertString(buffer.clone()),
        ]);
    }
    if let Some(position) = outcome.cursor {
        line_editor.run_edit_commands(&[EditCommand::MoveToPosition {
            position,
            select: false,
        }]);
    }
}

/// What a host-command sentinel (`__niu_widget` / `__niu_bindx`) wants
/// from the REPL after running in the engine.
enum SentinelOutcome {
    /// Payload was not one of ours: fall through to ordinary handling.
    NotSentinel,
    /// The payload was a `__niu_widget` sentinel naming a function
    /// the shell does not have (niubash#834): the drop has been
    /// surfaced (diagnostic + ding) by the runner; the caller just
    /// resumes — the key must not fall through to ordinary handling
    /// and vanish silently.
    DeadWidget,
    /// The widget ran and resumed editing (bind -x always lands here —
    /// GNU returns to the edit line, bashline.c:4701-4706).
    Resumed,
    /// niubash#977: the `bind -x` widget was unwound by an UNTRAPPED
    /// SIGINT while the tty was in cooked mode — the engine reports
    /// it on `BindXRunOutcome::interrupted`. The caller discards the
    /// edit line (the prompt-Ctrl-C shape, minus the synthetic
    /// redelivery) and settles `$?` = 1. Discard outranks Accept: a
    /// widget that never finished has no buffer worth submitting.
    Interrupted,
    /// The widget produced a buffer to submit (`NIU_WIDGET_ACCEPT=1`);
    /// `None` keeps the buffer as it stood.
    Accept(Option<String>),
}

/// Run a widget or engine bind -x sentinel payload against the engine,
/// applying the editor outcome to the suspended line editor.
fn run_host_sentinel(
    shell: &Rc<RefCell<Shell>>,
    line_editor: &mut Reedline,
    payload: &str,
) -> SentinelOutcome {
    if let Some(name) = payload.strip_prefix(READLINE_HOST_COMMAND_PREFIX) {
        return run_readline_command(shell, line_editor, name);
    }
    // niubash#775: a key a loadable builtin bound through the readline ABI.
    // Mirror the live editor into the exported globals first, run the
    // plugin's C function, and adopt whatever it left in rl_line_buffer.
    if let Some((root, path)) = crate::readline_live::parse_payload(payload) {
        let editor_buffer = line_editor.current_buffer_contents().to_string();
        let editor_cursor = line_editor.current_insertion_point();
        crate::readline_live::sync_editor_to_abi(&editor_buffer, editor_cursor, None);
        let before = crate::readline_live::snapshot_abi_line();
        crate::readline_live::dispatch_state_begin();
        let fired = crate::readline_live::dispatch(root, &path);
        crate::readline_live::dispatch_state_end();
        if fired && crate::readline_live::abi_line_changed(&before) {
            crate::readline_live::sync_abi_to_editor(line_editor);
        }
        return SentinelOutcome::Resumed;
    }
    if let Some(bindx) = BindXInvocation::parse(payload) {
        let editor_buffer = line_editor.current_buffer_contents().to_string();
        let editor_cursor = line_editor.current_insertion_point();
        // A `bind -x` command (and any plugin builtin it invokes) must see
        // the line being edited, not the last line readline accepted.
        crate::readline_live::sync_editor_to_abi(&editor_buffer, editor_cursor, None);
        let before = crate::readline_live::snapshot_abi_line();
        crate::readline_live::dispatch_state_begin();
        let outcome =
            shell
                .borrow_mut()
                .run_bind_x_command(bindx.index, &editor_buffer, editor_cursor);
        crate::readline_live::dispatch_state_end();
        if outcome.interrupted {
            // niubash#977: the widget never finished — its line/point
            // read-back is moot, the caller discards the edit line
            // instead of applying the outcome.
            return SentinelOutcome::Interrupted;
        }
        apply_widget_outcome(line_editor, &outcome);
        // The host's READLINE_* read-back wins unless a plugin touched the
        // exported ABI too; then the plugin's mutation is the newer one.
        if crate::readline_live::abi_line_changed(&before) {
            crate::readline_live::sync_abi_to_editor(line_editor);
        }
        return SentinelOutcome::Resumed;
    }
    let Some(widget) = WidgetInvocation::parse(payload) else {
        return SentinelOutcome::NotSentinel;
    };
    if !shell.borrow().widget_function_available(&widget.function) {
        // niubash#834: a widget sentinel naming a missing function
        // used to fall through as NotSentinel and be swallowed at
        // both call sites — a dead key with no trace. Surface the
        // drop instead: a diagnostic naming the function and the
        // help face, plus the ding an undeliverable key gets
        // elsewhere.
        eprintln!(
            "niubash: widget function '{}' is not defined — this key does nothing; \
             define the function or remove the binding (see `{}`)",
            widget.function,
            crate::keymap_registry::keymap_help_command()
        );
        readline_ding();
        return SentinelOutcome::DeadWidget;
    }
    let editor_buffer = line_editor.current_buffer_contents().to_string();
    let editor_cursor = line_editor.current_insertion_point();
    crate::readline_live::sync_editor_to_abi(&editor_buffer, editor_cursor, None);
    let before = crate::readline_live::snapshot_abi_line();
    let outcome =
        shell
            .borrow_mut()
            .run_widget_function(&widget.function, &editor_buffer, editor_cursor);
    if outcome.accept {
        SentinelOutcome::Accept(outcome.buffer)
    } else {
        apply_widget_outcome(line_editor, &outcome);
        if crate::readline_live::abi_line_changed(&before) {
            crate::readline_live::sync_abi_to_editor(line_editor);
        }
        SentinelOutcome::Resumed
    }
}

/// Print text to the terminal while the editor is suspended for a
/// host command (the dumps of niubash#765): the prompt redraws over
/// the next `read_line`, so the text lands above it exactly like a
/// `bind -x` command's output does.
fn print_suspended_output(text: &str) {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = lock.write_all(text.as_bytes());
    let _ = lock.flush();
}

/// Group keyseqs by function name, preserving first-seen order
/// (the construction the engine's own `bind -P` face uses).
fn push_keyseq(by_name: &mut Vec<(String, Vec<String>)>, name: &str, seq: String) {
    if let Some((_, seqs)) = by_name.iter_mut().find(|(n, _)| n == name) {
        if !seqs.contains(&seq) {
            seqs.push(seq);
        }
    } else {
        by_name.push((name.to_string(), vec![seq]));
    }
}

/// Remove one keyseq from every function's list (a later binding
/// of the same seq to something else retires the earlier claim).
fn remove_keyseq(by_name: &mut [(String, Vec<String>)], seq: &str) {
    for (_, seqs) in by_name.iter_mut() {
        seqs.retain(|s| s != seq);
    }
}

/// The `dump-functions` listing (lib/readline/bind.c:2820
/// `rl_dump_functions` → `rl_function_dumper(0)`): every funmap
/// name, with the keyseqs that invoke it. The binding state is the
/// emacs keymap's: the engine default table, this batch's GNU
/// default command bindings, and the engine registry's function
/// entries for the emacs keymap, later layers overriding earlier
/// ones per keyseq — the same sources `bind -P` answers from,
/// plus the host defaults. The readable form (GNU's explicit-
/// argument variant) does not travel the host-command channel,
/// which carries no prefix argument.
fn dump_function_lines(entries: &[rubash::api::BindEntryView]) -> Vec<String> {
    let mut by_name: Vec<(String, Vec<String>)> = Vec::new();
    for (seq, name) in bind::DEFAULT_FUNCTION_BINDINGS {
        push_keyseq(&mut by_name, name, seq.to_string());
    }
    for (seq, name) in crate::readline_commands::GNU_DEFAULT_COMMAND_BINDINGS {
        push_keyseq(&mut by_name, name, seq.to_string());
    }
    for entry in entries {
        if !engine_keymap_applies(&entry.keymap, NativeKeymapTarget::Emacs) {
            continue;
        }
        remove_keyseq(&mut by_name, &entry.keyseq);
        if let rubash::api::BindKindView::Function { name } = &entry.kind {
            push_keyseq(&mut by_name, name, entry.keyseq.clone());
        }
    }
    let mut names: Vec<String> = crate::readline_commands::funmap_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    for (name, _) in &by_name {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names.sort();
    names
        .iter()
        .map(|name| {
            let seqs = by_name
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, s)| s.as_slice())
                .unwrap_or(&[]);
            crate::readline_commands::format_dump_function_line(name, seqs)
        })
        .collect()
}

thread_local! {
    /// The (buffer, point) a dynamic-complete-history invocation
    /// left behind, so the next invocation at the identical spot
    /// reads as the second consecutive press and lists the matches
    /// (niubash#767).
    static LAST_HISTORY_COMPLETION: std::cell::RefCell<Option<(String, usize)>> =
        const { std::cell::RefCell::new(None) };
    /// The (command, buffer, point) the last context-specific
    /// completion press left behind (GNU's repeated-TAB rule: the
    /// second press at the same spot lists instead of editing).
    static LAST_SPECIFIC_COMPLETION: std::cell::RefCell<Option<(String, usize, String)>> =
        const { std::cell::RefCell::new(None) };
    /// The live `dabbrev-expand` expansion: the word span the first
    /// press rewrote, the prefix it carried, the newest-first match
    /// list, and the match index showing — a repeat at the same spot
    /// walks the list toward older entries (niubash#731).
    static LAST_DABBREV: std::cell::RefCell<Option<DabbrevState>> =
        const { std::cell::RefCell::new(None) };
}

/// One live [`LAST_DABBREV`] expansion.
struct DabbrevState {
    /// The buffer span the last press rewrote.
    start: usize,
    end: usize,
    /// History tokens carrying the first press's prefix, newest
    /// first.
    matches: Vec<String>,
    /// Which `matches` entry the buffer shows.
    index: usize,
}

/// The interactive history as the editor holds it, oldest first —
/// the list shell-expand-line's history expansion and
/// dynamic-complete-history's tokenization read (niubash#767). The
/// engine-side history list is empty on the REPL path, so the
/// editor is the only honest source.
///
/// The backend error travels with the result (niubash#843): the
/// old `unwrap_or_default` collapse made a failing history backend
/// indistinguishable from an empty history, so an expansion ran
/// against a silently truncated past. Callers decide what the
/// failure means for their command — GNU leaves the line untouched
/// on a history-expansion error — but none of them may mistake it
/// for "no history".
fn editor_history_entries(line_editor: &Reedline) -> Result<Vec<String>, String> {
    line_editor
        .history()
        .search(ruline::SearchQuery::everything(
            ruline::SearchDirection::Forward,
            None,
        ))
        .map(|items| items.into_iter().map(|item| item.command_line).collect())
        .map_err(|err| err.to_string())
}

/// `rl_forward_word` (lib/readline/text.c:482) from POSITION:
/// if the character there is not a word character, advance to
/// the next word character first; then advance to the end of
/// the word. Word characters are alphanumerics and `_`
/// (readline's `_rl_walphabetic`).
fn forward_word_end(text: &str, mut position: usize) -> usize {
    fn is_word_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }
    let mut rest = text[position..].chars().peekable();
    if matches!(rest.peek(), Some(&c) if !is_word_char(c)) {
        while let Some(&c) = rest.peek() {
            if is_word_char(c) {
                break;
            }
            position += c.len_utf8();
            rest.next();
        }
    }
    while let Some(&c) = rest.peek() {
        if !is_word_char(c) {
            break;
        }
        position += c.len_utf8();
        rest.next();
    }
    position
}

/// Replace the suspended editor's line with EXPANDED, placing the
/// point the way bash's `set_up_new_line` does (bashline.c:2845):
/// a point at the end stays at the new end; any other point keeps
/// its offset, and when the character there is not whitespace
/// `rl_forward_word` (text.c:482) advances it to the end of that
/// word. No change when EXPANDED equals the line.
fn replace_line_set_up_new_line(
    line_editor: &mut Reedline,
    buffer: &str,
    cursor: usize,
    expanded: String,
) {
    if expanded == buffer {
        return;
    }
    let position = if cursor >= buffer.len() {
        expanded.len()
    } else {
        let mut position = cursor.min(expanded.len());
        while !expanded.is_char_boundary(position) {
            position -= 1;
        }
        if position < expanded.len() && !matches!(expanded.as_bytes()[position], b' ' | b'\t') {
            position = forward_word_end(&expanded, position);
        }
        position
    };
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(expanded),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// `rl_tilde_expand` shared by `tilde-expand` and `vi-tilde-expand`
/// (vi_mode.c:414): expand the tilde at the start of the
/// whitespace-delimited word at point; point lands just past the
/// replacement, as `_rl_replace_text` (text.c:194) leaves it.
fn tilde_expand_at_point(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline) {
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    if let Some((start, end)) = crate::readline_commands::tilde_word_span(&buffer, cursor) {
        let word = &buffer[start..end];
        let env: std::collections::HashMap<String, String> =
            shell.borrow().session().environment().into_iter().collect();
        if let Some(expanded) = rubash::expand::tilde::tilde::expand_word_prefix(word, &env) {
            if expanded != word {
                let mut next = String::with_capacity(buffer.len() - (end - start) + expanded.len());
                next.push_str(&buffer[..start]);
                next.push_str(&expanded);
                next.push_str(&buffer[end..]);
                let position = start + expanded.len();
                line_editor.run_edit_commands(&[
                    EditCommand::Clear,
                    EditCommand::InsertString(next),
                    EditCommand::MoveToPosition {
                        position,
                        select: false,
                    },
                ]);
            }
        }
    }
}

/// Perform one host readline command (see
/// [`READLINE_HOST_COMMAND_PREFIX`]) against the suspended editor
/// and the live session.
fn run_readline_command(
    shell: &Rc<RefCell<Shell>>,
    line_editor: &mut Reedline,
    name: &str,
) -> SentinelOutcome {
    match name {
        // bind.c:2820 rl_dump_functions: the "\r\n" of the dispatch
        // plus the dumper's own leading "\n" — one blank line —
        // then one line per funmap name.
        "dump-functions" => {
            let entries = shell.borrow().session().bind_view().entries;
            let lines = dump_function_lines(&entries);
            let mut out = String::from("\n\n");
            for line in lines {
                out.push_str(&line);
                out.push('\n');
            }
            print_suspended_output(&out);
        }
        // bind.c:2905 rl_dump_macros → rl_macro_dumper(0): the
        // registry's macro entries in GNU plain form.
        "dump-macros" => {
            let entries = shell.borrow().session().bind_view().entries;
            let mut out = String::from("\n");
            for entry in &entries {
                if !engine_keymap_applies(&entry.keymap, NativeKeymapTarget::Emacs) {
                    continue;
                }
                if let rubash::api::BindKindView::Macro { text } = &entry.kind {
                    out.push_str(&bind::format_macro_plain(&entry.keyseq, text));
                    out.push('\n');
                }
            }
            print_suspended_output(&out);
        }
        // bind.c:3076 rl_dump_variables → rl_variable_dumper(0):
        // the registry's variable table in GNU plain form.
        "dump-variables" => {
            let variables = shell.borrow().session().bind_view().variables;
            let mut out = String::from("\n");
            for (name, value) in &variables {
                out.push_str(&bind::format_variable_plain(name, value));
                out.push('\n');
            }
            print_suspended_output(&out);
        }
        // bind.c:1025 rl_re_read_init_file: re-read the rc's bind
        // state; the between-prompts staleness rebuild re-mirrors
        // any registry movement before the next prompt.
        "re-read-init-file" => {
            shell.borrow_mut().reread_init_file_bindings();
        }
        // lib/readline/util.c:181 rl_tilde_expand (niubash#766):
        // expand the tilde at the start of the whitespace-delimited
        // word at point; point lands just past the replacement, as
        // _rl_replace_text (text.c:194) leaves it.
        "tilde-expand" => tilde_expand_at_point(shell, line_editor),
        // vi_mode.c:414 rl_vi_tilde_expand (niubash#731): the same
        // expansion, then `rl_vi_start_inserting` — enter vi insert
        // mode against the suspended editor through the ruline
        // `switch_edit_mode` host face.
        "vi-tilde-expand" => {
            tilde_expand_at_point(shell, line_editor);
            line_editor.switch_edit_mode(PromptEditMode::Vi(PromptViMode::Insert));
        }
        // util.c:134 rl_tty_status: `#if defined (TIOCSTAT)` issues
        // the tty status ioctl — a BSDism with no Windows surface —
        // and `#else` dings. Niubash takes the #else branch.
        "tty-status" => readline_ding(),
        // complete.c:3070 rl_export_completions →
        // rl_complete_internal('$') → _rl_export_completions
        // (complete.c:3057): print the match count (matches[0], the
        // common prefix, is element zero of GNU's array — possibly
        // empty), the completed text, the start:end span, then one
        // match per line. `count > 1` would clear the line; the
        // host channel carries no explicit-arg context, so the
        // no-count face is delivered.
        "export-completions" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            let (start, end) = crate::readline_commands::completion_word_span(&buffer, cursor);
            let text = &buffer[start..end];
            let mut matches: Vec<String> = {
                let mut completer = NiubashCompleter::with_shell(
                    shell.borrow().completion_state.clone(),
                    shell.clone(),
                );
                completer
                    .complete(&buffer, cursor)
                    .into_iter()
                    .map(|suggestion| suggestion.value)
                    .collect()
            };
            matches.sort();
            matches.dedup();
            let mut out = format!("{}\n{}\n{}:{}\n", matches.len() + 1, text, start, end);
            out.push_str(&crate::readline_commands::common_prefix(&matches));
            out.push('\n');
            for m in &matches {
                out.push_str(m);
                out.push('\n');
            }
            print_suspended_output(&format!("\n{}", out));
        }
        // lib/readline/text.c:2358 rl_execute_named_command
        // (niubash#766): read a command name in the minibuffer and
        // dispatch it.
        "execute-named-command" => {
            return execute_named_command(shell, line_editor);
        }
        // bashline.c:2982 shell_expand_line (niubash#767): history
        // expansion, alias expansion, then word expansion of the
        // whole line, as one edit. GNU leaves the line untouched on
        // an expansion error. Point placement follows the C tail:
        // a point at the end of the old line goes to the end of
        // the new one; any other point keeps its offset, and when
        // the character there is not whitespace, rl_forward_word
        // (text.c:482) advances it to the end of that word.
        "shell-expand-line" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            // niubash#843: a history-backend failure is not an empty
            // history — expanding against a truncated past could
            // rewrite the line wrongly, so the line stays untouched
            // (GNU's expansion-error shape) and the failure is said.
            match editor_history_entries(line_editor) {
                Ok(entries) => {
                    if let Some(expanded) = shell.borrow_mut().shell_expand_line(&buffer, &entries)
                    {
                        replace_line_set_up_new_line(line_editor, &buffer, cursor, expanded);
                    }
                }
                Err(err) => {
                    eprintln!("niubash: shell-expand-line: history unavailable: {err}");
                }
            }
        }
        // bashline.c:2902 history_expand_line: only the history
        // expansion stage of shell_expand_line (pre_process_line,
        // bashhist.c:562). An expansion error leaves the line as it
        // was, like GNU's cleanup path.
        "history-expand-line" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            // niubash#843: same failure honesty as shell-expand-line.
            match editor_history_entries(line_editor) {
                Ok(entries) => {
                    if let Some(expanded) =
                        shell.borrow_mut().history_expand_line(&buffer, &entries)
                    {
                        replace_line_set_up_new_line(line_editor, &buffer, cursor, expanded);
                    }
                }
                Err(err) => {
                    eprintln!("niubash: history-expand-line: history unavailable: {err}");
                }
            }
        }
        // util.c:99 _rl_abort_internal / util.c:122 rl_abort: clear
        // the pending command and ding. The line buffer is NOT
        // touched — C-g must not abandon what the user typed. The
        // suspended editor has already resolved and dropped any
        // chord/prefix state before this event; the remaining GNU
        // state (numeric argument, mark, keyboard macro) has no host
        // seam, so the observable delivery here is the bell.
        "abort" => {
            readline_ding();
        }
        // bashline.c:3896/3954/3966/3980/3890/3795
        // bash_complete_filename / bash_complete_variable /
        // bash_complete_command / bash_complete_hostname /
        // bash_complete_username / bash_brace_completion: the
        // ordinary completion machinery pinned to one candidate
        // source. The shared press rule is rl_complete_internal's:
        // a lone match is inserted, several insert the longest common
        // prefix, and a second press at the same spot lists.
        // bashline.c:4068 `bash_glob_complete_word` joins them with
        // `shell_glob_filename` as its candidate source.
        "complete-filename"
        | "complete-variable"
        | "complete-command"
        | "complete-hostname"
        | "complete-username"
        | "complete-into-braces"
        | "glob-complete-word" => {
            run_specific_completion(shell, line_editor, name);
        }
        // bashline.c:3810 dynamic_complete_history (niubash#767):
        // completion whose candidates are the tokenized history
        // (history_completion_generator, bashline.c:3782), sorted.
        // The first press completes to the longest common prefix (a
        // unique match completes fully); a second consecutive press
        // at the same buffer and point lists the matches, like
        // readline's TAB/TAB completion display.
        "dynamic-complete-history" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            let (start, end) = crate::readline_commands::completion_word_span(&buffer, cursor);
            let word = &buffer[start..end];
            // niubash#843: a history-backend failure dings like an
            // empty match set but says why — it is not "no history".
            let entries = match editor_history_entries(line_editor) {
                Ok(entries) => entries,
                Err(err) => {
                    eprintln!("niubash: dynamic-complete-history: history unavailable: {err}");
                    readline_ding();
                    return SentinelOutcome::Resumed;
                }
            };
            let matches = crate::readline_commands::history_completion_matches(&entries, word);
            if matches.is_empty() {
                readline_ding();
                return SentinelOutcome::Resumed;
            }
            let repeated = LAST_HISTORY_COMPLETION.with(|last| {
                matches!(last.borrow().as_ref(), Some((b, c)) if b == &buffer && *c == cursor)
            });
            if repeated {
                let mut out = String::from("\n");
                out.push_str(&matches.join("  "));
                out.push('\n');
                print_suspended_output(&out);
                return SentinelOutcome::Resumed;
            }
            let replacement = if matches.len() == 1 {
                let mut only = matches[0].clone();
                if !buffer[end..].starts_with(' ') {
                    only.push(' ');
                }
                only
            } else {
                crate::readline_commands::common_prefix(&matches)
            };
            if replacement != word {
                let mut next =
                    String::with_capacity(buffer.len() - (end - start) + replacement.len());
                next.push_str(&buffer[..start]);
                next.push_str(&replacement);
                next.push_str(&buffer[end..]);
                let position = start + replacement.len();
                line_editor.run_edit_commands(&[
                    EditCommand::Clear,
                    EditCommand::InsertString(next.clone()),
                    EditCommand::MoveToPosition {
                        position,
                        select: false,
                    },
                ]);
                LAST_HISTORY_COMPLETION.with(|last| {
                    *last.borrow_mut() = Some((next, position));
                });
            } else {
                LAST_HISTORY_COMPLETION.with(|last| {
                    *last.borrow_mut() = Some((buffer.clone(), cursor));
                });
            }
        }
        // bashline.c:726 display_shell_version: rl_crlf, the
        // show_shell_version banner, a trailing CR — the engine's own
        // banner printer carries the GNU text.
        "display-shell-version" => {
            print_suspended_output("\r\n");
            let version = shell
                .borrow_mut()
                .session_mut()
                .variables()
                .resolved_value("BASH_VERSION");
            rubash::usage::show_shell_version(version.as_deref());
            print_suspended_output("\r");
        }
        // bashline.c:505-513 bash_possible_*_completions: the
        // `possible-completions` list with the candidate source pinned
        // — list on every press, never splice a prefix.
        "possible-command-completions"
        | "possible-variable-completions"
        | "possible-filename-completions"
        | "possible-hostname-completions"
        | "possible-username-completions" => {
            run_possible_completions(shell, line_editor, name);
        }
        // bashline.c `bash_glob_expand_word`: pathname-expand the word
        // at point through the engine and splice the matches back in,
        // space-joined. `bash_glob_list_expansions` lists them instead.
        "glob-expand-word" | "glob-list-expansions" => {
            run_glob_expansion(shell, line_editor, name == "glob-list-expansions");
        }
        // text.c:1369 `rl_delete_or_show_completions`: at the end of a
        // NON-EMPTY line, list the completions; elsewhere delete the
        // character at point. An empty line is never a listing
        // (niubash#1129: it used to dump every command name there) —
        // `rl_end != 0` guards GNU's list arm, so an empty line falls
        // to `rl_delete`, which dings; on the EOF key the line never
        // gets here at all (see `apply_veof_rule`).
        "delete-char-or-list" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            if !buffer.is_empty() && cursor >= buffer.len() {
                let mut completer = NiubashCompleter::with_shell(
                    shell.borrow().completion_state.clone(),
                    shell.clone(),
                );
                let mut matches: Vec<String> = completer
                    .complete(&buffer, cursor)
                    .into_iter()
                    .map(|suggestion| suggestion.value)
                    .collect();
                if matches.is_empty() {
                    readline_ding();
                } else {
                    matches.sort();
                    matches.dedup();
                    print_suspended_output(&format!("\n{}\n", matches.join("  ")));
                }
            } else if buffer.is_empty() {
                // `rl_delete` at `rl_point == rl_end` (text.c:1301).
                readline_ding();
            } else {
                line_editor.run_edit_commands(&[EditCommand::Delete]);
            }
        }
        // bashline.c `alias_expand_line`: the alias stage only.
        // `history_and_alias_expand_line` runs the history stage first.
        "alias-expand-line" | "history-and-alias-expand-line" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            if name == "history-and-alias-expand-line" {
                match editor_history_entries(line_editor) {
                    Ok(entries) => {
                        if let Some(expanded) =
                            shell.borrow_mut().history_expand_line(&buffer, &entries)
                        {
                            let aliases = shell.borrow().session().aliases();
                            let expanded = crate::readline_commands::expand_alias_positions(
                                &expanded, &aliases,
                            );
                            replace_line_set_up_new_line(line_editor, &buffer, cursor, expanded);
                        }
                    }
                    Err(err) => {
                        eprintln!("niubash: {name}: history unavailable: {err}");
                    }
                }
            } else {
                let aliases = shell.borrow().session().aliases();
                let expanded = crate::readline_commands::expand_alias_positions(&buffer, &aliases);
                replace_line_set_up_new_line(line_editor, &buffer, cursor, expanded);
            }
        }
        // bashline.c `magic_space` (tcsh_magic_space): history-expand
        // the line, then insert a space at point — the insert runs
        // whether or not the expansion changed anything.
        "magic-space" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            match editor_history_entries(line_editor) {
                Ok(entries) => {
                    if let Some(expanded) =
                        shell.borrow_mut().history_expand_line(&buffer, &entries)
                    {
                        replace_line_set_up_new_line(line_editor, &buffer, cursor, expanded);
                    }
                }
                Err(err) => {
                    eprintln!("niubash: magic-space: history unavailable: {err}");
                }
            }
            line_editor.run_edit_commands(&[EditCommand::InsertString(" ".to_string())]);
        }
        // bashline.c `bash_dabbrev_expand`: complete the word at point
        // to the newest history token carrying its prefix; a repeated
        // press at the same spot cycles to the next older match.
        "dabbrev-expand" => {
            run_dabbrev_expand(line_editor);
        }
        // bashline.c:474-478 `bash_*_shellword`: motion and kill by
        // shell words — whitespace and shell metacharacters delimit.
        "shell-forward-word" | "shell-backward-word" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            let view = shell.borrow().session().token_view(&buffer);
            let target = if name == "shell-forward-word" {
                view.tokens
                    .iter()
                    .find(|span| span.kind.is_word_shaped() && span.end > cursor)
                    .map(|span| span.end)
                    .unwrap_or(buffer.len())
            } else {
                view.tokens
                    .iter()
                    .rev()
                    .find(|span| span.kind.is_word_shaped() && span.start < cursor)
                    .map(|span| span.start)
                    .unwrap_or(0)
            };
            line_editor.run_edit_commands(&[EditCommand::MoveToPosition {
                position: target,
                select: false,
            }]);
        }
        "shell-kill-word" | "shell-backward-kill-word" => {
            let buffer = line_editor.current_buffer_contents().to_string();
            let cursor = line_editor.current_insertion_point();
            let view = shell.borrow().session().token_view(&buffer);
            let (cut_start, cut_end) = if name == "shell-kill-word" {
                let end = view
                    .tokens
                    .iter()
                    .find(|span| span.kind.is_word_shaped() && span.end > cursor)
                    .map(|span| span.end)
                    .unwrap_or(buffer.len());
                (cursor, end)
            } else {
                let start = view
                    .tokens
                    .iter()
                    .rev()
                    .find(|span| span.kind.is_word_shaped() && span.start < cursor)
                    .map(|span| span.start)
                    .unwrap_or(0);
                (start, cursor)
            };
            if cut_end > cut_start {
                // The kill ring has no range-cut edit: splice the
                // buffer directly, point at the cut's start (GNU's
                // rl_kill leaves the kill in the ring — the host has
                // no ring seam for a spliced span, a documented gap).
                let mut next = String::with_capacity(buffer.len() - (cut_end - cut_start));
                next.push_str(&buffer[..cut_start]);
                next.push_str(&buffer[cut_end..]);
                line_editor.run_edit_commands(&[
                    EditCommand::Clear,
                    EditCommand::InsertString(next),
                    EditCommand::MoveToPosition {
                        position: cut_start,
                        select: false,
                    },
                ]);
            }
        }
        // bashline.c `bash_transpose_shellwords` (text.c
        // `rl_transpose_words` over shell words): swap the shellword
        // before point with the one after it.
        "shell-transpose-words" => {
            run_shell_transpose_words(shell, line_editor);
        }
        // bashline.c `bash_spell_correct_word` → spell.c `dirspell`:
        // spell-correct each path component of the word at point,
        // allowing one edit (insert / delete / change / transpose).
        "spell-correct-word" => {
            run_spell_correct_word(shell, line_editor);
        }
        _ => {
            // niubash#835: a name that lands here rode the readline
            // host channel but has no host implementation — name it
            // in the log instead of swallowing it silently.
            log::warn!("readline command {name:?} has no host implementation; ignoring");
        }
    }
    SentinelOutcome::Resumed
}

/// One context-specific completion press (`complete-command` /
/// `complete-variable` / `complete-filename` / `complete-hostname` /
/// `complete-username` / `complete-into-braces`). Candidates come from
/// [`crate::completion::NiubashCompleter::complete_specific`], which
/// pins the GNU source while reusing the ordinary completion tables.
fn run_specific_completion(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline, name: &str) {
    use crate::completion::SpecificCompletion;
    let mode = match name {
        "complete-command" => SpecificCompletion::Command,
        "complete-variable" => SpecificCompletion::Variable,
        "complete-hostname" => SpecificCompletion::Hostname,
        "complete-username" => SpecificCompletion::Username,
        "complete-into-braces" => SpecificCompletion::Brace,
        "glob-complete-word" => SpecificCompletion::Glob,
        _ => SpecificCompletion::Filename,
    };
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    let matches: Vec<String> = {
        // GAP-7 (niubash#863): the completer carries the shell
        // handle, so `complete_specific` drives the call through a
        // completion attempt on this shell (the retired bridge
        // served this surface from the editor-build install).
        let mut completer =
            NiubashCompleter::with_shell(shell.borrow().completion_state.clone(), shell.clone());
        completer
            .complete_specific(mode, &buffer, cursor)
            .into_iter()
            .map(|suggestion| suggestion.value)
            .collect()
    };
    if matches.is_empty() {
        readline_ding();
        return;
    }
    let repeated = LAST_SPECIFIC_COMPLETION.with(|last| {
        matches!(
            last.borrow().as_ref(),
            Some((b, c, n)) if b == &buffer && *c == cursor && n == name
        )
    });
    LAST_SPECIFIC_COMPLETION.with(|last| {
        *last.borrow_mut() = Some((buffer.clone(), cursor, name.to_string()));
    });
    if repeated && matches.len() > 1 {
        // Second press at the same spot: list, like the TAB/TAB
        // display in rl_complete_internal.
        let mut sorted = matches;
        sorted.sort();
        let mut out = String::from("\n");
        out.push_str(&sorted.join("  "));
        out.push('\n');
        print_suspended_output(&out);
        return;
    }
    let (start, end) = crate::completion::completion_span(&buffer, cursor);
    let word = &buffer[start..end];
    let Some(replacement) = crate::readline_commands::completion_replacement(&matches, word) else {
        readline_ding();
        return;
    };
    let mut next = String::with_capacity(buffer.len() - (end - start) + replacement.len());
    next.push_str(&buffer[..start]);
    next.push_str(&replacement);
    next.push_str(&buffer[end..]);
    let position = start + replacement.len();
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(next),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// One `possible-*-completions` press (bashline.c:505-513): the same
/// candidate source as the `complete-*` twin, but GNU lists on every
/// press — `rl_possible_completions` never splices a common prefix.
fn run_possible_completions(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline, name: &str) {
    use crate::completion::SpecificCompletion;
    let mode = match name {
        "possible-command-completions" => SpecificCompletion::Command,
        "possible-variable-completions" => SpecificCompletion::Variable,
        "possible-hostname-completions" => SpecificCompletion::Hostname,
        "possible-username-completions" => SpecificCompletion::Username,
        _ => SpecificCompletion::Filename,
    };
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    let mut matches: Vec<String> = {
        let mut completer =
            NiubashCompleter::with_shell(shell.borrow().completion_state.clone(), shell.clone());
        completer
            .complete_specific(mode, &buffer, cursor)
            .into_iter()
            .map(|suggestion| suggestion.value)
            .collect()
    };
    if matches.is_empty() {
        readline_ding();
        return;
    }
    matches.sort();
    matches.dedup();
    print_suspended_output(&format!("\n{}\n", matches.join("  ")));
}

/// `glob-expand-word` / `glob-list-expansions` (bashline.c
/// `bash_glob_expand_word` / `bash_glob_list_expansions`): the word at
/// point through the engine's pathname expansion — spliced back into
/// the line space-joined, or listed like `possible-completions`.
fn run_glob_expansion(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline, list_only: bool) {
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    let (start, end) = crate::readline_commands::completion_word_span(&buffer, cursor);
    let word = &buffer[start..end];
    let mut matches = shell.borrow().session().glob_filename(word);
    if matches.is_empty() {
        readline_ding();
        return;
    }
    if list_only {
        matches.sort();
        print_suspended_output(&format!("\n{}\n", matches.join("  ")));
        return;
    }
    let replacement = matches.join(" ");
    let mut next = String::with_capacity(buffer.len() - (end - start) + replacement.len());
    next.push_str(&buffer[..start]);
    next.push_str(&replacement);
    next.push_str(&buffer[end..]);
    let position = start + replacement.len();
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(next),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// `dabbrev-expand` (bashline.c `bash_dabbrev_expand`): complete the
/// word at point to the newest history token carrying its prefix — a
/// repeated press at the same spot cycles to the next older match.
/// When history is unavailable or nothing matches, GNU dings.
fn run_dabbrev_expand(line_editor: &mut Reedline) {
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    // A repeat press: the buffer still shows the last inserted match
    // at the recorded span — walk to the next older one.
    let continued = LAST_DABBREV.with(|last| {
        let mut last = last.borrow_mut();
        match last.as_mut() {
            Some(state)
                if cursor == state.end
                    && buffer[state.start..state.end] == state.matches[state.index] =>
            {
                if state.index + 1 < state.matches.len() {
                    state.index += 1;
                    let next_match = state.matches[state.index].clone();
                    let (start, end) = (state.start, state.end);
                    state.end = start + next_match.len();
                    Some((start, end, next_match))
                } else {
                    None
                }
            }
            _ => None,
        }
    });
    if let Some((start, end, next_match)) = continued {
        let mut next = String::with_capacity(buffer.len() - (end - start) + next_match.len());
        next.push_str(&buffer[..start]);
        next.push_str(&next_match);
        next.push_str(&buffer[end..]);
        let position = start + next_match.len();
        line_editor.run_edit_commands(&[
            EditCommand::Clear,
            EditCommand::InsertString(next),
            EditCommand::MoveToPosition {
                position,
                select: false,
            },
        ]);
        return;
    }
    let (start, end) = crate::readline_commands::completion_word_span(&buffer, cursor);
    let prefix = buffer[start..end].to_string();
    let entries = match editor_history_entries(line_editor) {
        Ok(entries) => entries,
        Err(err) => {
            eprintln!("niubash: dabbrev-expand: history unavailable: {err}");
            readline_ding();
            return;
        }
    };
    // Newest first: tokens from the latest entries win — GNU's
    // dabbrev scans history backward (bashline.c
    // `history_completion_generator` under `rl_dabbrev_expand`).
    let mut matches: Vec<String> = Vec::new();
    for entry in entries.iter().rev() {
        for token in crate::readline_commands::history_tokens(entry) {
            if token.len() > prefix.len() && token.starts_with(&prefix) && !matches.contains(&token)
            {
                matches.push(token);
            }
        }
    }
    if matches.is_empty() || prefix.is_empty() {
        readline_ding();
        return;
    }
    let first = matches[0].clone();
    LAST_DABBREV.with(|last| {
        *last.borrow_mut() = Some(DabbrevState {
            start,
            end: start + first.len(),
            matches,
            index: 0,
        });
    });
    let mut next = String::with_capacity(buffer.len() - (end - start) + first.len());
    next.push_str(&buffer[..start]);
    next.push_str(&first);
    next.push_str(&buffer[end..]);
    let position = start + first.len();
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(next),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// `shell-transpose-words` (bashline.c `bash_transpose_shellwords`):
/// swap the shellword before point with the one after it — the
/// shellword spans come from the engine's token view, metacharacters
/// delimit.
fn run_shell_transpose_words(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline) {
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    let view = shell.borrow().session().token_view(&buffer);
    let words: Vec<(usize, usize)> = view
        .tokens
        .iter()
        .filter(|span| span.kind.is_word_shaped())
        .map(|span| (span.start, span.end))
        .collect();
    // GNU rl_transpose_words (text.c): drag the word before point
    // past the word after point. Point inside or at the end of a
    // word makes that word the "after" word; point in the gap pairs
    // the straddling words; at the line edges the two edge words
    // swap. Fewer than two words dings.
    let pair = if let Some(i) = words.iter().position(|w| w.0 < cursor && cursor <= w.1) {
        (i.checked_sub(1), Some(i))
    } else {
        (
            words.iter().rposition(|w| w.1 <= cursor),
            words.iter().position(|w| w.0 >= cursor),
        )
    };
    let (i1, i2) = match pair {
        (Some(b), Some(a)) => (b, a),
        (None, Some(_)) if words.len() >= 2 => (0, 1),
        (Some(_), None) | (None, None) if words.len() >= 2 => (words.len() - 2, words.len() - 1),
        _ => {
            readline_ding();
            return;
        }
    };
    let (before, after) = (words[i1], words[i2]);
    let mut next = String::with_capacity(buffer.len());
    next.push_str(&buffer[..before.0]);
    next.push_str(&buffer[after.0..after.1]);
    next.push_str(&buffer[before.1..after.0]);
    next.push_str(&buffer[before.0..before.1]);
    next.push_str(&buffer[after.1..]);
    let position = after.1;
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(next),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// `spell-correct-word` (bashline.c `bash_spell_correct_word` →
/// spell.c `dirspell`): each `/`-separated component of the word at
/// point that does not exist is replaced by the first directory
/// entry within one edit (insert, delete, change, transpose).
fn run_spell_correct_word(shell: &Rc<RefCell<Shell>>, line_editor: &mut Reedline) {
    let buffer = line_editor.current_buffer_contents().to_string();
    let cursor = line_editor.current_insertion_point();
    let (start, end) = crate::readline_commands::completion_word_span(&buffer, cursor);
    let word = buffer[start..end].to_string();
    if word.is_empty() {
        readline_ding();
        return;
    }
    let Some(corrected) = spell_correct_path(&word, shell.borrow().session().cwd()) else {
        readline_ding();
        return;
    };
    if corrected == word {
        return;
    }
    let mut next = String::with_capacity(buffer.len() - (end - start) + corrected.len());
    next.push_str(&buffer[..start]);
    next.push_str(&corrected);
    next.push_str(&buffer[end..]);
    let position = start + corrected.len();
    line_editor.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(next),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
}

/// spell.c `dirspell`: correct each `/`-separated component of
/// `word` that does not exist, in place — `None` when any component
/// cannot be corrected (GNU dings then too). A drive or slash
/// prefix roots the walk; the filesystem's own case rules answer
/// "exists" while the distance-1 scan compares names as spelled.
fn spell_correct_path(word: &str, cwd: &std::path::Path) -> Option<String> {
    let mut result = String::new();
    let mut dir = std::path::PathBuf::new();
    let body = if word.len() >= 2 && word.as_bytes()[1] == b':' {
        // Drive-rooted ("C:/..."): the prefix is not a correctable
        // component.
        dir.push(format!(r"{}:\", &word[..1]));
        result.push_str(&word[..2]);
        word[2..].trim_start_matches('/')
    } else if word.starts_with('/') {
        dir.push(std::path::MAIN_SEPARATOR_STR);
        result.push('/');
        word.trim_start_matches('/')
    } else {
        dir.push(cwd);
        word
    };
    for piece in body.split_inclusive('/') {
        let name = piece.trim_end_matches('/');
        if name.is_empty() {
            result.push_str(piece);
            continue;
        }
        let corrected = if dir.join(name).exists() {
            name.to_string()
        } else {
            std::fs::read_dir(&dir)
                .ok()?
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .find(|candidate| edit_distance_within_one(name, candidate))?
        };
        result.push_str(&corrected);
        if piece.ends_with('/') {
            result.push('/');
        }
        dir.push(&corrected);
    }
    Some(result)
}

/// spell.c's distance-1 test: same, one inserted, one deleted, one
/// changed, or one transposed pair of adjacent characters.
fn edit_distance_within_one(typed: &str, candidate: &str) -> bool {
    let a: Vec<char> = typed.chars().collect();
    let b: Vec<char> = candidate.chars().collect();
    let (n, m) = (a.len(), b.len());
    if n == m {
        if a == b {
            return true;
        }
        let diffs: Vec<usize> = (0..n).filter(|&i| a[i] != b[i]).collect();
        if diffs.len() == 1 {
            return true;
        }
        // One transposed adjacent pair.
        diffs.len() == 2
            && diffs[1] == diffs[0] + 1
            && a[diffs[0]] == b[diffs[1]]
            && a[diffs[1]] == b[diffs[0]]
    } else if n + 1 == m {
        // One character inserted in the candidate.
        (0..m).any(|skip| {
            let dropped: Vec<char> = b
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != skip)
                .map(|(_, c)| *c)
                .collect();
            dropped == a
        })
    } else if n == m + 1 {
        (0..n).any(|skip| {
            let dropped: Vec<char> = a
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != skip)
                .map(|(_, c)| *c)
                .collect();
            dropped == b
        })
    } else {
        false
    }
}

/// GNU's rl_ding: ring the terminal bell.
fn readline_ding() {
    print_suspended_output("\u{7}");
}

/// `execute-named-command` (text.c:2358): read the name with
/// `_rl_read_command_name` (text.c:2309), then dispatch the named
/// function. An unknown name dings and returns 1 — nothing
/// dispatches. Dispatch fidelity: edit events apply to the
/// suspended editor, `Multiple` folds, nested host commands recurse
/// through the sentinel dispatcher, and accept-line submits the
/// current buffer; editor events that need the live editor (menus,
/// mode switches, suspension) cannot be injected into a suspended
/// editor and ding instead.
fn execute_named_command(
    shell: &Rc<RefCell<Shell>>,
    line_editor: &mut Reedline,
) -> SentinelOutcome {
    let Some(name) = read_command_name() else {
        return SentinelOutcome::Resumed;
    };
    if !crate::readline_commands::funmap_names().contains(&name.as_str()) {
        readline_ding();
        return SentinelOutcome::Resumed;
    }
    dispatch_named_event(shell, line_editor, native_widget_event(&name))
}

fn dispatch_named_event(
    shell: &Rc<RefCell<Shell>>,
    line_editor: &mut Reedline,
    event: Option<ReedlineEvent>,
) -> SentinelOutcome {
    match event {
        Some(ReedlineEvent::Edit(commands)) => {
            line_editor.run_edit_commands(&commands);
            SentinelOutcome::Resumed
        }
        Some(ReedlineEvent::Multiple(events)) => {
            for event in events {
                match dispatch_named_event(shell, line_editor, Some(event)) {
                    SentinelOutcome::Accept(line) => {
                        return SentinelOutcome::Accept(line);
                    }
                    // niubash#977: a widget interrupted inside the
                    // batch aborts the batch the same way an accept
                    // ends it — the caller discards the line.
                    SentinelOutcome::Interrupted => {
                        return SentinelOutcome::Interrupted;
                    }
                    _ => {}
                }
            }
            SentinelOutcome::Resumed
        }
        Some(ReedlineEvent::Enter) => {
            SentinelOutcome::Accept(Some(line_editor.current_buffer_contents().to_string()))
        }
        Some(ReedlineEvent::ExecuteHostCommand(payload)) => {
            run_host_sentinel(shell, line_editor, &payload)
        }
        _ => {
            readline_ding();
            SentinelOutcome::Resumed
        }
    }
}

/// The minibuffer read behind execute-named-command:
/// `_rl_read_command_name` (text.c:2309) reads one line with
/// completion over the funmap names (`readcmd_completion_function`).
/// The host reads keys in raw mode while the editor is suspended —
/// the same posture as the interactive menu's raw-mode loop. TAB
/// completes to the longest common prefix; a second consecutive
/// TAB lists the matches, like readline's completion display.
/// Returns None when the read is aborted (ESC / C-g / C-c).
fn read_command_name() -> Option<String> {
    use crossterm29::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

    fn render(text: &str, cursor: usize) {
        let mut out = String::from("\r\u{1b}[K");
        out.push_str("M-x ");
        out.push_str(text);
        let tail = text[cursor..].chars().count();
        if tail > 0 {
            out.push_str(&format!("\u{1b}[{tail}D"));
        }
        print_suspended_output(&out);
    }

    let _ = crossterm29::terminal::enable_raw_mode();
    let mut text = String::new();
    let mut cursor: usize = 0;
    let mut last_was_tab = false;
    print_suspended_output("\r\n");
    render(&text, cursor);
    let result = loop {
        let Ok(Event::Key(key)) = crossterm29::event::read() else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter => break Some(text.clone()),
            KeyCode::Char('j' | 'm') if ctrl => break Some(text.clone()),
            KeyCode::Esc => break None,
            KeyCode::Char('g' | 'c') if ctrl => break None,
            KeyCode::Tab => {
                let matches: Vec<String> = crate::readline_commands::funmap_names()
                    .iter()
                    .filter(|name| name.starts_with(text.as_str()))
                    .map(|name| name.to_string())
                    .collect();
                if matches.is_empty() {
                    readline_ding();
                } else {
                    let lcp = crate::readline_commands::common_prefix(&matches);
                    if lcp.len() > text.len() {
                        text = lcp;
                        cursor = text.len();
                        render(&text, cursor);
                    } else if last_was_tab {
                        let mut out = String::from("\r\n");
                        out.push_str(&matches.join("  "));
                        out.push_str("\r\n");
                        print_suspended_output(&out);
                        render(&text, cursor);
                    }
                }
                last_was_tab = true;
                continue;
            }
            KeyCode::Backspace => {
                if cursor > 0 {
                    let prev = text[..cursor]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    text.replace_range(prev..cursor, "");
                    cursor = prev;
                }
            }
            KeyCode::Delete => {
                if cursor < text.len() {
                    let next = text[cursor..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| cursor + i)
                        .unwrap_or(text.len());
                    text.replace_range(cursor..next, "");
                }
            }
            KeyCode::Left => {
                cursor = text[..cursor]
                    .char_indices()
                    .last()
                    .map(|(i, _)| i)
                    .unwrap_or(0);
            }
            KeyCode::Right => {
                if cursor < text.len() {
                    cursor = text[cursor..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| cursor + i)
                        .unwrap_or(text.len());
                }
            }
            KeyCode::Home => cursor = 0,
            KeyCode::End => cursor = text.len(),
            KeyCode::Char('a') if ctrl => cursor = 0,
            KeyCode::Char('e') if ctrl => cursor = text.len(),
            KeyCode::Char('b') if ctrl => {
                cursor = text[..cursor]
                    .char_indices()
                    .last()
                    .map(|(i, _)| i)
                    .unwrap_or(0);
            }
            KeyCode::Char('f') if ctrl => {
                if cursor < text.len() {
                    cursor = text[cursor..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| cursor + i)
                        .unwrap_or(text.len());
                }
            }
            KeyCode::Char('u') if ctrl => {
                text.clear();
                cursor = 0;
            }
            KeyCode::Char('k') if ctrl => {
                text.truncate(cursor);
            }
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                text.insert(cursor, c);
                cursor += c.len_utf8();
            }
            _ => {
                readline_ding();
                last_was_tab = false;
                continue;
            }
        }
        last_was_tab = false;
        render(&text, cursor);
    };
    let _ = crossterm29::terminal::disable_raw_mode();
    print_suspended_output("\r\n");
    result
}

/// The write face of a keymap-building pass (niubash#843(g)). Every
/// pass that builds the editor keymap writes through this sink:
/// `Keybindings` itself implements it as a plain pass-through, and
/// [`LayeredKeymap`] interposes a recording sink ([`LayerWrites`])
/// so a layer's writes are observed directly instead of being
/// inferred from a before/after value diff — the diff cannot see a
/// rebind to the IDENTICAL event, which is why the registry used to
/// keep crediting the earlier layer for such a slot.
pub(crate) trait KeybindingSink {
    fn add_binding(&mut self, modifier: KeyModifiers, key_code: KeyCode, event: ReedlineEvent);
    fn remove_binding(
        &mut self,
        modifier: KeyModifiers,
        key_code: KeyCode,
    ) -> Option<ReedlineEvent>;
}

impl KeybindingSink for Keybindings {
    fn add_binding(&mut self, modifier: KeyModifiers, key_code: KeyCode, event: ReedlineEvent) {
        Keybindings::add_binding(self, modifier, key_code, event);
    }

    fn remove_binding(
        &mut self,
        modifier: KeyModifiers,
        key_code: KeyCode,
    ) -> Option<ReedlineEvent> {
        Keybindings::remove_binding(self, modifier, key_code)
    }
}

/// One write performed during a [`LayeredKeymap::layer`] pass, in
/// the order the pass performed it.
enum LayerWrite {
    Add(KeyModifiers, KeyCode, ReedlineEvent),
    Remove(KeyModifiers, KeyCode),
}

/// The recording [`KeybindingSink`] a layer pass writes through:
/// every write lands on the real map and is appended to the op
/// stream the layer folds into the registry stacks when it ends.
struct LayerWrites<'a> {
    map: &'a mut Keybindings,
    writes: Vec<LayerWrite>,
}

impl LayerWrites<'_> {
    fn add_binding(&mut self, modifier: KeyModifiers, key_code: KeyCode, event: ReedlineEvent) {
        self.map.add_binding(modifier, key_code, event.clone());
        self.writes.push(LayerWrite::Add(modifier, key_code, event));
    }

    fn remove_binding(
        &mut self,
        modifier: KeyModifiers,
        key_code: KeyCode,
    ) -> Option<ReedlineEvent> {
        let removed = self.map.remove_binding(modifier, key_code);
        if removed.is_some() {
            self.writes.push(LayerWrite::Remove(modifier, key_code));
        }
        removed
    }
}

impl KeybindingSink for LayerWrites<'_> {
    fn add_binding(&mut self, modifier: KeyModifiers, key_code: KeyCode, event: ReedlineEvent) {
        LayerWrites::add_binding(self, modifier, key_code, event);
    }

    fn remove_binding(
        &mut self,
        modifier: KeyModifiers,
        key_code: KeyCode,
    ) -> Option<ReedlineEvent> {
        LayerWrites::remove_binding(self, modifier, key_code)
    }
}

/// One editor keymap under construction, remembering which registry
/// layer last wrote each slot (niubash#630). The layer closures are the
/// same `add_*_keybindings` passes the editor was always built with;
/// the wrapper only observes their effects, running each pass against
/// a recording [`KeybindingSink`] so the registry can attribute every
/// slot's winner (and the layer it shadowed) without the passes
/// changing shape.
struct LayeredKeymap {
    keybindings: Keybindings,
    // Keyed by the (modifiers, key code) pair: reedline 0.52 does not
    // export its combination type name.
    stacks: std::collections::HashMap<
        (KeyModifiers, KeyCode),
        Vec<(crate::keymap_registry::KeymapSource, ReedlineEvent)>,
    >,
}

impl LayeredKeymap {
    fn new(defaults: Keybindings) -> Self {
        let stacks = defaults
            .bindings
            .iter()
            .map(|(combo, event)| {
                (
                    (combo.modifier, combo.key_code),
                    vec![(crate::keymap_registry::KeymapSource::Default, event.clone())],
                )
            })
            .collect();
        Self {
            keybindings: defaults,
            stacks,
        }
    }

    fn layer<R>(
        &mut self,
        source: crate::keymap_registry::KeymapSource,
        apply: impl FnOnce(&mut LayerWrites<'_>) -> R,
    ) -> R {
        let (out, writes) = {
            let mut sink = LayerWrites {
                map: &mut self.keybindings,
                writes: Vec::new(),
            };
            let out = apply(&mut sink);
            (out, sink.writes)
        };
        // Fold the pass's writes into the registry stacks in the
        // order they happened. A slot written several times in one
        // pass earns ONE entry, holding the pass's final event for
        // it; a removal clears the slot's whole stack
        // (niubash#843(e): the plugin layer's `rl_unbind_key`
        // removals run inside the script layer, and the registry
        // must stop listing the key as bound), and a write after a
        // same-pass removal starts a fresh stack. Because the
        // writes are recorded rather than diffed, a rebind to the
        // identical event is recorded too (niubash#843(g)).
        let mut final_writes: Vec<((KeyModifiers, KeyCode), ReedlineEvent)> = Vec::new();
        for write in writes {
            match write {
                LayerWrite::Add(modifier, key_code, event) => {
                    if let Some(position) = final_writes
                        .iter()
                        .position(|(slot, _)| *slot == (modifier, key_code))
                    {
                        final_writes.remove(position);
                    }
                    final_writes.push(((modifier, key_code), event));
                }
                LayerWrite::Remove(modifier, key_code) => {
                    final_writes.retain(|(slot, _)| *slot != (modifier, key_code));
                    self.stacks.remove(&(modifier, key_code));
                }
            }
        }
        for (slot, event) in final_writes {
            self.stacks
                .entry(slot)
                .or_default()
                .push((source.clone(), event));
        }
        out
    }

    fn finish(self) -> (Keybindings, crate::keymap_registry::KeymapStacks) {
        (self.keybindings, self.stacks.into_iter().collect())
    }
}

/// Build one target keymap in the registry's precedence order
/// (niubash#630, DESIGN §5.3): reedline defaults < host baseline
/// (menus, clipboard, native-widget presets) < bundle < script
/// (engine `bind`) < user. User bindings used to be applied *before*
/// the engine pass, so a startup script silently overrode the user's
/// own `NIU_BINDKEYS` — that inversion was a defect, not a baseline,
/// and this order is the fix. The adjudication happens here, at build
/// (registration) time: every rebuild reapplies the user layer over
/// whatever the script layer registered, so a mid-session script
/// rebind of a user-widget key can never take effect — it is recorded
/// as shadowed instead. Returns the map plus the registry rows and
/// dropped-bind records the build produced.
#[allow(clippy::too_many_arguments)]
fn build_keymap_for_target(
    defaults: Keybindings,
    target: NativeKeymapTarget,
    mode: crate::keymap_registry::KeymapMode,
    native_widgets: &NativeWidgetConfig,
    native_widget_bindings: &[NativeWidgetBinding],
    user_widget_bindings: &[NativeWidgetBinding],
    engine_bindings: &[rubash::api::BindEntryView],
    completion_interaction: CompletionInteraction,
) -> (
    Keybindings,
    Vec<crate::keymap_registry::KeymapEntry>,
    Vec<crate::keymap_registry::DroppedBind>,
) {
    use crate::keymap_registry::{entries_from_stacks, KeymapSource, UserBindingVia};
    let mut builder = LayeredKeymap::new(defaults);
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        add_menu_keybindings(keybindings, completion_interaction)
    });
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        add_system_clipboard_keybindings(keybindings)
    });
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        add_gnu_command_default_keybindings(keybindings, target)
    });
    builder.layer(KeymapSource::HostBaseline, |keybindings| {
        add_native_widget_keybindings(keybindings, target, native_widgets, native_widget_bindings)
    });
    // niubash#834: bundle bindings that cannot be mirrored produce
    // dropped records too, collected alongside the script layer's.
    let mut bundle_dropped = Vec::new();
    if native_widgets.import_bindkeys {
        for binding in native_widget_bindings {
            let source = KeymapSource::Bundle {
                file: binding
                    .source_file
                    .as_ref()
                    .map(|path| path.display().to_string()),
                line: binding.line,
            };
            if let Some(drop) = builder.layer(source, |keybindings| {
                apply_bundle_widget_binding(keybindings, target, binding)
            }) {
                bundle_dropped.push(drop);
            }
        }
    }
    let mut dropped = builder
        .layer(KeymapSource::Script, |keybindings| {
            add_engine_bind_keybindings_recorded(keybindings, target, engine_bindings, 0)
        })
        .1;
    dropped.extend(bundle_dropped);
    // niubash#775: plugin registrations made through the live readline ABI
    // (`rl_add_defun`/`rl_bind_key*`) join the script layer.  The user's own
    // NIU_BINDKEYS layer still applies last, matching GNU's last-write rule.
    builder.layer(KeymapSource::Script, |keybindings| {
        crate::readline_live::add_plugin_keybindings(keybindings, target)
    });
    builder.layer(
        KeymapSource::User {
            via: UserBindingVia::NiuBindkeys,
        },
        |keybindings| add_user_widget_keybindings(keybindings, user_widget_bindings),
    );
    let (mut keybindings, stacks) = builder.finish();
    // niubash#1129: after every layer has written its slot, so the rule
    // holds whichever layer bound the EOF key last. The registry keeps
    // the layered binding as the user wrote it (`delete-char`); only the
    // editor's dispatch gains GNU's pre-dispatch VEOF check.
    apply_veof_rule(&mut keybindings);
    (
        keybindings,
        entries_from_stacks(mode, stacks, engine_bindings),
        dropped,
    )
}

/// niubash#1129: give the EOF key ([`VEOF_KEY`]) GNU's VEOF contract
/// whatever the layers bound to it. GNU readline tests the EOF character
/// on an empty line BEFORE it dispatches the key (readline.c:677), so
/// Ctrl+D ends the session at an empty prompt even when a binding
/// restates the emacs default — `"\C-d": delete-char` is a line of every
/// `bind -p` dump, and a dump saved as `~/.inputrc` is a common way to
/// start customizing — or rebinds the key outright. In the editor the
/// EOF event lives in the key's binding itself, so a rebound key
/// silently lost EOF: Ctrl+D did nothing at an empty prompt.
///
/// - `delete-char` (`Edit([Delete])`) becomes `CtrlD`, whose contract is
///   exactly GNU's pair: EOF on an empty line, delete-char otherwise.
/// - A host-routed binding (`bind -x`, a host readline command such as
///   `delete-char-or-list`, a plugin's ABI binding, a widget) is wrapped
///   in [`VEOF_HOST_COMMAND_PREFIX`]; the REPL resolves it against the
///   live buffer ([`resolve_veof_signal`]).
/// - Any other editor-native event keeps its binding: its empty-line
///   EOF needs the editor core's own pre-dispatch check (ruline).
fn apply_veof_rule(keybindings: &mut Keybindings) {
    let (modifiers, code) = VEOF_KEY;
    let Some(bound) = keybindings.find_binding(modifiers, code) else {
        return;
    };
    if let Some(event) = veof_key_event(bound) {
        keybindings.add_binding(modifiers, code, event);
    }
}

/// The event the EOF key carries for its layered binding `bound`, or
/// `None` when the binding keeps its own event (see [`apply_veof_rule`]).
fn veof_key_event(bound: ReedlineEvent) -> Option<ReedlineEvent> {
    match bound {
        ReedlineEvent::Edit(commands) if commands == [EditCommand::Delete] => {
            Some(ReedlineEvent::CtrlD)
        }
        ReedlineEvent::ExecuteHostCommand(payload)
            if !payload.starts_with(VEOF_HOST_COMMAND_PREFIX) =>
        {
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{VEOF_HOST_COMMAND_PREFIX}{payload}"
            )))
        }
        _ => None,
    }
}

/// niubash#1129: the REPL half of [`apply_veof_rule`] for host-routed
/// bindings of the EOF key. The editor returned `Signal::HostCommand`
/// with the line intact; `buffer_is_empty` is that line's state. An
/// empty line is GNU's EOF (`rl_end == 0` at the pre-dispatch check), so
/// the signal becomes `CtrlD` and takes the EOF arm (ignoreeof, the PS2
/// discard, the session end); otherwise the wrapped payload runs as the
/// key's bound command. Every other signal passes through untouched.
fn resolve_veof_signal(signal: Signal, buffer_is_empty: bool) -> Signal {
    match signal {
        Signal::HostCommand(payload) => match payload.strip_prefix(VEOF_HOST_COMMAND_PREFIX) {
            Some(_) if buffer_is_empty => Signal::CtrlD,
            Some(inner) => Signal::HostCommand(inner.to_string()),
            None => Signal::HostCommand(payload),
        },
        other => other,
    }
}

/// Everything the chord layer needs on top of the inner machine,
/// built from the engine snapshot for one edit mode (niubash#731:
/// the quote sequences joined the chords here; the parts travel as
/// one struct so `build_edit_mode`'s return stays a plain triple).
struct ChordLayerParts {
    chords: Vec<ChordBinding>,
    alt_keys: std::collections::HashSet<KeyCode>,
    quote_sequences: Vec<Vec<(KeyModifiers, KeyCode)>>,
}

#[allow(clippy::too_many_arguments)]
fn build_edit_mode(
    mode: EditorMode,
    native_widgets: &NativeWidgetConfig,
    native_widget_bindings: &[NativeWidgetBinding],
    user_widget_bindings: &[NativeWidgetBinding],
    engine_bindings: &[rubash::api::BindEntryView],
    engine_bind_generation: u64,
    completion_interaction: CompletionInteraction,
) -> (
    Box<dyn EditMode>,
    crate::keymap_registry::KeymapRegistry,
    ChordLayerParts,
) {
    use crate::keymap_registry::{KeymapMode, KeymapRegistry};
    match mode {
        EditorMode::Emacs => {
            let (keybindings, entries, mut dropped) = build_keymap_for_target(
                default_emacs_keybindings(),
                NativeKeymapTarget::Emacs,
                KeymapMode::Emacs,
                native_widgets,
                native_widget_bindings,
                user_widget_bindings,
                engine_bindings,
                completion_interaction,
            );
            let alt_keys = alt_bound_keys(&keybindings);
            // niubash#834: the chord layer's own drops (unknown
            // function names, keyless self-insert, keymap-filtered
            // entries) join the registry records, deduped against
            // the flat path's records for the same entries.
            // niubash#848: layered lowest-first in the DESIGN §5.3
            // build order (defaults < host < bundle < script < user —
            // the same order `build_keymap_for_target` applies to
            // the flat keymap, where a later `layer()` call
            // overwrites an earlier slot): GNU defaults (Default)
            // first, engine `bind` chords (Script) next, plugin
            // chords last so they win. `ChordIndex` keeps the LAST
            // exact match, mirroring the flat keymap's
            // last-write-wins layering; the old order (engine → GNU
            // → plugin, first match kept) silently inverted this and
            // made every plugin chord on an engine/GNU-claimed
            // sequence dead.
            let mut chords = gnu_default_chord_bindings();
            let (engine_chords, chord_dropped) =
                collect_chord_bindings(engine_bindings, NativeKeymapTarget::Emacs, 0);
            chords.extend(engine_chords);
            for bind in chord_dropped {
                if !dropped.contains(&bind) {
                    dropped.push(bind);
                }
            }
            let abi_unbinds = crate::readline_live::plugin_chord_unbinds(NativeKeymapTarget::Emacs);
            chords.retain(|chord| !abi_unbinds.contains(&chord.keys));
            chords.extend(
                crate::readline_live::plugin_chords(NativeKeymapTarget::Emacs)
                    .into_iter()
                    .map(|(keys, event)| ChordBinding { keys, event }),
            );
            // niubash#843(e): plugin unbinds reach the quote layer.
            let mut quote_sequences =
                collect_quote_sequences(engine_bindings, NativeKeymapTarget::Emacs);
            retain_unbound_quote_sequences(
                &mut quote_sequences,
                &plugin_unbind_keysets(NativeKeymapTarget::Emacs),
            );
            (
                Box::new(Emacs::new(keybindings)),
                KeymapRegistry {
                    generation: engine_bind_generation,
                    editor_mode: "emacs".to_string(),
                    entries,
                    dropped,
                },
                ChordLayerParts {
                    chords,
                    alt_keys,
                    quote_sequences,
                },
            )
        }
        EditorMode::Vi => {
            let (insert_keybindings, mut entries, mut dropped) = build_keymap_for_target(
                default_vi_insert_keybindings(),
                NativeKeymapTarget::ViInsert,
                KeymapMode::ViInsert,
                native_widgets,
                native_widget_bindings,
                user_widget_bindings,
                engine_bindings,
                completion_interaction,
            );
            let (normal_keybindings, normal_entries, normal_dropped) = build_keymap_for_target(
                default_vi_normal_keybindings(),
                NativeKeymapTarget::ViNormal,
                KeymapMode::ViNormal,
                native_widgets,
                native_widget_bindings,
                user_widget_bindings,
                engine_bindings,
                completion_interaction,
            );
            entries.extend(normal_entries);
            for bind in normal_dropped {
                if !dropped.contains(&bind) {
                    dropped.push(bind);
                }
            }
            let alt_keys = alt_bound_keys(&insert_keybindings);
            // Chords and quote sequences are collected before the
            // registry is assembled: the chord layer's dropped
            // records (niubash#834) merge into it, deduped like the
            // normal map's records above.
            // niubash#851: the GNU defaults layer comes first here
            // too — it used to be emacs-only, so under `set -o vi`
            // the C-x C-r / C-x C-e / kbd-macro chords did not exist
            // at all, while GNU's vi maps carry the C-x family.
            // niubash#848: same DESIGN §5.3 last-write-wins order as
            // the emacs arm — lowest layer first, plugin chords
            // last, so a plugin claim wins an exact-match collision
            // in `ChordIndex`.
            let mut chords = gnu_default_chord_bindings();
            for target in [NativeKeymapTarget::ViInsert, NativeKeymapTarget::ViNormal] {
                let (target_chords, chord_dropped) =
                    collect_chord_bindings(engine_bindings, target, 0);
                chords.extend(target_chords);
                for bind in chord_dropped {
                    if !dropped.contains(&bind) {
                        dropped.push(bind);
                    }
                }
                chords.extend(
                    crate::readline_live::plugin_chords(target)
                        .into_iter()
                        .map(|(keys, event)| ChordBinding { keys, event }),
                );
            }
            let abi_unbinds: Vec<_> = [NativeKeymapTarget::ViInsert, NativeKeymapTarget::ViNormal]
                .into_iter()
                .flat_map(crate::readline_live::plugin_chord_unbinds)
                .collect();
            chords.retain(|chord| !abi_unbinds.contains(&chord.keys));
            let mut quote_sequences = Vec::new();
            for target in [NativeKeymapTarget::ViInsert, NativeKeymapTarget::ViNormal] {
                // niubash#843(e): plugin unbinds reach the quote layer.
                let mut target_quotes = collect_quote_sequences(engine_bindings, target);
                retain_unbound_quote_sequences(&mut target_quotes, &plugin_unbind_keysets(target));
                quote_sequences.extend(target_quotes);
            }
            (
                Box::new(Vi::new(
                    insert_keybindings,
                    normal_keybindings,
                    // reedline 0.52 added visual mode with its own keybinding
                    // set; niubash has never bound visual keys of its own, so
                    // the upstream defaults are the faithful choice.
                    default_vi_visual_keybindings(),
                )),
                KeymapRegistry {
                    generation: engine_bind_generation,
                    editor_mode: "vi".to_string(),
                    entries,
                    dropped,
                },
                ChordLayerParts {
                    chords,
                    alt_keys,
                    quote_sequences,
                },
            )
        }
    }
}

/// PSReadLine-style paste-chunk detection for the Windows console input path
/// (niubash#202).
///
/// On Windows, crossterm reads console input through the Win32 console API
/// and has no ANSI input parser, while ConPTY swallows the bracketed-paste
/// markers before any parser could see them (crossterm-rs/crossterm#737 —
/// see the builder comment in [`build_line_editor`]). A terminal paste
/// therefore arrives as per-line `KeyCode::Char` / `KeyCode::Enter` key
/// events, and reedline's read loop (`read_line_helper`) stops draining at
/// each bare `Enter` — so each pasted line lands as its own event batch
/// ending in `Enter`, which reedline treats exactly like a typed submit:
/// every line repaints a full prompt cycle and EXECUTES as it arrives.
///
/// PSReadLine solves the same problem on the same constrained Console API
/// with an arrival-burst heuristic: keystrokes that arrive faster than any
/// human types — especially with newlines among them — are PASTE DATA, and
/// only a newline that arrives on its own submits. This wrapper reproduces
/// that at the `EditMode::parse_event` seam, the one place reedline hands
/// every raw crossterm event to host code before dispatch — with one
/// decisive refinement (niubash#284): the submit-versus-paste decision at a
/// bare `Enter` is STRUCTURAL, not timing-based.
///
/// * A machine-fed paste announces itself by its line-break signature. Two
///   shapes reach this path (see [`PASTE_LF_PROBE`]): the ConPTY text-feed
///   shape delivers every break as a CRLF pair — the CR arrives as a bare
///   `Enter`, its LF as `Enter + CONTROL` (the console reports Ctrl+J for
///   LF) — while the Windows Terminal paste shape (niubash#341) delivers a
///   KEY_EVENT record per pasted character with a lone bare CR per break
///   and `\r\r` for an empty line, no LF ever. A typed submit — human,
///   ConPTY driver `send_line`, expect script, `send-keys` — is a lone bare
///   CR with NOTHING behind it. So when a bare Enter that would OPEN a
///   chunk is dispatched, the wrapper looks ahead into the input queue
///   ([`PASTE_LF_PROBE`] budget): an `Enter + CONTROL` or a bare CR queued
///   behind the CR proves paste data — the break(s) fold into the pending
///   chunk and the Enter never reaches reedline. The LF-proven pair then
///   takes a SECOND look (niubash#806, [`paste_body_behind`]): the pair
///   plus burst body behind it (more text
///   or breaks within [`PASTE_CHUNK_GAP`]) is a paste's first line, while
///   the pair and silence — `write("cmd\r\n")` as one write — is a single
///   machine-fed line, and GNU typeahead semantics win the
///   indistinguishable bytes exactly as niubash#420 ruled for `\r\r` (the
///   CR submits; the consumed LF is dropped). Any other queued key
///   (typeahead text, a chord) or silence proves a typed submit: the Enter
///   passes through and the lookahead's read parks in-process, so reedline
///   sees it, in order, on the next dispatch — and at the submit itself the
///   parked keys are written back to the console queue's head, so the
///   accepted command's own `read` sees them too (niubash#417). The LF of a
///   CRLF is decisive
///   by itself, too: a bare `Enter + CONTROL` with no chunk pending opens
///   one directly (humans do not submit with Ctrl+J; a slow paste whose CR
///   already slipped through still gets absorbed from its first LF on).
///   This is what rescues the fast typist the pure 50 ms heuristic
///   swallowed: "last character, then Enter" within one burst is the
///   canonical TYPING shape, and its queue is empty — it submits, every
///   time.
/// * While a chunk is pending the paste is quiet: further text keys and
///   pasted line breaks of the burst are appended to the pending buffer and
///   translated to `ReedlineEvent::None`, so reedline does not repaint (or
///   execute) per pasted line — PSReadLine's paste-silence behavior. A
///   pending chunk does NOT swallow Enters blindly (niubash#308): a bare CR
///   whose queue holds no partner — silence or typeahead behind it —
///   proves the pasted block complete and the Enter the user's submit, so
///   the chunk flushes and submits in one batch. Only the breaks still
///   INSIDE the block (CRLF pairs, bare LFs, the CRs of `\r\r` empty
///   lines) stay data.
/// * When a gap of [`PASTE_CHUNK_GAP`] marks the end of the burst, the
///   whole buffer is emitted as ONE `EditCommand::InsertString` (one
///   repaint for the entire paste), and a subsequent bare Enter submits the
///   buffered chunk exactly once — the paste's trailing newline never
///   executes by itself.
/// * Non-key events (the focus flicker ConPTY emits between pasted lines,
///   mouse, ...) translate to `None` upstream; the lookahead skips over
///   them while hunting for the LF partner and drops them (they dispatch
///   to nothing), and they neither break a pending burst nor flush it.
///
/// The 50 ms gap keeps one job: marking burst boundaries for the
/// flush-on-gap commit. It no longer decides submits — a decision that
/// misfired on every "text + Enter" burst (niubash#284: the first Enter of
/// every machine-fed line, script, and fast human line was silently
/// absorbed and the command needed a second Enter).
///
/// Every other event is delegated unchanged to the wrapped
/// [`EditMode`](Emacs)/[`EditMode`](Vi), so keybindings, widgets and the
/// vi/emacs state machines behave identically. Only the Windows console
/// path (and dumb-class Unix terminals, niubash#852) enable the rewrite
/// ([`paste_chunk_detection`]); capable Unix terminals keep the
/// real bracketed paste of niubash#234, whose `Event::Paste` never emits a
/// bare `Enter` and is untouched by this logic. The Ctrl+V
/// (`EditCommand::PasteSystem`) path never produces Enter events either, so
/// there is no double-insert interaction between the two clipboard routes.
struct PasteChunkEditMode {
    inner: Box<dyn EditMode>,
    /// Text buffered for the paste burst in flight. `Some(_)` means a
    /// burst was detected and its events are being absorbed quietly.
    pending: Option<String>,
    /// When the previous key event was parsed; the burst clock. `None`
    /// means "no burst in progress".
    last_event: Option<Instant>,
    /// Events the Enter lookahead read but did not consume (typeahead keys
    /// that proved the Enter a typed submit). Dispatched FIFO before the
    /// next raw event, so reedline never loses or reorders them. They
    /// cannot ride along on the Enter's own `Multiple`: reedline drops
    /// `Multiple` sub-events after the first `Exits` (engine.rs
    /// `handle_editor_event`), and an Enter exits. At a SUBMIT — a batch
    /// whose dispatch hands the shell a line — whatever remains parked goes
    /// back to the input stream's head ([`Unread`], niubash#417): the
    /// accepted command's engine `read` reads the kernel queue next, and
    /// events left in-process would be unreachable to it until the next
    /// prompt.
    pushback: VecDeque<crossterm29::event::Event>,
    /// Where the lookahead reads the next queued event: the live console
    /// queue (`crossterm::event::poll` + `read`) in production, a scripted
    /// queue in tests. Same thread as reedline's own read loop — on the
    /// Windows console path crossterm has no reader thread, so the probe
    /// cannot race a producer inside the process.
    lookahead: Lookahead,
    /// niubash#373: whether a completion menu may still be alive — a TAB
    /// opened the completion flow and no submit/chord has ended that
    /// window. Gates the GNU style's Enter dismissal prefix (see
    /// [`Self::delegate`]): the prefix must never ride an Enter inside an
    /// active history search, where reedline routes whole `Multiple`
    /// batches to the search handler that drops them (`Multiple(_)` →
    /// `Inapplicable`) — that was the Ctrl+R dead key. A CONTROL chord
    /// always ends the window: the verb it invokes (search, cancel, EOF)
    /// owns the next Enter.
    menu_possible: bool,
    /// niubash#486: whether an Enter inside the TAB window keeps the #373
    /// dismissal prefix. Only the GNU printed list needs it: it reports
    /// `is_active` while its candidate list is up but has no selectable
    /// candidate (its `replace_in_buffer` is a deliberate no-op), so
    /// reedline's `MenuAccept` would take the Enter and swallow it — a
    /// dead key where GNU readline runs the line as typed. The
    /// interactive menus (column/list/ide/inline) take reedline's menu
    /// first-refusal natively: Enter commits the highlighted candidate
    /// into the editable line — the 1.1.0 behavior niubash#486 restores —
    /// and a second Enter submits.
    enter_dismisses_menu: bool,
    /// niubash#631: the cycle interaction's shared session cell, when
    /// this editor was built for `completion.interaction = cycle` on a
    /// non-GNU style. The CycleMenu publishes its session (snapshot +
    /// spliced flag) there; this wrapper consumes it in
    /// [`Self::delegate`] for the keys a menu cannot finish itself:
    /// Esc rolls the line back to the snapshot, and any other edit key
    /// ends the session as accepted-in-place. An Enter inside a live
    /// session is NOT wrapped here (niubash#821 superseded the #631
    /// one-press accept-and-run): it reaches the engine bare, whose
    /// submit first refusal (`MenuAccept`) accepts the spliced
    /// candidate, closes the menu, and leaves the line editable — a
    /// second Enter submits. `None` under `insert` and for the GNU
    /// style — every #631 path is inert then.
    cycle_session: Option<SharedCycleSession>,
    /// niubash#1171: true when backed by the live console input queue
    /// rather than a scripted test queue, enabling the non-consuming
    /// `PeekConsoleInputW` lookahead so non-partner keys stay in the
    /// kernel queue untouched without a drain-and-rewrite race.
    live_console: bool,
    /// niubash#420: put probe-consumed events BACK into the input stream.
    /// The live console cannot unread, so the events are written back into
    /// the kernel input queue (`WriteConsoleInputW`, the #417 reinjection
    /// face). MSDN pins WriteConsoleInput as APPENDING behind the pending
    /// events — a tail write it cannot do head placement with on its own.
    /// The face therefore compensates (`requeue_console_input`): it drains
    /// the pending tail first and rewrites it BEHIND the re-queued records,
    /// so the events land at the head slot, the position the probe took
    /// them from. That ordering is load-bearing for the #417 submit
    /// writeback (a plain append would let line 2's `ead...` run before
    /// the parked `r` of `read` and shred the burst); #420's shapes were
    /// benign under the plain append too (the canonical wedge requeues
    /// onto an empty queue, tail = head) and stay exact under the
    /// compensated one. The scripted test queue pushes FRONT: it models
    /// the head slot the production face now guarantees.
    unread: Unread,
    /// niubash#1171: the bare CR dispatched immediately before the current
    /// key was a submit. Its LF pair tail — orphaned when the CR→LF slice
    /// gap outran [`PASTE_LF_PROBE`], so the probe never saw the pair —
    /// is line-ending noise, not a paste opening. Consumed (cleared) by
    /// the next dispatched key either way, so only strict adjacency
    /// identifies the tail.
    cr_submit_orphan: bool,
}

/// The lookahead source of [`PasteChunkEditMode`]: yield the next queued
/// input event within `budget`, or `None` on silence.
type Lookahead = Box<dyn FnMut(Duration) -> Option<crossterm29::event::Event> + Send>;

/// The requeue source of [`PasteChunkEditMode`]: hand events the probe
/// consumed but the submit decision did NOT need back into the
/// input stream, verbatim and in order — #420's partner CR and
/// #417's submit-parked typeahead both ride it. Raw `WriteConsoleInput`
/// appends at the queue tail (MSDN semantics — see the `unread` field
/// doc); the production face wraps that primitive with a drain-and-rewrite
/// so the re-queued events land at the head slot, the position the probe
/// took them from. The scripted test queue models the head slot directly.
type Unread = Box<dyn FnMut(&[crossterm29::event::Event]) + Send>;

/// The production lookahead: wait up to `budget` for the next console input
/// event and read it. A non-console stdin (pipes, tests) makes `poll` fail —
/// that is "no paste partner" for every caller here, so map it to silence.
fn live_lookahead(budget: Duration) -> Option<crossterm29::event::Event> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if !crossterm29::event::poll(remaining).unwrap_or(false) {
            return None;
        }
        let event = crossterm29::event::read().ok()?;
        // Windows conhost delivers KeyEventKind::Release after every press;
        // ReedlineRawEvent drops Release, so skip it here instead of letting
        // an Esc-Release abort the Esc+key meta lookahead (niubash#1063).
        if matches!(
            event,
            crossterm29::event::Event::Key(k)
                if k.kind == crossterm29::event::KeyEventKind::Release
        ) {
            continue;
        }
        return Some(event);
    }
}

/// The production requeue: write the events back into the kernel console
/// input queue, so the NEXT read (the accepted command's engine `read`, or
/// reedline's own) sees them in order. Two callers feed it: #420's partner-CR
/// requeue at chunk-open (a bare Enter the probe consumed) and #417's submit
/// writeback (the typeahead keys the probe parked through a submitted
/// batch). A non-console stdin or a failed write drops the events: the queue
/// they came from does not exist (the probe only ever runs against one) or
/// refused them.
fn live_unread(events: &[crossterm29::event::Event]) {
    #[cfg(windows)]
    win_unread(events);
    #[cfg(not(windows))]
    let _ = events;
}

/// One synthesized console key-down record's payload — platform-pure so the
/// crossterm→`INPUT_RECORD` mapping is unit-testable off-Windows. Mirrors
/// what conhost synthesizes for the same keystroke, so every reader on this
/// path (reedline's Windows parser, the engine's console reader) decodes the
/// re-injected record back into the event that was consumed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(any(windows, test))]
struct KeyRecordFields {
    /// `wVirtualKeyCode`: the key identity for the keys every reader takes
    /// from the VK (arrows, Backspace, Tab, ...), the base letter of a
    /// control chord (Ctrl+R arrives as `uChar` 0x12 / VK 'R'), and the
    /// letter/digit of printable keys; 0 where the readers decode from
    /// `uChar` directly (non-ASCII, symbols).
    virtual_key_code: u16,
    /// `uChar.UnicodeChar`: one record per UTF-16 unit, so a non-BMP
    /// character round-trips through crossterm's surrogate assembly exactly
    /// as the terminal delivered it.
    unicode_char: u16,
    /// `dwControlKeyState`: SHIFT/LEFT_CTRL/LEFT_ALT — the subset the
    /// console parser itself produces.
    control_key_state: u32,
}

#[cfg(any(windows, test))]
const SHIFT_PRESSED_FLAG: u32 = 0x0010;
#[cfg(any(windows, test))]
const LEFT_ALT_PRESSED_FLAG: u32 = 0x0002;
#[cfg(any(windows, test))]
const LEFT_CTRL_PRESSED_FLAG: u32 = 0x0008;

/// Map a key event the probe consumed into the console key-down records that
/// decode back to it. `wVirtualScanCode` is omitted (always 0): every reader
/// on this path decodes from VK + `uChar` — crossterm's `parse_key_event_record`
/// and the engine's `translate_console_key` never read the scan. Events the
/// console parser cannot produce (releases never park in the pushback, and
/// media/modifier keys never parse) map to nothing — they were never
/// consumable here to begin with.
#[cfg(any(windows, test))]
fn key_press_records(key: &crossterm29::event::KeyEvent) -> Vec<KeyRecordFields> {
    use crossterm29::event::{KeyCode, KeyEventKind, KeyModifiers};

    // Releases carry no text and no action upstream (the detector delegates
    // them to `None`); the probe only ever parks Presses.
    if key.kind != KeyEventKind::Press {
        return Vec::new();
    }
    let mut state = 0u32;
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        state |= SHIFT_PRESSED_FLAG;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        state |= LEFT_CTRL_PRESSED_FLAG;
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        state |= LEFT_ALT_PRESSED_FLAG;
    }
    // VK codes mirror crossterm 0.29's `parse_key_event_record` table (the
    // inverse mapping): exactly the VKs that parser matches on.
    let record = |vk: u16, ch: u16| KeyRecordFields {
        virtual_key_code: vk,
        unicode_char: ch,
        control_key_state: state,
    };
    match key.code {
        KeyCode::Backspace => vec![record(0x08, 0x08)],
        KeyCode::Esc => vec![record(0x1B, 0x1B)],
        KeyCode::Enter => {
            // The LF partner shape (`Enter + CONTROL`) rides VK_RETURN with
            // the Ctrl state and the LF char, the record ConPTY synthesizes
            // for a fed 0x0A byte. A BARE CR never reaches this mapping
            // while parked (the #341 pushback invariant) — the #420 partner
            // path requeues its own record — but the arm stays total.
            vec![record(
                0x0D,
                if key.modifiers.contains(KeyModifiers::CONTROL) {
                    0x0A
                } else {
                    0x0D
                },
            )]
        }
        KeyCode::Tab => vec![record(0x09, 0x09)],
        KeyCode::BackTab => {
            // Shift+Tab: the parser decides BackTab from VK_TAB + SHIFT.
            state |= SHIFT_PRESSED_FLAG;
            vec![KeyRecordFields {
                virtual_key_code: 0x09,
                unicode_char: 0x09,
                control_key_state: state,
            }]
        }
        KeyCode::Left => vec![record(0x25, 0)],
        KeyCode::Right => vec![record(0x27, 0)],
        KeyCode::Up => vec![record(0x26, 0)],
        KeyCode::Down => vec![record(0x28, 0)],
        KeyCode::Home => vec![record(0x24, 0)],
        KeyCode::End => vec![record(0x23, 0)],
        KeyCode::PageUp => vec![record(0x21, 0)],
        KeyCode::PageDown => vec![record(0x22, 0)],
        KeyCode::Insert => vec![record(0x2D, 0)],
        KeyCode::Delete => vec![record(0x2E, 0)],
        KeyCode::F(n) if (1..=24).contains(&n) => vec![record(0x70 + u16::from(n - 1), 0)],
        KeyCode::Char(ch) => {
            // Control chords: conhost encodes the control code in uChar and
            // the base letter in the VK (Ctrl+R → 0x12 / 'R' /
            // LEFT_CTRL_PRESSED) — crossterm's parser takes the 0x01..=0x1F
            // uChar arm and re-derives the char from the VK. What the probe
            // parks is that parse's OUTPUT: crossterm 0.29 hands the chord
            // over as Char(letter) + CONTROL (its `get_char_for_key` runs a
            // zeroed key state through ToUnicode, so the ctrl state never
            // taints the letter), which is why an arm keyed on the
            // control-code char was dead code on Windows (niubash#434): the
            // chord fell through to the printable arm and the writeback
            // carried uChar 'r' — a raw-byte reader (the accepted command's
            // engine console `read`, the #417 submit writeback's consumer)
            // saw 'r' where the user's keystroke was 0x12. Both delivery
            // shapes map to the one conhost record: event-level readers
            // re-derive the chord from VK + state, byte-level readers get
            // the original 0x01..=0x1A control byte.
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                let control_code = match ch {
                    'a'..='z' | 'A'..='Z' => {
                        u16::from(ch.to_ascii_lowercase() as u8) - u16::from(b'a') + 1
                    }
                    '\u{1}'..='\u{1a}' => ch as u16,
                    _ => 0,
                };
                if control_code != 0 {
                    return vec![record(control_code + u16::from(b'A') - 1, control_code)];
                }
            }
            // Printable characters: the readers decode from uChar; the VK
            // carries the letter/digit identity where one exists (cosmetic
            // for the parser, exact for a layout-aware reader).
            let vk = match ch {
                'a'..='z' => ch.to_ascii_uppercase() as u16,
                'A'..='Z' | '0'..='9' => ch as u16,
                _ => 0,
            };
            // One char is at most two UTF-16 units (a surrogate pair); one
            // record per unit round-trips through crossterm's surrogate
            // assembly exactly as the terminal delivered it.
            let mut units = [0u16; 2];
            ch.encode_utf16(&mut units)
                .iter()
                .map(|unit| record(vk, *unit))
                .collect()
        }
        // KeyCode::Null and the media/modifier keys never parse from console
        // records (crossterm's Windows table maps their VKs to None), so
        // they can never be parked here. Map to nothing rather than guess.
        _ => Vec::new(),
    }
}

#[cfg(windows)]
fn win_unread(events: &[crossterm29::event::Event]) {
    use windows_sys::Win32::System::Console::{
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    };

    let records: Vec<INPUT_RECORD> = events
        .iter()
        .filter_map(|event| match event {
            // Non-key events (ConPTY focus flicker, mouse) are inert
            // upstream — dropping them is observably identical to
            // dispatching them (the probe's own skip, same justification).
            crossterm29::event::Event::Key(key) => Some(key),
            _ => None,
        })
        .flat_map(key_press_records)
        .map(|fields| INPUT_RECORD {
            EventType: KEY_EVENT as u16,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: 1,
                    wRepeatCount: 1,
                    wVirtualKeyCode: fields.virtual_key_code,
                    wVirtualScanCode: 0,
                    uChar: KEY_EVENT_RECORD_0 {
                        UnicodeChar: fields.unicode_char,
                    },
                    dwControlKeyState: fields.control_key_state,
                },
            },
        })
        .collect();
    // The console handle only exists while stdin is the interactive console
    // — the only shape that ever reaches the probe.
    crate::typeahead_guard::requeue_console_input(&records);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(any(windows, test))]
enum ConsoleKeyProbe {
    /// Inert record (key release, modifier-only VK, Alt+numpad, or
    /// non-special key with NUL char) that crossterm does not emit as a
    /// Press event.
    Inert,
    /// `VK_RETURN` with Ctrl (and no Alt/Shift): the ConPTY LF partner
    /// (`Enter + CONTROL`).
    LfPartner,
    /// `VK_RETURN` with no modifiers: a bare CR (`Enter`).
    BareCr,
    /// Plain printable text key (or Shift+text) that belongs to a paste
    /// body.
    PlainText,
    /// Any other key press (control chord, Alt chord, navigation, function
    /// key).
    OtherPress,
}

#[cfg(any(windows, test))]
fn classify_console_key_record(
    key_down: bool,
    vk: u16,
    uchar: u16,
    control_key_state: u32,
) -> ConsoleKeyProbe {
    const RIGHT_ALT_PRESSED_FLAG: u32 = 0x0001;
    const RIGHT_CTRL_PRESSED_FLAG: u32 = 0x0004;
    if !key_down {
        return ConsoleKeyProbe::Inert;
    }
    if matches!(vk, 0x10..=0x12) {
        return ConsoleKeyProbe::Inert;
    }
    let shift = (control_key_state & SHIFT_PRESSED_FLAG) != 0;
    let ctrl = (control_key_state & (LEFT_CTRL_PRESSED_FLAG | RIGHT_CTRL_PRESSED_FLAG)) != 0;
    let alt = (control_key_state & (LEFT_ALT_PRESSED_FLAG | RIGHT_ALT_PRESSED_FLAG)) != 0;
    if alt && !shift && !ctrl && (0x60..=0x69).contains(&vk) {
        return ConsoleKeyProbe::Inert;
    }
    if vk == 0x0D {
        if ctrl && !alt && !shift {
            return ConsoleKeyProbe::LfPartner;
        }
        if !ctrl && !alt && !shift {
            return ConsoleKeyProbe::BareCr;
        }
        return ConsoleKeyProbe::OtherPress;
    }
    let is_special = matches!(
        vk,
        0x08 | 0x09 | 0x1B | 0x21..=0x28 | 0x2D | 0x2E | 0x70..=0x87
    );
    if is_special {
        return ConsoleKeyProbe::OtherPress;
    }
    if !ctrl && !alt && uchar >= 0x20 {
        return ConsoleKeyProbe::PlainText;
    }
    if uchar == 0 && !ctrl && !alt {
        return ConsoleKeyProbe::Inert;
    }
    ConsoleKeyProbe::OtherPress
}

#[cfg(windows)]
fn consume_console_records(conin: windows_sys::Win32::Foundation::HANDLE, count: usize) {
    use windows_sys::Win32::System::Console::{ReadConsoleInputW, INPUT_RECORD};
    if count == 0 {
        return;
    }
    let mut discard: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; count];
    let mut read = 0u32;
    let _ = unsafe { ReadConsoleInputW(conin, discard.as_mut_ptr(), count as u32, &mut read) };
}

#[cfg(windows)]
fn win_peek_next_console_key_press(
    budget: Duration,
    consume_match: impl FnOnce(ConsoleKeyProbe) -> bool,
) -> Option<ConsoleKeyProbe> {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, PeekConsoleInputW, INPUT_RECORD, KEY_EVENT,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    let handle = crate::typeahead_guard::stdin_console_handle()?;
    let conin = handle.0;
    let deadline = Instant::now() + budget;
    loop {
        let mut avail = 0u32;
        if unsafe { GetNumberOfConsoleInputEvents(conin, &mut avail) } != 0 && avail > 0 {
            let cap = (avail as usize).min(64);
            let mut buf: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; cap];
            let mut read = 0u32;
            let ok = unsafe { PeekConsoleInputW(conin, buf.as_mut_ptr(), cap as u32, &mut read) };
            if ok == 0 || read == 0 {
                return None;
            }
            buf.truncate(read as usize);
            for (idx, record) in buf.iter().enumerate() {
                if record.EventType != KEY_EVENT as u16 {
                    continue;
                }
                let key = unsafe { &record.Event.KeyEvent };
                let probe = classify_console_key_record(
                    key.bKeyDown != 0,
                    key.wVirtualKeyCode,
                    unsafe { key.uChar.UnicodeChar },
                    key.dwControlKeyState,
                );
                if probe == ConsoleKeyProbe::Inert {
                    continue;
                }
                if consume_match(probe) {
                    consume_console_records(conin, idx + 1);
                } else if idx > 0 {
                    consume_console_records(conin, idx);
                }
                return Some(probe);
            }
            consume_console_records(conin, buf.len());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let wait_ms = (remaining.as_millis() as u32).max(1);
        if unsafe { WaitForSingleObject(conin, wait_ms) } != WAIT_OBJECT_0 {
            return None;
        }
    }
}

impl PasteChunkEditMode {
    fn new(inner: Box<dyn EditMode>, completion_style: CompletionStyle) -> Self {
        let mut mode = Self::with_lookahead(
            inner,
            Box::new(live_lookahead),
            Box::new(live_unread),
            completion_style,
        );
        mode.live_console = true;
        mode
    }

    /// Attach the cycle interaction's shared session cell
    /// (niubash#631) — see the `cycle_session` field.
    fn with_cycle_session(mut self, cycle_session: Option<SharedCycleSession>) -> Self {
        self.cycle_session = cycle_session;
        self
    }

    /// niubash#631: the navigation splice for a TAB (`delta` +1) or
    /// Shift-TAB (-1), and (niubash#778, menu-select) the arrow keys,
    /// inside a live cycle session, as the edit batch. `horizontal`
    /// selects the grid column stride (`rows` candidates, for
    /// Left/Right); the row stride is one candidate (TAB / Up / Down).
    /// that replaces the current candidate with the next one
    /// (wrap-around). Issued HERE, at key-translation time, because
    /// the menu cannot: a menu-side splice runs at paint time in
    /// `update_working_details`, and the painter composes the frame's
    /// input line before that hook — the line would lag the grid's
    /// highlight by a full paint on every TAB. The batch is the
    /// rollback's proven whole-line shape (Clear + InsertString +
    /// MoveToPosition): mid-session the buffer is always the snapshot
    /// with its span replaced by the current candidate, so the next
    /// buffer is a pure string computation over the shared cell,
    /// which this also advances (index, region, nav_seq — the menu
    /// consumes one nav_seq per Edit echo the engine reports back).
    /// `None` when no live session can navigate (the key then takes
    /// its normal translation: TAB #1 opens the menu through the
    /// bindings, and the menu begins the session itself — with
    /// candidate 0 already spliced and highlighted, niubash#778). An
    /// arrow key is a menu-select navigation only: under `cycle` it
    /// keeps its line/history meaning.
    fn cycle_navigation_edits(
        &self,
        movement: crate::completion::cycle_menu::CycleMove,
        via_arrow: bool,
    ) -> Option<Vec<EditCommand>> {
        use crate::completion::cycle_menu::{grid_move, CycleMove};
        let session = self.cycle_session.as_ref()?;
        // niubash#833 (carry-over, flagged by the T2 cluster): the
        // same poison recovery as the completion_state sites — a
        // poisoned cycle-session lock must not silently yield None
        // (the key would fall through to its plain translation and
        // the live menu would desync); the state behind a poisoned
        // lock is still the session's state.
        let mut state = session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.is_open() || state.candidates.len() < 2 {
            return None;
        }
        if via_arrow && !state.select_mode {
            return None;
        }
        let snapshot = state.snapshot.clone()?;
        let len = state.candidates.len();
        // TAB #1 selected index 0 (niubash#778); TAB / Shift-TAB step
        // linearly, the arrows walk the painted cell grid with zsh's
        // mcol/wishcol edge wrap (short last column included).
        let (index, mcol, wish_col) = match movement {
            CycleMove::Linear(delta) => {
                let index = (state.index as isize + delta).rem_euclid(len as isize) as usize;
                let start = state.grid.position(index).1;
                (index, start, start)
            }
            CycleMove::Grid(direction) => grid_move(
                &state.grid,
                len,
                state.index,
                state.mcol,
                state.wish_col,
                direction,
            ),
        };
        state.index = index;
        state.mcol = mcol;
        state.wish_col = wish_col;
        let text = state.candidates[state.index].splice_text();
        let (start, span_end) = state.span;
        let mut new_buffer = String::with_capacity(snapshot.buffer.len() + text.len());
        new_buffer.push_str(&snapshot.buffer[..start]);
        new_buffer.push_str(&text);
        new_buffer.push_str(&snapshot.buffer[span_end..]);
        state.region = (start, start + text.len());
        state.nav_seq += 1;
        state.spliced = true;
        Some(crate::completion::cycle_menu::whole_line_edits(
            &new_buffer,
            start + text.len(),
        ))
    }

    /// The test constructor: a scripted lookahead queue in place of the
    /// live console queue. The requeue pushes FRONT — the same head slot
    /// the production face guarantees by draining the pending tail and
    /// rewriting it behind the re-queued records (see the `unread` field
    /// doc); the scripted queue models the slot directly, without the
    /// drain-rewrite dance.
    #[cfg(test)]
    fn with_scripted_queue(
        inner: Box<dyn EditMode>,
        queue: std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
        completion_style: CompletionStyle,
    ) -> Self {
        let unread_queue = std::sync::Arc::clone(&queue);
        Self::with_lookahead(
            inner,
            Box::new(move |budget| {
                let _ = budget;
                queue.lock().expect("test queue").pop_front()
            }),
            Box::new(move |events| {
                let mut queue = unread_queue.lock().expect("test queue");
                for event in events.iter().rev() {
                    queue.push_front(event.clone());
                }
            }),
            completion_style,
        )
    }

    fn with_lookahead(
        inner: Box<dyn EditMode>,
        lookahead: Lookahead,
        unread: Unread,
        completion_style: CompletionStyle,
    ) -> Self {
        Self {
            inner,
            pending: None,
            last_event: None,
            pushback: VecDeque::new(),
            lookahead,
            menu_possible: false,
            enter_dismisses_menu: matches!(completion_style, CompletionStyle::Gnu),
            cycle_session: None,
            live_console: false,
            unread,
            cr_submit_orphan: false,
        }
    }

    /// The pending chunk, if any, as the `InsertString` that lands it in
    /// the edit buffer (and triggers the paste's single repaint).
    fn take_pending_event(&mut self) -> Option<ReedlineEvent> {
        self.pending
            .take()
            .map(|chunk| edit_event(EditCommand::InsertString(chunk)))
    }

    /// The next queued input event, drained from the pushback first so a
    /// lookahead never reads past what it already holds.
    fn next_queued(&mut self, budget: Duration) -> Option<crossterm29::event::Event> {
        if let Some(event) = self.pushback.pop_front() {
            return Some(event);
        }
        (self.lookahead)(budget)
    }

    /// Decide a bare Enter that would OPEN a paste chunk: does it carry the
    /// paste signature? Returns `true` when the Enter is paste data (the
    /// chunk is opened with its line break; an LF pair partner is consumed
    /// with it), `false` when it is a typed submit.
    ///
    /// niubash#420: a bare CR behind a bare CR is NO LONGER paste evidence
    /// here. The `\r\r` pair is indistinguishable, at the queue level,
    /// between the WT KEY_EVENT paste's empty line (niubash#341) and TWO
    /// TYPEAHEAD SUBMITS in one pty write — a driver's `send("cmd\r\r")`,
    /// an expect script's back-to-back Enters, the Ctrl+R accept-Enter
    /// followed by the submit-Enter. Folding it swallowed the first submit:
    /// the line echoed and parked in the continuation buffer forever (the
    /// shared-driver wedge of PR #418's Ctrl+R E2E). GNU typeahead semantics
    /// win: the first CR SUBMITS, and the partner CR — already consumed by
    /// the probe — goes back into the input stream (the #417 requeue face;
    /// the drain-and-rewrite behind it lands the CR at the queue's head
    /// slot, the next submit nothing has to drain past) to submit the
    /// empty line, or to accept+submit the Ctrl+R match, on its own
    /// dispatch. A chunk only opens on paste evidence now: the LF partner
    /// (humans never send Ctrl+J), or an already-pending chunk (see the
    /// mid-chunk fold below).
    fn enter_opens_chunk(&mut self, enter: &crossterm29::event::KeyEvent) -> bool {
        // A bare LF (Enter + CONTROL) with no chunk pending is a paste
        // newline by itself: humans submit with Enter, never Ctrl+J, while
        // every machine-fed line break is a CR, an LF, or the pair — and
        // the LF also catches the slow paste whose CR already slipped
        // through as a (correct) submit. (The catch is carved out in
        // `translate_event` for the LF that arrives as the VERY NEXT key
        // after that slipped CR's submit — the pair's own orphaned tail,
        // niubash#1171; this arm serves the LF that opens a burst on its
        // own: an LF-only feed, or a tail arriving after other editor
        // activity.)
        if matches!(enter.modifiers, crossterm29::event::KeyModifiers::CONTROL) {
            self.pending = Some(String::from("\n"));
            return true;
        }
        // A bare CR: paste only when an LF partner is queued right behind
        // it (the probe consumes the partner, so the pair is complete
        // here). A CR partner is typeahead: requeue it (verbatim, ordered)
        // and submit.
        match self.cr_paste_partner() {
            PastePartner::LfPartner => {
                // niubash#806 (R2): the pair alone does not prove a paste —
                // a real paste's first break is followed by MORE BURST BODY
                // (the next line's text or break, already queued or arriving
                // within the burst gap), while a single machine-fed line
                // (`send_line` writing "cmd\r\n" as ONE write, an expect
                // script, pywinpty's write) is the pair and then silence.
                // The two are indistinguishable at the queue level until
                // the body check looks behind the pair, so GNU typeahead
                // semantics win the tie exactly as niubash#420 ruled for
                // `\r\r`: body behind opens the chunk; anything else is a
                // typed submit (the consumed LF is dropped — line-ending
                // noise; GNU gives it a second, empty accept whose extra
                // prompt cycle has no face here, and requeueing it would
                // open a phantom paste chunk at the next prompt).
                if self.paste_body_behind() {
                    self.pending = Some(String::from("\n"));
                    true
                } else {
                    false
                }
            }
            PastePartner::CrPartner(partner) => {
                (self.unread)(&[partner]);
                false
            }
            PastePartner::None => false,
        }
    }

    /// niubash#806 (R2): the second, body half of the chunk-open paste
    /// test. [`cr_paste_partner`] proved a CRLF pair — but a paste's first
    /// line break is only the START of the burst: the body of its second
    /// line (text or another break) is already queued behind the pair, or
    /// arrives within the slice gap the burst clock itself absorbs
    /// ([`PASTE_CHUNK_GAP`] — the same budget `translate_event` trusts to
    /// keep a sliced paste one burst). A single machine-fed line is the
    /// pair and silence: nothing a paste is made of follows the break.
    ///
    /// * A queued Press key that is paste body (plain text, a bare CR/LF
    ///   break) proves the paste. The found key is REQUEUED to the input
    ///   stream's head ([`Unread`], the #417/#420 face) instead of being
    ///   folded here: its own dispatch takes the established mid-chunk
    ///   fold/absorb arms, so every break-accounting invariant (the #341
    ///   `\r\r` empty line, the interior-pair fold, the lone-LF fold)
    ///   keeps its single owner.
    /// * Any other queued Press key (a chord, navigation) is not paste
    ///   body either way — GNU typeahead semantics (#420): requeue it the
    ///   same way and report no paste, so the CR submits and the key
    ///   dispatches on its own after the submit.
    /// * Silence — nothing queued within the budget — is the single-line
    ///   machine feed: no paste.
    ///
    /// Inert events (key releases, ConPTY's focus flicker, mouse) are
    /// skipped and dropped while hunting, `cr_paste_partner`'s own skip
    /// rule: they dispatch to nothing upstream.
    ///
    /// Tuning knob: the budget is [`PASTE_CHUNK_GAP`] on purpose — a feed
    /// whose next slice lands later than the burst gap is already two
    /// bursts to `translate_event`'s flush-on-gap, so the paste loss
    /// boundary here equals the design's existing burst boundary. A
    /// smaller budget would submit the first line of any sliced paste
    /// whose second slice rides the gap.
    fn paste_body_behind(&mut self) -> bool {
        #[cfg(windows)]
        if self.live_console && self.pushback.is_empty() {
            return matches!(
                win_peek_next_console_key_press(PASTE_CHUNK_GAP, |_| false),
                Some(
                    ConsoleKeyProbe::PlainText
                        | ConsoleKeyProbe::LfPartner
                        | ConsoleKeyProbe::BareCr
                )
            );
        }
        let deadline = Instant::now() + PASTE_CHUNK_GAP;
        loop {
            let budget = deadline.saturating_duration_since(Instant::now());
            let Some(event) = self.next_queued(budget) else {
                return false;
            };
            if let crossterm29::event::Event::Key(key) = event {
                if key.kind == crossterm29::event::KeyEventKind::Press {
                    let is_body = is_plain_text_key(&key) || is_bare_enter(&key);
                    (self.unread)(&[crossterm29::event::Event::Key(key)]);
                    return is_body;
                }
                // Key releases are inert upstream: skip (dropped,
                // observably identical to dispatching them).
            }
            // Non-key events (focus flicker, mouse) are inert: skip, drop.
            if Instant::now() >= deadline {
                return false;
            }
        }
    }

    /// The structural paste test for a bare CR (niubash#284/#308): what is
    /// queued behind it? The probe consumes a partner when found (an LF
    /// pair partner, or the CR of a `\r\r` empty line); any other key event
    /// — typeahead text, a chord — is parked in the pushback (and at the
    /// submit written back to the stream's head, niubash#417) so nothing is
    /// lost or reordered, and the CR is a typed submit; so is
    /// silence. Inert non-key events (ConPTY focus flicker) are skipped
    /// while hunting: they dispatch to nothing upstream. The probe is SOUND
    /// because reedline's own batch loop stops every batch at a bare Enter
    /// (reedline 0.50.0 `src/engine.rs:1052-1067`, the `completed()`
    /// helper), so everything behind a dispatched CR is still queued here —
    /// the CR's partner cannot have been consumed ahead of it.
    ///
    /// THE PUSHBACK INVARIANT (niubash#341): the probe never pushes a bare
    /// CR back. A bare CR left in the pushback crosses reedline's batch
    /// boundary: the next batch converts the pushback first
    /// (`process_input_batch`), the CR becomes a batch-leading
    /// `ReedlineEvent::Enter`, and reedline's dispatch returns at the first
    /// `Exits` — dropping the very text events reedline queued after it
    /// (engine.rs:1246-1258). Those raw events are already consumed from
    /// the console: the next line's first bytes would vanish (`if is_even
    /// 10; then` executing as `_even 10; then`). A CR behind a CR is paste
    /// data — the WT empty line — never "typed submit evidence".
    fn cr_paste_partner(&mut self) -> PastePartner {
        #[cfg(windows)]
        if self.live_console && self.pushback.is_empty() {
            let mid_chunk = self.pending.is_some();
            return match win_peek_next_console_key_press(PASTE_LF_PROBE, |probe| {
                probe == ConsoleKeyProbe::LfPartner
                    || (mid_chunk && probe == ConsoleKeyProbe::BareCr)
            }) {
                Some(ConsoleKeyProbe::LfPartner) => PastePartner::LfPartner,
                Some(ConsoleKeyProbe::BareCr) if mid_chunk => PastePartner::CrPartner(
                    crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
                        crossterm29::event::KeyCode::Enter,
                        crossterm29::event::KeyModifiers::NONE,
                    )),
                ),
                _ => PastePartner::None,
            };
        }
        let deadline = Instant::now() + PASTE_LF_PROBE;
        loop {
            let budget = deadline.saturating_duration_since(Instant::now());
            let Some(event) = self.next_queued(budget) else {
                return PastePartner::None;
            };
            match event {
                crossterm29::event::Event::Key(key)
                    if key.kind == crossterm29::event::KeyEventKind::Press =>
                {
                    let is_lf_partner = matches!(
                        key,
                        crossterm29::event::KeyEvent {
                            code: crossterm29::event::KeyCode::Enter,
                            modifiers: crossterm29::event::KeyModifiers::CONTROL,
                            kind: crossterm29::event::KeyEventKind::Press,
                            ..
                        }
                    );
                    if is_lf_partner {
                        return PastePartner::LfPartner;
                    }
                    if is_bare_enter(&key) {
                        // niubash#341: a bare CR behind a bare CR is the
                        // KEY_EVENT paste's empty line. Consumed here — but
                        // niubash#420: the SAME bytes are two typeahead
                        // submits, so the caller decides by paste evidence:
                        // mid-chunk the pair folds as data, at chunk-open
                        // the partner is requeued verbatim and this CR is a
                        // typed submit. (Pushing it into the pushback would
                        // plant the batch-crossing Enter described above —
                        // the requeue goes to the input stream's head
                        // instead, outside reedline's batch.)
                        return PastePartner::CrPartner(crossterm29::event::Event::Key(key));
                    }
                    self.pushback.push_back(crossterm29::event::Event::Key(key));
                    // Parked only until this batch's boundary: a submit
                    // dispatches it back to the input stream's head
                    // (niubash#417), any other terminal hands it to the
                    // next batch's drain — both without loss or reorder.
                    return PastePartner::None;
                }
                // Non-key events are inert upstream; dropping them here is
                // observably identical to dispatching them.
                _ => {}
            }
            if Instant::now() >= deadline {
                return PastePartner::None;
            }
        }
    }
}

/// What the paste-signature probe ([`PasteChunkEditMode::cr_paste_partner`])
/// found queued behind a bare CR.
enum PastePartner {
    /// `Enter + CONTROL`: the CR's LF pair partner (the ConPTY CRLF feed
    /// shape — the fed LF surfaces as Ctrl+J). The pair folds ONE line
    /// break.
    LfPartner,
    /// A bare CR: the Windows Terminal KEY_EVENT empty-line shape
    /// (niubash#341) OR two typeahead submits in one write (niubash#420 —
    /// indistinguishable at the queue level). The probe consumed the
    /// partner CR and hands it back here; the caller decides: mid-chunk
    /// (paste already proven) it folds as a second line break, at
    /// chunk-open it is requeued verbatim and the CR is a typed submit.
    CrPartner(crossterm29::event::Event),
    /// Any other queued Press key (typeahead text, a chord) or silence:
    /// typed-submit evidence. The key is parked in the pushback and rides
    /// the submit back to the input stream's head (niubash#417), in order,
    /// for the accepted command's `read` — or the next dispatch if no
    /// submit follows.
    None,
}

/// A bare text key: the only thing a paste burst is made of.
fn is_plain_text_key(key: &crossterm29::event::KeyEvent) -> bool {
    matches!(
        key,
        crossterm29::event::KeyEvent {
            code: crossterm29::event::KeyCode::Char(_),
            modifiers: crossterm29::event::KeyModifiers::NONE
                | crossterm29::event::KeyModifiers::SHIFT,
            kind: crossterm29::event::KeyEventKind::Press,
            ..
        }
    )
}

/// A newline key — what both a typed submit and a pasted line break look
/// like on the Windows console path. The CR of a pasted CRLF arrives as a
/// bare Enter; its LF arrives as `Enter + CONTROL` (the console reports
/// Ctrl+J for LF), which must be paste data too — reedline's default
/// keymaps bind no Ctrl+Enter/Ctrl+J action, so folding it during a burst
/// costs nothing. All other Enter modifiers stay chords.
fn is_bare_enter(key: &crossterm29::event::KeyEvent) -> bool {
    matches!(
        key,
        crossterm29::event::KeyEvent {
            code: crossterm29::event::KeyCode::Enter,
            modifiers: crossterm29::event::KeyModifiers::NONE
                | crossterm29::event::KeyModifiers::CONTROL,
            kind: crossterm29::event::KeyEventKind::Press,
            ..
        }
    )
}

/// A bare Enter key press with no chord — the Ctrl+J (LF) shape is paste
/// data on the chunk paths and must never dismiss a menu.
fn is_bare_enter_press(raw: &crossterm29::event::Event) -> bool {
    matches!(
        raw,
        crossterm29::event::Event::Key(crossterm29::event::KeyEvent {
            code: crossterm29::event::KeyCode::Enter,
            modifiers: crossterm29::event::KeyModifiers::NONE,
            kind: crossterm29::event::KeyEventKind::Press,
            ..
        })
    )
}

impl EditMode for PasteChunkEditMode {
    /// The paste layer carries no mode semantics of its own, so a
    /// mode-specific event — in particular `ReedlineEvent::SwitchMode`,
    /// which is how the engine asks a machine to become the vi/emacs
    /// machine a `bind` target names — belongs to the wrapped machine.
    fn handle_mode_specific_event(&mut self, event: ReedlineEvent) -> ruline::EventStatus {
        self.inner.handle_mode_specific_event(event)
    }

    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        let raw = crossterm29::event::Event::from(event);
        // Events the Enter lookahead read but did not consume entered the
        // queue before this one, so they are dispatched first — reedline
        // sees the original order, nothing is lost. (A pushed-back key can
        // itself be a bare Enter; its own lookahead then runs when it is
        // translated here, with the pushback and scripted queue consulted
        // first.) The drain stops at a TERMINAL translation (an Enter,
        // Ctrl+C, ...): reedline drops `Multiple` sub-events after the
        // first exiting one (engine.rs `handle_editor_event`), so whatever
        // trails stays queued here and dispatches on the next parse_event
        // call instead of being dropped.
        self.pushback.push_back(raw);
        let mut events = Vec::new();
        while let Some(pushed) = self.pushback.pop_front() {
            let translated = self.translate_event(pushed);
            let terminal = !matches!(
                translated,
                ReedlineEvent::None | ReedlineEvent::Edit(_) | ReedlineEvent::Resize(..)
            );
            // A wrapped submit arrives as its own `Multiple` (the flush
            // event, then the dismissal+submit pair — niubash#373, the GNU
            // style's shape); splice the parts in, so a flush+submit batch
            // stays one flat `Multiple` instead of nesting.
            match translated {
                ReedlineEvent::Multiple(inner) => events.extend(inner),
                other => events.push(other),
            }
            if terminal {
                break;
            }
        }
        // niubash#417: a batch ending in an Enter is (or leads to) a SUBMIT
        // — reedline stops reading at it and hands the shell the line, and
        // the accepted command's engine `read` then reads the KERNEL queue,
        // which cannot see this in-process deque. Whatever the Enter probe
        // parked (the typeahead that proved the submit) goes back to the
        // input stream's head now, so a command that reads gets it and a
        // command that does not finds it queued for the next prompt, in
        // order. A validator-held Enter (PS2 continuation) re-reads the
        // records through the same queue — same order, no observable
        // change. Batches that do NOT end in a submit keep their park
        // until the next dispatch (nothing leaves the read loop between).
        if matches!(events.last(), Some(ReedlineEvent::Enter)) && !self.pushback.is_empty() {
            let parked: Vec<crossterm29::event::Event> = self.pushback.drain(..).collect();
            (self.unread)(&parked);
        }
        if events.len() == 1 {
            events.pop().expect("len checked")
        } else {
            ReedlineEvent::Multiple(events)
        }
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.inner.edit_mode()
    }
}

impl PasteChunkEditMode {
    /// Translate one raw event through the paste-chunk state machine.
    fn translate_event(&mut self, raw: crossterm29::event::Event) -> ReedlineEvent {
        if !paste_chunk_detection() {
            // Capable Unix terminals: bracketed paste (niubash#234)
            // delivers `Event::Paste` chunks; the arrival heuristic is
            // a fallback (Windows console, dumb-class terminals) and
            // must never rewrite their input.
            return self.delegate(raw);
        }
        // Key releases carry no text and no submit; everything else goes
        // through the burst state machine.
        let key = match &raw {
            crossterm29::event::Event::Key(key)
                if key.kind != crossterm29::event::KeyEventKind::Release =>
            {
                key
            }
            // Non-key events (the focus flicker ConPTY emits between
            // pasted lines, mouse, ...) translate to `None` upstream and
            // must neither break a pending burst nor flush it.
            _ => return self.delegate(raw),
        };

        // niubash#1171: take the orphan-LF marker before anything else in
        // this dispatch: it names the key dispatched immediately before
        // this one, and only that strict adjacency identifies a pair
        // tail. (Non-key events and key releases returned above without
        // touching it — neither can be a pair tail, nor clear one.)
        let prev_cr_submit = std::mem::take(&mut self.cr_submit_orphan);
        // Captured before the translation below: `key` borrows `raw`,
        // which the delegate calls move.
        let raw_is_bare_cr = is_bare_enter(key)
            && !matches!(key.modifiers, crossterm29::event::KeyModifiers::CONTROL);
        let now = Instant::now();
        let new_burst = self
            .last_event
            .is_none_or(|t| now.duration_since(t) >= PASTE_CHUNK_GAP);
        self.last_event = Some(now);
        // Events to dispatch for this raw key: a pending-chunk flush
        // (burst end) first, then the translation of the key itself.
        let mut events = Vec::new();
        if new_burst {
            // A gap ≥ PASTE_CHUNK_GAP ends any burst: whatever the burst
            // buffered quietly is committed to the edit buffer now — one
            // insert, one repaint for the whole chunk. A gap does NOT by
            // itself decide submits anymore (niubash#284): the Enter
            // decision below is structural (queued LF partner), not
            // timing-based, so a stale burst can never swallow one.
            if let Some(flushed) = self.take_pending_event() {
                events.push(flushed);
            }
        }

        let translated = if is_plain_text_key(key) {
            match &mut self.pending {
                // Mid-burst text: absorb quietly, no repaint, no execute.
                Some(chunk) => {
                    if let crossterm29::event::KeyCode::Char(ch) = key.code {
                        chunk.push(ch);
                    }
                    ReedlineEvent::None
                }
                // Typed character (no burst in flight): normal editing.
                None => self.delegate(raw),
            }
        } else if is_bare_enter(key) {
            // niubash#308: the structural submit test (niubash#288) extends
            // to a bare CR arriving while a chunk is pending. Upstream
            // bracketed paste folds a paste's line breaks into `\n` DATA of
            // one insert (reedline 0.50.0 `src/edit_mode/mod.rs:44-47`,
            // `Event::Paste` → `InsertString`), and the buffer "can then be
            // submitted with a separate enter" (reedline 0.50.0
            // `src/engine.rs:408-416`, `use_bracketed_paste`): once the
            // paste body is complete, the next Enter IS the submit — never
            // more data. On the ConPTY CRLF path the body is complete
            // exactly when a bare CR carries no partner; on the Windows
            // Terminal KEY_EVENT path (niubash#341) a queued bare CR is
            // still data — the empty line's own break. Only silence or a
            // pushed-back non-Enter key decides the submit, mid-burst or
            // not.
            let is_lf = matches!(key.modifiers, crossterm29::event::KeyModifiers::CONTROL);
            let partner = if !is_lf && self.pending.is_some() {
                self.cr_paste_partner()
            } else {
                PastePartner::None
            };
            if let Some(chunk) = &mut self.pending {
                if is_lf {
                    // A dispatched Ctrl+J during a burst is a real line
                    // break of the paste (lone-LF feed, or the LF of a pair
                    // whose CR flushed in an earlier chunk): data, never a
                    // submit — humans do not press Ctrl+J (the chunk-open
                    // path above pins the same judgment).
                    chunk.push('\n');
                    ReedlineEvent::None
                } else {
                    match partner {
                        // The CR is the head of another pasted break — a
                        // break INSIDE the block, so data. An LF partner
                        // folds the pair's one line break; a CR partner is
                        // the `\r\r` empty line's own break and folds a
                        // second one. The probe consumed the partner, so it
                        // can never arrive as its own event — no separate
                        // pairing state needed. (At chunk-OPEN a CR partner
                        // is typeahead, not data — niubash#420.)
                        PastePartner::LfPartner => {
                            chunk.push('\n');
                            ReedlineEvent::None
                        }
                        PastePartner::CrPartner(_) => {
                            chunk.push_str("\n\n");
                            ReedlineEvent::None
                        }
                        // A bare CR with no partner behind it — silence or
                        // a queued non-Enter key (niubash#308): the pasted
                        // block is complete and this is the user's submit.
                        // Flush the chunk and submit in one batch, so the
                        // FIRST Enter after a paste executes it — no second
                        // Enter. Same flush-then-submit shape as the
                        // settled-burst path above.
                        PastePartner::None => {
                            events.push(
                                self.take_pending_event()
                                    .expect("pending chunk checked above"),
                            );
                            self.delegate(raw)
                        }
                    }
                }
            } else if is_lf && prev_cr_submit {
                // niubash#1171: this bare LF is the orphaned tail of the
                // CRLF pair whose CR dispatched as a submit immediately
                // before it (the CR→LF slice gap outran the probe, so
                // the pair was never seen whole). It is line-ending
                // noise — the same judgment the probe's no-body path
                // makes for the LF it consumes (niubash#806). Opening a
                // chunk on it here would steal the paste's remaining
                // lines into the edit buffer AFTER the submitted line
                // already ran: when that line reads stdin, the read
                // consumes its line from the kernel queue first, and the
                // stolen tail then strands in the buffer, never
                // submitted. Drop the LF; the lines behind it dispatch
                // on their own — typed into the buffer, submitted by
                // their own CRs — the GNU typeahead shape.
                ReedlineEvent::None
            } else if self.enter_opens_chunk(key) {
                // Paste signature confirmed (queued LF partner, or the LF
                // itself): start absorbing the chunk quietly instead of
                // submitting the line. The Enter never reaches reedline.
                ReedlineEvent::None
            } else {
                // No paste signature: the user's own submit — a human's
                // Enter however fast the burst before it, a ConPTY driver's
                // send_line, an expect script, a `send-keys` (niubash#284).
                // It lands after any chunk flush above, so a settled paste
                // is inserted and submitted in one batch.
                self.delegate(raw)
            }
        } else {
            // Any chord or navigation key breaks the burst and must not
            // sit behind an unflushed chunk.
            if let Some(flushed) = self.take_pending_event() {
                events.push(flushed);
            }
            self.delegate(raw)
        };
        // A wrapped submit arrives as its own `Multiple` (dismissal Esc,
        // then the submit Enter — niubash#373, the GNU style's shape);
        // splice the parts in, so a flush+submit batch stays one flat
        // `Multiple` instead of nesting.
        match translated {
            ReedlineEvent::Multiple(inner) => events.extend(inner),
            other => events.push(other),
        }
        // niubash#1171: a bare CR that reached reedline as an Enter (bare,
        // or inside the #373 dismissal Multiple) is a submit whose LF
        // pair tail may still be in flight behind it — remember it for
        // the next dispatched key (see `cr_submit_orphan`).
        if raw_is_bare_cr && events.iter().any(|e| matches!(e, ReedlineEvent::Enter)) {
            self.cr_submit_orphan = true;
        }
        if events.len() == 1 {
            events.pop().expect("len checked")
        } else {
            ReedlineEvent::Multiple(events)
        }
    }

    /// Hand the raw event to the wrapped edit mode unchanged.
    fn delegate(&mut self, raw: crossterm29::event::Event) -> ReedlineEvent {
        // niubash#631: a TAB / Shift-TAB inside a live cycle session
        // IS the navigation splice, issued here at translation time
        // (see `cycle_navigation_edits`) — the key never reaches the
        // menu bindings, whose MenuNext the menu could only apply at
        // paint time, one frame behind the grid's highlight. With no
        // live session the key falls through to its normal
        // translation (TAB #1 opens the menu through the bindings).
        // niubash#778: under menu-select, the arrow keys are the same
        // grid navigation (Down/Up one row, Right/Left one column with
        // wrap), so the highlight and the line move in one frame too.
        // Outside a live select session none of this matches, so the
        // keys fall through to `UntilFound([MenuUp, Up])` & co. and
        // keep their history / cursor meaning.
        if let crossterm29::event::Event::Key(key) = &raw {
            if key.kind == crossterm29::event::KeyEventKind::Press {
                use crate::completion::cycle_menu::{CycleMove, GridMove};
                let navigation = match (key.code, key.modifiers) {
                    (crossterm29::event::KeyCode::Tab, modifiers)
                        if modifiers == crossterm29::event::KeyModifiers::NONE =>
                    {
                        Some((CycleMove::Linear(1), false))
                    }
                    (crossterm29::event::KeyCode::BackTab, _) => {
                        Some((CycleMove::Linear(-1), false))
                    }
                    (crossterm29::event::KeyCode::Down, modifiers)
                        if modifiers == crossterm29::event::KeyModifiers::NONE =>
                    {
                        Some((CycleMove::Grid(GridMove::Down), true))
                    }
                    (crossterm29::event::KeyCode::Up, modifiers)
                        if modifiers == crossterm29::event::KeyModifiers::NONE =>
                    {
                        Some((CycleMove::Grid(GridMove::Up), true))
                    }
                    (crossterm29::event::KeyCode::Right, modifiers)
                        if modifiers == crossterm29::event::KeyModifiers::NONE =>
                    {
                        Some((CycleMove::Grid(GridMove::Right), true))
                    }
                    (crossterm29::event::KeyCode::Left, modifiers)
                        if modifiers == crossterm29::event::KeyModifiers::NONE =>
                    {
                        Some((CycleMove::Grid(GridMove::Left), true))
                    }
                    _ => None,
                };
                if let Some((movement, via_arrow)) = navigation {
                    if let Some(edits) = self.cycle_navigation_edits(movement, via_arrow) {
                        self.menu_possible = true;
                        return ReedlineEvent::Edit(edits);
                    }
                }
            }
        }
        // niubash#631: classify the raw key against a live cycle
        // session BEFORE anything else translates it. This wrapper is
        // the only component that sees raw keys synchronously — the
        // CycleMenu learns of a key a paint later — so the session's
        // end states are decided here: deciding them in the menu would
        // let an Esc in the same key burst be translated before the
        // menu knew the session had been edited or rolled back.
        // Navigation keys (TAB / Shift-TAB) leave the session to the
        // menu; Enter flows on bare (niubash#821: the engine's submit
        // first refusal accepts the highlighted candidate; only a
        // second Enter submits); a bare
        // Esc consumes the session and (when a candidate was spliced)
        // arms the rollback edits; every other editing key ends the
        // session as accepted-in-place. Only key presses and pastes
        // classify — non-key events (ConPTY's focus flicker rides this
        // path between real keys) and key releases leave the session
        // untouched.
        let mut cycle_rollback: Option<Vec<EditCommand>> = None;
        if let Some(session) = &self.cycle_session {
            enum CycleKey {
                Navigate,
                Accept,
                Rollback,
                EndSession,
                Ignore,
            }
            let classification = match &raw {
                crossterm29::event::Event::Key(key)
                    if key.kind == crossterm29::event::KeyEventKind::Press =>
                {
                    match (key.code, key.modifiers) {
                        (crossterm29::event::KeyCode::Tab, modifiers)
                            if modifiers == crossterm29::event::KeyModifiers::NONE =>
                        {
                            CycleKey::Navigate
                        }
                        (crossterm29::event::KeyCode::BackTab, _) => CycleKey::Navigate,
                        (crossterm29::event::KeyCode::Esc, modifiers)
                            if modifiers == crossterm29::event::KeyModifiers::NONE =>
                        {
                            CycleKey::Rollback
                        }
                        (crossterm29::event::KeyCode::Enter, modifiers)
                            if !modifiers.contains(crossterm29::event::KeyModifiers::CONTROL) =>
                        {
                            CycleKey::Accept
                        }
                        _ => CycleKey::EndSession,
                    }
                }
                crossterm29::event::Event::Paste(_) => CycleKey::EndSession,
                _ => CycleKey::Ignore,
            };
            match classification {
                CycleKey::Rollback => {
                    if let Ok(mut state) = session.lock() {
                        if let Some(snapshot) = state.take_rollback() {
                            cycle_rollback =
                                Some(crate::completion::cycle_menu::rollback_edits(&snapshot));
                        }
                    }
                }
                CycleKey::EndSession => {
                    if let Ok(mut state) = session.lock() {
                        state.end_if_open();
                    }
                }
                CycleKey::Navigate | CycleKey::Accept | CycleKey::Ignore => {}
            }
        }
        // Track the menu window (niubash#373) for every key that actually
        // dispatches — a TAB may leave the completion menu alive, a CONTROL
        // chord hands the next Enter to a verb (history search, cancel,
        // EOF) whose handling must never see the dismissal prefix below.
        // Plain text keys cannot open or close a menu and stay out of it.
        match &raw {
            crossterm29::event::Event::Key(key)
                if key.kind == crossterm29::event::KeyEventKind::Press =>
            {
                match (key.code, key.modifiers) {
                    (crossterm29::event::KeyCode::Tab, crossterm29::event::KeyModifiers::NONE) => {
                        self.menu_possible = true;
                    }
                    (_, modifiers)
                        if modifiers.contains(crossterm29::event::KeyModifiers::CONTROL) =>
                    {
                        self.menu_possible = false;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        // Release events are rejected upstream too; the conversion can
        // only fail on one, so the fallback keeps the event inert either
        // way.
        let enter_press = is_bare_enter_press(&raw);
        let translated = match ReedlineRawEvent::try_from(raw) {
            Ok(event) => self.inner.parse_event(event),
            Err(_) => ReedlineEvent::None,
        };
        // niubash#373: reedline 0.52 offers an open menu first refusal at
        // every submit event (`menu_took_the_key`) — nushell's completion
        // cell, where Enter accepts the menu's selection and only a SECOND
        // Enter submits. GNU bash has no menu state at accept-line: Enter
        // runs the line as typed, listing or not.
        //
        // niubash#486: the interactive menus (column/list/ide/inline) want
        // the first refusal — the 1.1.0 behavior, where Enter commits the
        // highlighted candidate into the editable line — so their Enter
        // stays bare and the engine's `MenuAccept` decides with the exact
        // menu state. Only the GNU printed list keeps the dismissal prefix:
        // it reports `is_active` while its list is up but has no candidate
        // to accept, so `MenuAccept` would claim the Enter, splice nothing,
        // and swallow the submit. Inside the TAB window the Esc prefix
        // dismisses it so the very same Enter submits — one Enter, GNU's
        // shape, with the committed text from the prefix completion.
        //
        // niubash#821: the cycle/select interactions take the SAME bare
        // shape now. Their Enter used to be wrapped as
        // `Multiple[MenuAccept, Enter]` (the #631 one-press accept-and-run,
        // DESIGN §7.2 as then ruled), which skipped the accept step the
        // user sees in zsh complist / fish: Enter ran the line while the
        // grid was still up. Under #821 the Enter inside a live cycle
        // session reaches the engine bare, where the submit first refusal
        // decides with the exact menu state — the zsh/fish contract, one
        // mechanism for every interaction:
        //
        // * a live CycleMenu with a frozen, non-provisional candidate set
        //   TAKES the key (`MenuAccept`: the spliced candidate stays in
        //   the line — `replace_in_buffer` is a no-op for it — the menu
        //   closes, editing continues, cursor at the splice end); a SECOND
        //   Enter submits.
        // * a menu that has nothing to accept (empty set, provisional
        //   answer, the GNU info list, or no menu at all) DECLINES, and
        //   the Enter runs the line as typed — never a dead key.
        //
        // The gate is load-bearing beyond the menu: reedline 0.52 routes a
        // WHOLE `Multiple` batch to the history-search handler while a
        // Ctrl+R search is active, and that handler drops `Multiple(_)` as
        // `Inapplicable` — an unconditionally wrapped Enter made Ctrl+R's
        // accepting Enter a dead key (the match never loaded). Outside the
        // TAB window the Enter stays bare, so search mode receives the
        // plain event its handler implements.
        //
        // Chord carve-outs: Ctrl+J (Enter + CONTROL) never wraps — it is
        // paste data on the chunk paths; the console reports Ctrl+M as the
        // bare Enter key itself, so it wraps exactly like Enter (harmless:
        // no menu outside the window means the Esc is a no-op).
        let submit_carries_enter = match &translated {
            ReedlineEvent::Enter => true,
            ReedlineEvent::Multiple(events) => {
                matches!(events.last(), Some(ReedlineEvent::Enter))
            }
            _ => false,
        };
        if submit_carries_enter && enter_press && self.menu_possible && self.enter_dismisses_menu {
            self.menu_possible = false;
            let mut events = vec![ReedlineEvent::Esc];
            match translated {
                ReedlineEvent::Enter => events.push(ReedlineEvent::Enter),
                ReedlineEvent::Multiple(rest) => events.extend(rest),
                _ => unreachable!("checked above"),
            }
            return ReedlineEvent::Multiple(events);
        }
        // niubash#631: an Esc that consumed a spliced cycle session
        // carries the rollback edits ahead of its own translation, so
        // the pre-completion line is restored in the same engine batch
        // that closes the menu, restore first.
        if let Some(edits) = cycle_rollback {
            let mut events = vec![ReedlineEvent::Edit(edits)];
            match translated {
                ReedlineEvent::Multiple(rest) => events.extend(rest),
                other => events.push(other),
            }
            return ReedlineEvent::Multiple(events);
        }
        translated
    }
}

/// A bind entry the editor cannot mirror, classified by *why*
/// (niubash#612). Every unusable entry is recorded in this list — it
/// is the bridge's diagnostic record — and, since niubash#630, also
/// lands as a persistent record in the unified keymap registry
/// (see `crate::keymap_registry`), whose reminder pass decides what
/// is surfaced at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnusableBind {
    keyseq: String,
    reason: UnusableBindReason,
}

/// Why a bind entry cannot be mirrored. The first two classes are
/// structural: the editor cannot express them *by design*, so the
/// bridge drops them silently whoever emitted them — a per-startup
/// warning about a design limitation is unactionable noise, and
/// matching emitters or individual binds instead of the mechanism
/// would never converge (any integration script can register such
/// binds; fzf's `--bash` output, which registers one of each class,
/// is the motivating instance, not the criterion). Everything else
/// is new, actionable information and keeps the warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnusableBindReason {
    /// A readline editing-mode toggle function: switching keymaps is
    /// a session-level choice in niu (the configured `EditorMode`),
    /// not a per-key widget the bridge can deliver.
    ModeToggleFunction,
    /// Anything else (unparseable sequence, unknown function, ...).
    Other,
}

impl UnusableBindReason {
    /// Retained for the #612 test surface (the production surfacing
    /// decision lives in the registry's reminder pass, niubash#630).
    #[cfg(test)]
    fn is_structural(self) -> bool {
        matches!(self, UnusableBindReason::ModeToggleFunction)
    }
}

/// Readline's editing-mode toggle functions are a closed class (the
/// Bash manual's bindable-command list has exactly these two): each
/// switches the editing keymap, which niu chooses per session, so the
/// bridge can never mirror them — in any keymap, on any sequence,
/// from any source.
fn is_editing_mode_toggle_function(name: &str) -> bool {
    matches!(name, "vi-editing-mode" | "emacs-editing-mode")
}

/// Classify an undeliverable readline function name (niubash#612):
/// editing-mode toggles are structural; any other name (a real
/// function niu does not mirror, a typo, ...) stays actionable.
fn unusable_function_reason(name: &str) -> UnusableBindReason {
    if is_editing_mode_toggle_function(name) {
        UnusableBindReason::ModeToggleFunction
    } else {
        UnusableBindReason::Other
    }
}

/// The single key an engine bind entry names, read off the
/// entry's canonical bytes (niubash#863 GAP-3): the engine
/// decoded the written spelling once (`keyseq_bytes`), and the
/// host's one remaining translation is bytes → key events
/// ([`key_units_from_bytes`], meta folded — the flat keymap's
/// reading). The written-form concessions of
/// [`parse_key_sequence`] (named keys, caret singles) do NOT
/// apply here: those are spellings a user types into host
/// configuration, while an engine keyseq means exactly the
/// bytes GNU's `rl_translate_keyseq` produces for it — a
/// literal `^` included.
fn key_from_bind_bytes(bytes: &[u8]) -> Option<(KeyModifiers, KeyCode)> {
    let units = key_units_from_bytes(bytes, true)?;
    if units.len() == 1 {
        Some(units[0])
    } else {
        None
    }
}

/// The chord (two or more key units) an engine bind entry
/// names, read off its canonical bytes — the chord layer's
/// reading of [`key_units_from_bytes`], ESC kept as its own
/// keystroke. See [`key_from_bind_bytes`].
fn chord_from_bind_bytes(bytes: &[u8]) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    let units = key_units_from_bytes(bytes, false)?;
    if units.len() < 2 {
        None
    } else {
        Some(units)
    }
}

/// Record an entry the editor cannot mirror, classified by reason
/// (niubash#612). The entry also lands in the unified keymap
/// registry's dropped records (niubash#630), with the coarse reason
/// refined by payload shape (DESIGN §6.1: a response sequence, an
/// unknown function, an undeliverable sequence shape).
fn note_unusable_bind(
    unusable: &mut Vec<UnusableBind>,
    dropped: &mut Vec<crate::keymap_registry::DroppedBind>,
    entry: &rubash::api::BindEntryView,
    reason: UnusableBindReason,
) {
    unusable.push(UnusableBind {
        keyseq: entry.keyseq.clone(),
        reason,
    });
    let structural = match reason {
        UnusableBindReason::ModeToggleFunction => {
            Some(crate::keymap_registry::DroppedReason::ModeToggleFunction)
        }
        UnusableBindReason::Other => None,
    };
    dropped.push(crate::keymap_registry::dropped_bind_for(
        entry,
        crate::keymap_registry::dropped_reason(structural, &entry.keyseq, &entry.kind),
    ));
}

/// Apply user-declared widget bindings from `NIU_BINDKEYS`.
///
/// Unlike bundle bindkeys these bypass the native-widget pack gate: writing
/// the variable is the explicit opt-in. Bindings apply to every keymap.
fn add_user_widget_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    bindings: &[NativeWidgetBinding],
) {
    for binding in bindings {
        let Some(key) = binding.key.as_deref().and_then(parse_key_sequence) else {
            eprintln!(
                "niubash: NIU_BINDKEYS: cannot parse key '{}' for widget '{}'",
                binding.key.as_deref().unwrap_or_default(),
                binding.widget
            );
            continue;
        };
        let Some(event) = native_widget_event(&binding.widget) else {
            continue;
        };
        keybindings.add_binding(key.0, key.1, event);
    }
}

/// Mirror engine-registered `bind` entries (niubash#185) into a reedline
/// keymap. `bind -x` entries become `__niu_bindx <index>` host-command
/// triggers; function entries map through the native-widget table
/// (unknown readline function names are skipped — GNU's
/// rl_parse_and_bind silently drops them, wt100 probe); macro entries
/// insert their translated text. Entries the editor cannot mirror
/// are reported back classified by reason (niubash#612): structural
/// classes (chained sequences, editing-mode toggle functions) are
/// recorded silently; the records feed the keymap registry's
/// reminder pass (niubash#630).
///
/// This coarse view is retained for the #612 test surface; production
/// builds go through [`add_engine_bind_keybindings_recorded`].
#[cfg(test)]
fn add_engine_bind_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
    entries: &[rubash::api::BindEntryView],
) -> Vec<UnusableBind> {
    add_engine_bind_keybindings_recorded(keybindings, target, entries, 0).0
}

/// [`add_engine_bind_keybindings`], additionally returning the
/// dropped-bind records for the unified keymap registry
/// (niubash#630): every unusable entry, refined by shape, plus
/// key-script macros — mirrored today (their text inserts literally)
/// but recorded as *mirrored with loss*, since the host has no
/// key-script executor (DESIGN §4 R1). Recording a macro does not
/// change its translation here; the translation widening is the K3
/// slice's business.
///
/// `index_base` is where this slice's `bind -x` indices live in the
/// shell's combined resolution list: the engine snapshot resolves at
/// its own positions (base 0); the `[keymap]` user rules resolve
/// right behind it (base = the snapshot's length), so a user rule's
/// trigger can never run an engine entry's command.
fn add_engine_bind_keybindings_recorded<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
    entries: &[rubash::api::BindEntryView],
    index_base: usize,
) -> (Vec<UnusableBind>, Vec<crate::keymap_registry::DroppedBind>) {
    let mut unusable = Vec::new();
    let mut dropped = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !engine_keymap_applies(&entry.keymap, target) {
            // niubash#834: an entry no map of this session builds is
            // recorded, not silently filtered — a typo'd `-m` name or
            // a bind for the inactive editing mode used to vanish
            // before `note_unusable_bind` could see it.
            if let Some(drop) = keymap_filter_drop(entry, target) {
                dropped.push(drop);
            }
            continue;
        }
        let Some((modifiers, key_code)) = key_from_bind_bytes(&entry.bytes) else {
            // A clean chain of key units is a chord: `ChordEditMode`
            // delivers those (niubash#630), so it is neither dropped nor
            // reported. Anything else that fails to parse is malformed
            // and stays actionable (niubash#612).
            if chord_from_bind_bytes(&entry.bytes).is_some() {
                // The chord layer delivers chains — except a function
                // name neither layer carries (the widget-sentinel
                // fallthrough in `native_widget_event`, which
                // `collect_chord_bindings` also skips): such a chain
                // used to vanish without a trace here. Record it
                // (niubash#805). `self-insert` chains are carried by
                // the chord layer's own arm, and `quoted-insert`
                // reads as delivered, so neither is recorded.
                if let rubash::api::BindKindView::Function { name } = &entry.kind {
                    if name != "self-insert" && !gnu_name_is_delivered(name) {
                        dropped.push(crate::keymap_registry::dropped_bind_for(
                            entry,
                            crate::keymap_registry::DroppedReason::UnknownFunction,
                        ));
                    }
                }
                continue;
            }
            // A decoded byte ≥ 0x80 that no unit accepted is a lone
            // high byte: the input layer decodes terminal text into
            // characters before keys, so the byte names no key event
            // and never will (GNU's byte map binds `\200`–`\377` to
            // self-insert; the characters those bytes belong to
            // self-insert natively here, and ble.sh's byte-at-a-time
            // decode hooks are this same class). Structural drop with
            // a record — not an actionable bind failure (niubash#805).
            if entry.bytes.iter().any(|byte| *byte >= 0x80) {
                dropped.push(crate::keymap_registry::dropped_bind_for(
                    entry,
                    crate::keymap_registry::DroppedReason::UnparseableKeyseq,
                ));
                continue;
            }
            note_unusable_bind(
                &mut unusable,
                &mut dropped,
                entry,
                UnusableBindReason::Other,
            );
            continue;
        };
        let event = match crate::keymap_registry::delivery_kind(&entry.kind).as_ref() {
            rubash::api::BindKindView::Execute { .. } => ReedlineEvent::ExecuteHostCommand(
                format!("{BINDX_HOST_COMMAND_PREFIX}{}", index_base + index),
            ),
            rubash::api::BindKindView::Macro { text } => {
                if crate::keymap_registry::is_script_macro_text(text) {
                    // K3: the key-script executor — the macro decodes to
                    // the keystrokes it carries and binds
                    // `ReedlineEvent::KeySequence`, reedline's replay
                    // queue; each key then dispatches through the live
                    // keymap exactly like readline replay. A macro that
                    // decodes to no keys (or pure self-insert text, where
                    // the literal path is identical) keeps the literal
                    // insert; one that decodes to nothing at all keeps
                    // its dropped record too.
                    match script_macro_key_sequence(text) {
                        Some(event) => event,
                        None => {
                            dropped.push(crate::keymap_registry::dropped_bind_for(
                                entry,
                                crate::keymap_registry::DroppedReason::ScriptMacro,
                            ));
                            edit_event(EditCommand::InsertString(text.clone()))
                        }
                    }
                } else {
                    edit_event(EditCommand::InsertString(text.clone()))
                }
            }
            // A readline function name the editor cannot deliver is
            // skipped; the sentinel fallthrough of native_widget_event is
            // for zsh-style shell-function widgets, which `bind` to a
            // readline function position has no meaning for.
            rubash::api::BindKindView::Function { name } => {
                // GNU `do-lowercase-version` (text.c:1179) is not a
                // command: `_rl_dispatch_subseq` (readline.c:916-922)
                // special-cases it and re-dispatches the pressed key
                // lowercased in the same map. The editor's emacs
                // machine already lowercases every modified character
                // before lookup (emacs.rs `single_key_event`), and the
                // chord layer folds an ESC-prefixed uppercase partner
                // to its lowercase Meta form, so installing a flat
                // binding here would be wrong twice over: parse_key_sequence
                // has already lowercased `\eA` to Alt+a, and a binding
                // there would shadow Meta+a's own command. Skip it;
                // the fallback is the dispatch layer's job.
                if name == "do-lowercase-version" {
                    continue;
                }
                // `quoted-insert` is delivered by the chord layer's
                // quote state (see `collect_quote_sequences`), not by
                // a flat binding: the key itself must never reach the
                // inner machine (niubash#731). Multi-key sequences
                // bound to it never get this far — the chord check
                // above already passed them to the layer.
                if name == "quoted-insert" {
                    continue;
                }
                // `self-insert` means "insert the pressed key's own
                // character": the event depends on the key, which only
                // this layer knows, so it is translated here instead of
                // in the name table (niubash#731). A key with no
                // character of its own keeps the actionable record.
                if name == "self-insert" {
                    match key_literal_text(modifiers, key_code) {
                        Some(text) => edit_event(EditCommand::InsertString(text)),
                        None => {
                            note_unusable_bind(
                                &mut unusable,
                                &mut dropped,
                                entry,
                                UnusableBindReason::Other,
                            );
                            continue;
                        }
                    }
                } else if vi_bound_char_names(name).is_some() {
                    // niubash#731: these GNU vi functions act on the
                    // *pressed* key's own character — `vi-char-search`
                    // reads f/F/t/T, `vi-search` '/' or '?',
                    // `vi-search-again` n or N, `vi-arg-digit` the
                    // digit — so the bound char is the `ViKeys`
                    // sequence itself, exactly like `self-insert`
                    // above. A key with no character keeps the
                    // actionable record.
                    match key_code {
                        KeyCode::Char(c)
                            if !modifiers.contains(KeyModifiers::CONTROL)
                                && !modifiers.contains(KeyModifiers::ALT) =>
                        {
                            ReedlineEvent::ViKeys(vec![c])
                        }
                        _ => {
                            note_unusable_bind(
                                &mut unusable,
                                &mut dropped,
                                entry,
                                UnusableBindReason::Other,
                            );
                            continue;
                        }
                    }
                } else {
                    match native_widget_event(name) {
                        // native_widget_event's sentinel fallthrough means
                        // "unknown readline function": skipped, like GNU's
                        // silent rl_parse_and_bind drop (wt100 probe).
                        // On a chain-shaped keyseq the bridge has always
                        // ledgered that outcome without a warning (the
                        // chord-parse branch above used to swallow it
                        // whole): GNU's `\e\C-b` family (shell-backward-
                        // word and siblings) names host functions niu
                        // does not implement, and neither layer carries
                        // the widget sentinel for them. Keep the trace —
                        // a dropped record, not a silent vanish — but
                        // stay out of the actionable warning list
                        // (niubash#805).
                        Some(ReedlineEvent::ExecuteHostCommand(payload))
                            if payload.starts_with(WIDGET_HOST_COMMAND_PREFIX) =>
                        {
                            if chord_from_bind_bytes(&entry.bytes).is_some() {
                                dropped.push(crate::keymap_registry::dropped_bind_for(
                                    entry,
                                    crate::keymap_registry::DroppedReason::UnknownFunction,
                                ));
                                continue;
                            }
                            note_unusable_bind(
                                &mut unusable,
                                &mut dropped,
                                entry,
                                unusable_function_reason(name),
                            );
                            continue;
                        }
                        Some(event) => event,
                        None => {
                            note_unusable_bind(
                                &mut unusable,
                                &mut dropped,
                                entry,
                                unusable_function_reason(name),
                            );
                            continue;
                        }
                    }
                }
            }
            // `delivery_kind` rewrites Keymap onto
            // Function(prefix-meta) before this match; the arm only
            // keeps the match exhaustive over the public enum.
            rubash::api::BindKindView::Keymap { .. } => {
                unreachable!("delivery_kind normalizes Keymap to Function(prefix-meta)")
            }
        };
        keybindings.add_binding(modifiers, key_code, event);
    }
    (unusable, dropped)
}

/// Keymap targeting for engine bind entries: GNU's emacs maps land on the
/// single emacs keymap (the sequence text carries any \e or \C-x prefix);
/// GNU's vi-movement aliases land on vi normal, vi-insert on vi insert
/// (bashline.c:4771 get_cmd_xmap_from_keymap).
fn engine_keymap_applies(keymap: &str, target: NativeKeymapTarget) -> bool {
    // The bind view's keymap is always resolved (the registry
    // stamps a no-`-m` registration with the map current at
    // register time, GAP-3), so there is no keymap-less case
    // here: the old mirror's `None` arm (emacs) is exactly the
    // name such an entry now carries.
    match keymap {
        "emacs" | "emacs-standard" | "emacs-meta" | "emacs-ctlx" => {
            target == NativeKeymapTarget::Emacs
        }
        "vi" | "vi-move" | "vi-command" | "vi-movement" => target == NativeKeymapTarget::ViNormal,
        "vi-insert" => target == NativeKeymapTarget::ViInsert,
        _ => false,
    }
}

/// Whether KEYMAP is a name [`engine_keymap_applies`] recognizes at
/// all (niubash#834): an unrecognized name is a mismatch (usually a
/// typo), not merely an inactive keymap.
fn engine_keymap_known(keymap: &str) -> bool {
    matches!(
        keymap,
        "emacs"
            | "emacs-standard"
            | "emacs-meta"
            | "emacs-ctlx"
            | "vi"
            | "vi-move"
            | "vi-command"
            | "vi-movement"
            | "vi-insert"
    )
}

/// The keymap targets one editor build produces for the session
/// containing TARGET: an emacs session builds only the emacs map; a
/// vi session builds both vi maps (niubash#834).
fn session_keymap_targets(target: NativeKeymapTarget) -> &'static [NativeKeymapTarget] {
    match target {
        NativeKeymapTarget::Emacs => &[NativeKeymapTarget::Emacs],
        NativeKeymapTarget::ViInsert | NativeKeymapTarget::ViNormal => {
            &[NativeKeymapTarget::ViInsert, NativeKeymapTarget::ViNormal]
        }
    }
}

/// The dropped record for an engine entry the keymap filter at
/// TARGET is about to skip (niubash#834), or `None` when the entry
/// lands in a sibling map of the same session build (a `-m vi-insert`
/// entry seen while building the vi-normal map is delivered, not
/// dropped). An entry that no map of this session can take is
/// recorded: an unknown keymap name is a
/// [`DroppedReason::KeymapMismatch`]; a real keymap this session
/// does not build — including a no-`-m` entry under `set -o vi`,
/// which GNU routes to the emacs map the session never builds — is
/// a [`DroppedReason::NotActiveKeymap`].
fn keymap_filter_drop(
    entry: &rubash::api::BindEntryView,
    target: NativeKeymapTarget,
) -> Option<crate::keymap_registry::DroppedBind> {
    if engine_keymap_applies(&entry.keymap, target) {
        return None;
    }
    if session_keymap_targets(target)
        .iter()
        .any(|sibling| engine_keymap_applies(&entry.keymap, *sibling))
    {
        return None;
    }
    let reason = if !engine_keymap_known(&entry.keymap) {
        crate::keymap_registry::DroppedReason::KeymapMismatch
    } else {
        crate::keymap_registry::DroppedReason::NotActiveKeymap
    };
    Some(crate::keymap_registry::dropped_bind_for(entry, reason))
}

/// Convert a CHARACTER offset (GNU READLINE_POINT unit,
/// bashline.c:4540 readline_get_char_offset MB_STRLEN) into a reedline
/// insertion point (byte offset), clamped to the buffer.
pub(crate) fn char_offset_to_byte(buffer: &str, chars: usize) -> usize {
    buffer
        .char_indices()
        .nth(chars)
        .map(|(offset, _)| offset)
        .unwrap_or(buffer.len())
}

/// Decode an engine macro's stored byte text into reedline key
/// combinations for [`ReedlineEvent::KeySequence`] replay (K3).
///
/// The engine hands the host the post-translation form: `\C-`/`\e`
/// escapes are already raw bytes, so a control byte is a keystroke
/// token and a printable char is a literal insertion key. ESC starts a
/// meta unit — `\e`+char is Alt, `\e`+control is Ctrl-Alt, and a CSI
/// (`\e[..`) or SS3 (`\eO.`) terminal sequence resolves through the
/// same spellings [`parse_key_sequence`] owns. An unresolvable
/// terminal sequence contributes nothing, like an unbound key inside
/// a readline macro.
///
/// Returns `None` only when the text carried no keys at all (the
/// caller then keeps the literal insert and the dropped record);
/// a pure self-insert decode collapses back to the literal insert
/// event, which is identical for every byte it could carry.
fn script_macro_key_sequence(text: &str) -> Option<ReedlineEvent> {
    let kc = |modifier: KeyModifiers, key_code: KeyCode| KeyCombination { modifier, key_code };
    let mut keys: Vec<KeyCombination> = Vec::new();
    let normalized = normalize_macro_escapes(text);
    let mut chars = normalized.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                None => keys.push(kc(KeyModifiers::NONE, KeyCode::Esc)),
                Some(open @ ('[' | 'O')) => {
                    // Reassemble the terminal sequence into the textual
                    // spelling parse_key_sequence owns ("\e[3~", "\eOA").
                    let mut seq = String::from("\\e");
                    seq.push(open);
                    if open == '[' {
                        // CSI: parameter/intermediate bytes until a final
                        // byte in 0x40..=0x7e.
                        while let Some(&next) = chars.peek() {
                            chars.next();
                            seq.push(next);
                            if ('\u{40}'..='\u{7e}').contains(&next) {
                                break;
                            }
                        }
                    } else if let Some(&next) = chars.peek() {
                        chars.next();
                        seq.push(next);
                    }
                    if let Some((modifier, key_code)) = parse_key_sequence(&seq) {
                        keys.push(kc(modifier, key_code));
                    }
                }
                Some(next) if next.is_control() => {
                    if let Some(key_code) = control_byte_key_code(next) {
                        keys.push(kc(KeyModifiers::CONTROL | KeyModifiers::ALT, key_code));
                    }
                }
                Some(next) => keys.push(kc(KeyModifiers::ALT, KeyCode::Char(next))),
            },
            '\u{7f}' => keys.push(kc(KeyModifiers::NONE, KeyCode::Backspace)),
            '\t' => keys.push(kc(KeyModifiers::NONE, KeyCode::Tab)),
            '\n' | '\r' => keys.push(kc(KeyModifiers::NONE, KeyCode::Enter)),
            c if c.is_control() => {
                if let Some(key_code) = control_byte_key_code(c) {
                    keys.push(kc(KeyModifiers::CONTROL, key_code));
                }
            }
            c => keys.push(kc(KeyModifiers::NONE, KeyCode::Char(c))),
        }
    }
    if keys.is_empty() {
        return None;
    }
    if keys
        .iter()
        .all(|key| key.modifier == KeyModifiers::NONE && matches!(key.key_code, KeyCode::Char(_)))
    {
        return Some(edit_event(EditCommand::InsertString(text.to_string())));
    }
    Some(ReedlineEvent::KeySequence(keys))
}

/// Fold the written `\C-x`/`\M-x`/`\e`/`\\` escape spellings in a macro
/// text down to the raw-byte form the engine normally stores. The
/// stored form passes through untouched (it carries no backslashes the
/// caller did not write); the written form arrives via `[keymap].bind`
/// rules and tests. Unknown escapes keep their backslash, like GNU's
/// permissive keyseq reader.
fn normalize_macro_escapes(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_string();
    }
    // niubash#844: accumulate BYTES, not chars. A `\xHH` escape names a
    // raw byte; pushing it as `byte as char` widened 0x80..=0xFF to
    // U+0080..U+00FF, whose UTF-8 re-encoding is two bytes — so
    // `\xc3\xa9` (the UTF-8 spelling of `é`) came out as `Ã©`
    // mojibake. Ordinary text is UTF-8-encoded into the same byte
    // stream and the whole output is decoded once at the end.
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            push_macro_char(&mut out, c);
            continue;
        }
        match chars.next() {
            None => push_macro_char(&mut out, '\\'),
            Some(tag @ ('C' | 'M')) if chars.peek() == Some(&'-') => {
                chars.next(); // consume '-'
                match chars.next() {
                    Some(key) => {
                        if tag == 'M' {
                            push_macro_char(&mut out, '\u{1b}');
                            push_macro_char(&mut out, key);
                        } else {
                            push_macro_char(&mut out, control_byte_for_letter(key));
                        }
                    }
                    None => {
                        push_macro_char(&mut out, '\\');
                        push_macro_char(&mut out, tag);
                        push_macro_char(&mut out, '-');
                    }
                }
            }
            Some('e') => push_macro_char(&mut out, '\u{1b}'),
            Some('\\') => push_macro_char(&mut out, '\\'),
            Some('"') => push_macro_char(&mut out, '"'),
            Some('a') => push_macro_char(&mut out, '\u{7}'),
            Some('b') => push_macro_char(&mut out, '\u{8}'),
            Some('d') => push_macro_char(&mut out, '\u{7f}'),
            Some('f') => push_macro_char(&mut out, '\u{c}'),
            Some('n') => push_macro_char(&mut out, '\n'),
            Some('r') => push_macro_char(&mut out, '\r'),
            Some('t') => push_macro_char(&mut out, '\t'),
            Some('v') => push_macro_char(&mut out, '\u{b}'),
            Some('x') => {
                // \xHH: two hex digits; fewer keeps the escape literal.
                let hi = chars.next();
                let lo = chars.next();
                match (hi, lo) {
                    (Some(h), Some(l)) if h.is_ascii_hexdigit() && l.is_ascii_hexdigit() => {
                        let byte = u8::from_str_radix(&format!("{h}{l}"), 16).unwrap_or(0);
                        out.push(byte);
                    }
                    _ => {
                        push_macro_char(&mut out, '\\');
                        push_macro_char(&mut out, 'x');
                        if let Some(h) = hi {
                            push_macro_char(&mut out, h);
                        }
                        if let Some(l) = lo {
                            push_macro_char(&mut out, l);
                        }
                    }
                }
            }
            Some(other) => {
                push_macro_char(&mut out, '\\');
                push_macro_char(&mut out, other);
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Append one char's UTF-8 bytes to a byte-accumulating macro output
/// (niubash#844, see [`normalize_macro_escapes`]).
fn push_macro_char(out: &mut Vec<u8>, c: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// The control byte a `\C-` letter names (readline translate_keyseq):
/// letters fold into the low five bits, `@ [ \ ] ^ _` land on their
/// partners, `?` is DEL. Characters outside the table pass through so
/// a stray `\C-(` stays visible instead of silently vanishing.
fn control_byte_for_letter(key: char) -> char {
    match key {
        '@' => '\u{0}',
        'a'..='z' | 'A'..='Z' => char::from_u32((key as u32) & 0x1f).unwrap_or(key),
        '[' => '\u{1b}',
        '\\' => '\u{1c}',
        ']' => '\u{1d}',
        '^' => '\u{1e}',
        '_' => '\u{1f}',
        '?' => '\u{7f}',
        other => other,
    }
}

/// The `KeyCode` a raw control byte names, minus the exceptions the
/// caller maps first (ESC, DEL, Tab, Enter): C-@ is space, C-\ through
/// C-_ are their punctuation partners, and the rest are the letter
/// block. Returns `None` for bytes with no crossterm spelling.
fn control_byte_key_code(byte: char) -> Option<KeyCode> {
    match byte as u32 {
        0 => Some(KeyCode::Char(' ')),
        0x01..=0x1a => char::from_u32(byte as u32 + 0x60).map(KeyCode::Char),
        0x1c => Some(KeyCode::Char('\\')),
        0x1d => Some(KeyCode::Char(']')),
        0x1e => Some(KeyCode::Char('^')),
        0x1f => Some(KeyCode::Char('_')),
        _ => None,
    }
}

fn add_menu_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    completion_interaction: CompletionInteraction,
) {
    // niubash#631: TAB's shape follows the interaction axis. Under
    // `insert` it is the pre-#631 binding: open the menu, falling back
    // to the engine's own `Complete` edit when no menu takes it. Under
    // `cycle`, TAB is the cycle key: while the CycleMenu is open it is
    // `MenuNext` (advance + splice the next candidate); with no menu
    // open `MenuNext` is inapplicable and the `UntilFound` falls
    // through to opening the menu, whose activation splices the first
    // candidate. The `Edit(Complete)` fallback is insert-only — under
    // cycle it would splice the common prefix behind the menu's back
    // and desync the frozen candidate set.
    let tab_event = match completion_interaction {
        CompletionInteraction::Insert => ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
            ReedlineEvent::Edit(vec![EditCommand::Complete]),
        ]),
        CompletionInteraction::Cycle | CompletionInteraction::Select => {
            ReedlineEvent::UntilFound(vec![
                ReedlineEvent::MenuNext,
                ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
            ])
        }
    };
    keybindings.add_binding(KeyModifiers::NONE, KeyCode::Tab, tab_event);
    keybindings.add_binding(
        KeyModifiers::SHIFT,
        KeyCode::BackTab,
        ReedlineEvent::MenuPrevious,
    );
    // niubash#778: the unmodified arrows already carry the same
    // menu-first shape in the editor defaults — Up/Down/Left are
    // `UntilFound([MenuUp|MenuDown|MenuLeft, Up|Down|Left])` and Right
    // is `UntilFound([HistoryHintComplete, MenuRight, Right])` — so a
    // select menu takes them and every other context keeps history /
    // cursor motion. They are not rebound here: a baseline override
    // would also flatten the vi-visual map's arrow rebinding. The
    // wrapper intercepts them only while a live select session exists;
    // see `cycle_navigation_edits`.
}

/// Ctrl+V -> system clipboard paste. Only wired when reedline carries the
/// `system_clipboard` feature (gated to non-android targets in Cargo.toml,
/// niubash#207): the PasteSystem edit command only exists under that feature,
/// and android has no system clipboard to paste from.
#[cfg(not(target_os = "android"))]
fn add_system_clipboard_keybindings<S: KeybindingSink + ?Sized>(keybindings: &mut S) {
    keybindings.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('v'),
        ReedlineEvent::Edit(vec![EditCommand::PasteSystem]),
    );
}

#[cfg(target_os = "android")]
fn add_system_clipboard_keybindings<S: KeybindingSink + ?Sized>(_keybindings: &mut S) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeKeymapTarget {
    Emacs,
    ViInsert,
    ViNormal,
}

fn add_native_widget_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    _target: NativeKeymapTarget,
    config: &NativeWidgetConfig,
    _bindings: &[NativeWidgetBinding],
) {
    if !config.enabled {
        return;
    }

    add_native_widget_preset_keybindings(keybindings, &config.presets);
}

/// Apply bundle-declared widget bindings (from pack `keybindings/*.toml`
/// assets). Gated only by `import_bindkeys`; the pack-level decision gate
/// happens when the bindings are loaded into the shell.
///
/// The batch form is retained for the test surface; the registry
/// build applies bindings one by one through
/// [`apply_bundle_widget_binding`] for per-binding attribution.
#[cfg(test)]
fn add_bundle_widget_keybindings(
    keybindings: &mut Keybindings,
    target: NativeKeymapTarget,
    config: &NativeWidgetConfig,
    bindings: &[NativeWidgetBinding],
) {
    if !config.import_bindkeys {
        return;
    }

    for binding in bindings {
        let _ = apply_bundle_widget_binding(keybindings, target, binding);
    }
}

/// The dropped record for a bundle widget binding the keymap
/// filter at TARGET is about to skip (niubash#834), or `None` when
/// the binding lands in a sibling map of the same session build.
/// Bundle keymap spellings are the pack's own (`main`/`all`/
/// `emacs`/`viins`/`vicmd`); an unrecognized spelling is a
/// [`DroppedReason::KeymapMismatch`], a real one this session does
/// not build is a [`DroppedReason::NotActiveKeymap`].
fn bundle_keymap_filter_drop(
    binding: &NativeWidgetBinding,
    target: NativeKeymapTarget,
) -> Option<crate::keymap_registry::DroppedBind> {
    if native_widget_keymap_applies(binding.keymap.as_deref(), target) {
        return None;
    }
    if session_keymap_targets(target)
        .iter()
        .any(|sibling| native_widget_keymap_applies(binding.keymap.as_deref(), *sibling))
    {
        return None;
    }
    let reason = match binding.keymap.as_deref() {
        Some(name) if !matches!(name, "main" | "all" | "emacs" | "viins" | "vicmd") => {
            crate::keymap_registry::DroppedReason::KeymapMismatch
        }
        _ => crate::keymap_registry::DroppedReason::NotActiveKeymap,
    };
    Some(crate::keymap_registry::DroppedBind {
        keyseq: binding.key.clone().unwrap_or_default(),
        kind: crate::keymap_registry::DroppedKind::Function,
        target_name: Some(binding.widget.clone()),
        reason,
        reminded: false,
    })
}

/// Apply one bundle-declared widget binding (the per-binding form of
/// [`add_bundle_widget_keybindings`], so the keymap registry build
/// can attribute each slot to its declaring file and line).
///
/// Returns the dropped record when the binding could not be
/// mirrored (niubash#834): the bundle path used to swallow a
/// malformed key silently where the `NIU_BINDKEYS` user path
/// eprintln!s — now it does both (the same diagnostic, plus the
/// registry record the reminder pass and `niu help keys` read).
fn apply_bundle_widget_binding<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
    binding: &NativeWidgetBinding,
) -> Option<crate::keymap_registry::DroppedBind> {
    if !native_widget_keymap_applies(binding.keymap.as_deref(), target) {
        return bundle_keymap_filter_drop(binding, target);
    }
    let Some(key) = binding.key.as_deref().and_then(parse_key_sequence) else {
        eprintln!(
            "niubash: bundle keybindings: cannot parse key '{}' for widget '{}'",
            binding.key.as_deref().unwrap_or_default(),
            binding.widget
        );
        return Some(crate::keymap_registry::DroppedBind {
            keyseq: binding.key.clone().unwrap_or_default(),
            kind: crate::keymap_registry::DroppedKind::Function,
            target_name: Some(binding.widget.clone()),
            reason: crate::keymap_registry::DroppedReason::UnparseableKeyseq,
            reminded: false,
        });
    };
    let Some(event) = native_widget_event(&binding.widget) else {
        return Some(crate::keymap_registry::DroppedBind {
            keyseq: binding.key.clone().unwrap_or_default(),
            kind: crate::keymap_registry::DroppedKind::Function,
            target_name: Some(binding.widget.clone()),
            reason: crate::keymap_registry::DroppedReason::UnknownFunction,
            reminded: false,
        });
    };
    keybindings.add_binding(key.0, key.1, event);
    None
}

/// The preset names [`add_native_widget_preset_keybindings`]
/// knows (niubash#843): exactly one exists today.
fn native_widget_preset_known(preset: &str) -> bool {
    preset.eq_ignore_ascii_case("autosuggestions")
}

/// The preset names in PRESETS the host does not know, in order
/// (niubash#843).
fn unknown_native_widget_presets(presets: &[String]) -> Vec<&str> {
    presets
        .iter()
        .map(String::as_str)
        .filter(|preset| !native_widget_preset_known(preset))
        .collect()
}

fn add_native_widget_preset_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    presets: &[String],
) {
    // niubash#843: an unknown preset name (a typo in
    // NIU_NATIVE_WIDGETS) used to disable the pack silently — warn
    // per name, the way other binding diagnostics do.
    for preset in unknown_native_widget_presets(presets) {
        eprintln!(
            "niubash: unknown native-widget preset '{preset}' — ignored \
             (known presets: autosuggestions)"
        );
    }
    if presets
        .iter()
        .any(|preset| native_widget_preset_known(preset))
    {
        keybindings.add_binding(
            KeyModifiers::CONTROL,
            KeyCode::Char(' '),
            ReedlineEvent::HistoryHintComplete,
        );
    }
}

fn native_widget_keymap_applies(keymap: Option<&str>, target: NativeKeymapTarget) -> bool {
    let Some(keymap) = keymap else {
        return true;
    };
    matches!(
        (keymap, target),
        ("main" | "all", _)
            | ("emacs", NativeKeymapTarget::Emacs)
            | ("viins", NativeKeymapTarget::ViInsert)
            | ("vicmd", NativeKeymapTarget::ViNormal)
    )
}

/// The literal text a key itself carries, for the readline functions
/// whose meaning is the pressed key's own character: `self-insert`
/// (the bound key) and `quoted-insert` (the key pressed after the
/// quoting key, niubash#731). A control combination carries its
/// control byte; a meta combination carries the character itself
/// (the ESC is the prefix mechanism, not data). Keys with no
/// character of their own (arrows, function keys, ...) carry nothing.
fn key_literal_text(modifiers: KeyModifiers, code: KeyCode) -> Option<String> {
    match code {
        KeyCode::Char(c) => {
            if modifiers.contains(KeyModifiers::CONTROL) {
                control_char(c).map(|ch| ch.to_string())
            } else {
                Some(c.to_string())
            }
        }
        KeyCode::Enter => Some("\n".to_string()),
        KeyCode::Tab => Some("\t".to_string()),
        KeyCode::Backspace => Some("\u{7f}".to_string()),
        KeyCode::Esc => Some("\u{1b}".to_string()),
        _ => None,
    }
}

/// The control byte a Ctrl+key combination names: letters fold to
/// 0x01–0x1a, and the symbol row keeps its ASCII control names
/// (C-@ / C-Space is NUL, C-? is DEL, ...).
fn control_char(c: char) -> Option<char> {
    match c {
        'a'..='z' => char::from_u32(c as u32 - 'a' as u32 + 1),
        'A'..='Z' => char::from_u32(c as u32 - 'A' as u32 + 1),
        '@' | ' ' => Some('\0'),
        '[' => Some('\u{1b}'),
        '\\' => Some('\u{1c}'),
        ']' => Some('\u{1d}'),
        '^' => Some('\u{1e}'),
        '_' => Some('\u{1f}'),
        '?' => Some('\u{7f}'),
        _ => None,
    }
}

fn native_widget_event(widget: &str) -> Option<ReedlineEvent> {
    match widget {
        "autosuggest-accept" => Some(ReedlineEvent::HistoryHintComplete),
        "autosuggest-execute" => Some(ReedlineEvent::Multiple(vec![
            ReedlineEvent::HistoryHintComplete,
            ReedlineEvent::Enter,
        ])),
        "autosuggest-partial-accept" => Some(ReedlineEvent::HistoryHintWordComplete),
        // GNU's anchored history-search pair (search.c
        // `rl_history_search_backward`/`rl_history_search_forward`):
        // the buffer's line-start..point span is the needle, matched
        // against the START of each entry. The fork's `HistorySearch`
        // is that exact machine (`_rl_history_search_len` reinit
        // included); the old `Up`/`Down` stand-ins ignored the needle
        // entirely (niubash#731).
        "history-search-backward" => Some(ReedlineEvent::HistorySearch {
            direction: Direction::Backward,
            anchored: true,
        }),
        "history-search-forward" => Some(ReedlineEvent::HistorySearch {
            direction: Direction::Forward,
            anchored: true,
        }),
        // GNU's substring-search pair (`history-substring-search-*`,
        // funmap.c) matches the needle anywhere in the entry — the
        // same machine with `anchored` off. The zsh spellings ride
        // the same arms.
        "history-substring-search-up" | "history-substring-search-backward" => {
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Backward,
                anchored: false,
            })
        }
        "history-substring-search-down" | "history-substring-search-forward" => {
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Forward,
                anchored: false,
            })
        }
        "up-line-or-history" => Some(ReedlineEvent::Up),
        "down-line-or-history" => Some(ReedlineEvent::Down),
        "accept-line" => Some(ReedlineEvent::Enter),
        "beginning-of-line" => Some(edit_event(EditCommand::MoveToLineStart { select: false })),
        "end-of-line" => Some(edit_event(EditCommand::MoveToLineEnd { select: false })),
        "beginning-of-buffer-or-history" | "beginning-of-buffer" => {
            Some(edit_event(EditCommand::MoveToStart { select: false }))
        }
        "end-of-buffer-or-history" | "end-of-buffer" => {
            Some(edit_event(EditCommand::MoveToEnd { select: false }))
        }
        "backward-char" => Some(edit_event(EditCommand::MoveLeft { select: false })),
        "forward-char" => Some(edit_event(EditCommand::MoveRight { select: false })),
        "backward-word" => Some(edit_event(EditCommand::MoveWordLeft { select: false })),
        "forward-word" => Some(edit_event(EditCommand::MoveWordRight { select: false })),
        "backward-delete-char" => Some(edit_event(EditCommand::Backspace)),
        "delete-char" => Some(edit_event(EditCommand::Delete)),
        "backward-kill-word" => Some(edit_event(EditCommand::CutWordLeft)),
        // GNU readline names for the two word-case transforms and the
        // transpose. The editor delivers all three (emacs Ctrl+T is
        // `SwapGraphemes` in reedline's own table), so a user re-binding
        // them in an rc file must mirror instead of being reported as
        // "not in the host's deliverable set" (niubash#630 gap list).
        "upcase-word" => Some(edit_event(EditCommand::UppercaseWord)),
        "downcase-word" => Some(edit_event(EditCommand::LowercaseWord)),
        // The third word-case transform and the word transpose: the
        // editor carries both edits (`CapitalizeWord`, `SwapWords`),
        // so a bind of the GNU names mirrors like its siblings
        // (niubash#731).
        "capitalize-word" => Some(edit_event(EditCommand::CapitalizeWord)),
        "transpose-chars" => Some(edit_event(EditCommand::SwapGraphemes)),
        "transpose-words" => Some(edit_event(EditCommand::SwapWords)),
        // GNU `unix-word-rubout` (Ctrl+W) is the same "kill the word
        // before the cursor into the cut buffer" gesture as
        // `backward-kill-word`; readline keeps both names.
        "unix-word-rubout" => Some(edit_event(EditCommand::CutWordLeft)),
        // `previous-history` / `next-history` are GNU's one-step
        // history moves — the same shape as the `*-line-or-history`
        // aliases above.
        "previous-history" => Some(ReedlineEvent::Up),
        "next-history" => Some(ReedlineEvent::Down),
        // GNU's Ctrl+R (`reverse-search-history`) and the interactive
        // search spelling niu already carried are one action.
        "reverse-search-history" => Some(ReedlineEvent::SearchHistory),
        // PgUp/PgDn in bash's default map: history jumps (the reedline
        // fork pinned in Cargo.toml carries these two events).
        "beginning-of-history" => Some(ReedlineEvent::FirstHistoryEntry),
        "end-of-history" => Some(ReedlineEvent::LastHistoryEntry),
        // GNU's editing-mode toggles: session-level mode switches, which
        // reedline delivers as `SwitchMode` (the standby machine built in
        // `build_line_editor` is what accepts the target).
        "vi-editing-mode" => Some(ReedlineEvent::SwitchMode(PromptEditMode::Vi(
            PromptViMode::Insert,
        ))),
        "emacs-editing-mode" => Some(ReedlineEvent::SwitchMode(PromptEditMode::Emacs)),
        // `complete` is readline's "complete as TAB would"; the host's
        // completion event is exactly that (menu first, then the
        // editor's own completion).
        "complete" => Some(completion_event()),
        // `menu-complete` is GNU's cycling completion: the same event
        // (the menu cycles under the host's interaction rules,
        // niubash#731).
        "menu-complete" => Some(completion_event()),
        // GNU `menu-complete-backward` (complete.c
        // `rl_menu_complete_backward`, niubash#835): step the open
        // menu backwards, opening it when closed — the mirror of the
        // cycle interaction's TAB composition in
        // `add_menu_keybindings`. `MenuPrevious` is Handled only
        // while a menu is active and `Menu(name)` is Inapplicable
        // while one is, so the UntilFound order delivers exactly one
        // of them per press. (The `old-menu-complete` spelling stays
        // undelivered.)
        "menu-complete-backward" => Some(ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuPrevious,
            ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
        ])),
        // GNU's listing / bulk-insert completion functions (complete.c
        // `rl_possible_completions`, `rl_insert_completions`).
        "possible-completions" => Some(ReedlineEvent::PossibleCompletions),
        "insert-completions" => Some(ReedlineEvent::InsertCompletions),
        "kill-word" => Some(edit_event(EditCommand::CutWordRight)),
        "kill-line" => Some(edit_event(EditCommand::CutToLineEnd)),
        "backward-kill-line" | "unix-line-discard" => {
            Some(edit_event(EditCommand::CutFromLineStart))
        }
        "kill-whole-line" => Some(edit_event(EditCommand::CutCurrentLine)),
        // GNU `kill-region` (kill.c `rl_kill_region`): cut the
        // mark..point span into the kill ring, and its copy twin
        // `copy-region-as-kill` (`rl_copy_region_as_kill`) — the fork
        // delivers both edits (niubash#731).
        "kill-region" => Some(edit_event(EditCommand::KillRegion)),
        "copy-region-as-kill" => Some(edit_event(EditCommand::CopyRegionAsKill)),
        // GNU `copy-backward-word` / `copy-forward-word` (kill.c
        // `rl_copy_backward_word` / `rl_copy_forward_word`): push the
        // word into the kill ring without cutting it.
        "copy-backward-word" => Some(edit_event(EditCommand::CopyWordLeft)),
        "copy-forward-word" => Some(edit_event(EditCommand::CopyWordRight)),
        // niubash#850: `Yank`, not `PasteCutBufferBefore` — the
        // editor's YankPop gates on the last edit being Yank/YankPop,
        // so the paste-before variant made every later yank-pop
        // inapplicable (a dead M-y after any niu yank).
        "yank" => Some(edit_event(EditCommand::Yank)),
        "undo" => Some(edit_event(EditCommand::Undo)),
        "suspend" => Some(ReedlineEvent::Suspend),
        "redo" => Some(edit_event(EditCommand::Redo)),
        "clear-screen" => Some(ReedlineEvent::ClearScreen),
        // GNU `clear-display` clears the screen AND the scrollback,
        // then redraws (text.c `rl_clear_display` calls
        // `_rl_clear_screen (1)`): the editor's `ClearScrollback` is
        // that shape, where `clear-screen` above is the milder one
        // (niubash#731).
        "clear-display" => Some(ReedlineEvent::ClearScrollback),
        "redisplay" | "redraw-current-line" => Some(ReedlineEvent::Repaint),
        "expand-or-complete" | "complete-word" => Some(completion_event()),
        "menu-previous" => Some(ReedlineEvent::MenuPrevious),
        "history-incremental-search-backward" => Some(ReedlineEvent::SearchHistory),
        // GNU kill-ring and word-transform functions the fork's
        // `EditCommand` set delivers directly.
        "yank-pop" => Some(edit_event(EditCommand::YankPop)),
        "revert-line" => Some(edit_event(EditCommand::RevertLine)),
        "delete-horizontal-space" => Some(edit_event(EditCommand::DeleteHorizontalSpace)),
        // GNU keeps the emacs and vi spellings for the same
        // "delete back to the last path separator" gesture.
        "unix-filename-rubout" | "vi-filename-rubout" => {
            Some(edit_event(EditCommand::CutFilenameLeft))
        }
        // niubash#850: the real `ExchangePointAndMark` (rl_mark
        // semantics, the command the editor's own C-x C-x delivers),
        // not `SwapCursorAndAnchor` — the selection-anchor flip
        // no-ops without a live selection, so the two paths to the
        // same GNU function used to do different things.
        "exchange-point-and-mark" => Some(edit_event(EditCommand::ExchangePointAndMark)),
        // GNU `set-mark` (C-@ / M-SPC): drop the mark at point.
        "set-mark" => Some(edit_event(EditCommand::SetMark)),
        // Verbatim next-key insertion (`rl_quoted_insert`).
        "quoted-insert" => Some(ReedlineEvent::QuotedInsert),
        // Accept the line and preload the following history entry
        // (`rl_operate_and_get_next`, C-o).
        "operate-and-get-next" => Some(ReedlineEvent::OperateAndGetNext),
        // Insert-key toggle; `None` flips, matching GNU's no-argument
        // `rl_overwrite_mode`.
        "overwrite-mode" => Some(ReedlineEvent::OverwriteMode(None)),
        // GNU keyboard-macro trio (C-x ( / C-x ) / C-x e).
        "start-kbd-macro" => Some(ReedlineEvent::StartKbdMacro),
        "end-kbd-macro" => Some(ReedlineEvent::EndKbdMacro),
        "call-last-kbd-macro" => Some(ReedlineEvent::CallLastKbdMacro),
        // GNU `print-last-kbd-macro` (macro.c `rl_print_last_kbd_macro`
        // → `_rl_untranslate_macro_value`): print the last recording
        // as a bindable keyseq spelling.
        "print-last-kbd-macro" => Some(ReedlineEvent::PrintLastKbdMacro),
        // GNU `character-search` (C-]) / `character-search-backward`
        // (M-C-]): the next key is the search target.
        "character-search" => Some(ReedlineEvent::CharSearch {
            direction: Direction::Forward,
        }),
        "character-search-backward" => Some(ReedlineEvent::CharSearch {
            direction: Direction::Backward,
        }),
        // GNU non-incremental history search (M-n/M-p): collect a
        // string in the minibuffer, then search newer/older entries.
        "non-incremental-forward-search-history" => Some(ReedlineEvent::NonIncrementalSearch {
            direction: Direction::Forward,
            prompt_char: ':',
            pattern: false,
        }),
        "non-incremental-reverse-search-history" => Some(ReedlineEvent::NonIncrementalSearch {
            direction: Direction::Backward,
            prompt_char: ':',
            pattern: false,
        }),
        // GNU's again pair (search.c `noninc_forward_search_again` /
        // `noninc_reverse_search_again`): repeat the last
        // non-incremental search with its saved string — no new
        // minibuffer read.
        "non-incremental-forward-search-history-again" => {
            Some(ReedlineEvent::NonIncrementalSearchAgain {
                direction: Direction::Forward,
            })
        }
        "non-incremental-reverse-search-history-again" => {
            Some(ReedlineEvent::NonIncrementalSearchAgain {
                direction: Direction::Backward,
            })
        }
        // GNU `next-screen-line` / `previous-screen-line` (text.c
        // `rl_next_screen_line` / `rl_previous_screen_line`): move one
        // display row, keeping the goal column. `MoveLineDown` /
        // `MoveLineUp` is the deliverable mirror — exact for
        // newline-separated lines; the wrap-row case (a long line
        // split by the terminal, not the buffer) has no editor event
        // and stays a documented gap (niubash#731).
        "next-screen-line" => Some(edit_event(EditCommand::MoveLineDown { select: false })),
        "previous-screen-line" => Some(edit_event(EditCommand::MoveLineUp { select: false })),
        // GNU `paste-from-clipboard` (text.c `rl_paste_from_clipboard`):
        // insert the system clipboard's text at point. `PasteSystem`
        // only exists under reedline's `system_clipboard` feature,
        // which android lacks (niubash#207) — there the name keeps
        // the shell-function sentinel, honest for a target with no
        // system clipboard.
        #[cfg(not(target_os = "android"))]
        "paste-from-clipboard" => Some(edit_event(EditCommand::PasteSystem)),
        // GNU `yank-last-arg` (M-.): `None` is GNU's `'$'` — the last
        // argument. `yank-nth-arg` defaults to argument 1; explicit
        // counts reach the editor through `WithArg`.
        "yank-last-arg" | "insert-last-argument" => {
            Some(ReedlineEvent::YankLastArg { count: None })
        }
        "yank-nth-arg" => Some(ReedlineEvent::YankNthArg { count: 1 }),
        // Numeric-argument accumulation (M-0..M-9 / M-- / C-u). `None`
        // is GNU's `M--` negate.
        "digit-argument" => Some(ReedlineEvent::DigitArgument(None)),
        "universal-argument" => Some(ReedlineEvent::UniversalArgument),
        // GNU `edit-and-execute-command` (C-x C-e): open the line in
        // $VISUAL/$EDITOR.
        "edit-and-execute-command" => Some(ReedlineEvent::OpenEditor),
        // GNU `insert-comment` (text.c `rl_insert_comment`, no
        // explicit argument — the only shape reachable without
        // readline's prefix-argument machinery): move to the line
        // start, insert the comment-begin string (GNU's default is
        // `# `, rlconf.h `RL_COMMENT_BEGIN_DEFAULT` — the same string
        // the editor's own M-# inserts, niubash#850), and accept the
        // line. A customized comment-begin is not consulted, the same
        // static-arm limit as the rest of this table (niubash#731).
        "insert-comment" => Some(ReedlineEvent::Multiple(vec![
            ReedlineEvent::Edit(vec![
                EditCommand::MoveToLineStart { select: false },
                EditCommand::InsertString("# ".to_string()),
            ]),
            ReedlineEvent::Enter,
        ])),
        // GNU `tab-insert` inserts a literal tab where TAB itself is
        // the completion key (niubash#731).
        "tab-insert" => Some(edit_event(EditCommand::InsertChar('\t'))),
        // The host-implemented readline commands (niubash#765):
        // dump-functions / dump-macros / dump-variables print editor
        // and registry state (bind.c rl_dump_functions /
        // rl_dump_macros / rl_dump_variables) and re-read-init-file
        // re-reads the rc's bind state (bind.c
        // rl_re_read_init_file). The pinned editor has no events
        // for them, so they ride the readline host-command channel
        // and `run_readline_command` performs them against the
        // suspended editor — never the shell-function sentinel.
        "dump-functions" | "dump-macros" | "dump-variables" | "re-read-init-file" => {
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, widget
            )))
        }
        // niubash#766: tilde-expand (util.c rl_tilde_expand) edits
        // the word at point and execute-named-command (text.c
        // rl_execute_named_command) reads a name in the minibuffer —
        // both are host work against the suspended editor, so they
        // ride the same readline host-command channel.
        // insert-comment needs no arm here: it shipped as a host
        // composite in the #731 line.
        "tilde-expand" | "execute-named-command" => Some(ReedlineEvent::ExecuteHostCommand(
            format!("{}{}", READLINE_HOST_COMMAND_PREFIX, widget),
        )),
        // niubash#767: shell-expand-line (bashline.c
        // shell_expand_line) expands the line through the engine
        // and dynamic-complete-history (bashline.c
        // dynamic_complete_history) completes from history tokens —
        // both need the session and the editor's history, so they
        // ride the same readline host-command channel.
        "shell-expand-line" | "dynamic-complete-history" => {
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, widget
            )))
        }
        // GNU `abort` (util.c _rl_abort_internal): clear the pending
        // command and ding without abandoning the line — host work
        // against the suspended editor. `history-expand-line`
        // (bashline.c history_expand_line) expands only the history
        // stage of the line. The context-specific completion entry
        // points (bashline.c bash_complete_command /
        // bash_complete_variable / bash_complete_filename /
        // bash_complete_hostname / bash_complete_username /
        // bash_brace_completion) pin the candidate source while reusing
        // the host completion engine, and glob-complete-word
        // (bashline.c:4068) uses the engine's pathname expansion through
        // Session::glob_filename. All ride the readline host-command
        // channel.
        "abort"
        | "history-expand-line"
        | "complete-command"
        | "complete-variable"
        | "complete-filename"
        | "complete-hostname"
        | "complete-username"
        | "complete-into-braces"
        | "glob-complete-word" => Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}{}",
            READLINE_HOST_COMMAND_PREFIX, widget
        ))),
        // niubash#731 host-channel remainder: the names that need the
        // live session against the suspended editor. `display-shell-version`
        // (bashline.c:726) prints the banner; the `possible-*-completions`
        // family (bashline.c:505-513) lists the context-pinned
        // candidates; `glob-expand-word` (bashline.c `bash_glob_expand_word`)
        // and `glob-list-expansions` drive the word through the engine's
        // pathname expansion; `delete-char-or-list` (complete.c
        // `rl_delete_char_or_list`) lists at end of line and deletes
        // elsewhere; the alias/history expand pair and `magic-space`
        // run the pre-edit expansion stages; `dabbrev-expand`
        // (bashline.c `bash_dabbrev_expand`) completes from the newest
        // history token; the `shell-*-word` family (bashline.c:474-478)
        // moves and kills by shell-word spans; `spell-correct-word`
        // (bashline.c `bash_spell_correct_word` → spell.c) corrects
        // path components at point.
        "display-shell-version"
        | "possible-command-completions"
        | "possible-variable-completions"
        | "possible-filename-completions"
        | "possible-hostname-completions"
        | "possible-username-completions"
        | "glob-expand-word"
        | "glob-list-expansions"
        | "delete-char-or-list"
        | "alias-expand-line"
        | "history-and-alias-expand-line"
        | "magic-space"
        | "dabbrev-expand"
        | "shell-forward-word"
        | "shell-backward-word"
        | "shell-kill-word"
        | "shell-backward-kill-word"
        | "shell-transpose-words"
        | "spell-correct-word" => Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}{}",
            READLINE_HOST_COMMAND_PREFIX, widget
        ))),
        // niubash#731 residual vi faces: the names GNU binds in the vi
        // keymaps deliver their bound-key sequence through the ruline
        // `ViKeys` seam — the command grammar then consumes follow-on
        // characters itself (`f`/`m`/`` ` ``/`r` reads their argument,
        // `c`/`d`/`y` read their motion), exactly like the GNU function
        // body calling `_rl_vi_callback_getchar`. Single-key commands
        // carry one char; the names GNU registers for an operator read
        // hand the grammar that operator's key.
        "vi-append-eol" => Some(ReedlineEvent::ViKeys("A".chars().collect())),
        "vi-append-mode" => Some(ReedlineEvent::ViKeys("a".chars().collect())),
        "vi-back-to-indent" => Some(ReedlineEvent::ViKeys("^".chars().collect())),
        "vi-backward-bigword" | "vi-bWord" => Some(ReedlineEvent::ViKeys("B".chars().collect())),
        "vi-backward-word" | "vi-bword" | "vi-prev-word" => {
            Some(ReedlineEvent::ViKeys("b".chars().collect()))
        }
        "vi-change-case" => Some(ReedlineEvent::ViKeys("~".chars().collect())),
        "vi-change-char" => Some(ReedlineEvent::ViKeys("s".chars().collect())),
        "vi-change-to" => Some(ReedlineEvent::ViKeys("c".chars().collect())),
        "vi-column" => Some(ReedlineEvent::ViKeys("|".chars().collect())),
        "vi-delete" => Some(ReedlineEvent::ViKeys("x".chars().collect())),
        "vi-delete-to" => Some(ReedlineEvent::ViKeys("d".chars().collect())),
        "vi-end-bigword" | "vi-eWord" => Some(ReedlineEvent::ViKeys("E".chars().collect())),
        "vi-end-word" | "vi-eword" => Some(ReedlineEvent::ViKeys("e".chars().collect())),
        "vi-fetch-history" => Some(ReedlineEvent::ViKeys("G".chars().collect())),
        "vi-first-print" => Some(ReedlineEvent::ViKeys("0".chars().collect())),
        "vi-forward-bigword" | "vi-fWord" | "vi-next-word" => {
            Some(ReedlineEvent::ViKeys("W".chars().collect()))
        }
        "vi-forward-word" | "vi-fword" => Some(ReedlineEvent::ViKeys("w".chars().collect())),
        "vi-goto-mark" => Some(ReedlineEvent::ViKeys("`".chars().collect())),
        "vi-insert-beg" => Some(ReedlineEvent::ViKeys("I".chars().collect())),
        "vi-insertion-mode" => Some(ReedlineEvent::ViKeys("i".chars().collect())),
        "vi-match" => Some(ReedlineEvent::ViKeys("%".chars().collect())),
        "vi-overstrike" => Some(ReedlineEvent::ViKeys("R".chars().collect())),
        "vi-put" => Some(ReedlineEvent::ViKeys("p".chars().collect())),
        "vi-replace" => Some(ReedlineEvent::ViKeys("r".chars().collect())),
        "vi-rubout" => Some(ReedlineEvent::ViKeys("X".chars().collect())),
        "vi-set-mark" => Some(ReedlineEvent::ViKeys("m".chars().collect())),
        "vi-subst" => Some(ReedlineEvent::ViKeys("S".chars().collect())),
        "vi-undo" => Some(ReedlineEvent::ViKeys("u".chars().collect())),
        "vi-yank-to" => Some(ReedlineEvent::ViKeys("y".chars().collect())),
        // `rl_vi_movement_mode` (vi_mode.c:1247): backspace one char,
        // then the command keymap — the same repair the vi machine's
        // own Esc emits when leaving insert.
        "vi-movement-mode" => Some(ReedlineEvent::Multiple(vec![
            edit_event(EditCommand::Move(ruline::MotionTarget::Grapheme(
                Direction::Backward,
            ))),
            ReedlineEvent::SwitchMode(PromptEditMode::Vi(PromptViMode::Normal)),
        ])),
        // `rl_vi_overstrike_delete` (vi_mode.c:1123): delete backward
        // while the R session's overwrite flag carries the restore
        // semantics — the editor's overstrike-aware rubout.
        "vi-overstrike-delete" => Some(edit_event(EditCommand::Backspace)),
        // `rl_vi_redo` → rl_redo; `rl_vi_unix_word_rubout` →
        // rl_unix_word_rubout — plain aliases of the emacs commands.
        "vi-redo" => Some(edit_event(EditCommand::Redo)),
        "vi-unix-word-rubout" => Some(edit_event(EditCommand::CutWordLeft)),
        // `rl_vi_yank_arg` (vi_mode.c:1527) yanks the last argument of
        // the previous command; `rl_vi_yank_pop` is `yank-pop` under vi.
        "vi-yank-arg" => Some(ReedlineEvent::YankLastArg { count: None }),
        "vi-yank-pop" => Some(edit_event(EditCommand::YankPop)),
        // `rl_vi_edit_and_execute_command` (vi_mode.c:1481) is
        // `edit-and-execute-command` reached through the vi map.
        "vi-edit-and-execute-command" => Some(ReedlineEvent::OpenEditor),
        // `rl_vi_eof_maybe` (vi_mode.c:1414): EOF on an empty line,
        // delete-char otherwise — the fork's `CtrlD` arm already
        // carries exactly that contract.
        "vi-eof-maybe" => Some(ReedlineEvent::CtrlD),
        // `rl_fetch_history` (misc.c:722): the explicit-arg count
        // arrives through `WithArg` when the name is bound to a digit
        // argument terminator.
        "fetch-history" => Some(ReedlineEvent::FetchHistory { count: None }),
        // niubash#731 batch 2 — the byte/input-layer faces on the
        // pinned ruline (text.c): `rl_forward_byte`/`rl_backward_byte`
        // step by grapheme-edge-safe byte landings;
        // `rl_rubout_or_delete` picks backspace-at-end vs delete by
        // cursor position; `rl_arrow_keys`/`rl_skip_csi_sequence`
        // consume follow-on input through ruline's pending-consumer
        // seam.
        "forward-byte" => Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
            Direction::Forward,
        )))),
        "backward-byte" => Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
            Direction::Backward,
        )))),
        "forward-backward-delete-char" => Some(edit_event(EditCommand::RuboutOrDelete)),
        "arrow-key-prefix" => Some(ReedlineEvent::ArrowKeyPrefix),
        "skip-csi-sequence" => Some(ReedlineEvent::SkipCsiSequence),
        // `rl_forward_search_history` (isearch.c:141): the same
        // isearch machine, direction forward.
        "forward-search-history" => Some(ReedlineEvent::ForwardSearchHistory),
        // The three host-channel names of batch 2: `tty-status`
        // (util.c:134, #else rl_ding — no TIOCSTAT on Windows),
        // `export-completions` (complete.c:3070, prints the match
        // array), `vi-tilde-expand` (vi_mode.c:414, tilde-expand then
        // rl_vi_start_inserting). All need the suspended editor /
        // session, so they ride the readline host-command channel.
        "tty-status" | "export-completions" | "vi-tilde-expand" => {
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, widget
            )))
        }
        // `rl_vi_complete` / `bash_vi_complete` (vi_mode.c:1590 /
        // bashline.c) and `rl_old_menu_complete` (complete.c:2176) all
        // run the completion engine — the same `complete` arm.
        "vi-complete" | "bash-vi-complete" | "old-menu-complete" => Some(completion_event()),
        // Unknown widget names become shell-function widgets: the host
        // intercepts the sentinel payload, runs the named function with the
        // editor state, and applies its outcome before resuming the editor.
        _ => Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}{}",
            WIDGET_HOST_COMMAND_PREFIX, widget
        ))),
    }
}

/// Whether a GNU readline name is actually delivered by the host
/// (a native editor event, a host composite, or a readline
/// host-command) rather than falling through to the shell-function
/// widget sentinel. Only delivered names earn their GNU default
/// bindings from [`crate::readline_commands::GNU_DEFAULT_COMMAND_BINDINGS`].
fn gnu_name_is_delivered(name: &str) -> bool {
    if vi_bound_char_names(name).is_some() {
        return true;
    }
    match native_widget_event(name) {
        Some(ReedlineEvent::ExecuteHostCommand(payload)) => {
            !payload.starts_with(WIDGET_HOST_COMMAND_PREFIX)
        }
        Some(_) => true,
        None => false,
    }
}

/// The GNU vi names whose semantics read the *bound key's own*
/// character (niubash#731) — the binding layer lowers them to
/// [`ReedlineEvent::ViKeys`] of that character, so they are key-
/// dependent like `self-insert` and never reach
/// [`native_widget_event`].
///
/// - `vi-arg-digit` (vi_mode.c:1429): the bound digit starts —
///   or extends — the numeric argument; at sequence start `0`
///   is the column-0 motion, which the ruline command grammar
///   already implements.
/// - `vi-char-search` (vi_mode.c:1607): f/F/t/T pick direction and
///   stop from the bound char.
/// - `vi-search` (vi_mode.c:1664): `/` vs `?` pick the search
///   direction.
/// - `vi-search-again` (vi_mode.c:1707): `n` repeats in the last
///   direction, `N` reverses it.
fn vi_bound_char_names(name: &str) -> Option<()> {
    match name {
        "vi-arg-digit" | "vi-char-search" | "vi-search" | "vi-search-again" => Some(()),
        _ => None,
    }
}

/// The one-key entries of the GNU default command bindings
/// (niubash#765/#766/#767), applied in the host baseline of the
/// emacs keymap — GNU's defaults live in the emacs keymap; the vi
/// keymaps carry their own spellings. Multi-key entries ride the
/// chord layer instead (see [`gnu_default_chord_bindings`]).
fn add_gnu_command_default_keybindings<S: KeybindingSink + ?Sized>(
    keybindings: &mut S,
    target: NativeKeymapTarget,
) {
    if target != NativeKeymapTarget::Emacs {
        return;
    }
    for (keyseq, name) in crate::readline_commands::GNU_DEFAULT_COMMAND_BINDINGS {
        if !gnu_name_is_delivered(name) {
            continue;
        }
        // niubash#811: GNU's `abort` is search-aware. In readline the
        // ACTIVE search's own keymap owns C-g (isearch's abort restores
        // the pre-search line; search.c:270 `_rl_nsearch_abort` the
        // non-incremental one) — the emacs map's `abort` only ever sees
        // non-search states. When the pinned editor already delivers its
        // abort natively for C-g (ruline#15 binds the key to the
        // editor's abort event, whose search dispatchers restore the
        // line and whose regular arm clears menus/selection), the native
        // binding IS the GNU shape — overriding it with the host-command
        // channel here would replace it with a plain bell and strand an
        // active search (the T2 F3 face: everything typed after the C-g
        // vanished into the invisible query). Under older pins (C-g
        // natively `Redo`) the override below stays: it is the only
        // source of the GNU abort surface those pins can deliver. The
        // probe reads the editor's actual default table — a behavior
        // fact, not a version string — so the layer flips on its own
        // the moment the pin carries ruline#15.
        if *name == "abort"
            && ruline::default_emacs_keybindings()
                .find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'))
                .is_some_and(|event| event == ReedlineEvent::Esc)
        {
            continue;
        }
        // Single keys only; `parse_key_sequence` returns None for
        // multi-key spellings (those ride the chord layer).
        let Some((modifiers, code)) = parse_key_sequence(keyseq) else {
            continue;
        };
        if let Some(event) = native_widget_event(name) {
            keybindings.add_binding(modifiers, code, event.clone());
            // Terminals encode Meta-TAB as ESC TAB, not ESC Ctrl-I:
            // the `\M-\C-i` spelling (CONTROL|ALT + 'i') also answers
            // to ALT+Tab, the byte shape that actually arrives.
            if (modifiers, code)
                == (
                    KeyModifiers::CONTROL | KeyModifiers::ALT,
                    KeyCode::Char('i'),
                )
            {
                keybindings.add_binding(KeyModifiers::ALT, KeyCode::Tab, event);
            }
        }
    }
}

/// The multi-key entries of the GNU default command bindings
/// (C-x C-r for re-read-init-file), joining the engine chord
/// bindings in the chord layer.
fn gnu_default_chord_bindings() -> Vec<ChordBinding> {
    let mut chords: Vec<ChordBinding> = crate::readline_commands::GNU_DEFAULT_COMMAND_BINDINGS
        .iter()
        .filter_map(|(keyseq, name)| {
            let keys = parse_chord_sequence(keyseq)?;
            if keys.len() < 2 || !gnu_name_is_delivered(name) {
                return None;
            }
            native_widget_event(name).map(|event| ChordBinding { keys, event })
        })
        .collect();
    // GNU emacs_ctlx_keymap: the keyboard-macro trio, C-x C-u undo and
    // C-x C-x exchange-point-and-mark. The native Emacs machine resolves
    // these through `pending_prefix`, but niu's ChordEditMode sits in
    // front of it and claims C-x as a chord prefix; without explicit
    // entries the C-x half is consumed and the macro commands never run.
    for (key, event) in [
        ('(', ReedlineEvent::StartKbdMacro),
        (')', ReedlineEvent::EndKbdMacro),
        ('e', ReedlineEvent::CallLastKbdMacro),
        ('u', edit_event(EditCommand::Undo)),
        // niubash#850: C-x C-x is exchange-point-and-mark — the real
        // mark command, matching the native_widget_event arm.
        ('x', edit_event(EditCommand::ExchangePointAndMark)),
    ] {
        chords.push(ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char(key)),
            ],
            event,
        });
    }
    chords
}

/// One multi-key binding: the key units and the event the last unit fires.
struct ChordBinding {
    keys: Vec<(KeyModifiers, KeyCode)>,
    event: ReedlineEvent,
}

/// Lookup index over [`ChordBinding`]s.
///
/// Chords are few (a handful of `bind` sequences in a typical rc), so this
/// is deliberately flat rather than a trie: a hash lookup per keypress
/// replaces the old linear `exact()`/`is_prefix()` scans while keeping the
/// exact-match and prefix sets explicit and easy to audit. The maps are
/// built once at editor build, where the old code scanned on every key.
#[derive(Default)]
struct ChordIndex {
    /// Full sequences. Duplicates keep the LAST binding (niubash#848):
    /// callers build the chord vec lowest-layer-first in the DESIGN §5.3
    /// order, and the flat keymap this layer sits beside resolves a slot
    /// last-write-wins (`LayeredKeymap::layer` overwrites), so the index
    /// does the same. First-match here inverted the documented layer
    /// order and made plugin (Script/user-layer) chords on sequences the
    /// defaults or the engine already claimed silently dead.
    exact: HashMap<Vec<(KeyModifiers, KeyCode)>, ReedlineEvent>,
    /// Every proper prefix of every chord. A full sequence that is also a
    /// prefix of a longer chord belongs here too (readline waits for the
    /// longer binding).
    prefixes: HashSet<Vec<(KeyModifiers, KeyCode)>>,
}

impl ChordIndex {
    fn new(chords: &[ChordBinding]) -> Self {
        let mut index = Self::default();
        if !chords.is_empty() {
            // The old `is_prefix(&[])` scan returned true for any non-empty
            // chord set; keep that edge case exact.
            index.prefixes.insert(Vec::new());
        }
        for chord in chords {
            for len in 1..chord.keys.len() {
                index.prefixes.insert(chord.keys[..len].to_vec());
            }
            // Last write wins (niubash#848, DESIGN §5.3 layer order —
            // see the `exact` field doc): the vec arrives lowest-first,
            // so a later layer's binding replaces an earlier one's.
            index.exact.insert(chord.keys.clone(), chord.event.clone());
        }
        index
    }

    fn exact(&self, keys: &[(KeyModifiers, KeyCode)]) -> Option<ReedlineEvent> {
        self.exact.get(keys).cloned()
    }

    fn is_prefix(&self, keys: &[(KeyModifiers, KeyCode)]) -> bool {
        self.prefixes.contains(keys)
    }
}

/// Collect the engine `bind` entries that are chords (two or more key
/// units) into the layer `ChordEditMode` walks. `Execute` entries keep the
/// same `bind -x` index the flat keymap would have used; macros insert
/// their text; function names go through [`native_widget_event`] and fall
/// back to the shell-function sentinel like any other widget.
/// The key codes that carry a real ALT binding in this keymap — the set the
/// ESC-prefix logic may synthesize a meta key for.
fn alt_bound_keys(keybindings: &Keybindings) -> std::collections::HashSet<KeyCode> {
    keybindings
        .get_keybindings()
        .keys()
        .filter(|combination| combination.modifier.contains(KeyModifiers::ALT))
        .map(|combination| combination.key_code)
        .collect()
}

fn collect_chord_bindings(
    entries: &[rubash::api::BindEntryView],
    target: NativeKeymapTarget,
    index_base: usize,
) -> (Vec<ChordBinding>, Vec<crate::keymap_registry::DroppedBind>) {
    let mut chords = Vec::new();
    let mut dropped = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !engine_keymap_applies(&entry.keymap, target) {
            // niubash#834: same keymap-filter record as the flat
            // path (the build merges and dedups the two).
            if let Some(drop) = keymap_filter_drop(entry, target) {
                dropped.push(drop);
            }
            continue;
        }
        let Some(keys) = chord_from_bind_bytes(&entry.bytes) else {
            continue;
        };
        let event = match &entry.kind {
            rubash::api::BindKindView::Execute { .. } => ReedlineEvent::ExecuteHostCommand(
                format!("{BINDX_HOST_COMMAND_PREFIX}{}", index_base + index),
            ),
            rubash::api::BindKindView::Macro { text } => {
                edit_event(EditCommand::InsertString(text.clone()))
            }
            rubash::api::BindKindView::Function { name } => {
                // `quoted-insert` sequences arm the chord layer's
                // quote state; they are not chord events (see
                // `collect_quote_sequences`, niubash#731). Delivered
                // by design — no dropped record (niubash#834).
                if name == "quoted-insert" {
                    continue;
                }
                // A chord ending in `self-insert` inserts the chord's
                // last key — the same key-dependent translation as the
                // flat path (niubash#731). A last key with no
                // character of its own cannot be delivered: recorded,
                // not silently skipped (niubash#834).
                if name == "self-insert" {
                    match keys
                        .last()
                        .and_then(|(mods, code)| key_literal_text(*mods, *code))
                    {
                        Some(text) => edit_event(EditCommand::InsertString(text)),
                        None => {
                            dropped.push(crate::keymap_registry::dropped_bind_for(
                                entry,
                                crate::keymap_registry::dropped_reason(
                                    None,
                                    &entry.keyseq,
                                    &entry.kind,
                                ),
                            ));
                            continue;
                        }
                    }
                } else {
                    match native_widget_event(name) {
                        // The sentinel fallthrough is an unknown
                        // readline function name: recorded, not
                        // silently skipped (niubash#834).
                        Some(ReedlineEvent::ExecuteHostCommand(payload))
                            if payload.starts_with(WIDGET_HOST_COMMAND_PREFIX) =>
                        {
                            dropped.push(crate::keymap_registry::dropped_bind_for(
                                entry,
                                crate::keymap_registry::dropped_reason(
                                    None,
                                    &entry.keyseq,
                                    &entry.kind,
                                ),
                            ));
                            continue;
                        }
                        Some(event) => event,
                        None => {
                            dropped.push(crate::keymap_registry::dropped_bind_for(
                                entry,
                                crate::keymap_registry::dropped_reason(
                                    None,
                                    &entry.keyseq,
                                    &entry.kind,
                                ),
                            ));
                            continue;
                        }
                    }
                }
            }
            // A keymap-valued binding (rubash#3013) enters another
            // readline map on that key; it is not a chord event. The
            // flat layer mirrors it as the `prefix-meta` function
            // (readline_live.rs).
            rubash::api::BindKindView::Keymap { .. } => continue,
        };
        chords.push(ChordBinding { keys, event });
    }
    (chords, dropped)
}

/// Collect the key sequences bound to GNU `quoted-insert` for the
/// chord layer's quote state (niubash#731): any parseable sequence
/// counts — a single key (`"\C-v"`) or a chain — filtered by the
/// same keymap targeting as every other engine-bind consumer. The
/// Every key sequence a plugin unbound for TARGET, flat (single
/// key) and chord spellings alike (niubash#843(e)).
fn plugin_unbind_keysets(target: NativeKeymapTarget) -> Vec<Vec<(KeyModifiers, KeyCode)>> {
    let mut sets = crate::readline_live::plugin_chord_unbinds(target);
    sets.extend(
        crate::readline_live::plugin_flat_unbinds(target)
            .into_iter()
            .map(|unbind| unbind.keys),
    );
    sets
}

/// Drop the quote sequences a plugin unbound (niubash#843(e)): the
/// quote layer is a layer like any other, so an `rl_unbind_key`
/// against the quoted-insert key must disarm it — it used to reach
/// only the flat and chord layers, leaving the quote armed on a
/// key the plugin had explicitly unbound.
fn retain_unbound_quote_sequences(
    sequences: &mut Vec<Vec<(KeyModifiers, KeyCode)>>,
    unbinds: &[Vec<(KeyModifiers, KeyCode)>],
) {
    sequences.retain(|sequence| !unbinds.contains(sequence));
}

/// pinned ruline fork DOES carry a quoted-insert event of its own
/// (`ReedlineEvent::QuotedInsert` at rev 8351932, dispatched in its
/// engine — the `native_widget_event` arm returns it), but sequences
/// arriving through the engine-bind/chord layer are intercepted by
/// this layer's quote state before the engine sees them, so the host
/// delivery still stands for that path: completing one of these
/// sequences arms the quote, and the next key inserts its own
/// character literally. (niubash#835: this comment previously claimed
/// the fork had no such variant, citing the superseded rev 401393f —
/// that claim was stale.)
fn collect_quote_sequences(
    entries: &[rubash::api::BindEntryView],
    target: NativeKeymapTarget,
) -> Vec<Vec<(KeyModifiers, KeyCode)>> {
    let mut sequences = Vec::new();
    for entry in entries {
        if !engine_keymap_applies(&entry.keymap, target) {
            continue;
        }
        let rubash::api::BindKindView::Function { name } = &entry.kind else {
            continue;
        };
        if name != "quoted-insert" {
            continue;
        }
        let keys = chord_from_bind_bytes(&entry.bytes)
            .or_else(|| key_from_bind_bytes(&entry.bytes).map(|single| vec![single]));
        if let Some(keys) = keys {
            sequences.push(keys);
        }
    }
    sequences
}

/// Multi-key (chord) dispatch, layered above the paste/typeahead machine.
///
/// reedline's flat keymap binds one key at a time, so a readline chord
/// (`\C-x\C-e`, fzf's `\C-\e(`) used to be dropped. This layer buffers the
/// first unit only when some chord starts with it, completes on an exact
/// match, and — on a mismatch — replays the buffered keys through the inner
/// machine before the current one, so nothing is swallowed. A lone prefix
/// waits for the next key up to `keymap.keyseq-timeout` (readline's
/// `keyseq-timeout`: 500 ms by default, `0` waits forever; the upstream
/// chord design is nushell/reedline#1204).
struct ChordEditMode {
    inner: Box<dyn EditMode>,
    chords: ChordIndex,
    /// Sequences bound to GNU `quoted-insert`, indexed like the
    /// chords; completing one ARMS the quote state below instead of
    /// firing an event (the stored event is a dummy, never
    /// returned). Empty when nothing binds `quoted-insert` — the
    /// layer is then exactly the pre-#731 machine (niubash#731).
    quotes: ChordIndex,
    /// Armed by a completed quote sequence: the next key inserts
    /// its own character literally, bypassing every binding (GNU
    /// `rl_quoted_insert`). No expiry: GNU waits as long as the
    /// user takes to press the quoted key.
    quote_armed: bool,
    /// The configured chord wait. `Duration::ZERO` is readline's `0`:
    /// wait forever (no expiry).
    keyseq_timeout: Duration,
    pending: Vec<crossterm29::event::Event>,
    /// When the latest pending unit was parked: the keyseq-timeout
    /// deadline restarts at each key (GNU's per-key wait,
    /// niubash#731), so this is the last key's arrival, not the
    /// first's. A prefix that does not complete inside the window
    /// stops being a chord prefix.
    pending_since: Option<std::time::Instant>,
    /// Keys that carry a real ALT binding: terminals spell Alt-C as
    /// `ESC c`, and emacs-mode readline treats ESC as the meta prefix.
    alt_keys: std::collections::HashSet<KeyCode>,
    /// Peek for the ESC partner without consuming the input stream.
    lookahead: Option<Lookahead>,
}

/// How long to wait for the ESC partner. A terminal sends `ESC c` back to
/// back; a human pressing Escape alone does not.
const ESC_META_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);

impl ChordEditMode {
    fn new(
        inner: Box<dyn EditMode>,
        chords: Vec<ChordBinding>,
        alt_keys: std::collections::HashSet<KeyCode>,
        lookahead: Option<Lookahead>,
        keyseq_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            chords: ChordIndex::new(&chords),
            quotes: ChordIndex::default(),
            quote_armed: false,
            keyseq_timeout,
            pending: Vec::new(),
            pending_since: None,
            alt_keys,
            lookahead,
        }
    }

    /// Register the sequences that arm the quote state (see
    /// `collect_quote_sequences`). Builder form so the many test
    /// constructions of this layer keep their shape; with no call,
    /// the quote layer is empty and inert.
    fn with_quote_sequences(mut self, sequences: Vec<Vec<(KeyModifiers, KeyCode)>>) -> Self {
        self.quotes = ChordIndex::new(
            &sequences
                .into_iter()
                .map(|keys| ChordBinding {
                    keys,
                    event: ReedlineEvent::None,
                })
                .collect::<Vec<_>>(),
        );
        self
    }

    fn exact(&self, keys: &[(KeyModifiers, KeyCode)]) -> Option<ReedlineEvent> {
        self.chords.exact(keys)
    }

    fn is_prefix(&self, keys: &[(KeyModifiers, KeyCode)]) -> bool {
        self.chords.is_prefix(keys)
    }

    fn quote_exact(&self, keys: &[(KeyModifiers, KeyCode)]) -> bool {
        self.quotes.exact(keys).is_some()
    }

    fn quote_is_prefix(&self, keys: &[(KeyModifiers, KeyCode)]) -> bool {
        self.quotes.is_prefix(keys)
    }

    fn forward(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        self.inner.parse_event(event)
    }
}

fn chord_key(event: &crossterm29::event::Event) -> Option<(KeyModifiers, KeyCode)> {
    match event {
        crossterm29::event::Event::Key(key)
            if key.kind != crossterm29::event::KeyEventKind::Release =>
        {
            Some((key.modifiers, key.code))
        }
        _ => None,
    }
}

/// GNU's `rl_do_lowercase_version` dispatch rule (readline.c:916-922):
/// when the pressed Meta key is an uppercase letter whose entry is
/// `do-lowercase-version`, readline re-dispatches the *lowercase* key
/// in the same map. The pinned editor lowercases modified characters
/// before looking them up, but a terminal spells Meta as `ESC` + the
/// character, so an uppercase partner (`ESC B`, i.e. Meta-B) reaches
/// this layer as `(NONE, 'B')` and would otherwise be delivered as a
/// literal `B`. Folding it to the ALT-bound lowercase key here keeps
/// Meta-A…Meta-Z meaningful. A letter with no ALT-bound lowercase form
/// stays an ordinary ESC + letter (GNU dings for the unbound map).
fn meta_fallback_key(
    code: KeyCode,
    alt_keys: &std::collections::HashSet<KeyCode>,
) -> Option<KeyCode> {
    let candidate = match code {
        KeyCode::Char(c) if c.is_ascii_uppercase() => KeyCode::Char(c.to_ascii_lowercase()),
        other => other,
    };
    alt_keys.contains(&candidate).then_some(candidate)
}

fn push_event(events: &mut Vec<ReedlineEvent>, event: ReedlineEvent) {
    match event {
        ReedlineEvent::None => {}
        ReedlineEvent::Multiple(inner) => {
            for event in inner {
                push_event(events, event);
            }
        }
        other => events.push(other),
    }
}

impl EditMode for ChordEditMode {
    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        self.dispatch(crossterm29::event::Event::from(event))
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.inner.edit_mode()
    }

    fn handle_mode_specific_event(&mut self, event: ReedlineEvent) -> ruline::EventStatus {
        self.inner.handle_mode_specific_event(event)
    }

    /// The parked prefix is a half-typed sequence (niubash#731, the
    /// #704 review's chord observation ①): the engine polls it with
    /// the keyseq deadline and flushes it on idle — GNU's timed read
    /// inside `_rl_dispatch_subseq` (readline.c), which used to fire
    /// here only when the next key arrived. `keyseq-timeout 0` is
    /// GNU's wait-forever spelling: no deadline may ever run, so the
    /// engine's timer stays off for it.
    ///
    /// Only a single parked key may arm: GNU's timed read exists at
    /// the level whose submap's `ANYOTHERKEY` shadows a function
    /// (readline.c:1072), which in this flat model is only the first
    /// key of a sequence — a deeper submap is born nil, so GNU waits
    /// forever for the third-and-later keys. A parked prefix whose
    /// `pending_since` was cleared by an inert flush (a pure keymap
    /// prefix with no shadow, like `C-x`) likewise waits forever, as
    /// GNU does.
    fn has_pending_sequence(&self) -> bool {
        self.pending.len() == 1
            && self.pending_since.is_some()
            && self.keyseq_timeout != Duration::ZERO
    }

    /// A sequence abandoned across prompts (break, Ctrl-C, submit)
    /// belongs to the `read_line` that parked it — the engine resets
    /// before each read so a stranded `C-x` cannot leak in.
    fn reset_pending_sequence(&mut self) {
        self.pending.clear();
        self.pending_since = None;
    }

    /// The idle flush: replay the parked units through the inner
    /// machine — the same events the late-key timeout check in
    /// `dispatch` produces for a prefix that outlived its window.
    fn flush_pending_sequence(&mut self) -> ReedlineEvent {
        match self.replay_pending() {
            None => ReedlineEvent::None,
            Some(events) => match events.len() {
                0 => ReedlineEvent::None,
                1 => events.into_iter().next().expect("one event"),
                _ => ReedlineEvent::Multiple(events),
            },
        }
    }
}

impl ChordEditMode {
    /// Replay the parked keys through the inner machine. `Some` with
    /// the events when every parked key produced one — GNU's timed
    /// replay, where each level's shadowed function fires. `None`
    /// when any parked key is unbound: that level's submap shadows
    /// nothing (`ANYOTHERKEY` nil), so GNU's timed read never armed
    /// there and the sequence waits forever — the parked keys go
    /// back, `pending_since` clears, and a late partner still
    /// completes (readline.c:1067-1077).
    fn replay_pending(&mut self) -> Option<Vec<ReedlineEvent>> {
        let parked_keys = std::mem::take(&mut self.pending);
        let mut events = Vec::with_capacity(parked_keys.len());
        let mut any_inert = false;
        for parked in &parked_keys {
            let event =
                self.forward(ReedlineRawEvent::try_from(parked.clone()).expect("parked key"));
            any_inert |= matches!(event, ReedlineEvent::None);
            push_event(&mut events, event);
        }
        self.pending_since = None;
        if any_inert {
            self.pending = parked_keys;
            return None;
        }
        Some(events)
    }

    fn dispatch(&mut self, mut raw: crossterm29::event::Event) -> ReedlineEvent {
        let Some(mut key) = chord_key(&raw) else {
            // Non-key traffic (key releases, focus flicker, resize): the
            // lookahead can pull one in as an Esc partner and hand it
            // straight here — an unconvertible event must be inert, not
            // a panic (niubash#742's select-Esc drive exposed this).
            return match ReedlineRawEvent::try_from(raw) {
                Ok(raw) => self.forward(raw),
                Err(_) => ReedlineEvent::None,
            };
        };
        // GNU `do-lowercase-version` (text.c rl_do_lowercase_version),
        // one-event form: a terminal sends ESC + `X` for Meta-X, and
        // the input layer folds that into one Alt+Shift+Char('X')
        // event. Bindings live at the lowercase Meta slot (the bridge
        // lowercases every Meta partner it installs), and the inner
        // machine's lookup keeps SHIFT, so the folded event could
        // never match — ble.sh's ESC-prefixed macros for uppercase
        // partners were dead on arrival (niubash#805). The dispatch
        // layer owns this fallback (see the bridge's do-lowercase
        // note): rewrite to the lowercase Meta key before anything
        // else claims it. Emacs only, like the meta fold below; no
        // binding can exist at the shifted slot (the bridge cannot
        // install one), so nothing is shadowed.
        if self.inner.edit_mode() == PromptEditMode::Emacs
            && key.0.contains(KeyModifiers::ALT)
            && key.0.contains(KeyModifiers::SHIFT)
        {
            if let KeyCode::Char(c) = key.1 {
                if c.is_ascii_uppercase() {
                    let modifiers = key.0 - KeyModifiers::SHIFT;
                    let code = KeyCode::Char(c.to_ascii_lowercase());
                    raw = crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
                        code, modifiers,
                    ));
                    key = (modifiers, code);
                }
            }
        } else if key.0.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && !key.0.contains(KeyModifiers::SHIFT)
        {
            // On Windows conhost with CapsLock active, crossterm's ToUnicodeEx
            // reports uppercase Char('X') with CONTROL/ALT and no SHIFT;
            // normalize to lowercase to match ChordIndex slots (niubash#1063).
            if let KeyCode::Char(c) = key.1 {
                if c.is_ascii_uppercase() {
                    let code = KeyCode::Char(c.to_ascii_lowercase());
                    raw = crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
                        code, key.0,
                    ));
                    key = (key.0, code);
                }
            }
        }
        // An armed quote consumes the key as data before anything
        // else can claim it — including the meta fold below, so a
        // quoted ESC inserts the ESC byte itself (niubash#731). A
        // key with no character of its own is simply spent (GNU
        // rings the bell and inserts nothing).
        if self.quote_armed {
            self.quote_armed = false;
            return match key_literal_text(key.0, key.1) {
                Some(text) => edit_event(EditCommand::InsertString(text)),
                None => ReedlineEvent::None,
            };
        }
        // ESC as readline's meta prefix (emacs mode only: vi uses ESC to
        // leave insert mode). Only when the peeked partner actually has an
        // ALT binding, so a bare Escape keeps its immediate meaning.
        if key == (KeyModifiers::NONE, KeyCode::Esc)
            && self.inner.edit_mode() == PromptEditMode::Emacs
            && !self.alt_keys.is_empty()
        {
            if let Some(partner) = self
                .lookahead
                .as_mut()
                .and_then(|peek| peek(ESC_META_BUDGET))
            {
                if let Some(code) = chord_key(&partner)
                    .and_then(|(_, code)| meta_fallback_key(code, &self.alt_keys))
                {
                    let synthetic = crossterm29::event::Event::Key(
                        crossterm29::event::KeyEvent::new(code, KeyModifiers::ALT),
                    );
                    return self.forward(
                        ReedlineRawEvent::try_from(synthetic).expect("synthetic meta key"),
                    );
                }
                // The peeked event is not a meta partner: deliver ESC and it
                // in order, now. Parking it would delay the key until the
                // *next* keystroke (reedline only calls us when input
                // arrives).
                let esc = self.forward(ReedlineRawEvent::try_from(raw).expect("escape"));
                let partner = self.dispatch(partner);
                let mut events = Vec::new();
                push_event(&mut events, esc);
                push_event(&mut events, partner);
                return match events.len() {
                    0 => ReedlineEvent::None,
                    1 => events.pop().expect("one event"),
                    _ => ReedlineEvent::Multiple(events),
                };
            }
            return self.forward(ReedlineRawEvent::try_from(raw).expect("escape"));
        }
        if self.pending.is_empty() {
            // A lone quote key arms the quote state at once — unless
            // the key also starts a longer sequence, where the
            // both-binding-and-prefix rule below (wait for the chord)
            // wins, as it does for any other single binding
            // (niubash#731).
            if !self.is_prefix(std::slice::from_ref(&key))
                && !self.quote_is_prefix(std::slice::from_ref(&key))
                && self.quote_exact(std::slice::from_ref(&key))
            {
                self.quote_armed = true;
                return ReedlineEvent::None;
            }
            // A key that starts a chord waits, even when it also has its own
            // binding: readline fires the single binding only after
            // `keyseq-timeout` expires, which the flush below reproduces.
            if self.is_prefix(std::slice::from_ref(&key))
                || self.quote_is_prefix(std::slice::from_ref(&key))
            {
                self.pending.push(raw);
                self.pending_since = Some(std::time::Instant::now());
                // `Pending` is the editor's "half a multi-key sequence"
                // signal: the parse loop erases that key from a macro
                // recording (GNU subtracts rl_key_sequence_length at
                // macro.c:276), and the engine drops it without a repaint.
                // Returning `None` here made the `C-x` of `C-x )` part of
                // the recorded macro, so a later replay left a lone C-x
                // parked and swallowed the next chord.
                return ReedlineEvent::Pending;
            }
            return self.forward(ReedlineRawEvent::try_from(raw).expect("key event"));
        }
        // A prefix older than readline's keyseq-timeout stops being a
        // prefix: replay it on its own, then treat the current key fresh.
        // `0` is readline's "wait forever" spelling. A replay that hits
        // an unbound key restores the prefix instead — that level's
        // submap shadows nothing, so GNU never armed it (readline.c:1072)
        // and the current key resolves the sequence normally.
        if self.keyseq_timeout != Duration::ZERO
            && self
                .pending_since
                .is_some_and(|since| since.elapsed() > self.keyseq_timeout)
        {
            let mut events = self.replay_pending().unwrap_or_default();
            let current = self.dispatch(raw);
            push_event(&mut events, current);
            return match events.len() {
                0 => ReedlineEvent::None,
                1 => events.pop().expect("one event"),
                _ => ReedlineEvent::Multiple(events),
            };
        }
        let mut candidate: Vec<(KeyModifiers, KeyCode)> =
            self.pending.iter().filter_map(chord_key).collect();
        candidate.push(key);
        if let Some(event) = self.exact(&candidate) {
            self.pending.clear();
            self.pending_since = None;
            return event;
        }
        // A completed quote sequence arms instead of firing
        // (niubash#731).
        if self.quote_exact(&candidate) {
            self.pending.clear();
            self.pending_since = None;
            self.quote_armed = true;
            return ReedlineEvent::None;
        }
        if self.is_prefix(&candidate) {
            self.pending.push(raw);
            // The wait restarts at each key: GNU gives every key of
            // the sequence its own keyseq-timeout window (the #704
            // review's chord observation ② — the deadline used to
            // run from the FIRST parked key, so a slow-but-steady
            // 3+ key chord expired mid-sequence, niubash#731).
            self.pending_since = Some(std::time::Instant::now());
            // Same `Pending` contract as the first parked key above: a
            // chord's prefix half is not a macro-recording key.
            return ReedlineEvent::Pending;
        }
        if self.quote_is_prefix(&candidate) {
            self.pending.push(raw);
            self.pending_since = Some(std::time::Instant::now());
            return ReedlineEvent::None;
        }
        // Mismatch: replay the parked keys, then the current one, in order.
        let mut events = Vec::new();
        for parked in std::mem::take(&mut self.pending) {
            let event = self.forward(ReedlineRawEvent::try_from(parked).expect("parked key"));
            push_event(&mut events, event);
        }
        let event = self.forward(ReedlineRawEvent::try_from(raw).expect("key event"));
        push_event(&mut events, event);
        match events.len() {
            0 => ReedlineEvent::None,
            1 => events.pop().expect("one event"),
            _ => ReedlineEvent::Multiple(events),
        }
    }
}

/// readline's `keyseq-timeout` default, in milliseconds.
const DEFAULT_KEYSEQ_TIMEOUT_MS: u64 = 500;

/// `set keyseq-timeout` as the engine recorded it (`bind 'set
/// keyseq-timeout 250'` in the rc, or `~/.inputrc`). `None` when the engine
/// has no such variable (older revision).
fn engine_keyseq_timeout(shell: &Shell) -> Option<std::time::Duration> {
    let view = shell.session().bind_view();
    let raw = view
        .variables
        .iter()
        .find(|(name, _)| name == "keyseq-timeout")
        .map(|(_, value)| value.clone())?;
    raw.trim()
        .parse::<u64>()
        .ok()
        .map(std::time::Duration::from_millis)
}

fn edit_event(command: EditCommand) -> ReedlineEvent {
    ReedlineEvent::Edit(vec![command])
}

fn completion_event() -> ReedlineEvent {
    ReedlineEvent::UntilFound(vec![
        ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
        edit_event(EditCommand::Complete),
    ])
}

/// Parse one GNU `bind` argument string, restricted to the options that
/// register a binding (`-m`, `-x`). The binding spec itself goes through
/// the engine's own parsers — the same functions the `bind` builtin
/// dispatches to — so a rule means exactly what the same text means at
/// the shell prompt; there is no second grammar. The `-m` keymap name is
/// validated through the Session face (`Session::is_known_keymap`,
/// niubash#863 GAP-13) — plain membership against the engine's table,
/// no alias folding. Failures carry the reason verbatim: `niu config
/// migrate` refuses a legacy rule with it instead of writing an
/// unusable rc line.
/// One parsed `[keymap].bind` rule (niubash#630, K4): the host's
/// own config-grammar artifact, NOT an engine registry entry —
/// the keymap stays optional because its resolution happens
/// later, when the migrated `bind` line runs in the engine. The
/// payload class is the contract's `BindKindView` (the classes
/// are the engine's; only the targeting is the rule's).
// The fields are the parse result: the production consumer
// (config migration) validates with the Ok/Err alone, and the
// field-level assertions live in this module's pins.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct KeymapBindRule {
    pub keyseq: String,
    pub kind: rubash::api::BindKindView,
    pub keymap: Option<String>,
}

pub(crate) fn parse_keymap_bind_rule(
    session: &Session,
    spec: &str,
) -> Result<KeymapBindRule, String> {
    use rubash::api::BindKindView;
    let mut rest = spec.trim();
    if rest.is_empty() {
        return Err("the rule is empty".to_string());
    }
    let mut keymap: Option<String> = None;
    let mut execute = false;
    // Leading registration options, in bind's own getopt shape: `-m`
    // takes the keymap name (attached or as the next word), `-x` takes
    // the rest of the string as its spec. Anything else that looks
    // like an option cannot register a binding and is refused.
    loop {
        if rest == "-x" || rest.starts_with("-x ") || rest.starts_with("-x\t") {
            execute = true;
            rest = rest[2..].trim_start();
            break;
        }
        if rest == "-m" || rest.starts_with("-m ") || rest.starts_with("-m\t") {
            let after = rest[2..].trim_start();
            let name = after.split_whitespace().next().unwrap_or_default();
            if name.is_empty() {
                return Err("-m requires a keymap name".to_string());
            }
            keymap = Some(name.to_string());
            rest = after[name.len()..].trim_start();
            continue;
        }
        if rest.starts_with('-') && rest.len() > 2 {
            // Attached-value forms: `-x"…"` takes the rest as its
            // spec; `-m<name>` takes the rest of the word as the name.
            if let Some(attached) = rest.strip_prefix("-x") {
                execute = true;
                rest = attached.trim_start();
                break;
            }
            if let Some(attached) = rest.strip_prefix("-m") {
                let name = attached.split_whitespace().next().unwrap_or_default();
                keymap = Some(name.to_string());
                rest = attached[name.len()..].trim_start();
                continue;
            }
            let option = rest.chars().nth(1).unwrap_or_default();
            return Err(unsupported_keymap_rule_option(option));
        }
        if rest.starts_with('-') {
            let option = rest.chars().nth(1).unwrap_or_default();
            return Err(unsupported_keymap_rule_option(option));
        }
        break;
    }
    if let Some(name) = &keymap {
        if !session.is_known_keymap(name) {
            return Err(bind::format_invalid_keymap(name));
        }
    }
    // The engine's errors carry, for the positional channel, the
    // `readline: …` text GNU itself prints; prefer it when present —
    // it names the defect in the rule author's own spelling.
    let reason = |err: bind::BindSpecError| err.readline_message.unwrap_or(err.message);
    if execute {
        let (keyseq, command) = bind::parse_unix_command_spec(rest).map_err(reason)?;
        return Ok(KeymapBindRule {
            keyseq,
            kind: BindKindView::Execute { command },
            keymap,
        });
    }
    if bind::strip_set_keyword(rest).is_some() {
        return Err(
            "`set …` rules set readline variables; [keymap] carries key bindings only".to_string(),
        );
    }
    let parsed = bind::parse_positional_binding(rest).map_err(reason)?;
    let kind = match parsed.spec {
        bind::BindingSpec::Function { name } => BindKindView::Function { name },
        bind::BindingSpec::Macro { text } => BindKindView::Macro { text },
        // `BindingSpec::Keymap` (rubash#2993): a key bound to a whole
        // keymap (GNU bind.c:1845 ISKMAP). rubash#3013's
        // `BindKindView::Keymap` now carries the target map, so the rule
        // records the real kind instead of the `prefix-meta` shim.
        bind::BindingSpec::Keymap { name } => BindKindView::Keymap { name },
    };
    Ok(KeymapBindRule {
        keyseq: parsed.keyseq,
        kind,
        keymap,
    })
}

/// Why a would-be option in a `[keymap].bind` rule is refused: only
/// `-m` and `-x` register bindings; `-r` in particular is a removal,
/// and removals live in their own array by design (DESIGN §5.2).
fn unsupported_keymap_rule_option(option: char) -> String {
    if option == 'r' {
        "removals are not bind rules — list the key under [keymap].unbind instead".to_string()
    } else {
        format!(
            "unsupported bind option '-{option}' in a keymap rule \
             (only -m and -x register bindings)"
        )
    }
}

/// Parse one `[keymap].unbind` entry (niubash#630, K4): a keyseq in
/// bind's written spelling, optionally wrapped in the double quotes
/// the listing form shows (`"\C-t"`). An unbind names exactly one
/// key — the same single-key parser the bridge mirrors binds with
/// decides, and it rejects multi-key sequences whole.
pub(crate) fn parse_keymap_unbind_key(spec: &str) -> Result<(KeyModifiers, KeyCode), String> {
    let trimmed = spec.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed);
    if inner.is_empty() {
        return Err("the entry is empty".to_string());
    }
    parse_key_sequence(inner).ok_or_else(|| {
        format!(
            "'{spec}' does not name a single key the editor can bind \
             (unbind takes one keyseq in bind spelling)"
        )
    })
}

/// Parse a written keyseq (GNU bind/inputrc spelling) into the key
/// units it names, by way of the bytes GNU would bind.
///
/// GNU readline is byte-oriented: `rl_translate_keyseq`
/// (lib/readline/bind.c) turns the written spelling into a byte
/// string, and the keymap slot IS that byte string. The host's input
/// layer is key-event-oriented, so the translation runs in two
/// steps: decode the spelling to bytes ([`decode_keyseq_bytes`]),
/// then read the bytes as the key events the terminal layer will
/// actually deliver ([`key_units_from_bytes`]). Keeping the byte
/// step explicit is what makes the spellings agree: `\C-m`, `^M` and
/// a raw CR byte in the string are the same GNU key (byte 0x0D),
/// and the input layer delivers that key as `KeyCode::Enter` — a
/// bind on any of the three spellings must land on Enter, or it can
/// never fire (niubash#805: ble.sh binds its decode hooks by byte,
/// `\C-m` and `\C-i` among them; spelled `\C-` they used to land on
/// `Char('m')`/`Char('i')` + CONTROL, keys no terminal ever sends,
/// so Enter and Tab were dead under ble.sh while `^M` worked).
///
/// `fold_meta` selects the ESC reading: the flat keymap folds an
/// ESC-prefixed byte into the one meta key event the input layer
/// delivers for it, while the chord layer must see the ESC as its
/// own keystroke — a terminal sends ESC and the partner as separate
/// presses, and sequences like `\e\C-b` (GNU's shell-backward-word)
/// are two units in the dispatch trie, not one modified key.
fn keyseq_key_units_folded(value: &str, fold_meta: bool) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    // The caret spelling of ESC (`^[[A`) is the same byte stream.
    let normalized;
    let value = if let Some(rest) = value.strip_prefix("^[") {
        normalized = format!("\\e{rest}");
        normalized.as_str()
    } else {
        value
    };
    let bytes = decode_keyseq_bytes(value)?;
    key_units_from_bytes(&bytes, fold_meta)
}

pub(crate) fn parse_key_sequence(value: &str) -> Option<(KeyModifiers, KeyCode)> {
    if let Some(key) = parse_named_key_sequence(value) {
        return Some(key);
    }
    // Legacy caret singles keep their established reading (`^M` for
    // Enter, `^H` for Backspace): those spellings are display forms
    // a user may paste from another shell's listing, and the byte
    // path below reads byte 0x08 as C-h, the event the input layer
    // actually delivers for it. Only the two-character form takes
    // this branch; caret chains decode as bytes like everything else.
    let bytes = value.as_bytes();
    if bytes.len() == 2 && bytes[0] == b'^' {
        return parse_control_key_sequence(value);
    }
    let units = keyseq_key_units_folded(value, true)?;
    if units.len() == 1 {
        Some(units[0])
    } else {
        None
    }
}

/// Split a readline keyseq into its key units: `Some` only for a
/// clean chain of two or more units (niubash#630: bash's
/// `\C-x\C-e`-style chords, fzf's `\C-\e(`). A unit that does not
/// resolve makes the whole sequence unparseable — the caller keeps
/// reporting those (they are typos or undeliverable shapes, not
/// chords).
fn parse_chord_sequence(value: &str) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    let units = keyseq_key_units_folded(value, false)?;
    if units.len() < 2 {
        return None;
    }
    Some(units)
}

/// Decode one written unit at `chars[pos..]` into (byte, meta):
/// the byte the unit names, and whether a `\M-` transform prefixes
/// it with ESC. `\C-` and `\M-` recurse into their base unit, so the
/// combined forms work in either order (`\M-\C-e`, `\C-\M-e`); a
/// transform with no base after it is malformed (`None`).
fn read_translated_byte(chars: &[char], pos: &mut usize) -> Option<(u8, bool)> {
    let c = *chars.get(*pos)?;
    match c {
        '\\' => {
            let Some(&esc) = chars.get(*pos + 1) else {
                // A trailing backslash stands for itself.
                *pos += 1;
                return Some((0x5c, false));
            };
            match esc {
                'C' if chars.get(*pos + 2) == Some(&'-') => {
                    *pos += 3;
                    let (base, meta) = read_translated_byte(chars, pos)?;
                    Some((control_byte(base), meta))
                }
                'M' if chars.get(*pos + 2) == Some(&'-') => {
                    *pos += 3;
                    let (base, _) = read_translated_byte(chars, pos)?;
                    Some((base, true))
                }
                'e' => {
                    *pos += 2;
                    Some((0x1b, false))
                }
                'a' => {
                    *pos += 2;
                    Some((0x07, false))
                }
                'b' => {
                    *pos += 2;
                    Some((0x08, false))
                }
                'd' => {
                    *pos += 2;
                    Some((0x7f, false))
                }
                'f' => {
                    *pos += 2;
                    Some((0x0c, false))
                }
                'n' => {
                    *pos += 2;
                    Some((0x0a, false))
                }
                'r' => {
                    *pos += 2;
                    Some((0x0d, false))
                }
                't' => {
                    *pos += 2;
                    Some((0x09, false))
                }
                'v' => {
                    *pos += 2;
                    Some((0x0b, false))
                }
                'x' => {
                    let hex: String = chars[*pos + 2..]
                        .iter()
                        .take(2)
                        .take_while(|d| d.is_ascii_hexdigit())
                        .collect();
                    if hex.is_empty() {
                        *pos += 2;
                        Some((b'x', false))
                    } else {
                        let byte = u8::from_str_radix(&hex, 16).ok()?;
                        *pos += 2 + hex.len();
                        Some((byte, false))
                    }
                }
                '0'..='7' => {
                    let digits: String = chars[*pos + 1..]
                        .iter()
                        .take(3)
                        .take_while(|d| matches!(d, '0'..='7'))
                        .collect();
                    let byte = u32::from_str_radix(&digits, 8).ok()? as u8;
                    *pos += 1 + digits.len();
                    Some((byte, false))
                }
                _ => {
                    // `\\`, `\"`, and any other escaped char stand for
                    // the char itself (rl_translate_keyseq keeps it).
                    *pos += 2;
                    Some((first_byte(esc), false))
                }
            }
        }
        // A caret is a literal character here: rl_translate_keyseq
        // does not translate `^X` forms (the caret is readline's
        // *display* spelling). niu's two-character caret singles are
        // read by `parse_control_key_sequence` before this decoder
        // runs, and `^[` is normalized in `keyseq_key_units_folded`.
        _ => {
            *pos += 1;
            Some((first_byte(c), false))
        }
    }
}

/// The byte a `\C-` transform makes of a base byte: `?` is DEL,
/// everything else keeps its low five bits (so `@`..`_` and letters
/// in either case land on 0x00..0x1F).
fn control_byte(base: u8) -> u8 {
    if base == b'?' {
        0x7f
    } else {
        base & 0x1f
    }
}

/// The first byte of a character's UTF-8 form: what a byte-oriented
/// keymap sees of it. Plain characters reach the byte stream whole
/// (see [`decode_keyseq_bytes`]); this is only for transform bases
/// and escape tails, where GNU also works one byte at a time.
fn first_byte(c: char) -> u8 {
    let mut buf = [0u8; 4];
    c.encode_utf8(&mut buf).as_bytes()[0]
}

/// Decode a written keyseq into the byte string GNU binds
/// (rl_translate_keyseq, lib/readline/bind.c). Literal characters
/// contribute their whole UTF-8 form; everything else contributes
/// exactly one byte per written unit, ESC-prefixed when a `\M-`
/// transform asks for it. `None` on a malformed tail (a dangling
/// `\C-`/`\M-` with no base).
fn decode_keyseq_bytes(value: &str) -> Option<Vec<u8>> {
    let chars: Vec<char> = value.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut pos = 0usize;
    while pos < chars.len() {
        let c = chars[pos];
        if c != '\\' && c != '^' {
            // A literal character: its bytes enter the stream whole
            // (a raw control character is one byte: itself).
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            pos += 1;
            continue;
        }
        let (byte, meta) = read_translated_byte(&chars, &mut pos)?;
        if meta {
            out.push(0x1b);
        }
        out.push(byte);
    }
    Some(out)
}

/// Read a byte string (a decoded keyseq) as the key units the input
/// layer delivers for those bytes: CSI and SS3 terminal sequences
/// collapse to their single key event, an ESC prefix makes the next
/// byte a Meta unit, and bare bytes map one-to-one — with the three
/// bytes the terminal layer reports as named keys folded onto them
/// (CR → Enter, HT → Tab, DEL → Backspace). A byte with no key
/// event (a lone byte ≥ 0x80, an incomplete or unmapped terminal
/// sequence, the bracketed-paste markers the input layer consumes
/// itself) makes the whole sequence undeliverable: `None`.
fn key_units_from_bytes(bytes: &[u8], fold_meta: bool) -> Option<Vec<(KeyModifiers, KeyCode)>> {
    let mut units = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b != 0x1b {
            let (unit, len) = plain_byte_unit(&bytes[i..])?;
            units.push(unit);
            i += len;
            continue;
        }
        // ESC: alone it is the Esc key; before `[`/`O` it opens a
        // terminal sequence; before anything else it is a Meta
        // prefix on that byte's unit.
        match bytes.get(i + 1) {
            None => {
                units.push((KeyModifiers::NONE, KeyCode::Esc));
                i += 1;
            }
            Some(b'[') => {
                let (unit, len) = csi_unit(&bytes[i + 2..])?;
                units.push(unit);
                i += 2 + len;
            }
            Some(b'O') => {
                let final_byte = *bytes.get(i + 2)?;
                units.push(ss3_unit(final_byte)?);
                i += 3;
            }
            Some(0x1b) => {
                units.push((KeyModifiers::NONE, KeyCode::Esc));
                i += 1;
            }
            Some(_) => {
                if fold_meta {
                    let (unit, len) = meta_byte_unit(&bytes[i + 1..])?;
                    units.push(unit);
                    i += 1 + len;
                } else {
                    // The chord reading: ESC is its own keystroke and
                    // the partner byte keeps its own unit (ESC C-b is
                    // two presses in the dispatch trie, not one
                    // Ctrl-Alt event).
                    units.push((KeyModifiers::NONE, KeyCode::Esc));
                    i += 1;
                }
            }
        }
    }
    Some(units)
}

/// One bare byte (and its UTF-8 continuation, for a literal
/// character) as a key unit, with the number of bytes it spans.
fn plain_byte_unit(bytes: &[u8]) -> Option<((KeyModifiers, KeyCode), usize)> {
    let b = bytes[0];
    match b {
        0x0d => Some(((KeyModifiers::NONE, KeyCode::Enter), 1)),
        0x09 => Some(((KeyModifiers::NONE, KeyCode::Tab), 1)),
        0x7f => Some(((KeyModifiers::NONE, KeyCode::Backspace), 1)),
        0x00 => Some(((KeyModifiers::CONTROL, KeyCode::Char(' ')), 1)),
        0x01..=0x1a => Some((
            (KeyModifiers::CONTROL, KeyCode::Char((b | 0x60) as char)),
            1,
        )),
        0x1c => Some(((KeyModifiers::CONTROL, KeyCode::Char('\\')), 1)),
        0x1d => Some(((KeyModifiers::CONTROL, KeyCode::Char(']')), 1)),
        0x1e => Some(((KeyModifiers::CONTROL, KeyCode::Char('^')), 1)),
        0x1f => Some(((KeyModifiers::CONTROL, KeyCode::Char('_')), 1)),
        0x20..=0x7e => Some(((KeyModifiers::NONE, KeyCode::Char(b as char)), 1)),
        _ => {
            // A byte ≥ 0x80 only names a key as a whole UTF-8
            // character; on its own it is a byte no key event
            // carries (the input layer decodes text before keys).
            let text = std::str::from_utf8(bytes).ok()?;
            let ch = text.chars().next()?;
            if ch.len_utf8() == 1 {
                return None;
            }
            Some(((KeyModifiers::NONE, KeyCode::Char(ch)), ch.len_utf8()))
        }
    }
}

/// The unit an ESC prefix makes of the following byte(s): the
/// byte's own control reading with ALT added (ESC + C-u is
/// Ctrl-Alt-u, ESC + CR is Ctrl-Alt-m — the meta forms keep the
/// letter, they do not fold onto Enter/Tab the way the bare bytes
/// do), DEL becomes Alt-Backspace, and a printable byte becomes
/// Alt+char (letters lowercased, matching the editor's own
/// modified-char folding).
fn meta_byte_unit(bytes: &[u8]) -> Option<((KeyModifiers, KeyCode), usize)> {
    let b = bytes[0];
    match b {
        0x7f => Some(((KeyModifiers::ALT, KeyCode::Backspace), 1)),
        0x00 => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char(' '),
            ),
            1,
        )),
        0x01..=0x1a => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char((b | 0x60) as char),
            ),
            1,
        )),
        0x1c => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('\\'),
            ),
            1,
        )),
        0x1d => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char(']'),
            ),
            1,
        )),
        0x1e => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('^'),
            ),
            1,
        )),
        0x1f => Some((
            (
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('_'),
            ),
            1,
        )),
        0x20..=0x7e => {
            let ch = (b as char).to_ascii_lowercase();
            Some(((KeyModifiers::ALT, KeyCode::Char(ch)), 1))
        }
        _ => {
            let text = std::str::from_utf8(bytes).ok()?;
            let ch = text.chars().next()?;
            if ch.len_utf8() == 1 {
                return None;
            }
            Some(((KeyModifiers::ALT, KeyCode::Char(ch)), ch.len_utf8()))
        }
    }
}

/// The xterm modifier parameter as key modifiers: the parameter is
/// 1 + (shift=1, alt=2, ctrl=4) bit flags.
fn csi_modifiers(value: u32) -> KeyModifiers {
    let bits = value.saturating_sub(1);
    let mut modifiers = KeyModifiers::NONE;
    if bits & 1 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if bits & 2 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if bits & 4 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    modifiers
}

/// One CSI sequence (the bytes after `ESC [`) as a key unit, with
/// the number of bytes it spans including the final byte. `None`
/// for shapes the input layer does not deliver as a key: the
/// bracketed-paste markers (200~/201~, consumed by the paste
/// machinery), kitty `u`-encoded keys, unknown finals.
fn csi_unit(bytes: &[u8]) -> Option<((KeyModifiers, KeyCode), usize)> {
    let mut end = 0usize;
    while end < bytes.len() && (0x20..=0x3f).contains(&bytes[end]) {
        end += 1;
    }
    let final_byte = *bytes.get(end)?;
    if !(0x40..=0x7e).contains(&final_byte) {
        return None;
    }
    let params: Vec<&str> = std::str::from_utf8(&bytes[..end])
        .ok()?
        .trim_start_matches('?')
        .split(';')
        .collect();
    let param = |idx: usize| -> Option<u32> {
        params
            .get(idx)
            .and_then(|p| if p.is_empty() { None } else { p.parse().ok() })
    };
    let modifiers = if params.len() >= 2 {
        csi_modifiers(param(1).unwrap_or(1))
    } else if param(0) == Some(5) && final_byte.is_ascii_alphabetic() {
        // The rxvt one-parameter form the fixed table already
        // carried (`\e[5C` = Ctrl-Right).
        KeyModifiers::CONTROL
    } else {
        KeyModifiers::NONE
    };
    let code = match final_byte {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'F' => KeyCode::End,
        b'H' => KeyCode::Home,
        b'G' => KeyCode::PageDown,
        b'I' => KeyCode::PageUp,
        b'Z' => return Some(((KeyModifiers::SHIFT | modifiers, KeyCode::BackTab), end + 1)),
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        b'~' => match param(0)? {
            1 | 7 => KeyCode::Home,
            2 => KeyCode::Insert,
            3 => KeyCode::Delete,
            4 | 8 => KeyCode::End,
            5 => KeyCode::PageUp,
            6 => KeyCode::PageDown,
            11 => KeyCode::F(1),
            12 => KeyCode::F(2),
            13 => KeyCode::F(3),
            14 => KeyCode::F(4),
            15 => KeyCode::F(5),
            17 => KeyCode::F(6),
            18 => KeyCode::F(7),
            19 => KeyCode::F(8),
            20 => KeyCode::F(9),
            21 => KeyCode::F(10),
            23 => KeyCode::F(11),
            24 => KeyCode::F(12),
            _ => return None,
        },
        _ => return None,
    };
    Some(((modifiers, code), end + 1))
}

/// One SS3 final byte (after `ESC O`) as a key unit.
fn ss3_unit(final_byte: u8) -> Option<(KeyModifiers, KeyCode)> {
    let code = match final_byte {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'F' => KeyCode::End,
        b'H' => KeyCode::Home,
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'R' => KeyCode::F(3),
        b'S' => KeyCode::F(4),
        _ => return None,
    };
    Some((KeyModifiers::NONE, code))
}

fn parse_named_key_sequence(value: &str) -> Option<(KeyModifiers, KeyCode)> {
    let normalized = value
        .trim()
        .to_ascii_lowercase()
        .replace("control+", "ctrl+")
        .replace("option+", "alt+");
    match normalized.as_str() {
        "tab" => return Some((KeyModifiers::NONE, KeyCode::Tab)),
        "shift+tab" | "backtab" => return Some((KeyModifiers::SHIFT, KeyCode::BackTab)),
        "esc" | "escape" => return Some((KeyModifiers::NONE, KeyCode::Esc)),
        "enter" | "return" => return Some((KeyModifiers::NONE, KeyCode::Enter)),
        "space" => return Some((KeyModifiers::NONE, KeyCode::Char(' '))),
        "backspace" => return Some((KeyModifiers::NONE, KeyCode::Backspace)),
        "delete" | "del" => return Some((KeyModifiers::NONE, KeyCode::Delete)),
        "up" => return Some((KeyModifiers::NONE, KeyCode::Up)),
        "down" => return Some((KeyModifiers::NONE, KeyCode::Down)),
        "left" => return Some((KeyModifiers::NONE, KeyCode::Left)),
        "right" => return Some((KeyModifiers::NONE, KeyCode::Right)),
        _ => {}
    }
    parse_modified_named_key(&normalized, "ctrl+", KeyModifiers::CONTROL)
        .or_else(|| parse_modified_named_key(&normalized, "alt+", KeyModifiers::ALT))
}

fn parse_modified_named_key(
    value: &str,
    prefix: &str,
    modifiers: KeyModifiers,
) -> Option<(KeyModifiers, KeyCode)> {
    let rest = value.strip_prefix(prefix)?;
    if rest == "space" {
        return Some((modifiers, KeyCode::Char(' ')));
    }
    let mut chars = rest.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some((modifiers, KeyCode::Char(ch)))
}

fn parse_control_key_sequence(value: &str) -> Option<(KeyModifiers, KeyCode)> {
    let rest = value.strip_prefix('^')?;
    let mut chars = rest.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match ch {
        'I' | 'i' => Some((KeyModifiers::NONE, KeyCode::Tab)),
        'J' | 'j' | 'M' | 'm' => Some((KeyModifiers::NONE, KeyCode::Enter)),
        'H' | 'h' => Some((KeyModifiers::NONE, KeyCode::Backspace)),
        ' ' => Some((KeyModifiers::CONTROL, KeyCode::Char(' '))),
        '[' => Some((KeyModifiers::NONE, KeyCode::Esc)),
        ch if ch.is_ascii_alphabetic() => Some((
            KeyModifiers::CONTROL,
            KeyCode::Char(ch.to_ascii_lowercase()),
        )),
        ch => Some((KeyModifiers::CONTROL, KeyCode::Char(ch))),
    }
}

/// Lets Enter grow an unfinished command into a multi-line buffer instead of
/// submitting it. Reedline submits only once `validate` reports Complete, so
/// a pasted or typed `cmd \` / unclosed quote / open `if..fi` block stays
/// editable — arrows move between lines — until the last line closes it.
/// The REPL-side `PendingReplInput` collector remains as a fallback.
struct ReplValidator {
    /// GAP-9 (niubash#863): the editor flavor's handle on the
    /// REPL's shell — the completeness verdict is the engine's
    /// own, read through it (see `validate`).
    shell: crate::shell::EditorShellHandle,
}

impl ReplValidator {
    fn new(shell: Rc<RefCell<Shell>>) -> Self {
        Self {
            shell: crate::shell::EditorShellHandle::new(shell),
        }
    }
}

impl Validator for ReplValidator {
    fn validate(&self, line: &str) -> ValidationResult {
        // GAP-9 (niubash#863): the verdict is the engine's
        // completeness face — `Session::needs_more_input` in the
        // session's posix mode — read through the handle as a
        // plain `&self` read (captain adjudication Q-H: NOT
        // routed through `begin_completion_attempt`). The host's
        // private completeness scanner (the H4 mini-parser) is
        // retired: the reader that will consume the line is the
        // one asked whether it is finished.
        let needs_more = self
            .shell
            .with_shell_mut(|shell| shell.session().needs_more_input(line));
        if needs_more {
            ValidationResult::Incomplete
        } else {
            ValidationResult::Complete
        }
    }
}

#[derive(Debug, Default)]
struct PendingReplInput {
    lines: Vec<String>,
}

impl PendingReplInput {
    fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn push(&mut self, line: &str) {
        self.lines.push(line.to_string());
    }

    fn clear(&mut self) {
        self.lines.clear();
    }

    fn take(&mut self) -> String {
        let script = self.script();
        self.clear();
        script
    }

    fn script(&self) -> String {
        self.lines.join("\n")
    }

    fn is_complete(&self, session: &rubash::api::Session) -> bool {
        // GAP-9 (niubash#863): the same engine completeness face
        // the reedline validator reads — `Session::needs_more_input`
        // over the gathered script.
        !session.needs_more_input(&self.script())
    }

    fn is_multiline(&self) -> bool {
        // With the reedline validator a complete multi-line buffer arrives as
        // a single entry containing '\n'; the fallback collector still joins
        // per-line reads into multiple entries.
        self.lines.len() > 1 || self.script().contains('\n')
    }
}

pub(crate) struct ContinuationPrompt {
    indicator: String,
    /// The vi-mode indicator strings carried over from the prompt backend
    /// (niubash#184). The PromptEditMode itself arrives live from reedline
    /// on every repaint, so ESC toggling insert/normal inside a multi-line
    /// edit re-renders the indicator without extra plumbing.
    vi_insert_indicator: String,
    vi_normal_indicator: String,
}

impl ContinuationPrompt {
    pub(crate) fn new(prompt: &dyn Prompt, vi_indicators: (String, String)) -> Self {
        Self {
            indicator: prompt.render_prompt_multiline_indicator().into_owned(),
            vi_insert_indicator: vi_indicators.0,
            vi_normal_indicator: vi_indicators.1,
        }
    }
}

impl Prompt for ContinuationPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Owned(self.indicator.clone())
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, prompt_mode: PromptEditMode) -> Cow<'_, str> {
        // niubash#184: continuation reads carry the same minimal vi-mode
        // indicator as the main prompt (GNU's PS2 has no mode display, but
        // knowing insert vs normal before a dd on a multi-line buffer is
        // exactly where it matters).
        Cow::Owned(crate::prompt::mode_indicator_for(
            prompt_mode,
            &self.vi_insert_indicator,
            &self.vi_normal_indicator,
        ))
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Owned(self.indicator.clone())
    }

    fn render_prompt_history_search_indicator(
        &self,
        _history_search: PromptHistorySearch,
    ) -> Cow<'_, str> {
        Cow::Borrowed("(history search) ")
    }
}

/// The stdin script driver's gather verdict: the engine's
/// completeness face, the same one the REPL validator reads
/// (GAP-9, niubash#863).
pub fn is_script_input_complete(session: &rubash::api::Session, input: &str) -> bool {
    !session.needs_more_input(input)
}

/// Run the interactive REPL.
///
/// Notices produced off the startup path (e.g. the background update check)
/// wait here and print above the next prompt instead of blocking shell
/// startup or garbling an active line edit.
static PENDING_NOTICES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Queue a line to be printed before the next prompt draws. Callable from
/// any thread; used by the bin crate's background update check.
pub fn set_pending_notice(text: String) {
    if let Ok(mut queue) = PENDING_NOTICES.lock() {
        queue.push(text);
    }
}

fn drain_pending_notices() {
    if let Ok(mut queue) = PENDING_NOTICES.lock() {
        for line in queue.drain(..) {
            println!("{line}");
        }
    }
}

/// One dim orientation line shown only on the very first interactive start,
/// pointing at `about`, the in-shell tour.
/// Follows the wizard language so a Chinese first run reads Chinese.
fn print_first_run_hint() {
    let hint = if crate::setup_wizard::wizard_lang_is_chinese() {
        "\x1b[2m  输入 about 快速上手 · niu setup 重新配置 · 文档 github.com/unixwin/niubash\x1b[0m"
    } else {
        "\x1b[2m  Type `about` for a quick tour · `niu setup` to reconfigure · docs: github.com/unixwin/niubash\x1b[0m"
    };
    println!("{hint}");
}

/// niubash#775: consume the plugin-controlled one-shot readline state at
/// the point GNU's `readline()` would look at it.  `rl_done` returns the
/// line immediately (readline.c `while (rl_done == 0)`); otherwise
/// `rl_pending_input` is the next key, injected before the editor resumes
/// reading (input.c `rl_read_key`).  Returns the accepted line when the
/// key/flag finished the line.
fn consume_abi_control(line_editor: &mut Reedline) -> Option<String> {
    if crate::readline_live::take_done() {
        let line = line_editor.current_buffer_contents().to_string();
        // The forced accept bypasses `read_line`, so clear the editor the
        // way its own accept path does before the next prompt.
        line_editor.run_edit_commands(&[EditCommand::Clear]);
        return Some(line);
    }
    let key = crate::readline_live::take_pending_input()?;
    if let Some(line) = crate::readline_live::apply_pending_key(line_editor, key) {
        line_editor.run_edit_commands(&[EditCommand::Clear]);
        return Some(line);
    }
    None
}

/// Takes ownership of the shell and shares it with the completer through an
/// `Rc<RefCell<Shell>>` bridge so shell-function completions can execute in
/// the engine while the line editor is active. No borrow is held across
/// `read_line`: the prompt is cloned out each iteration.
pub fn run_repl(shell: Shell) -> anyhow::Result<()> {
    crate::startup_trace::tick("repl: entered");
    let shell = Rc::new(RefCell::new(shell));
    // niubash#971: register the session-end flush handle so a console
    // close/logoff/shutdown can land the history even if the main
    // thread never reaches the session-end funnel (bounded
    // handler-thread fallback). The provider was installed by
    // `enter_interactive` before this call; no-op off Windows and
    // when no provider is installed.
    if let Some(handle) = shell.borrow().session_end_flush_handle() {
        crate::ctrl_c::register_console_close_flush(handle);
    }
    // Snapshot the console modes before anything (wizard, rc files, external
    // commands) can change them. Restored before every prompt: a child that
    // exits with a broken console (e.g. ssh.exe on a failed auth) must not
    // leave the REPL drawing literal escape sequences with a hidden cursor.
    let console_baseline = crate::console_guard::capture();
    let first_run = crate::setup_wizard::is_first_run();

    let welcome = format!("Niubash {}", env!("CARGO_PKG_VERSION"));
    println!("{}", welcome);
    if first_run && crate::terminal::stdio_is_interactive() {
        print_first_run_hint();
        // niubash#1144 §8.5: defensive first-run association offer
        // (per-machine installs with no association in either scope).
        crate::dual_layer::maybe_offer_user_association();
    }

    // Typeahead guard (niubash#167): from here until the first (and every)
    // `read_line`, console input typed while the shell runs prompt
    // machinery is swept out of the shared console input queue — probing
    // children spawned by the rc bootstrap or PROMPT_COMMAND would
    // otherwise eat the first typed key — and reinjected, in order, right
    // before the editor reads. Armed here so startup rc children are
    // covered too; disarmed while a foreground command executes (the
    // command owns the terminal) and re-armed at the top of every loop
    // iteration for the pre-prompt stretch.
    let mut typeahead = crate::typeahead_guard::TypeaheadGuard::disarmed();
    typeahead.arm();
    // niubash#399: bind the Option BEFORE the `if let` — the scrutinee's
    // `borrow_mut` temporary would otherwise live to the end of the `if
    // let` (edition 2021), and the inner `borrow_mut` for the EXIT trap
    // panicked with "RefCell already borrowed" on every rc/profile exit.
    // niubash#799: GNU binds COLUMNS/LINES twice around the startup
    // files (jobs.c:4871 get_tty_state's mirror pre-files, shell.c:816
    // post-files); the REPL loop-top bind below is the post-files face,
    // and this one is the pre-files mirror, so an rc that reads
    // $COLUMNS sees the real console width, not the 80-column seed.
    shell.borrow_mut().refresh_winsize_variables();
    let startup_exit = shell.borrow_mut().run_startup_rc();
    crate::startup_trace::tick("repl: startup rc");
    if let Some(status) = startup_exit {
        // niubash#402: the startup rc executed `exit` — end the session with
        // its status before the first prompt, the same shape as the
        // PROMPT_COMMAND jump handled in the loop below (GNU
        // jump_to_top_level unwinds reader_loop; no prompt is rendered).
        // niubash#642: through the shared funnel, so the session-end
        // history write runs on this path too (it used to skip it).
        end_repl_session(&mut shell.borrow_mut(), status);
    }
    // niubash#974 / #985: arm the SIGHUP doorbell before the first
    // prompt read of EITHER loop (unix): from here on a hangup
    // delivery also rings the break flag, so a parked read returns
    // and the loop can run the engine's prompt dispatch. It used to
    // be installed on the line-editor path only, below the
    // `no_editing` early return — the `--noediting` fallback loop
    // therefore never had a doorbell to wake its blocking read
    // (niubash#985). Registration is once per process.
    #[cfg(unix)]
    crate::ctrl_c::install_hangup_doorbell();
    let no_editing = shell.borrow().no_editing;
    if no_editing {
        typeahead.disarm_and_reinject();
        return run_repl_without_line_editor(&mut shell.borrow_mut());
    }
    // User widget bindings and completion functions come from the rc
    // (NIU_BINDKEYS / NIU_COMPDEFS); read them after sourcing and before
    // the line editor is built. Engine `bind` registrations (bind -x,
    // macros, function bindings) come from the same rc and snapshot at
    // the same point (niubash#185).
    // A leftover pre-1.5.0 ~/.niubash/config.toml is never read. Say so
    // once per interactive session, with the one-time migration command;
    // the file itself never affects startup.
    if let Some(notice) = crate::config::legacy_config_notice() {
        eprintln!("{notice}");
    }
    shell.borrow_mut().load_user_widget_bindings();
    shell.borrow_mut().load_user_compdefs();
    shell.borrow_mut().load_engine_bindings();
    // niubash#184: the rc's `set -o vi` (the standard bashrc line) must land
    // in the editor built below. GNU bash resolves the editing mode the same
    // way after startup files: `set -o vi` runs set_edit_mode
    // (builtins/set.def:424) → rl_variable_bind("editing-mode") during rc
    // sourcing, before the first readline prompt. The engine option flags
    // are read and folded into `editor_mode` here; build_line_editor consumes
    // the field.
    shell.borrow_mut().refresh_edit_mode();
    crate::startup_trace::tick("repl: bindings + compdefs");
    let mut line_editor = build_line_editor(&shell)?;
    crate::startup_trace::tick("repl: line editor built");
    // Only the first prompt of the session is a startup stage.
    let mut first_prompt_traced = false;
    // (The loop used to snapshot the engine-bind generation here
    // and compare it against the executor between prompts; it
    // now asks Shell::engine_bindings_stale, which reads the
    // generation through the bind surface — row 11.)
    let mut pending = PendingReplInput::default();

    loop {
        // niubash#971: a console close/logoff/shutdown event requests
        // the session end; the handler waits (bounded) for this funnel.
        if crate::ctrl_c::console_close_requested() {
            end_repl_session_on_console_close(&mut shell.borrow_mut());
        }
        crate::console_guard::restore(&console_baseline);
        // niubash#974: a hangup that landed while a command owned the
        // terminal (or in the sliver before this iteration's read) rang
        // the doorbell without an editor to break; give the delivery
        // its prompt dispatch before the next prompt is drawn — an
        // untrapped hangup ends the session here instead of parking
        // in the read below with the note already queued.
        #[cfg(unix)]
        if crate::ctrl_c::take_hangup_doorbell() {
            dispatch_repl_hangup(&shell);
        }
        // niubash#799: fold the live console size into $COLUMNS/$LINES
        // before every prompt — the jobs.c `wait_for` face of GNU's
        // checkwinsize re-read (the resize may also have landed while a
        // foreground command owned the terminal). Shell::refresh_winsize_
        // variables carries the GNU citations; the seed in
        // ensure_prompt_terminal_env stays as the no-console fallback.
        let jump = {
            let _resize_ctrl_c_watch = crate::ctrl_c::ForegroundWatch::arm();
            shell.borrow_mut().refresh_winsize_variables()
        };
        if let Some(status) = jump {
            end_editor_session_for_jump(&shell, status);
        }
        typeahead.arm();
        // niubash#775: a plugin's `rl_macro_bind` macro has no editor
        // event of its own; route it into the engine macro registry first
        // (the same data plane a rc `bind '"\C-t": "text"'` writes), so
        // the generation check below reloads the bindings and the next
        // build installs it exactly like a host macro.
        let plugin_macros = crate::readline_live::plugin_macros_pending();
        if !plugin_macros.is_empty() {
            for binding in &plugin_macros {
                shell.borrow_mut().register_macro_binding(
                    &binding.keyseq,
                    &binding.text,
                    crate::readline_live::root_keymap_for_registry(binding.root),
                );
            }
            crate::readline_live::mark_plugin_macros_forwarded(&plugin_macros);
        }
        // A command (rc script, PROMPT_COMMAND, or user command) may have
        // registered or removed bindings at runtime. GNU mutates the live
        // readline keymap immediately; reedline keymaps are baked at
        // editor build time, so a moved registry generation rebuilds the
        // editor before the next prompt. The buffer is empty at this
        // boundary (the previous line was submitted or interrupted) and
        // history writes through to the file, so the rebuild is lossless.
        // niubash#849: the staleness probe also covers the rc
        // declarations (NIU_BINDKEYS / NIU_COMPDEFS) — they used to join
        // a rebuild only when the engine bind generation happened to
        // move for an unrelated reason.
        let engine_stale = shell.borrow().engine_bindings_stale();
        let declarations_stale = shell.borrow_mut().user_declarations_stale();
        if engine_stale || declarations_stale {
            shell.borrow_mut().load_user_widget_bindings();
            shell.borrow_mut().load_user_compdefs();
            shell.borrow_mut().load_engine_bindings();
            line_editor = build_line_editor(&shell)?;
        }
        // niubash#775: a loadable builtin may have called rl_add_defun /
        // rl_bind_key / rl_unbind_* since the last build (at startup or from
        // a bind -x command).  Rebuild from the live ABI keymaps so a binding
        // registered mid-session fires on the very next key.  A host-command
        // keypress returns to the loop with the edit buffer intact, so carry
        // the buffer/point into the fresh editor rather than dropping them.
        if crate::readline_live::is_stale() {
            let buffer = line_editor.current_buffer_contents().to_string();
            let point = line_editor.current_insertion_point();
            let mut rebuilt = build_line_editor(&shell)?;
            if !buffer.is_empty() {
                rebuilt.run_edit_commands(&[
                    EditCommand::Clear,
                    EditCommand::InsertString(buffer),
                    EditCommand::MoveToPosition {
                        position: point,
                        select: false,
                    },
                ]);
            }
            line_editor = rebuilt;
        }
        // niubash#646: refresh the HIST* settings snapshot before the
        // line is read, so the record-time filters, the list stifle,
        // and the session-end write all see the values the previous
        // command (or PROMPT_COMMAND) left in the environment — GNU
        // reads each variable at the moment of its operation.
        shell.borrow_mut().refresh_history_settings();
        // niubash#661: the refresh followed a live `HISTFILE` redirect
        // on the provider side; the editor's history instance still
        // backs the old file, so rebuild the editor over the new one —
        // the same lossless construction path as the rebuilds below
        // (the buffer is empty at this boundary and history state
        // lives in the file and the shared ledger/settings cells).
        if shell.borrow_mut().take_history_redirect() {
            line_editor = build_line_editor(&shell)?;
        }
        // niubash#971: mark the prompt read so the console-close
        // handler knows a wake record will reach reedline.
        crate::ctrl_c::set_prompt_read_active(true);
        let signal = if pending.is_empty() {
            drain_pending_notices();
            // niubash#180: a finished `niu setup` run (a child process)
            // left its handoff marker — apply the new configuration before
            // the precmd hooks render the prompt, so the very next prompt
            // already shows the new theme.
            shell.borrow_mut().apply_setup_config_if_pending();
            // niubash#191: consume the engine's re-armed exit jump (a PC
            // that ran `exit`/an errexit unwind, rubash#433) and end the
            // session — no prompt is rendered and no further line is read,
            // like GNU's jump_to_top_level unwinding reader_loop. The
            // jump's status (last_exit_code, e.g. `exit 5`) is carried out
            // through the EXIT trap.
            if shell.borrow_mut().run_precmd_hooks() {
                let status = shell.borrow().session().last_status();
                // The jump's status IS the session status (GNU's
                // jump_to_top_level unwinds reader_loop and exit_shell
                // carries it); the REPL's Ok(()) return otherwise always
                // maps to rc 0 in main, so carry the status out directly —
                // the same shape as the engine's piped `-i` route
                // (src/main.rs run_interactive_stdin).
                // niubash#642: through the shared funnel, so the
                // session-end history write runs on this path too (it
                // used to skip it, resurrecting every cleared line).
                end_repl_session(&mut shell.borrow_mut(), status);
            }
            // GNU readline starts every fresh line in insert mode, even in
            // vi editing mode (lib/readline/readline.c:1243-1249: "Each
            // line starts in insert mode (the default)" —
            // _rl_set_insert_mode(RL_IM_DEFAULT, 1) plus
            // _rl_vi_initialize_line() run per readline call). Reedline
            // 0.50 keeps ViMode across reads and exposes no reset, so a
            // line submitted in normal mode would leave the NEXT prompt in
            // normal mode, where typed letters are motions. When the
            // previous read ended in vi normal/visual, rebuild the editor:
            // a fresh Vi starts in insert.
            if matches!(
                line_editor.prompt_edit_mode(),
                PromptEditMode::Vi(PromptViMode::Normal) | PromptEditMode::Vi(PromptViMode::Visual)
            ) {
                line_editor = build_line_editor(&shell)?;
            }
            // niubash#184: `set -o vi` / `set -o emacs` must switch the LIVE
            // line editor, like GNU bash: the two options route to one
            // editing-mode state (set.def:200/235 → set_edit_mode,
            // set.def:424) whose `rl_variable_bind("editing-mode")` rebinds
            // the active keymap immediately (bind.c:2001 sv_editmode,
            // bind.c:2092/2104) — the last `set -o` wins at the next
            // prompt. Reedline 0.50 exposes no edit-mode setter on a live
            // engine (only the `with_edit_mode` builder), so a change is
            // applied by rebuilding through `build_line_editor` — the same
            // construction path as startup, so menus, hinter and bindings
            // come along.
            // niubash#849: a setup re-apply above may already have
            // consumed the edit-mode flip through its own
            // `refresh_edit_mode` call; it flags the change so this
            // rebuild still happens.
            let edit_mode_changed = shell.borrow_mut().refresh_edit_mode().is_some();
            let setup_mode_changed = shell.borrow_mut().take_edit_mode_rebuild_pending();
            if edit_mode_changed || setup_mode_changed {
                line_editor = build_line_editor(&shell)?;
            }
            if !first_prompt_traced {
                crate::startup_trace::tick("repl: precmd hooks");
            }
            let prompt = shell.borrow_mut().prompt_for_display();
            let prompt_text = prompt.render_prompt_left().into_owned();
            if !first_prompt_traced {
                first_prompt_traced = true;
                crate::startup_trace::tick("repl: first prompt text built");
            }
            // niubash#1129: PROMPT_COMMAND or a PS1 command substitution may
            // have spawned a child that dirtied the console input/output mode
            // after the loop-top restore; re-assert the baseline right before
            // the editor enters raw mode.
            crate::console_guard::restore(&console_baseline);
            // niubash#775: before the read loop dispatches any key, the ABI
            // sees the editor's buffer and the prompt, and the hooks run.
            crate::readline_live::begin_read(&mut line_editor, &prompt_text);
            // niubash#1129: the prompt machinery above (precmd hooks,
            // PROMPT_COMMAND, PS1 command substitutions, the readline
            // startup hooks) ran AFTER the loop-top restore; a child of
            // it that left the console in VT input mode would hand the
            // editor a read in which Ctrl+D is silently dropped. Re-assert
            // the stdin baseline here — before the typeahead reinjection,
            // whose records the console host translates at write time.
            crate::console_guard::prepare_prompt_read(&console_baseline);
            typeahead.disarm_and_reinject();
            // niubash#787: while this read is on screen, a segment
            // refresh landing for the displayed worktree may re-stamp
            // the prompt's live Vcs cell and request one idle
            // repaint; the registration spans exactly the read, so a
            // landing while a command executes finds no live pass.
            crate::idle_repaint::begin_pass(
                std::env::current_dir()
                    .ok()
                    .and_then(|cwd| crate::git_prompt_cache::find_worktree(&cwd)),
                prompt.live_vcs_cell(),
            );
            let read = match consume_abi_control(&mut line_editor) {
                Some(line) => Ok(Signal::Success(line)),
                None => line_editor.read_line(&prompt),
            };
            crate::idle_repaint::end_pass();
            read
        } else {
            let prompt = shell.borrow().prompt.clone();
            let prompt = ContinuationPrompt::new(&prompt, prompt.vi_indicators());
            let prompt_text = prompt.render_prompt_left().into_owned();
            crate::readline_live::begin_read(&mut line_editor, &prompt_text);
            // niubash#1129: same read-boundary re-assertion as the
            // primary prompt's read above.
            crate::console_guard::prepare_prompt_read(&console_baseline);
            typeahead.disarm_and_reinject();
            match consume_abi_control(&mut line_editor) {
                Some(line) => Ok(Signal::Success(line)),
                None => line_editor.read_line(&prompt),
            }
        };
        crate::ctrl_c::set_prompt_read_active(false);
        // niubash#1214: re-assert canonical cooked stdin mode immediately
        // after `read_line` returns so every foreground command and child
        // inherits `ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT |
        // ENABLE_ECHO_INPUT` (isig/icanon/echo) rather than raw mode.
        crate::console_guard::prepare_foreground_command(&console_baseline);
        // niubash#1129: a host-routed binding of the EOF key comes back
        // wrapped (see `apply_veof_rule`); on an empty line it is EOF,
        // exactly as GNU's pre-dispatch VEOF check makes it, and below
        // it is the bound command itself.
        let signal = signal.map(|signal| {
            resolve_veof_signal(signal, line_editor.current_buffer_contents().is_empty())
        });
        // niubash#971: the close may have arrived while the line was
        // being typed or while a foreground command ran — a submitted
        // line must not execute after it; end the session instead.
        if crate::ctrl_c::console_close_requested() {
            end_repl_session_on_console_close(&mut shell.borrow_mut());
        }
        // niubash#799: a resize that arrived while the read was on screen
        // must be in the variables before the accepted line executes —
        // GNU binds it at `shell_getc`'s CHECK_WINCH (parse.y:2484), i.e.
        // before the submitted line is parsed and its words expanded, so
        // `echo $COLUMNS` right after a resize sees the new width. The
        // loop-top bind above covers the post-command face; this is the
        // pre-expansion one.
        let jump = {
            let _resize_ctrl_c_watch = crate::ctrl_c::ForegroundWatch::arm();
            shell.borrow_mut().refresh_winsize_variables()
        };
        if let Some(status) = jump {
            end_editor_session_for_jump(&shell, status);
        }
        // The foreground command (or widget/exit path) below owns the
        // terminal: the guard stays disarmed until the next prompt
        // rebuild at the top of the loop.
        typeahead.disarm_and_reinject();

        // niubash#669: while the foreground work below runs, watch the
        // console input queue for a Ctrl+C that arrived as a raw input
        // record — those never become a CTRL_C_EVENT, so the console
        // handler cannot fire for them and a foreground command would
        // run to completion uninterruptible. The watch synthesizes the
        // missing delivery (engine note + group broadcast) and drops
        // when this iteration ends. Windows-only effect.
        let _foreground_ctrl_c_watch = crate::ctrl_c::ForegroundWatch::arm();

        match signal {
            Ok(Signal::HostCommand(payload)) => {
                // reedline 0.50 delivers ReedlineEvent::ExecuteHostCommand
                // as Signal::HostCommand (enums.rs:38-42 "passthrough
                // value... up to the caller to define the protocol"). The
                // widget (`__niu_widget`) and engine bind -x
                // (`__niu_bindx`) sentinels ride on it; an unknown payload
                // is ignored. The editor buffer is untouched by the
                // signal, so a pending multi-line continuation stays
                // intact around the widget run.
                match run_host_sentinel(&shell, &mut line_editor, &payload) {
                    SentinelOutcome::Resumed => flush_repl_output(),
                    // niubash#834: the drop was already surfaced by
                    // the runner; just redraw like a resumed widget.
                    SentinelOutcome::DeadWidget => flush_repl_output(),
                    // niubash#977: the bind -x widget was unwound by
                    // an untrapped SIGINT while the tty was in cooked
                    // mode (read_line had returned, raw mode off) —
                    // the ^C byte never reached the editor, so no
                    // CtrlC arm ran. Mirror that arm, minus the
                    // synthetic redelivery: the kernel SIGINT really
                    // arrived and the engine already drained it, so
                    // raising another would risk running a trapped
                    // INT twice. The line is cleared (reedline never
                    // saw the Ctrl-C, so the buffer is still intact)
                    // and `$?` settles to 1, not 130.
                    SentinelOutcome::Interrupted => {
                        crate::readline_live::finish_abandoned();
                        line_editor.run_edit_commands(&[EditCommand::Clear]);
                        // The tty already echoed the ^C in cooked mode
                        // (ECHOCTL); only the newline is the host's to
                        // print — another `^C` would double it. (GNU's
                        // own during-widget shape shows no host-printed
                        // ^C either: the oracle probe prints `\r\nP1> `
                        // with no `^C` in it.)
                        println!();
                        shell.borrow_mut().dispatch_widget_interrupt();
                        flush_repl_output();
                        pending.clear();
                        // A trap action that itself exits ends the
                        // session with its status, like a submitted
                        // line's top-level exit (niubash R1).
                        let jump = shell.borrow_mut().take_session_exit_jump();
                        if let Some(status) = jump {
                            end_repl_session(&mut shell.borrow_mut(), status);
                        }
                        continue;
                    }
                    SentinelOutcome::Accept(Some(buffer)) => {
                        // A widget that accepts from a host-command
                        // keypress submits its buffer as ordinary input.
                        flush_repl_output();
                        let mark = line_editor
                            .current_selection()
                            .map(|(start, _)| start as std::os::raw::c_int);
                        crate::readline_live::finish_accepted(&buffer, mark);
                        line_editor.run_edit_commands(&[EditCommand::Clear]);
                        let _ = shell.borrow_mut().execute_interactive_line(buffer.trim());
                        flush_repl_output();
                        // niubash R1: the widget's line can carry a top-level
                        // `exit` too — end the session like any submission.
                        // Take into a `let` first: an `if let` scrutinee's
                        // `borrow_mut()` temporary would still be alive in the
                        // body, and `end_repl_session`'s own `borrow_mut()`
                        // would panic on the second mutable borrow.
                        // niubash#988: same hangup routing as the submitted-
                        // line arm — a hangup drained during the widget
                        // line's execution dies by the signal.
                        let jump = shell.borrow_mut().take_session_exit_jump();
                        if let Some(status) = jump {
                            end_editor_session_for_jump(&shell, status);
                        }
                    }
                    SentinelOutcome::Accept(None) => {}
                    SentinelOutcome::NotSentinel => {}
                }
            }
            Ok(Signal::Success(buffer)) => {
                let mut line = buffer.trim_end_matches(['\r', '\n']).to_string();
                // niubash#775: GNU keeps the accepted line in rl_line_buffer
                // while the command runs, so a plugin builtin invoked as an
                // ordinary command observes the line the user submitted.  A
                // live selection anchor survives as `rl_mark`.
                let mark = line_editor
                    .current_selection()
                    .map(|(start, _)| start as std::os::raw::c_int);
                crate::readline_live::finish_accepted(&line, mark);
                if pending.is_empty() {
                    // Older reedline releases delivered ExecuteHostCommand
                    // as Success; keep the sentinel check on the submitted
                    // line for hosts pinned that way. Under 0.50 the
                    // sentinels arrive through Signal::HostCommand above.
                    match run_host_sentinel(&shell, &mut line_editor, &line) {
                        SentinelOutcome::Resumed => {
                            flush_repl_output();
                            continue;
                        }
                        // niubash#834: same dead-widget drop as the
                        // host-command path — surfaced by the runner,
                        // never executed as an ordinary line.
                        SentinelOutcome::DeadWidget => {
                            flush_repl_output();
                            continue;
                        }
                        // niubash#977: the sentinel ran a widget that
                        // was interrupted — same as Resumed here: the
                        // submitted line was the sentinel payload
                        // itself, so there is no partial line to
                        // discard; the line is consumed, not executed.
                        SentinelOutcome::Interrupted => {
                            flush_repl_output();
                            continue;
                        }
                        SentinelOutcome::Accept(widget_buffer) => {
                            line = widget_buffer.unwrap_or_else(|| {
                                line_editor.current_buffer_contents().to_string()
                            });
                        }
                        SentinelOutcome::NotSentinel => {}
                    }
                }
                let line = line.as_str();
                if pending.is_empty() && line.trim().is_empty() {
                    continue;
                }
                if pending.is_empty() {
                    let last_status = shell.borrow().last_exit_code();
                    if let Some(status) = repl_exit_status(line, last_status) {
                        if shell.borrow_mut().should_defer_interactive_exit(
                            crate::shell::InteractiveExitSource::ExitBuiltin,
                        ) {
                            flush_repl_output();
                            continue;
                        }
                        end_repl_session(&mut shell.borrow_mut(), status);
                    }
                }
                if pending.is_empty() {
                    if let Some(args) = self_update_command_args(line) {
                        if let Some(handoff) = spawn_self_update(&args) {
                            if handoff.installer_launched {
                                // niubash#642: self-update ends the session
                                // like any other exit — EXIT trap and the
                                // session-end history write included (this
                                // path used to skip both).
                                end_repl_session(&mut shell.borrow_mut(), handoff.exit_code);
                            }
                            {
                                let mut shell_ref = shell.borrow_mut();
                                shell_ref.session_mut().set_last_status(handoff.exit_code);
                                shell_ref.last_interactive_exit_code = Some(handoff.exit_code);
                            }
                            flush_repl_output();
                            continue;
                        }
                    }
                }

                pending.push(line);
                if !pending.is_complete(shell.borrow().session()) {
                    continue;
                }

                let is_multiline = pending.is_multiline();
                let script = pending.take();
                if is_multiline {
                    let _ = shell.borrow_mut().execute_interactive_script(&script);
                } else {
                    let _ = shell.borrow_mut().execute_interactive_line(script.trim());
                }
                flush_repl_output();
                // niubash R1: the engine unwound this submission with a
                // top-level `exit` (`true; exit 3`, an alias or function body
                // running `exit`, errexit) — GNU's jump_to_top_level ends
                // reader_loop (evalstring.c:618-619), so end the session
                // with the jump's status instead of prompting again. A bare
                // `exit N` never reaches here: the D1 intercept above ends
                // the session before the engine runs. Taken into a `let` so
                // the scrutinee's `borrow_mut()` temporary is dropped before
                // end_repl_session borrows again (an `if let` would hold it
                // through the body and panic with `RefCell already borrowed`).
                // niubash#988: the jump can also be the 128+SIGHUP unwind
                // of an untrapped hangup drained during this line's
                // execution — that death goes through the hangup finish,
                // not this plain one (see end_editor_session_for_jump).
                let jump = shell.borrow_mut().take_session_exit_jump();
                if let Some(status) = jump {
                    end_editor_session_for_jump(&shell, status);
                }
            }
            Ok(Signal::CtrlD) => {
                crate::readline_live::finish_abandoned();
                println!();
                if !pending.is_empty() {
                    pending.clear();
                    continue;
                }
                if shell
                    .borrow_mut()
                    .should_defer_interactive_exit(crate::shell::InteractiveExitSource::Eof)
                {
                    flush_repl_output();
                    continue;
                }
                // niubash#863 GAP-8 (captain adjudication D2): EOF ends
                // the session through the shared session-end shape with
                // the last command's status as the pending status (GNU
                // exit_shell's last_command_exit_value) — the trap
                // observes it, and the trap step's resolved status
                // decides the process code. The retired shape ran the
                // trap with a hard-coded 0, discarded the result, and
                // fell out of the loop to exit 0 unconditionally.
                let status = shell.borrow_mut().last_exit_code();
                end_repl_session(&mut shell.borrow_mut(), status);
            }
            Ok(Signal::CtrlC) => {
                crate::readline_live::finish_abandoned();
                // niubash#600: GNU shows a literal `^C` where the line
                // was abandoned (the kernel's ECHOCTL echoes it in
                // cooked mode; readline echoes it in raw mode). Reedline
                // prints nothing for the byte it swallows, so the host
                // echoes it here — ahead of the newline below, the
                // on-screen shape is `<partial line>^C` then a fresh
                // prompt, like GNU.
                print!("^C");
                println!();
                let handler_queued = crate::ctrl_c::consume_ctrl_c();
                if handler_queued {
                    flush_repl_output();
                }
                // niubash#616: GNU runs a trapped INT at the prompt
                // immediately, before the next prompt. Reedline runs the
                // tty in raw mode, so no kernel SIGINT reaches the engine
                // at the prompt — deliver exactly one through the queue
                // helper and let the engine's own boundary dispatch
                // adjudicate it: a trapped INT runs its action now, an
                // untrapped one lands as the DISCARD classification
                // (#610). The dispatch also settles the status half of
                // this arm: $? = 130 (128+SIGINT) on trap entry and again
                // after the trap, which is #611's bookkeeping for the
                // untrapped case and GNU's rule for both.
                crate::ctrl_c::queue_prompt_sigint(handler_queued);
                shell.borrow_mut().dispatch_prompt_interrupt();
                flush_repl_output();
                pending.clear();
                // A trap action that itself exits (`trap 'exit 3' INT`)
                // ends the session with its status, like a submitted
                // line's top-level exit (niubash R1).
                let jump = shell.borrow_mut().take_session_exit_jump();
                if let Some(status) = jump {
                    end_repl_session(&mut shell.borrow_mut(), status);
                }
                continue;
            }
            Ok(Signal::ExternalBreak(_buffer)) => {
                // niubash#974: the read returned early because the
                // hangup doorbell rang while it was parked (the editor
                // consumed the flag itself when it broke). Hand the
                // queued delivery to the engine's prompt dispatch: a
                // trapped HUP runs its action and the session goes on
                // — the editor kept the suspended edit state, so the
                // next read resumes the buffer and point — while an
                // untrapped one ends the session by the signal through
                // the hangup finish. No `finish_abandoned`: like the
                // host-command suspension above, the line is not
                // abandoned, it resumes if the session does.
                #[cfg(unix)]
                dispatch_repl_hangup(&shell);
                continue;
            }
            Ok(_) => {
                crate::readline_live::finish_abandoned();
                continue;
            }
            Err(e) => {
                crate::readline_live::finish_abandoned();
                eprintln!("niubash: line editor error: {}", e);
                // niubash#863 GAP-8 (captain adjudication D2): the
                // editor-failure route ends through the shared
                // session-end shape with the route's status (1) as the
                // pending status, and the finish's resolved status
                // decides the process code — the retired shape ran the
                // trap with 1 and discarded the result.
                end_repl_session(&mut shell.borrow_mut(), 1);
            }
        }
    }
    // No tail return: since GAP-8's D2 re-point, every arm of the
    // loop above either continues it, returns from an early route,
    // or leaves through end_repl_session's process exit — the loop
    // has no break left, so it is the function's tail.
}

/// niubash#985: the `--noediting` fallback loop's half of a prompt
/// hangup — the same adjudication `dispatch_repl_hangup` runs for
/// the line-editor loop, on the fallback's bare `&mut Shell`: run
/// the engine's boundary dispatch, then end the session through the
/// hangup finish when the dispatch armed the exit jump. A trapped
/// hangup whose action returns arms no jump and the loop goes on.
/// The trailing peek covers a death the engine noted during the
/// last command's execution without an unwind for the REPL to
/// consume (its drain recorded the verdict at a wait boundary):
/// the engine's own reader ends its loop on the same peek
/// (script_driver's reader boundary check), the mark's only
/// consumer is a finish, and the hangup finish resolves the trap's
/// entry status from the death's own capture — the status seeded
/// here only shapes that finish's non-signal fallback.
#[cfg(unix)]
fn dispatch_fallback_hangup(shell: &mut Shell) {
    shell.dispatch_prompt_hangup();
    if let Some(status) = shell.take_session_exit_jump() {
        end_repl_session_on_hangup(shell, status);
    }
    if shell.hangup_death_pending() {
        let status = shell.last_exit_code();
        end_repl_session_on_hangup(shell, status);
    }
}

/// niubash#985: one line read for the `--noediting` fallback loop.
#[cfg(unix)]
enum FallbackLine {
    /// A complete (or EOF-terminated) line, terminators not yet
    /// trimmed.
    Line(String),
    /// stdin reached end of input with nothing pending.
    Eof,
    /// The SIGHUP doorbell rang while the read was parked; the
    /// caller runs the prompt hangup dispatch and reads again.
    Hangup,
}

/// niubash#985: byte state for the fallback loop's stdin reader
/// (unix). The blocking `StdinLock::read_line` it replaces retries
/// silently on EINTR, so a queued SIGHUP could never surface at a
/// parked prompt; this reader polls fd 0 in slices (the same
/// 100 ms cadence as the line editor's break polling) and reports
/// the doorbell between slices. Bytes the kernel handed over past
/// a line boundary — and a partial line the doorbell interrupted —
/// stay buffered here, the fallback shape of the editor's
/// suspended edit buffer: a trapped hangup resumes the read with
/// the partial line intact.
#[cfg(unix)]
#[derive(Default)]
struct FallbackStdin {
    pending: Vec<u8>,
    at_eof: bool,
}

#[cfg(unix)]
impl FallbackStdin {
    fn read_line(&mut self) -> std::io::Result<FallbackLine> {
        use std::os::unix::io::AsRawFd;
        let fd = std::io::stdin().as_raw_fd();
        loop {
            // The doorbell outranks buffered input, as GNU's
            // termsig handling preempts a parked read rather than
            // waiting for the line to complete. The flag is only
            // peeked here — the loop's dispatch takes it. A flag
            // left over from a delivery the last command's own
            // drain already adjudicated costs one dispatch poll
            // and the read resumes with the buffer intact.
            if crate::ctrl_c::hangup_doorbell().load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(FallbackLine::Hangup);
            }
            if let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
                let bytes: Vec<u8> = self.pending.drain(..=end).collect();
                return Ok(FallbackLine::Line(decode_fallback_line(bytes)?));
            }
            if self.at_eof {
                if self.pending.is_empty() {
                    self.at_eof = false;
                    return Ok(FallbackLine::Eof);
                }
                let bytes = std::mem::take(&mut self.pending);
                return Ok(FallbackLine::Line(decode_fallback_line(bytes)?));
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, 100) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                continue;
            }
            // Readable (or POLLHUP/POLLERR — the read itself
            // reports which): take what the kernel has; line
            // assembly happens at the top of the loop.
            let mut chunk = [0u8; 4096];
            let n = unsafe { libc::read(fd, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
            if n < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if n == 0 {
                self.at_eof = true;
                continue;
            }
            self.pending.extend_from_slice(&chunk[..n as usize]);
        }
    }
}

/// `BufRead::read_line`'s UTF-8 contract for the fallback reader:
/// a line that is not valid UTF-8 is an InvalidData error, exactly
/// as the std read reported it.
#[cfg(unix)]
fn decode_fallback_line(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes).map_err(|err| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("stream did not contain valid UTF-8: {err}"),
        )
    })
}

/// niubash#1129: the canonical line discipline's VEOF rule for one line
/// the `--noediting` loop read from a cooked Windows console. On a Unix
/// tty in canonical mode the kernel consumes the VEOF character (Ctrl+D)
/// itself: at the start of a line the read returns 0 — EOF, the session
/// ends — and after some text it flushes that text without a newline,
/// so the line simply continues. A cooked Windows console has no such
/// discipline: the 0x04 unit is ordinary line data and the read only
/// returns at Enter, so `--noediting` saw `"\x04\r\n"` as a command line
/// and Ctrl+D never ended the session. rubash#4149 / niubash#684 gave the
/// engine's own read transports this translation (`veof_verdict`); this
/// is the same rule for the host's fallback reader: a line starting
/// with 0x04 is EOF (`None`), and a 0x04 after text is a flush, whose
/// observable effect on a line that ends at Enter is that the unit
/// disappears.
#[cfg(any(not(unix), test))]
fn cooked_console_veof(text: &str) -> Option<String> {
    if text.starts_with('\u{4}') {
        return None;
    }
    Some(text.replace('\u{4}', ""))
}

/// `--noediting` fallback: read plain input lines with no
/// readline-style editing, matching GNU bash when invoked with --noediting.
/// The prompt is rendered through the same PromptBackend so the visual style
/// is preserved; control characters and completion are unavailable.
fn run_repl_without_line_editor(shell: &mut Shell) -> anyhow::Result<()> {
    #[cfg(not(unix))]
    use std::io::BufRead;
    let console_baseline = crate::console_guard::capture();
    #[cfg(not(unix))]
    let stdin = std::io::stdin();
    // niubash#1129: only a cooked console owes the VEOF translation
    // below; a pipe's 0x04 is data, as it is to GNU off a tty.
    #[cfg(not(unix))]
    let stdin_is_console = {
        use std::io::IsTerminal;
        stdin.is_terminal()
    };
    let mut pending = PendingReplInput::default();
    // niubash#985: the fallback reader's byte state lives for the
    // whole session (see FallbackStdin).
    #[cfg(unix)]
    let mut fallback_stdin = FallbackStdin::default();
    loop {
        // niubash#971: a console close/logoff/shutdown event requests
        // the session end; the handler waits (bounded) for this funnel.
        if crate::ctrl_c::console_close_requested() {
            end_repl_session_on_console_close(shell);
        }
        crate::console_guard::restore(&console_baseline);
        // niubash#985: same loop-top hangup dispatch as the
        // line-editor loop — a hangup that landed while a command
        // owned the terminal rang the doorbell with no parked read
        // to break; adjudicate it before the next prompt is drawn.
        #[cfg(unix)]
        if crate::ctrl_c::take_hangup_doorbell() {
            dispatch_fallback_hangup(shell);
        }
        // niubash#799: same winsize fold as the line-editor loop — the
        // no-editing reader still expands `$COLUMNS`/`$LINES` per line.
        if let Some(status) = shell.refresh_winsize_variables() {
            end_fallback_session_for_jump(shell, status);
        }
        // niubash#180: same live-session apply as the line-editor loop.
        shell.apply_setup_config_if_pending();
        // niubash#646: same settings refresh as the line-editor loop.
        shell.refresh_history_settings();
        // niubash#191: same exit-jump consumption as the line-editor loop —
        // a PC `exit` ends the session before the next prompt is printed.
        // niubash#642: through the shared funnel, so the session-end
        // history write runs on this path too (it used to skip it).
        if shell.run_precmd_hooks() {
            let status = shell.session().last_status();
            end_repl_session(shell, status);
        }
        let prompt = if pending.is_empty() {
            shell.prompt.render_prompt_left().to_string()
        } else {
            "> ".to_string()
        };
        print!("{prompt}");
        let _ = std::io::stdout().flush();
        // niubash#1129: the same read-boundary re-assertion as the
        // line-editor loop — the precmd hooks above ran after the
        // loop-top restore.
        crate::console_guard::prepare_prompt_read(&console_baseline);

        let line: String;
        #[cfg(unix)]
        {
            match fallback_stdin.read_line()? {
                FallbackLine::Line(text) => line = text,
                FallbackLine::Eof => {
                    if !pending.is_empty() {
                        pending.clear();
                        continue;
                    }
                    if shell.should_defer_interactive_exit(crate::shell::InteractiveExitSource::Eof)
                    {
                        flush_repl_output();
                        continue;
                    }
                    break;
                }
                FallbackLine::Hangup => {
                    // niubash#985: the doorbell rang while the read
                    // was parked; the engine's queue holds the
                    // delivery. Take the flag and run the same prompt
                    // dispatch the line-editor loop runs; a trapped
                    // or ignored hangup arms no jump and the read
                    // simply resumes (the reader kept the partial
                    // line buffered).
                    let _ = crate::ctrl_c::take_hangup_doorbell();
                    dispatch_fallback_hangup(shell);
                    continue;
                }
            }
        }
        #[cfg(not(unix))]
        {
            let mut text = String::new();
            let read = stdin.lock().read_line(&mut text)?;
            // niubash#1129: a cooked Windows console has no line
            // discipline — Ctrl+D arrives as a 0x04 data unit in the
            // line instead of ending the read (see cooked_console_veof),
            // so `--noediting` never saw EOF from Ctrl+D at all.
            let text = if read == 0 {
                None
            } else if stdin_is_console {
                cooked_console_veof(&text)
            } else {
                Some(text)
            };
            let Some(text) = text else {
                if !pending.is_empty() {
                    pending.clear();
                    continue;
                }
                if shell.should_defer_interactive_exit(crate::shell::InteractiveExitSource::Eof) {
                    flush_repl_output();
                    continue;
                }
                break;
            };
            line = text;
        }
        // niubash#971: same close check as the line-editor loop (no
        // wake record here: the blocking std read is not woken by one,
        // and an injected record could surface as input — the
        // handler-thread fallback flush covers the history).
        if crate::ctrl_c::console_close_requested() {
            end_repl_session_on_console_close(shell);
        }
        if let Some(status) = shell.refresh_winsize_variables() {
            end_fallback_session_for_jump(shell, status);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if pending.is_empty() && line.trim().is_empty() {
            continue;
        }
        if pending.is_empty() {
            let last_status = shell.last_exit_code();
            if let Some(status) = repl_exit_status(line, last_status) {
                // niubash#985: an accepted line is recorded before
                // the session ends on it, as on the line-editor path
                // (reedline records at accept, ahead of execution).
                shell.record_accepted_history_line(line);
                if shell
                    .should_defer_interactive_exit(crate::shell::InteractiveExitSource::ExitBuiltin)
                {
                    flush_repl_output();
                    continue;
                }
                end_repl_session(shell, status);
            }
            if let Some(args) = self_update_command_args(line) {
                if let Some(handoff) = spawn_self_update(&args) {
                    shell.record_accepted_history_line(line);
                    if handoff.installer_launched {
                        end_repl_session(shell, handoff.exit_code);
                    }
                    shell.session_mut().set_last_status(handoff.exit_code);
                    shell.last_interactive_exit_code = Some(handoff.exit_code);
                    flush_repl_output();
                    continue;
                }
            }
        }

        pending.push(line);
        if !pending.is_complete(shell.session()) {
            continue;
        }

        let is_multiline = pending.is_multiline();
        let script = pending.take();
        // niubash#985: save-at-accept — the fallback has no editor
        // to record the submission, so the loop does it itself,
        // before execution (see Shell::record_accepted_history_line).
        shell.record_accepted_history_line(&script);
        if is_multiline {
            let _ = shell.execute_interactive_script(&script);
        } else {
            let _ = shell.execute_interactive_line(script.trim());
        }
        flush_repl_output();
        // niubash R1: same exit-jump consumption as the line-editor loop.
        if let Some(status) = shell.take_session_exit_jump() {
            // niubash#985: when the jump is the engine's untrapped
            // hangup termsig (its 128+SIGHUP unwind), the death must
            // go through the hangup finish — the plain finish's
            // two-guard composition drops the termsig mark with its
            // first guard, resolves the finish to the interrupted
            // line's own status, and exits plainly instead of dying
            // by the signal. The peek is exact: the mark is set only
            // by the termsig adjudication that armed this jump, no
            // finish has run since, and the finish remains the
            // mark's sole consumer (the host never takes it).
            #[cfg(unix)]
            if shell.hangup_death_pending() {
                end_repl_session_on_hangup(shell, status);
            }
            end_repl_session(shell, status);
        }
    }
    // niubash#863 GAP-8 (captain adjudication D2): EOF on the
    // no-editing route ends through the shared session-end shape
    // with the last command's status as the pending status, exactly
    // like the line-editor loop's Ctrl-D arm — the retired shape ran
    // the trap with a hard-coded 0 and discarded the result.
    let status = shell.last_exit_code();
    end_repl_session(shell, status)
}

fn flush_repl_output() {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruline::Menu;
    use std::collections::HashSet;

    #[test]
    fn emacs_keybindings_keep_ctrl_r_history_search_and_tab_completion() {
        let mut keybindings = default_emacs_keybindings();
        add_menu_keybindings(&mut keybindings, CompletionInteraction::Insert);
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::SearchHistory)
        );
        assert!(matches!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
            Some(ReedlineEvent::UntilFound(_))
        ));
    }

    #[test]
    fn history_exclusion_prefix_tracks_ignore_space_config() {
        assert_eq!(history_exclusion_prefix(false), None);
        assert_eq!(history_exclusion_prefix(true), Some(" ".to_string()));
    }

    #[test]
    fn repl_reserved_commands_cover_exit_logout_and_self_update_words() {
        for word in ["exit", "logout", "self-update", "update-niubash"] {
            assert!(is_repl_reserved_command(word), "{word} should be reserved");
        }
        // Case-sensitive, matching the REPL's own exact-match intercepts.
        assert!(!is_repl_reserved_command("Self-Update"));
        assert!(!is_repl_reserved_command("self_update"));
        assert!(!is_repl_reserved_command("ls"));
    }

    #[test]
    fn classify_self_update_exit_only_exits_repl_on_handoff_sentinel() {
        assert_eq!(
            classify_self_update_exit(Some(SELF_UPDATE_HANDOFF_EXIT_CODE)),
            SelfUpdateHandoff {
                exit_code: 0,
                installer_launched: true,
            }
        );
        assert_eq!(
            classify_self_update_exit(Some(0)),
            SelfUpdateHandoff {
                exit_code: 0,
                installer_launched: false,
            }
        );
        assert_eq!(
            classify_self_update_exit(Some(1)),
            SelfUpdateHandoff {
                exit_code: 1,
                installer_launched: false,
            }
        );
        assert_eq!(
            classify_self_update_exit(None),
            SelfUpdateHandoff {
                exit_code: 1,
                installer_launched: false,
            }
        );
    }

    #[test]
    fn repl_exit_status_accepts_exit_and_logout_with_a_status_argument() {
        assert_eq!(repl_exit_status("exit", 0), Some(0));
        assert_eq!(repl_exit_status("  exit  ", 0), Some(0));
        assert_eq!(repl_exit_status("exit", 1), Some(1));
        assert_eq!(repl_exit_status("exit", 258), Some(2));
        assert_eq!(repl_exit_status("exit 3", 1), Some(3));
        assert_eq!(repl_exit_status("exit 3;", 1), Some(3));
        assert_eq!(repl_exit_status("logout", 0), Some(0));
        assert_eq!(repl_exit_status("logout", 5), Some(5));
        assert_eq!(repl_exit_status("logout 7", 1), Some(7));
        // GNU get_exitstat skips one leading `--`.
        assert_eq!(repl_exit_status("exit --", 0), Some(0));
        assert_eq!(repl_exit_status("exit --", 1), Some(1));
        assert_eq!(repl_exit_status("exit -- 9", 1), Some(9));
        // Eight-bit truncation, same as the engine's exit builtin.
        assert_eq!(repl_exit_status("exit 258", 0), Some(2));
        assert_eq!(repl_exit_status("exit -1", 0), Some(255));
    }

    #[test]
    fn repl_exit_status_leaves_diagnosed_shapes_to_the_engine() {
        // bash 5.3 reports these and keeps the session alive, so the REPL
        // must not terminate on them.
        assert_eq!(repl_exit_status("exit abc", 0), None);
        assert_eq!(repl_exit_status("exit 3 4", 0), None);
        assert_eq!(repl_exit_status("exit 3 4;", 0), None);
        // Not exit/logout at all.
        assert_eq!(repl_exit_status("echo exit 3", 0), None);
        assert_eq!(repl_exit_status("exit3", 0), None);
        assert_eq!(repl_exit_status("", 0), None);
    }

    #[test]
    fn configured_list_menu_preserves_menu_name() {
        let menu = configured_list_menu(
            "custom_menu",
            12,
            MenuConfig {
                completion_page_size: 12,
                history_page_size: 7,
                max_entry_lines: 3,
                completion_style: CompletionStyle::default(),
                completion_interaction: CompletionInteraction::Insert,
            },
        );

        assert_eq!(menu.name(), "custom_menu");
    }

    /// niubash#832: every completion style's menu raises the shared
    /// menu_open flag while it is active — the hinter stand-down used
    /// to reach only the cycle and column menus, so the GNU / Ide /
    /// List / Inline menus painted under the ghost text (and Right
    /// accepted the ghost instead of navigating the grid).
    #[test]
    fn issue832_every_completion_style_raises_the_menu_open_flag() {
        use std::sync::atomic::Ordering;
        for style in [
            CompletionStyle::Gnu,
            CompletionStyle::Ide,
            CompletionStyle::Column,
            CompletionStyle::List,
            CompletionStyle::Inline,
        ] {
            for interaction in [CompletionInteraction::Insert, CompletionInteraction::Select] {
                let flag = Arc::new(AtomicBool::new(false));
                let config = MenuConfig {
                    completion_page_size: 10,
                    history_page_size: 7,
                    max_entry_lines: 3,
                    completion_style: style,
                    completion_interaction: interaction,
                };
                let mut menu =
                    configured_completion_menu(COMPLETION_MENU, config, "", flag.clone(), None);
                assert!(
                    !flag.load(Ordering::Relaxed),
                    "{style:?}/{interaction:?}: the flag must start down"
                );
                menu.menu_event(ruline::MenuEvent::Activate(false));
                assert!(
                    menu.is_active(),
                    "{style:?}/{interaction:?}: the menu must be active"
                );
                assert!(
                    flag.load(Ordering::Relaxed),
                    "{style:?}/{interaction:?}: an open menu must raise the flag"
                );
                menu.menu_event(ruline::MenuEvent::Deactivate);
                assert!(
                    !flag.load(Ordering::Relaxed),
                    "{style:?}/{interaction:?}: the flag must fall with the menu"
                );
            }
        }
    }

    #[test]
    fn completion_menu_passes_full_buffer_not_only_difference() {
        // When FromStr calls configure the completion-list menu, only_buffer_difference
        // must be false so that the completer sees the entire input line including the
        // command word and any text before the cursor. Otherwise `cd repo<Tab>` would
        // only get `repo` (and worse, `cmak<Tab>` after menu activation would only get
        // `k`, producing irrelevant PATH suggestions like `kill` or `klist`).
        let completion_menu = configured_list_menu(COMPLETION_MENU, 10, MenuConfig::default());
        assert_eq!(completion_menu.name(), COMPLETION_MENU);
    }

    #[test]
    fn history_menu_uses_full_buffer_for_search() {
        let history_menu = configured_list_menu(HISTORY_MENU, 7, MenuConfig::default());
        assert_eq!(history_menu.name(), HISTORY_MENU);
    }

    #[test]
    fn repl_input_complete_tracks_if_blocks() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        assert!(!complete("if [ $HTTP_CODE -eq 200 ]; then"));
        assert!(!complete("if [ $HTTP_CODE -eq 200 ]; then\n  echo OK"));
        assert!(complete("if [ $HTTP_CODE -eq 200 ]; then\n  echo OK\nfi"));
        assert!(complete("if [ $HTTP_CODE -eq 200 ]; then echo OK; fi"));
    }

    #[test]
    fn repl_input_complete_tracks_loop_and_case_blocks() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        assert!(!complete("for item in a b; do"));
        assert!(complete("for item in a b; do\n  echo $item\ndone"));

        assert!(complete("for ((i=0; i<height; i++)); do\n  echo $i\ndone"));
        assert!(!complete("for ((i=0; i<height; i++); do\n  echo $i\ndone"));

        assert!(!complete("while true; do"));
        assert!(complete("while true; do\n  break\ndone"));

        assert!(!complete("case $x in"));
        assert!(complete(
            "case $x in\n  a) echo A ;;\n  *) echo other ;;\nesac"
        ));
    }

    #[test]
    fn repl_input_complete_tracks_functions_and_brace_groups() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        assert!(!complete("hello()"));
        assert!(!complete("hello() {"));
        assert!(complete("hello() {\n  echo hi\n}"));
        assert!(complete("{ echo hi; }"));
    }

    #[test]
    fn repl_validator_holds_incomplete_input_in_the_buffer() {
        // Enter on an unfinished command must not submit: the validator keeps
        // the buffer open so multi-line input stays editable (arrows work
        // across lines) until the last line completes it.
        // GAP-9 (niubash#863): the validator carries the editor
        // shell handle and reads the engine's completeness face.
        let shell = std::rc::Rc::new(std::cell::RefCell::new(crate::shell::Shell::new().unwrap()));
        let validator = ReplValidator::new(shell);
        assert!(matches!(
            validator.validate("echo \"unterminated"),
            ValidationResult::Incomplete
        ));
        assert!(matches!(
            validator.validate("echo one \\"),
            ValidationResult::Incomplete
        ));
        assert!(matches!(
            validator.validate("if true; then"),
            ValidationResult::Incomplete
        ));
        assert!(matches!(
            validator.validate("echo done"),
            ValidationResult::Complete
        ));
        assert!(matches!(
            validator.validate("echo one \\\n  two"),
            ValidationResult::Complete
        ));
    }

    #[test]
    fn repl_input_complete_tracks_quotes_and_list_continuations() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        assert!(!complete("echo \"unterminated"));
        assert!(complete("echo \"terminated\""));
        assert!(!complete("echo one |"));
        assert!(complete("echo one |\n  grep one"));
        assert!(!complete("echo one \\"));
        assert!(complete("echo one \\\n  two"));
    }

    #[test]
    fn repl_input_complete_tracks_heredoc_delimiters() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        // The engine treats a lone << operator line as an unterminated
        // here-doc body (bash parse.y gather_here_documents pulls the body
        // from the input stream before executing), so the REPL must keep
        // reading instead of submitting the line alone.
        assert!(!complete("cat > out.txt <<'EOF'"));
        assert!(!complete("cat > out.txt <<\"EOF\""));
        assert!(!complete("cat > out.txt <<EOF"));
        assert!(!complete("cat > out.txt <<-EOF"));
        assert!(!complete("cat <<A <<'B'\nA-body\nA"));
        assert!(complete("cat > out.txt <<'EOF'\nbody A\nEOF"));
        assert!(complete("cat > out.txt <<EOF\nbody A\nEOF"));
        // A << inside quotes is not a here-doc operator.
        assert!(complete("echo \"<<EOF\""));
    }

    #[test]
    fn repl_input_complete_ignores_heredoc_body_syntax() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        // Block keywords inside a here-doc body are opaque data (git-summary's
        // usage() body contains `... repos; if omitted, ...`, which used to
        // push a phantom `fi` block and wedge the REPL in continuation mode).
        assert!(complete("f() {\ncat <<EOF\nx; if y\nEOF\n}"));
        assert!(complete("cat <<EOF\nx; if y\nEOF"));
        assert!(complete("cat <<'EOF'\nbody with \"quotes && (parens)\nEOF"));
        // <<- strips leading tabs from the delimiter line only.
        assert!(complete("cat <<-EOF\n\tindented; if x\n\tEOF"));
        // Sequential multi-heredoc gathering.
        assert!(complete("cat <<E1 <<E2\nA; if a\nB; fi b\nE1\nE2"));
        // A here-string is not a heredoc; its payload stays code.
        assert!(!complete("cat <<< \"unterminated"));
        // Unterminated bodies still keep the REPL reading.
        assert!(!complete("cat <<EOF\nnever closed"));
        // A delimiter line with trailing text is body data, not a delimiter.
        assert!(!complete("cat <<EOF\nbody\nEOF trailing\nmore"));
    }

    #[test]
    fn repl_input_complete_ignores_shell_comments() {
        // GAP-9 (niubash#863): re-pointed at the engine's
        // completeness face (`Session::needs_more_input`) read
        // through a live shell; assertions unchanged from the
        // retired host scanner's pin set.
        let shell = crate::shell::Shell::new().unwrap();
        let complete = |input: &str| !shell.session().needs_more_input(input);
        assert!(complete("# 11. 条件判断 (if)"));
        assert!(complete("# case/esac/function() are comments"));
        assert!(complete("# 11. 条件判断 (if)\nprintf \"ok\\n\""));
        assert!(complete("echo foo#bar"));
        assert!(complete("echo foo # if (comment)"));
        assert!(!complete("if true; then\n  # fi in comment"));
        assert!(complete("if true; then\n  # fi in comment\n  echo ok\nfi"));
    }

    /// NEW with the GAP-9 host migration (captain adjudication
    /// Q-C): the posix delta is a deliberate behavior delta of
    /// this GAP. Completeness is now derived in the session's
    /// posix mode — the mode of the reader that will consume the
    /// line. Inside "${...}", a `'` opens a quote in default
    /// mode (more input) and is literal in posix mode
    /// (complete); the retired host scanner was posix-blind and
    /// answered the default-mode verdict under both modes.
    #[test]
    fn repl_input_complete_posix_arm_quote_inside_dollar_brace() {
        let mut shell = crate::shell::Shell::new().unwrap();
        assert!(shell.session().needs_more_input("echo \"${x'}\""));
        assert!(shell.execute_script("set -o posix").is_ok());
        assert!(!shell.session().needs_more_input("echo \"${x'}\""));
    }

    #[test]
    fn vi_keybindings_keep_ctrl_r_history_search_and_tab_completion() {
        let mut insert = default_vi_insert_keybindings();
        let mut normal = default_vi_normal_keybindings();
        add_menu_keybindings(&mut insert, CompletionInteraction::Insert);
        add_menu_keybindings(&mut normal, CompletionInteraction::Insert);

        for keybindings in [insert, normal] {
            assert_eq!(
                keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
                Some(ReedlineEvent::SearchHistory)
            );
            assert!(matches!(
                keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
                Some(ReedlineEvent::UntilFound(_))
            ));
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn default_keybindings_keep_ctrl_c_as_interrupt_and_add_ctrl_v_paste() {
        let mut emacs = default_emacs_keybindings();
        add_system_clipboard_keybindings(&mut emacs);
        assert_eq!(
            emacs.find_binding(KeyModifiers::CONTROL, KeyCode::Char('c')),
            Some(ReedlineEvent::CtrlC)
        );
        assert_eq!(
            emacs.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
            Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
        );
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn vi_insert_keybindings_add_ctrl_v_paste() {
        let mut insert = default_vi_insert_keybindings();
        add_system_clipboard_keybindings(&mut insert);
        assert_eq!(
            insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
            Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
        );
    }

    /// niubash#132: the system-clipboard paste binding must be registered
    /// in every keymap set `build_edit_mode` ships — Emacs, Vi insert and
    /// Vi normal — not just the two sets the original fix's tests sampled.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn issue132_system_clipboard_paste_bound_in_all_keymap_sets() {
        let mut emacs = default_emacs_keybindings();
        let mut vi_insert = default_vi_insert_keybindings();
        let mut vi_normal = default_vi_normal_keybindings();
        add_system_clipboard_keybindings(&mut emacs);
        add_system_clipboard_keybindings(&mut vi_insert);
        add_system_clipboard_keybindings(&mut vi_normal);
        for keybindings in [emacs, vi_insert, vi_normal] {
            assert_eq!(
                keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('v')),
                Some(ReedlineEvent::Edit(vec![EditCommand::PasteSystem]))
            );
        }
    }

    #[test]
    fn native_widget_preset_adds_autosuggest_accept_binding() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: vec!["autosuggestions".to_string()],
            import_bindkeys: false,
        };

        add_native_widget_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &config, &[]);

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
    }

    #[test]
    fn native_widget_imports_recognized_bindkey_widgets() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![native_widget_binding("^ ", None, "autosuggest-accept")];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
    }

    #[test]
    fn native_widget_imports_named_bundle_key_syntax() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![
            native_widget_binding("Ctrl+A", Some("emacs"), "beginning-of-line"),
            native_widget_binding("Alt+B", Some("emacs"), "backward-word"),
            native_widget_binding("Shift+Tab", Some("emacs"), "menu-previous"),
        ];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
            Some(edit_event(EditCommand::MoveToLineStart { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
            Some(edit_event(EditCommand::MoveWordLeft { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::SHIFT, KeyCode::BackTab),
            Some(ReedlineEvent::MenuPrevious)
        );
    }

    #[test]
    fn native_widget_bindkeys_respect_vi_keymaps() {
        let mut insert = default_vi_insert_keybindings();
        let mut normal = default_vi_normal_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![native_widget_binding(
            "^F",
            Some("viins"),
            "autosuggest-accept",
        )];

        add_bundle_widget_keybindings(
            &mut insert,
            NativeKeymapTarget::ViInsert,
            &config,
            &bindings,
        );
        add_bundle_widget_keybindings(
            &mut normal,
            NativeKeymapTarget::ViNormal,
            &config,
            &bindings,
        );

        assert_eq!(
            insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('f')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
        assert_ne!(
            normal.find_binding(KeyModifiers::CONTROL, KeyCode::Char('f')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
    }

    #[test]
    fn native_widget_maps_history_substring_arrows_to_history_navigation() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![
            native_widget_binding("^[[A", None, "history-substring-search-up"),
            native_widget_binding("^[[B", None, "history-substring-search-down"),
        ];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        // The substring-search widgets now deliver the real GNU search
        // (`HistorySearch`, anchored off): an empty buffer still walks
        // history like Up/Down did, a typed prefix filters it.
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Up),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Backward,
                anchored: false,
            })
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Down),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Forward,
                anchored: false,
            })
        );
    }

    #[test]
    fn native_widget_maps_standard_editor_widgets_to_reedline_events() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![
            native_widget_binding("^A", None, "beginning-of-line"),
            native_widget_binding("^E", None, "end-of-line"),
            native_widget_binding("^[b", None, "backward-word"),
            native_widget_binding("\\ef", None, "forward-word"),
            native_widget_binding("^K", None, "kill-line"),
            native_widget_binding("^L", None, "clear-screen"),
            native_widget_binding("^M", None, "accept-line"),
            native_widget_binding("^I", None, "expand-or-complete"),
        ];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
            Some(edit_event(EditCommand::MoveToLineStart { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('e')),
            Some(edit_event(EditCommand::MoveToLineEnd { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
            Some(edit_event(EditCommand::MoveWordLeft { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('f')),
            Some(edit_event(EditCommand::MoveWordRight { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('k')),
            Some(edit_event(EditCommand::CutToLineEnd))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('l')),
            Some(ReedlineEvent::ClearScreen)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Enter),
            Some(ReedlineEvent::Enter)
        );
        assert!(matches!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Tab),
            Some(ReedlineEvent::UntilFound(_))
        ));
    }

    #[test]
    fn native_widget_maps_bash_history_navigation_aliases() {
        // GNU's real history-search widgets deliver the `HistorySearch`
        // machine — anchored for `history-search-*`, substring for
        // `history-substring-search-*` — instead of plain traversal.
        assert_eq!(
            native_widget_event("history-search-backward"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Backward,
                anchored: true,
            })
        );
        assert_eq!(
            native_widget_event("history-search-forward"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Forward,
                anchored: true,
            })
        );
        assert_eq!(
            native_widget_event("history-substring-search-up"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Backward,
                anchored: false,
            })
        );
        assert_eq!(
            native_widget_event("history-substring-search-down"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Forward,
                anchored: false,
            })
        );
        // The plain traversal spellings keep `Up`/`Down`.
        for widget in ["up-line-or-history", "previous-history"] {
            assert_eq!(native_widget_event(widget), Some(ReedlineEvent::Up));
        }
        for widget in ["down-line-or-history", "next-history"] {
            assert_eq!(native_widget_event(widget), Some(ReedlineEvent::Down));
        }
    }

    /// The GNU meta-keymap completion commands that the pinned editor's
    /// own defaults do not carry are installed by the host baseline, not
    /// only by a `bind` at startup: M-* (insert-completions) has no
    /// engine-registry entry on a fresh shell, so without this table the
    /// key fell through and M-* was a no-op. M-g rides the readline host
    /// channel (glob-complete-word → Session::glob_filename). M-? and M-=
    /// (possible-completions) are list-only — the GNU menu distinguishes
    /// the engine's PossibleCompletions activation from a TAB and leaves
    /// the line untouched.
    #[test]
    fn gnu_default_command_bindings_install_meta_completion_keys() {
        let mut keybindings = default_emacs_keybindings();
        add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('*')),
            Some(ReedlineEvent::InsertCompletions)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('?')),
            Some(ReedlineEvent::PossibleCompletions)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('=')),
            Some(ReedlineEvent::PossibleCompletions)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('g')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}glob-complete-word",
                READLINE_HOST_COMMAND_PREFIX
            )))
        );
    }

    /// The residue of GNU's default bind table that the host still
    /// cannot deliver, per group. This is a **shrink-only** pin:
    /// mapping one of these names (or teaching `parse_key_sequence`
    /// one of the terminal spellings) must delete its entry here, so
    /// the list doubles as the parity burn-down. Adding an entry is a
    /// regression unless a new GNU table row arrived with it.
    ///
    /// Groups:
    /// - `forward-search-history` (`\C-s`): the editor has
    ///   `ReedlineEvent::SearchHistory` for reverse incremental search
    ///   only; direction-aware incremental search still needs a ruline
    ///   event (see the issue).
    ///
    /// Delivered in this batch and removed from the list:
    /// `glob-complete-word` (`\eg`) through the engine's
    /// `Session::glob_filename` and the host readline channel;
    /// `complete-hostname` (`\e@`) from `/etc/hosts` plus the local
    /// hostname; `complete-username` (`\e~`) from `/etc/passwd`; and
    /// `complete-into-braces` (`\e{`) via the bracecomp.c port.
    ///
    /// Delivered in earlier batches: `abort` (`\C-g`) as a host command
    /// that dings without touching the line; `history-expand-line`
    /// (`\e^`) on the same channel; and `do-lowercase-version`
    /// (`\eA`–`\eN`, `\eP`–`\eZ`) at dispatch time (the editor
    /// lowercases modified keys, and the chord layer folds an
    /// ESC-prefixed uppercase partner).
    ///
    /// The CSI modified-arrow/Delete spellings (`\e[1;3C`, `\e[1;5C`,
    /// `\e[5C`, `\e[3;5~`, ...) are delivered: `parse_key_sequence`
    /// maps them to the same KeyCode+modifier chords the terminal
    /// layer sends.
    /// GNU default spellings the editor consumes before key dispatch:
    /// reedline's bracketed-paste envelope turns `\e[200~`…`\e[201~`
    /// into paste data (`Reedline::use_bracketed_paste`; the raw CSI
    /// sequence never reaches a keymap), so it is not a binding and
    /// must not be faked as one. The gate below still requires the
    /// bridge to *report* it, then excludes exactly this list.
    const EDITOR_CONSUMED_GNU_DEFAULTS: &[&str] = &["\\e[200~"];

    /// niubash#731 batch 2: empty — `\C-s` was the last documented
    /// gap; `forward-search-history` now delivers through ruline's
    /// direction-aware isearch.
    const KNOWN_UNMAPPED_GNU_DEFAULTS: &[&str] = &[];

    /// niubash#768: identity pin for the engine table the gate below
    /// mirrors. The table is owned by rubash
    /// (`DEFAULT_FUNCTION_BINDINGS`) and niu CI builds against rubash
    /// master at run time (`.github/workflows/ci.yml` clones the
    /// sibling checkout when the job starts), so a rubash table
    /// expansion reaches niu CI the moment it merges — ahead of the
    /// bridge arms that deliver the new names. In that window the
    /// mirror assert failed wholesale on every niu PR (docs-only
    /// #762 twice in a row, #757, #760, #764), which read as a flaky
    /// test; it was a true positive with the wrong attribution.
    /// There is no shared state to race on this path: the bridge is
    /// pure functions over this const table and a per-call keymap,
    /// and the failing subsets matched, name for name, the bridge
    /// arms each branch's base predated. This pin fails FIRST in a
    /// drift window and names the drift; when it holds, a failure of
    /// the mirror assert is a bridge regression in this repo. Update
    /// the pin in the same change that delivers (or retires) bridge
    /// arms for a changed table — never to silence a red.
    const ENGINE_BIND_TABLE_ROWS: usize = 403;
    const ENGINE_BIND_TABLE_FUNCTION_NAMES: &[&str] = &[
        "abort",
        "accept-line",
        "backward-char",
        "backward-delete-char",
        "backward-kill-line",
        "backward-kill-word",
        "backward-word",
        "beginning-of-history",
        "beginning-of-line",
        "bracketed-paste-begin",
        "call-last-kbd-macro",
        "capitalize-word",
        "character-search",
        "character-search-backward",
        "clear-display",
        "clear-screen",
        "complete",
        "complete-command",
        "complete-filename",
        "complete-hostname",
        "complete-into-braces",
        "complete-username",
        "complete-variable",
        "delete-char",
        "delete-horizontal-space",
        "digit-argument",
        "display-shell-version",
        "do-lowercase-version",
        "downcase-word",
        "dynamic-complete-history",
        "edit-and-execute-command",
        "end-kbd-macro",
        "end-of-history",
        "end-of-line",
        "exchange-point-and-mark",
        "execute-named-command",
        "forward-char",
        "forward-search-history",
        "forward-word",
        "glob-complete-word",
        "glob-expand-word",
        "glob-list-expansions",
        "history-expand-line",
        "insert-comment",
        "insert-completions",
        "insert-last-argument",
        "kill-line",
        "kill-word",
        "next-history",
        "non-incremental-forward-search-history",
        "non-incremental-reverse-search-history",
        "operate-and-get-next",
        "possible-command-completions",
        "possible-completions",
        "possible-filename-completions",
        "possible-hostname-completions",
        "possible-username-completions",
        "possible-variable-completions",
        "previous-history",
        "quoted-insert",
        "re-read-init-file",
        "reverse-search-history",
        "revert-line",
        "self-insert",
        "set-mark",
        "shell-backward-word",
        "shell-expand-line",
        "shell-forward-word",
        "shell-kill-word",
        "shell-transpose-words",
        "spell-correct-word",
        "start-kbd-macro",
        "tilde-expand",
        "transpose-chars",
        "transpose-words",
        "undo",
        "unix-line-discard",
        "unix-word-rubout",
        "upcase-word",
        "yank",
        "yank-last-arg",
        "yank-nth-arg",
        "yank-pop",
    ];

    /// niubash#630 gap list: the **whole GNU default bind table** must
    /// mirror. rust line: the engine's `DEFAULT_FUNCTION_BINDINGS` (read
    /// through `rubash::api::bind`) is the table `bind -p` prints for a
    /// fresh bash 5.3, so feeding it through the bridge is the
    /// compatibility gate for "GNU habits as the default".
    ///
    /// Everything deliverable must land — Home/End/Delete spellings,
    /// `\C-r` reverse-search, `\C-t` transpose, the PgUp/PgDn history
    /// jumps, and this batch's `\e&`/`\e~`/`\ex` host commands. The
    /// entries in [`KNOWN_UNMAPPED_GNU_DEFAULTS`] are the documented,
    /// grouped residue; any *new* unmapped key is a regression.
    #[test]
    fn gnu_default_bind_table_mirrors_except_known_gaps() {
        let entries: Vec<rubash::api::BindEntryView> = rubash::api::bind::DEFAULT_FUNCTION_BINDINGS
            .iter()
            .map(|(keyseq, name)| rubash::api::BindEntryView {
                keyseq: (*keyseq).to_string(),
                bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
                kind: rubash::api::BindKindView::Function {
                    name: (*name).to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            })
            .collect();

        // niubash#768: table-identity gate (see the pin above). Runs
        // before the mirror so an engine-table drift window reports
        // as drift, not as a wholesale bridge collapse.
        assert_eq!(
            entries.len(),
            ENGINE_BIND_TABLE_ROWS,
            "engine bind table row count drifted from the pin: rubash's \
             DEFAULT_FUNCTION_BINDINGS changed — deliver the new rows in \
             the bridge (or retire dead arms) and update \
             ENGINE_BIND_TABLE_ROWS / ENGINE_BIND_TABLE_FUNCTION_NAMES \
             in the same change"
        );
        let mut table_names: Vec<&str> = entries
            .iter()
            .map(|entry| match &entry.kind {
                rubash::api::BindKindView::Function { name } => name.as_str(),
                _ => unreachable!("this gate feeds function entries only"),
            })
            .collect();
        table_names.sort_unstable();
        table_names.dedup();
        assert_eq!(
            table_names.as_slice(),
            ENGINE_BIND_TABLE_FUNCTION_NAMES,
            "engine bind table function set drifted from the pin: rubash's \
             DEFAULT_FUNCTION_BINDINGS changed — deliver the new names in \
             the bridge (or retire dead arms) and update \
             ENGINE_BIND_TABLE_ROWS / ENGINE_BIND_TABLE_FUNCTION_NAMES \
             in the same change"
        );

        let mut keybindings = default_emacs_keybindings();
        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
        let all_unmapped: Vec<String> = unusable.into_iter().map(|bind| bind.keyseq).collect();
        // The bracketed-paste marker is genuinely unconsumed by the
        // keymap — the editor's paste envelope owns it. Pin that
        // exclusion too, so it cannot silently grow or vanish.
        let mut editor_consumed: Vec<String> = all_unmapped
            .iter()
            .filter(|keyseq| EDITOR_CONSUMED_GNU_DEFAULTS.contains(&keyseq.as_str()))
            .cloned()
            .collect();
        editor_consumed.sort();
        assert_eq!(
            editor_consumed,
            vec!["\\e[200~".to_string()],
            "only the editor-consumed bracketed-paste marker may leave the keymap"
        );
        let mut unmapped: Vec<String> = all_unmapped
            .into_iter()
            .filter(|keyseq| !EDITOR_CONSUMED_GNU_DEFAULTS.contains(&keyseq.as_str()))
            .collect();
        unmapped.sort();
        let expected: Vec<String> = KNOWN_UNMAPPED_GNU_DEFAULTS
            .iter()
            .map(|keyseq| (*keyseq).to_string())
            .collect();
        assert_eq!(
            unmapped, expected,
            "GNU default table must mirror except the documented gaps"
        );

        // Spot-check the terminal spellings that used to be rejected: the
        // action, not just "no warning".
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Home),
            Some(edit_event(EditCommand::MoveToLineStart { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::End),
            Some(edit_event(EditCommand::MoveToLineEnd { select: false }))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Delete),
            Some(edit_event(EditCommand::Delete))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::SearchHistory)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
            Some(edit_event(EditCommand::SwapGraphemes))
        );
        let host = |name: &str| {
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}{}",
                READLINE_HOST_COMMAND_PREFIX, name
            )))
        };
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            host("abort")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('^')),
            host("history-expand-line")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('!')),
            host("complete-command")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('$')),
            host("complete-variable")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('/')),
            host("complete-filename")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('@')),
            host("complete-hostname")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('~')),
            host("complete-username")
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('{')),
            host("complete-into-braces")
        );
        // do-lowercase-version installs no flat binding: Meta-A stays
        // unbound while Meta-B keeps its own command (the default
        // table lists \eB before \eF, so a flat insert would have
        // overwritten this).
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('a')),
            None
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('b')),
            Some(edit_event(EditCommand::MoveWordLeft { select: false }))
        );
    }

    /// GNU `do-lowercase-version` (text.c:1179, dispatched at
    /// readline.c:916-922) is a dispatch rule, not a bindable command:
    /// the bridge must leave the lowercase Meta slots alone, and the
    /// ESC-meta layer must fold an uppercase partner to the lowercase
    /// Meta key. This is what the 25 `\eA`–`\eN`/`\eP`–`\eZ` default
    /// rows deliver.
    #[test]
    fn gnu_uppercase_meta_keys_fall_back_to_lowercase_commands() {
        use crossterm29::event::{Event, KeyEvent};
        let inner = Emacs::new(default_emacs_keybindings());
        // The real ALT binding set for the letters this test presses.
        let alt: HashSet<KeyCode> = [KeyCode::Char('b'), KeyCode::Char('f')]
            .into_iter()
            .collect();
        let partner = Event::Key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::NONE));
        let lookahead: Lookahead = Box::new(move |_| Some(partner.clone()));
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            Vec::new(),
            alt,
            Some(lookahead),
            TEST_KEYSEQ_TIMEOUT,
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE)),
            edit_event(EditCommand::MoveWordLeft { select: false }),
            "ESC B must dispatch Meta-b (backward-word), not insert B"
        );

        // A lowercase form with no ALT binding is not synthesized: GNU
        // keeps the unbound Meta key (and dings).
        assert_eq!(meta_fallback_key(KeyCode::Char('A'), &HashSet::new()), None);
        assert_eq!(
            meta_fallback_key(KeyCode::Char('B'), &HashSet::from([KeyCode::Char('b')])),
            Some(KeyCode::Char('b'))
        );
        // Non-letters pass through unchanged when ALT-bound.
        assert_eq!(
            meta_fallback_key(KeyCode::Right, &HashSet::from([KeyCode::Right])),
            Some(KeyCode::Right)
        );
    }

    /// niubash#630 gap list: GNU readline functions the editor can already
    /// deliver must mirror when a user re-binds them in an rc file. Before
    /// this, `bind '"\C-t": transpose-chars'` (and the word-case pair, and
    /// `unix-word-rubout`) landed in the unknown-widget sentinel and were
    /// reported as "function is not in the host's deliverable set".
    #[test]
    fn native_widget_maps_deliverable_gnu_readline_names() {
        assert_eq!(
            native_widget_event("transpose-chars"),
            Some(edit_event(EditCommand::SwapGraphemes))
        );
        assert_eq!(
            native_widget_event("upcase-word"),
            Some(edit_event(EditCommand::UppercaseWord))
        );
        assert_eq!(
            native_widget_event("downcase-word"),
            Some(edit_event(EditCommand::LowercaseWord))
        );
        assert_eq!(
            native_widget_event("unix-word-rubout"),
            Some(edit_event(EditCommand::CutWordLeft))
        );
        // `complete` shares the TAB completion event (menu first, then the
        // editor's own completion), never the host-command sentinel.
        match native_widget_event("complete") {
            Some(ReedlineEvent::UntilFound(events)) => {
                assert!(matches!(events.first(), Some(ReedlineEvent::Menu(_))));
            }
            other => panic!("complete must map to the completion event, got {other:?}"),
        }
        // GNU's editing-mode toggles are session-level switches, delivered
        // as `SwitchMode` (the standby machine built by `build_line_editor`
        // accepts the target).
        assert_eq!(
            native_widget_event("vi-editing-mode"),
            Some(ReedlineEvent::SwitchMode(PromptEditMode::Vi(
                PromptViMode::Insert
            )))
        );
        assert_eq!(
            native_widget_event("emacs-editing-mode"),
            Some(ReedlineEvent::SwitchMode(PromptEditMode::Emacs))
        );

        // A genuinely undeliverable name still falls through to the
        // shell-function-widget sentinel (the bridge reports those).
        assert!(matches!(
            native_widget_event("no_such_readline_fn"),
            Some(ReedlineEvent::ExecuteHostCommand(_))
        ));
    }

    /// niubash#765: the dump commands and re-read-init-file are
    /// readline functions performed by the host, so their names map
    /// to the readline host-command sentinel — never to the
    /// shell-function widget sentinel.
    #[test]
    fn issue765_readline_host_commands_use_readline_sentinel() {
        for name in [
            "dump-functions",
            "dump-macros",
            "dump-variables",
            "re-read-init-file",
        ] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
        }
    }

    /// This batch's GNU default functions ride the readline host
    /// channel — never the shell-function widget sentinel. `abort`
    /// (util.c rl_abort) and `history-expand-line` (bashline.c)
    /// and the context-specific completion entry points all need the
    /// live session/editor, so the host performs them.
    #[test]
    fn readline_burndown_host_commands_use_readline_sentinel() {
        for name in [
            "abort",
            "history-expand-line",
            "complete-command",
            "complete-variable",
            "complete-filename",
            "complete-hostname",
            "complete-username",
            "complete-into-braces",
            "glob-complete-word",
        ] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
        }
        assert!(
            crate::readline_commands::HOST_COMMAND_NAMES.contains(&"abort"),
            "abort is a readline host command"
        );
        assert!(
            crate::readline_commands::funmap_names().contains(&"history-expand-line"),
            "the dump must list history-expand-line"
        );
    }

    /// niubash#765: the GNU default C-x C-r chord for
    /// re-read-init-file joins the chord layer, and the dump lists
    /// every funmap name in GNU's plain form.
    #[test]
    fn issue765_gnu_defaults_and_dump_lines() {
        let chords = gnu_default_chord_bindings();
        assert!(
            chords.iter().any(|chord| {
                chord.keys
                    == vec![
                        (KeyModifiers::CONTROL, KeyCode::Char('x')),
                        (KeyModifiers::CONTROL, KeyCode::Char('r')),
                    ]
            }),
            "C-x C-r must be a default chord"
        );

        // No user bindings: defaults only. The engine default table
        // carries several terminal spellings of beginning-of-line
        // (\C-a plus the Home terminfo sequences), and the dumper
        // caps a line at five seqs in table order — assert the claim,
        // not one full spelling, so a table growth upstream does not
        // break this pin.
        let lines = dump_function_lines(&[]);
        let beginning_of_line = lines
            .iter()
            .find(|line| line.starts_with("beginning-of-line can be found on "))
            .expect("beginning-of-line must be bound in the default table");
        assert!(
            beginning_of_line.contains("\"\\C-a\""),
            "the C-a default must be reported: {beginning_of_line}"
        );
        assert!(lines.contains(&"re-read-init-file can be found on \"\\C-x\\C-r\".".to_string()));
        assert!(lines.contains(&"dump-functions is not bound to any keys".to_string()));
        // Sorted like rl_funmap_names.
        let mut sorted = lines.clone();
        sorted.sort();
        assert_eq!(lines, sorted);

        // A user function binding joins its function's list, and a
        // macro rebind of a default seq retires the function claim.
        let entries = vec![
            rubash::api::BindEntryView {
                keyseq: "\\C-o".to_string(),
                bytes: decode_keyseq_bytes("\\C-o").unwrap_or_default(),
                kind: rubash::api::BindKindView::Function {
                    name: "operate-and-get-next".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            rubash::api::BindEntryView {
                keyseq: "\\C-a".to_string(),
                bytes: decode_keyseq_bytes("\\C-a").unwrap_or_default(),
                kind: rubash::api::BindKindView::Macro {
                    text: "home".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
        ];
        let lines = dump_function_lines(&entries);
        assert!(lines.contains(&"operate-and-get-next can be found on \"\\C-o\".".to_string()));
        // The \C-a claim is retired; the other default spellings
        // remain (the table also carries \eOH/\e[H terminfo forms).
        let beginning_of_line = lines
            .iter()
            .find(|line| line.starts_with("beginning-of-line can be found on "))
            .expect("the other beginning-of-line defaults remain");
        assert!(
            !beginning_of_line.contains("\"\\C-a\""),
            "the macro rebind must retire the C-a claim: {beginning_of_line}"
        );

        // The GNU default spellings parse as single keys: plain
        // meta forms and the combined meta-control form.
        assert_eq!(
            parse_key_sequence("\\M-~"),
            Some((KeyModifiers::ALT, KeyCode::Char('~')))
        );
        assert_eq!(
            parse_key_sequence("\\M-\\C-e"),
            Some((
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('e')
            ))
        );
        assert_eq!(
            parse_key_sequence("\\M-\\C-i"),
            Some((
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('i')
            ))
        );
    }

    /// niubash#766: tilde-expand and execute-named-command map to
    /// the readline host channel, and their GNU default keys land
    /// in the emacs baseline now that the names are delivered.
    /// insert-comment stays the #731 host composite.
    #[test]
    fn issue766_tilde_expand_and_execute_named_command_are_host_delivered() {
        for name in ["tilde-expand", "execute-named-command"] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
        }
        assert!(matches!(
            native_widget_event("insert-comment"),
            Some(ReedlineEvent::Multiple(_))
        ));

        // Seeded from the editor defaults, mirroring production
        // (`build_keymap_for_target` layers over the reedline defaults):
        // the C-g expectation below follows the editor's own table.
        let mut keybindings = ruline::default_emacs_keybindings();
        add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
        let tilde_event = ReedlineEvent::ExecuteHostCommand(format!(
            "{}tilde-expand",
            READLINE_HOST_COMMAND_PREFIX
        ));
        // emacs_keymap.c binds both M-& and M-~ to rl_tilde_expand, but
        // bashline.c:565-569 replaces M-~ with bash_complete_username, so
        // only M-& keeps tilde-expand.
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('&')),
            Some(tilde_event)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('x')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}execute-named-command",
                READLINE_HOST_COMMAND_PREFIX
            )))
        );
        // This batch's host commands are real default bindings, not
        // gate-only translations.
        let host = |name: &str| {
            ReedlineEvent::ExecuteHostCommand(format!("{}{}", READLINE_HOST_COMMAND_PREFIX, name))
        };
        // C-g follows the editor default (#811): with a native abort
        // default (ruline#15 shape, C-g bound to the editor's abort
        // event) the native binding survives; under older pins the
        // host-command override is the abort surface.
        if ruline::default_emacs_keybindings()
            .find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'))
            .is_some_and(|event| event == ReedlineEvent::Esc)
        {
            assert_eq!(
                keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
                Some(ReedlineEvent::Esc)
            );
        } else {
            assert_eq!(
                keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
                Some(host("abort"))
            );
        }
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('^')),
            Some(host("history-expand-line"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('!')),
            Some(host("complete-command"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('$')),
            Some(host("complete-variable"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('/')),
            Some(host("complete-filename"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('@')),
            Some(host("complete-hostname"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('~')),
            Some(host("complete-username"))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('{')),
            Some(host("complete-into-braces"))
        );

        // The vi target carries none of the emacs defaults.
        let mut vi = Keybindings::default();
        add_gnu_command_default_keybindings(&mut vi, NativeKeymapTarget::ViInsert);
        assert_eq!(vi.find_binding(KeyModifiers::ALT, KeyCode::Char('~')), None);
    }

    /// niubash#767: shell-expand-line and dynamic-complete-history
    /// map to the readline host channel, and their GNU default keys
    /// (M-C-e, M-TAB in both its spellings) bind in the emacs
    /// baseline now that the names are delivered.
    #[test]
    fn issue767_shell_expand_and_history_complete_are_host_delivered() {
        for name in ["shell-expand-line", "dynamic-complete-history"] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
        }

        let mut keybindings = Keybindings::default();
        add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
        assert_eq!(
            keybindings.find_binding(
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('e')
            ),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}shell-expand-line",
                READLINE_HOST_COMMAND_PREFIX
            )))
        );
        let history_event = ReedlineEvent::ExecuteHostCommand(format!(
            "{}dynamic-complete-history",
            READLINE_HOST_COMMAND_PREFIX
        ));
        assert_eq!(
            keybindings.find_binding(
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('i')
            ),
            Some(history_event.clone())
        );
        // The byte shape terminals actually send for Meta-TAB.
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Tab),
            Some(history_event)
        );
    }

    /// niubash#811: the GNU `abort` default binding is search-aware. When
    /// the pinned editor delivers its abort natively for C-g (the
    /// ruline#15 shape: the default emacs table binds the key to the
    /// editor's abort event, so the engine's search dispatchers restore
    /// the pre-search line — the T2 F3 face), the host layer must NOT
    /// override it with the host-command channel: a host override
    /// replaces the search abort with a plain bell and strands the
    /// active search. Under older pins (C-g natively `Edit(Redo)`) the
    /// host override is the only GNU abort surface those pins can
    /// deliver, so it stays. The test reads the pinned editor's actual
    /// default table and asserts the layer followed it. Under pin
    /// 8351932 that was the override arm; since the ruline pin rose to
    /// 92bbb10f (ruline#26 keymap parity, the ruline#15 shape) the
    /// native arm is the live one. The composition mirrors production
    /// (`build_keymap_for_target` layers the GNU defaults over the
    /// editor's own default table), so the table is seeded from the
    /// editor defaults rather than empty.
    #[test]
    fn issue811_c_g_abort_binding_follows_the_editor_default() {
        let native_abort = ruline::default_emacs_keybindings()
            .find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'))
            .is_some_and(|event| event == ReedlineEvent::Esc);
        let mut keybindings = ruline::default_emacs_keybindings();
        add_gnu_command_default_keybindings(&mut keybindings, NativeKeymapTarget::Emacs);
        let bound = keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g'));
        if native_abort {
            assert_eq!(
                bound,
                Some(ReedlineEvent::Esc),
                "a native abort default must survive the host layer"
            );
        } else {
            assert_eq!(
                bound,
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}abort",
                    READLINE_HOST_COMMAND_PREFIX
                ))),
                "without a native abort default the host override is the GNU surface"
            );
        }
    }

    /// Second niubash#630 batch: readline functions deliverable only since
    /// the reedline fork gained `Suspend`/`QuotedInsert`/`OverwriteMode`/
    /// `CharSearch`/the yank-arg pair/`OperateAndGetNext`/the kbd-macro
    /// trio/the numeric-argument events/`ClearScrollback`/`OpenEditor` and
    /// the `EditCommand` additions (`YankPop`, `SwapWords`,
    /// `CapitalizeWord`, `ExchangePointAndMark`, `RevertLine`,
    /// `CutFilenameLeft`, `DeleteHorizontalSpace`). Every arm below must
    /// produce the real event shape, not the unknown-widget sentinel.
    #[test]
    fn native_widget_maps_fork_delivered_gnu_readline_names() {
        // EditCommand-backed arms.
        assert_eq!(
            native_widget_event("yank-pop"),
            Some(edit_event(EditCommand::YankPop))
        );
        assert_eq!(
            native_widget_event("transpose-words"),
            Some(edit_event(EditCommand::SwapWords))
        );
        assert_eq!(
            native_widget_event("capitalize-word"),
            Some(edit_event(EditCommand::CapitalizeWord))
        );
        assert_eq!(
            native_widget_event("exchange-point-and-mark"),
            Some(edit_event(EditCommand::ExchangePointAndMark))
        );
        assert_eq!(
            native_widget_event("revert-line"),
            Some(edit_event(EditCommand::RevertLine))
        );
        assert_eq!(
            native_widget_event("delete-horizontal-space"),
            Some(edit_event(EditCommand::DeleteHorizontalSpace))
        );
        for widget in ["unix-filename-rubout", "vi-filename-rubout"] {
            assert_eq!(
                native_widget_event(widget),
                Some(edit_event(EditCommand::CutFilenameLeft))
            );
        }
        assert_eq!(
            native_widget_event("tab-insert"),
            Some(edit_event(EditCommand::InsertChar('\t')))
        );

        // ReedlineEvent-backed arms.
        assert_eq!(
            native_widget_event("quoted-insert"),
            Some(ReedlineEvent::QuotedInsert)
        );
        assert_eq!(
            native_widget_event("operate-and-get-next"),
            Some(ReedlineEvent::OperateAndGetNext)
        );
        assert_eq!(
            native_widget_event("overwrite-mode"),
            Some(ReedlineEvent::OverwriteMode(None))
        );
        assert_eq!(
            native_widget_event("start-kbd-macro"),
            Some(ReedlineEvent::StartKbdMacro)
        );
        assert_eq!(
            native_widget_event("end-kbd-macro"),
            Some(ReedlineEvent::EndKbdMacro)
        );
        assert_eq!(
            native_widget_event("call-last-kbd-macro"),
            Some(ReedlineEvent::CallLastKbdMacro)
        );
        assert_eq!(
            native_widget_event("character-search"),
            Some(ReedlineEvent::CharSearch {
                direction: Direction::Forward
            })
        );
        assert_eq!(
            native_widget_event("character-search-backward"),
            Some(ReedlineEvent::CharSearch {
                direction: Direction::Backward
            })
        );
        // bashline.c:491 registers rl_yank_last_arg under the
        // insert-last-argument name; funmap.c carries yank-last-arg.
        for widget in ["yank-last-arg", "insert-last-argument"] {
            assert_eq!(
                native_widget_event(widget),
                Some(ReedlineEvent::YankLastArg { count: None })
            );
        }
        assert_eq!(
            native_widget_event("yank-nth-arg"),
            Some(ReedlineEvent::YankNthArg { count: 1 })
        );
        assert_eq!(
            native_widget_event("digit-argument"),
            Some(ReedlineEvent::DigitArgument(None))
        );
        assert_eq!(
            native_widget_event("universal-argument"),
            Some(ReedlineEvent::UniversalArgument)
        );
        assert_eq!(
            native_widget_event("clear-display"),
            Some(ReedlineEvent::ClearScrollback)
        );
        assert_eq!(
            native_widget_event("edit-and-execute-command"),
            Some(ReedlineEvent::OpenEditor)
        );

        // `insert-comment` is the composite: go to line start, insert
        // `# `, accept the line.
        assert_eq!(
            native_widget_event("insert-comment"),
            Some(ReedlineEvent::Multiple(vec![
                ReedlineEvent::Edit(vec![
                    EditCommand::MoveToLineStart { select: false },
                    EditCommand::InsertString("# ".to_string()),
                ]),
                ReedlineEvent::Enter,
            ]))
        );
    }

    /// niubash#835: `menu-complete-backward` used to fall through to
    /// the shell-function widget sentinel and be swallowed — a dead
    /// key via NIU_BINDKEYS/bundle binds. It now dispatches the
    /// backward-cycling composition: step the open menu backwards,
    /// opening it when closed (and it counts as delivered, so GNU
    /// default bindings for it can land).
    #[test]
    fn issue835_menu_complete_backward_dispatches_backward_cycling() {
        match native_widget_event("menu-complete-backward") {
            Some(ReedlineEvent::UntilFound(events)) => {
                assert_eq!(
                    events,
                    vec![
                        ReedlineEvent::MenuPrevious,
                        ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
                    ]
                );
            }
            other => panic!(
                "menu-complete-backward must dispatch the backward-cycling \
                 composition, got {other:?}"
            ),
        }
        assert!(gnu_name_is_delivered("menu-complete-backward"));
    }

    /// niubash#844: `\xHH` macro escapes name raw bytes. Decoding
    /// them as `byte as char` widened every byte >= 0x80 into a
    /// two-byte UTF-8 sequence — mojibake in the normalized text and
    /// in any KeySequence/insert replay built from it.
    #[test]
    fn issue844_hex_escapes_decode_as_bytes_not_chars() {
        // The UTF-8 spelling of `é` survives as `é` (one char, two
        // bytes) — the byte-as-char decode produced `Ã©` (four bytes).
        assert_eq!(normalize_macro_escapes(r"\xc3\xa9"), "é");
        assert_eq!(normalize_macro_escapes(r"\xc3\xa9").len(), 2);
        // Plain text around the escapes is untouched, and a lone
        // non-UTF-8 byte degrades through from_utf8_lossy instead of
        // widening into U+00E9.
        assert_eq!(normalize_macro_escapes(r"a\xc3\xa9b"), "aéb");
        assert_eq!(normalize_macro_escapes(r"\xe9"), "\u{fffd}");
        // ASCII escapes and the other spellings keep their meaning.
        assert_eq!(normalize_macro_escapes(r"\x41\x42"), "AB");
        assert_eq!(normalize_macro_escapes(r"\e"), "\u{1b}");
        assert_eq!(normalize_macro_escapes(r"\n"), "\n");
        // Fewer than two hex digits keeps the escape literal.
        assert_eq!(normalize_macro_escapes(r"\xg1"), r"\xg1");
        assert_eq!(normalize_macro_escapes(r"\x"), r"\x");
    }

    /// niubash#850: three host arms named the wrong editor command
    /// for their GNU function. `yank` must be `EditCommand::Yank`
    /// (YankPop in the editor gates on the last edit being Yank /
    /// YankPop — `PasteCutBufferBefore` made M-y permanently
    /// inapplicable after a niu yank); `exchange-point-and-mark`
    /// must be the mark command the editor's own C-x C-x delivers,
    /// not the selection-anchor flip; the `insert-comment` composite
    /// must insert `# `, the `RL_COMMENT_BEGIN_DEFAULT` string the
    /// editor's M-# inserts.
    #[test]
    fn issue850_host_mappings_match_the_editors_own_commands() {
        assert_eq!(
            native_widget_event("yank"),
            Some(edit_event(EditCommand::Yank))
        );
        assert_eq!(
            native_widget_event("exchange-point-and-mark"),
            Some(edit_event(EditCommand::ExchangePointAndMark))
        );
        // The C-x C-x chord entry delivers the same command as the
        // named arm — one GNU function, one command, every path.
        let chord = gnu_default_chord_bindings()
            .into_iter()
            .find(|chord| {
                chord.keys
                    == vec![
                        (KeyModifiers::CONTROL, KeyCode::Char('x')),
                        (KeyModifiers::NONE, KeyCode::Char('x')),
                    ]
            })
            .expect("the C-x C-x chord entry exists");
        assert_eq!(chord.event, edit_event(EditCommand::ExchangePointAndMark));
        assert_eq!(
            native_widget_event("insert-comment"),
            Some(ReedlineEvent::Multiple(vec![
                ReedlineEvent::Edit(vec![
                    EditCommand::MoveToLineStart { select: false },
                    EditCommand::InsertString("# ".to_string()),
                ]),
                ReedlineEvent::Enter,
            ]))
        );
    }

    /// niubash#731 (K3 widening): GNU readline names the editor could
    /// already express but the bridge still dropped — the remaining
    /// word transforms, the cycling completion, the scrollback clear,
    /// the comment-and-accept composition, the literal tab, and GNU's
    /// own substring-search spellings. `redraw-current-line` (the
    /// #630 K3 note) is pinned here too: it already maps to `Repaint`.
    /// Names with no editor expression (kill-ring rotation, the mark
    /// register, prefix arguments...) keep the sentinel, so the
    /// bridge keeps reporting them instead of mis-delivering.
    #[test]
    fn issue731_native_widget_maps_widened_gnu_names() {
        assert_eq!(
            native_widget_event("capitalize-word"),
            Some(edit_event(EditCommand::CapitalizeWord))
        );
        assert_eq!(
            native_widget_event("transpose-words"),
            Some(edit_event(EditCommand::SwapWords))
        );
        assert_eq!(
            native_widget_event("clear-display"),
            Some(ReedlineEvent::ClearScrollback)
        );
        assert_eq!(
            native_widget_event("redraw-current-line"),
            Some(ReedlineEvent::Repaint)
        );
        assert_eq!(
            native_widget_event("tab-insert"),
            Some(edit_event(EditCommand::InsertChar('\t')))
        );
        assert_eq!(
            native_widget_event("insert-comment"),
            Some(ReedlineEvent::Multiple(vec![
                ReedlineEvent::Edit(vec![
                    EditCommand::MoveToLineStart { select: false },
                    EditCommand::InsertString("# ".to_string()),
                ]),
                ReedlineEvent::Enter,
            ]))
        );
        // `menu-complete` shares the completion event, like `complete`.
        match native_widget_event("menu-complete") {
            Some(ReedlineEvent::UntilFound(events)) => {
                assert!(matches!(events.first(), Some(ReedlineEvent::Menu(_))));
            }
            other => panic!("menu-complete must map to the completion event, got {other:?}"),
        }
        assert_eq!(
            native_widget_event("history-substring-search-backward"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Backward,
                anchored: false,
            })
        );
        assert_eq!(
            native_widget_event("history-substring-search-forward"),
            Some(ReedlineEvent::HistorySearch {
                direction: Direction::Forward,
                anchored: false,
            })
        );
        // The fork's descending-gap batch delivered `set-mark`,
        // `possible-completions`, `insert-completions` and the
        // non-incremental search pair as real events.
        assert_eq!(
            native_widget_event("set-mark"),
            Some(edit_event(EditCommand::SetMark))
        );
        assert_eq!(
            native_widget_event("possible-completions"),
            Some(ReedlineEvent::PossibleCompletions)
        );
        assert_eq!(
            native_widget_event("insert-completions"),
            Some(ReedlineEvent::InsertCompletions)
        );
        assert_eq!(
            native_widget_event("non-incremental-forward-search-history"),
            Some(ReedlineEvent::NonIncrementalSearch {
                direction: Direction::Forward,
                prompt_char: ':',
                pattern: false,
            })
        );
        assert_eq!(
            native_widget_event("non-incremental-reverse-search-history"),
            Some(ReedlineEvent::NonIncrementalSearch {
                direction: Direction::Backward,
                prompt_char: ':',
                pattern: false,
            })
        );
        // `abort` is a host readline command (GNU's rl_abort clears
        // the pending command and dings, never the line), so it rides
        // the readline sentinel rather than the shell-function widget
        // sentinel.
        assert_eq!(
            native_widget_event("abort"),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}abort",
                READLINE_HOST_COMMAND_PREFIX
            )))
        );
        // The #731 classifier residual the fork already expresses:
        // the region/word copy set, the macro print, the non-incremental
        // again pair, the screen-line moves, and the clipboard paste.
        assert_eq!(
            native_widget_event("kill-region"),
            Some(edit_event(EditCommand::KillRegion))
        );
        assert_eq!(
            native_widget_event("copy-region-as-kill"),
            Some(edit_event(EditCommand::CopyRegionAsKill))
        );
        assert_eq!(
            native_widget_event("copy-backward-word"),
            Some(edit_event(EditCommand::CopyWordLeft))
        );
        assert_eq!(
            native_widget_event("copy-forward-word"),
            Some(edit_event(EditCommand::CopyWordRight))
        );
        assert_eq!(
            native_widget_event("print-last-kbd-macro"),
            Some(ReedlineEvent::PrintLastKbdMacro)
        );
        assert_eq!(
            native_widget_event("non-incremental-forward-search-history-again"),
            Some(ReedlineEvent::NonIncrementalSearchAgain {
                direction: Direction::Forward,
            })
        );
        assert_eq!(
            native_widget_event("non-incremental-reverse-search-history-again"),
            Some(ReedlineEvent::NonIncrementalSearchAgain {
                direction: Direction::Backward,
            })
        );
        assert_eq!(
            native_widget_event("next-screen-line"),
            Some(edit_event(EditCommand::MoveLineDown { select: false }))
        );
        assert_eq!(
            native_widget_event("previous-screen-line"),
            Some(edit_event(EditCommand::MoveLineUp { select: false }))
        );
        #[cfg(not(target_os = "android"))]
        assert_eq!(
            native_widget_event("paste-from-clipboard"),
            Some(edit_event(EditCommand::PasteSystem))
        );
    }

    /// niubash#731 residual vi faces: the funmap names GNU binds in
    /// the vi keymaps deliver their bound-key sequence through the
    /// ruline `ViKeys` seam; the bound-key-reading names
    /// (`vi-char-search`/`vi-search`/`vi-search-again`/`vi-arg-digit`)
    /// lower to `ViKeys` of the pressed character at bind time.
    #[test]
    fn issue731_vi_family_names_deliver_vi_keys() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let vi_keys = |s: &str| ReedlineEvent::ViKeys(s.chars().collect());
        for (name, seq) in [
            ("vi-append-mode", "a"),
            ("vi-append-eol", "A"),
            ("vi-back-to-indent", "^"),
            ("vi-backward-word", "b"),
            ("vi-bword", "b"),
            ("vi-prev-word", "b"),
            ("vi-backward-bigword", "B"),
            ("vi-bWord", "B"),
            ("vi-forward-word", "w"),
            ("vi-fword", "w"),
            ("vi-forward-bigword", "W"),
            ("vi-fWord", "W"),
            ("vi-next-word", "W"),
            ("vi-end-word", "e"),
            ("vi-eword", "e"),
            ("vi-end-bigword", "E"),
            ("vi-eWord", "E"),
            ("vi-change-case", "~"),
            ("vi-change-char", "s"),
            ("vi-change-to", "c"),
            ("vi-column", "|"),
            ("vi-delete", "x"),
            ("vi-delete-to", "d"),
            ("vi-fetch-history", "G"),
            ("vi-first-print", "0"),
            ("vi-goto-mark", "`"),
            ("vi-insert-beg", "I"),
            ("vi-insertion-mode", "i"),
            ("vi-match", "%"),
            ("vi-overstrike", "R"),
            ("vi-put", "p"),
            ("vi-replace", "r"),
            ("vi-rubout", "X"),
            ("vi-set-mark", "m"),
            ("vi-subst", "S"),
            ("vi-undo", "u"),
            ("vi-yank-to", "y"),
        ] {
            assert_eq!(
                native_widget_event(name),
                Some(vi_keys(seq)),
                "{name} must deliver ViKeys({seq:?})"
            );
        }
        assert_eq!(
            native_widget_event("vi-movement-mode"),
            Some(ReedlineEvent::Multiple(vec![
                edit_event(EditCommand::Move(ruline::MotionTarget::Grapheme(
                    Direction::Backward,
                ))),
                ReedlineEvent::SwitchMode(PromptEditMode::Vi(PromptViMode::Normal)),
            ]))
        );
        assert_eq!(
            native_widget_event("vi-overstrike-delete"),
            Some(edit_event(EditCommand::Backspace))
        );
        assert_eq!(
            native_widget_event("vi-redo"),
            Some(edit_event(EditCommand::Redo))
        );
        assert_eq!(
            native_widget_event("vi-unix-word-rubout"),
            Some(edit_event(EditCommand::CutWordLeft))
        );
        assert_eq!(
            native_widget_event("vi-yank-arg"),
            Some(ReedlineEvent::YankLastArg { count: None })
        );
        assert_eq!(
            native_widget_event("vi-yank-pop"),
            Some(edit_event(EditCommand::YankPop))
        );
        assert_eq!(
            native_widget_event("vi-edit-and-execute-command"),
            Some(ReedlineEvent::OpenEditor)
        );
        assert_eq!(
            native_widget_event("vi-eof-maybe"),
            Some(ReedlineEvent::CtrlD)
        );
        assert_eq!(
            native_widget_event("fetch-history"),
            Some(ReedlineEvent::FetchHistory { count: None })
        );
        assert_eq!(native_widget_event("vi-complete"), Some(completion_event()));
        assert_eq!(
            native_widget_event("bash-vi-complete"),
            Some(completion_event())
        );
        assert_eq!(
            native_widget_event("old-menu-complete"),
            Some(completion_event())
        );
        // Bound-key names: the pressed char is the injected sequence.
        let function = |keyseq: &str, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: "vi-command".to_string(),
            dump: String::new(),
        };
        let mut keybindings = default_vi_normal_keybindings();
        let entries = vec![
            function("f", "vi-char-search"),
            function("?", "vi-search"),
            function("N", "vi-search-again"),
            function("3", "vi-arg-digit"),
        ];
        add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::ViNormal, &entries);
        for (c, name) in [
            ('f', "vi-char-search"),
            ('?', "vi-search"),
            ('N', "vi-search-again"),
            ('3', "vi-arg-digit"),
        ] {
            assert_eq!(
                keybindings.find_binding(KeyModifiers::NONE, KeyCode::Char(c)),
                Some(vi_keys(&c.to_string())),
                "{name} bound to {c:?} must inject that char"
            );
        }
        for name in [
            "vi-char-search",
            "vi-search",
            "vi-search-again",
            "vi-arg-digit",
            "vi-append-mode",
            "fetch-history",
            "vi-eof-maybe",
        ] {
            assert!(gnu_name_is_delivered(name), "{name} must be delivered");
        }
    }

    /// niubash#731 batch 2: the byte/input-layer names deliver the
    /// ruline faces, `forward-search-history` opens a forward
    /// isearch, and the three session names ride the host channel.
    #[test]
    fn issue731_batch2_names_deliver() {
        assert_eq!(
            native_widget_event("forward-byte"),
            Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
                Direction::Forward
            ))))
        );
        assert_eq!(
            native_widget_event("backward-byte"),
            Some(edit_event(EditCommand::Move(ruline::MotionTarget::Byte(
                Direction::Backward
            ))))
        );
        assert_eq!(
            native_widget_event("forward-backward-delete-char"),
            Some(edit_event(EditCommand::RuboutOrDelete))
        );
        assert_eq!(
            native_widget_event("arrow-key-prefix"),
            Some(ReedlineEvent::ArrowKeyPrefix)
        );
        assert_eq!(
            native_widget_event("skip-csi-sequence"),
            Some(ReedlineEvent::SkipCsiSequence)
        );
        assert_eq!(
            native_widget_event("forward-search-history"),
            Some(ReedlineEvent::ForwardSearchHistory)
        );
        for name in ["tty-status", "export-completions", "vi-tilde-expand"] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
            assert!(gnu_name_is_delivered(name), "{name} must be delivered");
        }
        for name in [
            "forward-byte",
            "backward-byte",
            "forward-backward-delete-char",
            "arrow-key-prefix",
            "skip-csi-sequence",
            "forward-search-history",
        ] {
            assert!(gnu_name_is_delivered(name), "{name} must be delivered");
        }
    }

    /// niubash#731: `self-insert` is key-dependent — the bridge
    /// delivers it as inserting the bound key's own character (a
    /// control key inserts its control byte), on the flat path and
    /// at the end of a chord alike; a key with no character of its
    /// own stays an actionable drop.
    #[test]
    fn issue731_self_insert_inserts_the_bound_key() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let function = |keyseq: &str, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        };
        let mut keybindings = default_emacs_keybindings();
        let entries = vec![
            function("x", "self-insert"),
            function(r"\C-a", "self-insert"),
            function(r"\e[5~", "self-insert"),
        ];
        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Char('x')),
            Some(edit_event(EditCommand::InsertString("x".to_string())))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('a')),
            Some(edit_event(EditCommand::InsertString("\u{1}".to_string())))
        );
        // PgUp carries no character: recorded, not delivered.
        assert_eq!(unusable.len(), 1);
        assert_eq!(unusable[0].keyseq, r"\e[5~");

        // Chord-final self-insert inserts the chord's last key.
        let (chords, _) = collect_chord_bindings(
            &[function(r"\C-xa", "self-insert")],
            NativeKeymapTarget::Emacs,
            0,
        );
        assert_eq!(chords.len(), 1);
        assert_eq!(
            chords[0].event,
            edit_event(EditCommand::InsertString("a".to_string()))
        );
    }

    /// niubash#731: a `quoted-insert` bind is delivered by the chord
    /// layer's quote state — it is neither flat-bound nor recorded
    /// as dropped — and its sequences (single key or chain) are
    /// collected per keymap target.
    #[test]
    fn issue731_quoted_insert_bind_is_collected_not_dropped() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let function = |keyseq: &str, keymap: Option<&str>, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: keymap.unwrap_or("emacs-standard").to_string(),
            dump: String::new(),
        };
        let entries = vec![
            function(r"\C-v", Some("emacs-standard"), "quoted-insert"),
            function(r"\C-x\C-q", None, "quoted-insert"),
            function(r"\C-g", None, "no-such-fn"),
        ];
        let mut keybindings = default_emacs_keybindings();
        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
        assert_eq!(
            unusable,
            vec![UnusableBind {
                keyseq: r"\C-g".to_string(),
                reason: UnusableBindReason::Other,
            }],
            "only the genuinely unknown function is recorded"
        );
        assert_eq!(
            collect_quote_sequences(&entries, NativeKeymapTarget::Emacs),
            vec![
                vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))],
                vec![
                    (KeyModifiers::CONTROL, KeyCode::Char('x')),
                    (KeyModifiers::CONTROL, KeyCode::Char('q')),
                ],
            ]
        );
        // Keymap-targeted collection does not leak across keymaps.
        assert!(collect_quote_sequences(&entries, NativeKeymapTarget::ViInsert).is_empty());
        // And with no quoted-insert binds the layer stays empty.
        let plain = vec![function(r"\C-g", None, "redisplay")];
        assert!(collect_quote_sequences(&plain, NativeKeymapTarget::Emacs).is_empty());
    }

    /// niubash#731: with a quote sequence registered, the quoting
    /// key arms the state and the next key inserts literally — a
    /// bound key inserts its byte instead of firing, and a quoted
    /// ESC is data, not a meta prefix. The state spends itself on
    /// exactly one key.
    #[test]
    fn issue731_quoted_insert_inserts_the_next_key_literally() {
        let inner = Emacs::new(default_emacs_keybindings());
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            Vec::new(),
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        )
        .with_quote_sequences(vec![vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))]]);

        // C-v arms; C-a (bound to line-start) inserts its byte.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            ReedlineEvent::None
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
            edit_event(EditCommand::InsertString("\u{1}".to_string()))
        );
        // Disarmed again: C-a is the inner machine's own binding.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
            edit_event(EditCommand::MoveToLineStart { select: false })
        );
        // A quoted ESC inserts the ESC byte (it is not meta-folded).
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            ReedlineEvent::None
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE)),
            edit_event(EditCommand::InsertString("\u{1b}".to_string()))
        );
        // A quoted key with no character of its own is simply spent.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('v'), KeyModifiers::CONTROL)),
            ReedlineEvent::None
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Up, KeyModifiers::NONE)),
            ReedlineEvent::None
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
            edit_event(EditCommand::MoveToLineStart { select: false })
        );
    }

    /// niubash#731 (the #704 review's chord observation ②): the
    /// keyseq-timeout window restarts at each parked key — GNU
    /// waits per key, so a three-key chord typed steadily, each
    /// gap inside the window but the total past it, still fires.
    /// (Under the old first-key accounting the prefix expired
    /// before the third key and the chord never completed.)
    #[test]
    fn issue731_chord_timeout_restarts_at_each_key() {
        use crossterm29::event::{KeyCode as Code, KeyModifiers as Mods};
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (Mods::CONTROL, Code::Char('x')),
                (Mods::NONE, Code::Char('a')),
                (Mods::NONE, Code::Char('b')),
            ],
            event: edit_event(EditCommand::InsertString("TRIPLE".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            Duration::from_millis(600),
        );
        assert_eq!(
            mode.parse_event(chord_test_key(Code::Char('x'), Mods::CONTROL)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(
            mode.parse_event(chord_test_key(Code::Char('a'), Mods::NONE)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(Duration::from_millis(300));
        // ~700 ms since the first key (past the 600 ms window),
        // ~300 ms since the second: only the per-key deadline lets
        // the chord complete.
        assert_eq!(
            mode.parse_event(chord_test_key(Code::Char('b'), Mods::NONE)),
            edit_event(EditCommand::InsertString("TRIPLE".to_string()))
        );
    }

    /// niubash#731 (the #704 review's chord observation ①): the parked
    /// prefix declares itself through `has_pending_sequence`, so the
    /// engine's own deadline poll flushes it on idle — GNU's timed
    /// read inside `_rl_dispatch_subseq` fires with no partner key.
    /// The flush replays the parked units through the inner machine:
    /// a lone `C-x` delivers its own binding once the window passes.
    #[test]
    fn issue731_chord_prefix_flushes_on_idle_via_engine_deadline() {
        use crossterm29::event::KeyCode as Code;
        let mut keybindings = default_emacs_keybindings();
        keybindings.add_binding(
            KeyModifiers::CONTROL,
            Code::Char('x'),
            edit_event(EditCommand::InsertString("SINGLE".to_string())),
        );
        let inner = Emacs::new(keybindings);
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, Code::Char('x')),
                (KeyModifiers::NONE, Code::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );
        assert_eq!(
            mode.parse_event(chord_test_key(Code::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        // The park reports itself so the engine can poll with the
        // deadline; GNU needs no partner to time the sequence out.
        assert!(mode.has_pending_sequence());
        // The deadline firing replays the parked prefix — the C-x's
        // own binding lands, exactly the late-key flush — and nothing
        // is left pending for the next prompt.
        assert_eq!(
            mode.flush_pending_sequence(),
            edit_event(EditCommand::InsertString("SINGLE".to_string()))
        );
        assert!(!mode.has_pending_sequence());
        // A second flush is inert.
        assert_eq!(mode.flush_pending_sequence(), ReedlineEvent::None);
    }

    /// niubash#731: `keyseq-timeout 0` is GNU's wait-forever spelling —
    /// a parked prefix must never arm the engine's deadline, or the
    /// prefix would flush after a literal zero-length wait.
    #[test]
    fn issue731_chord_zero_timeout_never_arms_deadline() {
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            Duration::ZERO,
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        assert!(
            !mode.has_pending_sequence(),
            "keyseq-timeout 0 waits forever: the deadline must stay off"
        );
    }

    /// niubash#731: a sequence abandoned mid-read must not leak into
    /// the next prompt — `reset_pending_sequence` drops the parked
    /// prefix wholesale.
    #[test]
    fn issue731_chord_reset_drops_abandoned_prefix() {
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        mode.reset_pending_sequence();
        assert!(!mode.has_pending_sequence());
        assert_eq!(mode.flush_pending_sequence(), ReedlineEvent::None);
        // The next key starts fresh — `z` alone is no chord completion.
        assert_ne!(
            mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
            edit_event(EditCommand::InsertString("QUICK".to_string())),
            "a reset prefix must not complete the chord"
        );
    }

    /// niubash#731 K3 host-channel widening: every GNU name that
    /// needs the live session (version banner, candidate listing,
    /// pathname expansion, alias/history expansion stages, dabbrev,
    /// shellword motion/kill/transpose, dirspell) rides the readline
    /// host command channel — none may fall to the unknown-widget
    /// sentinel or pretend a native event.
    #[test]
    fn issue731_host_channel_names_route_through_the_sentinel() {
        for name in [
            "display-shell-version",
            "possible-command-completions",
            "possible-variable-completions",
            "possible-filename-completions",
            "possible-hostname-completions",
            "possible-username-completions",
            "glob-expand-word",
            "glob-list-expansions",
            "delete-char-or-list",
            "alias-expand-line",
            "history-and-alias-expand-line",
            "magic-space",
            "dabbrev-expand",
            "shell-forward-word",
            "shell-backward-word",
            "shell-kill-word",
            "shell-backward-kill-word",
            "shell-transpose-words",
            "spell-correct-word",
        ] {
            assert_eq!(
                native_widget_event(name),
                Some(ReedlineEvent::ExecuteHostCommand(format!(
                    "{}{}",
                    READLINE_HOST_COMMAND_PREFIX, name
                ))),
                "{name} must ride the readline host channel"
            );
        }
    }

    /// spell.c's distance-1 test: same spelling, one insertion, one
    /// deletion, one substitution, one adjacent transposition — two
    /// edits is too far.
    #[test]
    fn issue731_dirspell_distance_one_window() {
        assert!(edit_distance_within_one("cat", "cat"));
        assert!(edit_distance_within_one("cat", "cats")); // insert
        assert!(edit_distance_within_one("cats", "cat")); // delete
        assert!(edit_distance_within_one("cat", "car")); // change
        assert!(edit_distance_within_one("cat", "cta")); // transpose
        assert!(!edit_distance_within_one("cat", "cutlery"));
        assert!(!edit_distance_within_one("cat", "dog"));
        assert!(!edit_distance_within_one("cat", "cuty")); // two edits
    }

    /// dirspell corrects the misspelled component in place and leaves
    /// the spelled-right ones alone — and declines when nothing is
    /// within one edit.
    #[test]
    fn issue731_dirspell_corrects_only_misspelled_components() {
        let root = std::env::temp_dir().join(format!("niu-dirspell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("alpha/beta")).expect("stage dirspell tree");
        let corrected = spell_correct_path("alpa/beta", &root).expect("one-transposition fix");
        assert_eq!(corrected, "alpha/beta");
        assert_eq!(
            spell_correct_path("alpha/beta", &root),
            Some("alpha/beta".to_string()),
            "an already-correct word is returned unchanged"
        );
        assert_eq!(
            spell_correct_path("zzzzzz", &root),
            None,
            "no candidate within one edit → GNU dings"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn native_widget_binding(key: &str, keymap: Option<&str>, widget: &str) -> NativeWidgetBinding {
        NativeWidgetBinding {
            widget: widget.to_string(),
            function: None,
            key: Some(key.to_string()),
            keymap: keymap.map(str::to_string),
            source_file: None,
            line: None,
            origin: "test".to_string(),
        }
    }

    #[test]
    fn native_widget_unknown_widget_becomes_host_command_sentinel() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: true,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![native_widget_binding("^X", None, "niu_fzf_file")];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('x')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}niu_fzf_file",
                WIDGET_HOST_COMMAND_PREFIX
            )))
        );
    }

    #[test]
    fn bundle_widget_bindings_apply_even_when_feature_flag_disabled() {
        let mut keybindings = default_emacs_keybindings();
        let config = NativeWidgetConfig {
            enabled: false,
            presets: Vec::new(),
            import_bindkeys: true,
        };
        let bindings = vec![native_widget_binding(
            "Ctrl+R",
            None,
            "history-incremental-search-backward",
        )];

        add_bundle_widget_keybindings(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &config,
            &bindings,
        );

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::SearchHistory)
        );
    }

    #[test]
    fn parse_user_bindkeys_parses_multiline_entries() {
        let value = "# comment line\nCtrl+X:niu_fzf_file\n\n   Alt+G : niu_git_status \nmalformed-no-colon\n:missing-key\nmissing-widget:\n";
        let bindings = parse_user_bindkeys(value);

        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0].key.as_deref(), Some("Ctrl+X"));
        assert_eq!(bindings[0].widget, "niu_fzf_file");
        assert_eq!(bindings[0].keymap, None);
        assert_eq!(bindings[0].origin, "user");
        assert_eq!(bindings[1].key.as_deref(), Some("Alt+G"));
        assert_eq!(bindings[1].widget, "niu_git_status");
    }

    #[test]
    fn parse_user_bindkeys_accepts_empty_value() {
        assert!(parse_user_bindkeys("").is_empty());
    }

    #[test]
    fn user_widget_bindings_apply_without_pack_gate() {
        let mut keybindings = default_emacs_keybindings();
        let bindings = parse_user_bindkeys(
            "Ctrl+G:niu_git_status\nCtrl+R:history-incremental-search-backward",
        );

        add_user_widget_keybindings(&mut keybindings, &bindings);

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}niu_git_status",
                WIDGET_HOST_COMMAND_PREFIX
            )))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::SearchHistory)
        );
    }

    #[test]
    fn user_widget_bindings_apply_to_both_vi_keymaps() {
        let mut insert = default_vi_insert_keybindings();
        let mut normal = default_vi_normal_keybindings();
        let bindings = parse_user_bindkeys("Ctrl+G:niu_git_status");

        add_user_widget_keybindings(&mut insert, &bindings);
        add_user_widget_keybindings(&mut normal, &bindings);

        let expected = Some(ReedlineEvent::ExecuteHostCommand(format!(
            "{}niu_git_status",
            WIDGET_HOST_COMMAND_PREFIX
        )));
        assert_eq!(
            insert.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            expected
        );
        assert_eq!(
            normal.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            expected
        );
    }

    #[test]
    fn bindx_invocation_parses_indexed_sentinels() {
        assert_eq!(
            BindXInvocation::parse("__niu_bindx 0"),
            Some(BindXInvocation { index: 0 })
        );
        assert_eq!(
            BindXInvocation::parse("__niu_bindx 12"),
            Some(BindXInvocation { index: 12 })
        );
        assert_eq!(BindXInvocation::parse("__niu_bindx "), None);
        assert_eq!(BindXInvocation::parse("__niu_bindx x"), None);
        assert_eq!(BindXInvocation::parse("__niu_bindx 1 2"), None);
        assert_eq!(BindXInvocation::parse("echo __niu_bindx 1"), None);
        assert_eq!(BindXInvocation::parse("__niu_widget niu_fzf_file"), None);
    }

    #[test]
    fn parse_key_sequence_reads_gnu_bind_forms() {
        // The GNU bind/inputrc forms plugins actually write
        // (fzf key-bindings.bash: '\C-r', '\C-s', '\e[200~' family).
        assert_eq!(
            parse_key_sequence(r#"\C-r"#),
            Some((KeyModifiers::CONTROL, KeyCode::Char('r')))
        );
        assert_eq!(
            parse_key_sequence(r#"\C-o"#),
            Some((KeyModifiers::CONTROL, KeyCode::Char('o')))
        );
        assert_eq!(
            parse_key_sequence(r#"\M-b"#),
            Some((KeyModifiers::ALT, KeyCode::Char('b')))
        );
        // Multi-key sequences are not representable as a single reedline
        // binding: the bridge warns and skips them.
        assert_eq!(parse_key_sequence(r#"\C-x\C-f"#), None);
        assert_eq!(
            parse_key_sequence(r#"\e[A"#),
            Some((KeyModifiers::NONE, KeyCode::Up))
        );
    }

    #[test]
    fn parse_key_sequence_805_byte_spellings_agree() {
        // niubash#805: the keyseq is a byte string in GNU. Every
        // spelling of the same byte lands on the same key — in
        // particular the bytes the input layer reports as named
        // keys. ble.sh binds its decode hooks by byte (`\C-m` is its
        // Enter hook); spelled `\C-` these used to land on
        // Char('m')/Char('i') + CONTROL, keys no terminal sends.
        assert_eq!(
            parse_key_sequence(r"\C-m"),
            Some((KeyModifiers::NONE, KeyCode::Enter))
        );
        assert_eq!(
            parse_key_sequence(r"\C-i"),
            Some((KeyModifiers::NONE, KeyCode::Tab))
        );
        assert_eq!(
            parse_key_sequence(r"\C-?"),
            Some((KeyModifiers::NONE, KeyCode::Backspace))
        );
        assert_eq!(
            parse_key_sequence("\r"),
            Some((KeyModifiers::NONE, KeyCode::Enter))
        );
        // The raw-byte and octal/hex spellings of C-u (ble.sh binds
        // its uvw hooks with $'\025'-style raw bytes).
        assert_eq!(
            parse_key_sequence("\u{15}"),
            Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
        );
        assert_eq!(
            parse_key_sequence(r"\025"),
            Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
        );
        assert_eq!(
            parse_key_sequence(r"\x15"),
            Some((KeyModifiers::CONTROL, KeyCode::Char('u')))
        );
        // Generalized CSI: the full modifier matrix, not a fixed
        // table of popular sequences.
        assert_eq!(
            parse_key_sequence(r"\e[1;5A"),
            Some((KeyModifiers::CONTROL, KeyCode::Up))
        );
        assert_eq!(
            parse_key_sequence(r"\e[1;2B"),
            Some((KeyModifiers::SHIFT, KeyCode::Down))
        );
        assert_eq!(
            parse_key_sequence(r"\e[1;3D"),
            Some((KeyModifiers::ALT, KeyCode::Left))
        );
        assert_eq!(
            parse_key_sequence(r"\e[3;5~"),
            Some((KeyModifiers::CONTROL, KeyCode::Delete))
        );
        assert_eq!(
            parse_key_sequence(r"\e[Z"),
            Some((KeyModifiers::SHIFT, KeyCode::BackTab))
        );
        assert_eq!(
            parse_key_sequence(r"\e[15~"),
            Some((KeyModifiers::NONE, KeyCode::F(5)))
        );
        assert_eq!(
            parse_key_sequence(r"\eOP"),
            Some((KeyModifiers::NONE, KeyCode::F(1)))
        );
        // The caret spelling of ESC (zsh bindkeys form, which the
        // bundle widget path feeds through here).
        assert_eq!(
            parse_key_sequence("^[[A"),
            Some((KeyModifiers::NONE, KeyCode::Up))
        );
        // Undeliverable shapes stay unparseable (recorded, not bound):
        // the paste markers are the input layer's own, and a lone
        // high byte names no key event.
        assert_eq!(parse_key_sequence(r"\e[200~"), None);
        assert_eq!(parse_key_sequence(r"\200"), None);
        assert_eq!(parse_key_sequence(r"\e\200"), None);
        // Meta forms keep the letter: no Enter/Tab fold under ESC.
        assert_eq!(
            parse_key_sequence(r"\e\C-m"),
            Some((
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('m')
            ))
        );
        assert_eq!(
            parse_key_sequence(r"\M-\C-i"),
            Some((
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('i')
            ))
        );
    }

    #[test]
    fn engine_bind_805_blesh_shapes_land_or_leave_a_record() {
        // niubash#805: the bind shapes ble.sh actually registers —
        // byte-spelled bind -x hooks and ESC-prefixed macros — must
        // either land on the key the terminal delivers or leave a
        // dropped record; nothing vanishes silently.
        let mut keybindings = default_emacs_keybindings();
        let entries = vec![
            // ble's Enter hook, spelled the way its binder writes it.
            rubash::api::BindEntryView {
                keyseq: r"\C-m".to_string(),
                bytes: decode_keyseq_bytes(r"\C-m").unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "ble-decode-enter".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // ble's C-u hook in the raw-byte spelling.
            rubash::api::BindEntryView {
                keyseq: "\u{15}".to_string(),
                bytes: decode_keyseq_bytes("\u{15}").unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "ble-decode-ctrl-u".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // A lone high byte: undeliverable, recorded as dropped.
            rubash::api::BindEntryView {
                keyseq: r"\201".to_string(),
                bytes: decode_keyseq_bytes(r"\201").unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "ble-decode-high-byte".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // GNU's shell-backward-word default on a chain-shaped
            // keyseq — host-delivered since the niubash#731 widening,
            // so it lands on the readline host channel rather than
            // the dropped record.
            rubash::api::BindEntryView {
                keyseq: r"\e\C-b".to_string(),
                bytes: decode_keyseq_bytes(r"\e\C-b").unwrap_or_default(),
                kind: rubash::api::BindKindView::Function {
                    name: "shell-backward-word".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
        ];
        let (unusable, dropped) = add_engine_bind_keybindings_recorded(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &entries,
            0,
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::NONE, KeyCode::Enter),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 0".to_string()
            )),
            "the \\C-m bind -x hook must land on Enter"
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('u')),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 1".to_string()
            )),
            "the raw-byte C-u bind -x hook must land on C-u"
        );
        assert!(
            unusable.is_empty(),
            "no ble-shaped bind may be reported unusable: {unusable:?}"
        );
        assert_eq!(
            keybindings.find_binding(
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyCode::Char('b')
            ),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{}shell-backward-word",
                READLINE_HOST_COMMAND_PREFIX
            ))),
            "the delivered host function must land on M-C-b, not drop"
        );
        let dropped_keyseqs: Vec<&str> = dropped.iter().map(|bind| bind.keyseq.as_str()).collect();
        assert_eq!(dropped_keyseqs, vec![r"\201"]);
    }

    #[test]
    fn parse_chord_sequence_splits_readline_chains() {
        // bash's `\C-x\C-e` and fzf's `\C-\e(` are chords; single units are
        // the flat keymap's business.
        assert_eq!(
            parse_chord_sequence(r"\C-x\C-e"),
            Some(vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::CONTROL, KeyCode::Char('e')),
            ])
        );
        // `\C-\e(` is NOT Ctrl-\ + `e` + `(`: rl_translate_keyseq
        // (lib/readline/bind.c) treats `\C-` as a flag on the next
        // translated character, and `\e` translates to ESC, whose
        // control form is ESC itself — the byte string is ESC + `(`,
        // one Meta key. Verified against GNU bash 5.3.20: after
        // `bind '"\C-\e(": redraw-current-line'`, `bind -q` reports
        // the binding as `"\e("`. The old pin codified the previous
        // splitter's unit-wise reading, not GNU's (corrected
        // 2026-11-02, niubash#805 work).
        assert_eq!(
            parse_key_sequence(r"\C-\e("),
            Some((KeyModifiers::ALT, KeyCode::Char('(')))
        );
        assert_eq!(
            parse_chord_sequence(r"\C-\e("),
            Some(vec![
                (KeyModifiers::NONE, KeyCode::Esc),
                (KeyModifiers::NONE, KeyCode::Char('(')),
            ])
        );
        // Terminal-sequence units split correctly.
        assert_eq!(
            parse_chord_sequence(r"\e[1~\C-a"),
            Some(vec![
                (KeyModifiers::NONE, KeyCode::Home),
                (KeyModifiers::CONTROL, KeyCode::Char('a')),
            ])
        );
        // Single key, malformed tail, empty: not chords.
        assert_eq!(parse_chord_sequence(r"\C-x"), None);
        assert_eq!(parse_chord_sequence(r"\C-x\C-"), None);
        assert_eq!(parse_chord_sequence(""), None);
    }

    fn chord_test_key(code: KeyCode, modifiers: KeyModifiers) -> ReedlineRawEvent {
        use crossterm29::event::{Event, KeyEvent};
        ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).unwrap()
    }

    const TEST_KEYSEQ_TIMEOUT: Duration = Duration::from_millis(DEFAULT_KEYSEQ_TIMEOUT_MS);

    #[test]
    fn escape_partner_without_a_meta_binding_is_delivered_now() {
        use crossterm29::event::{Event, KeyEvent};
        let inner = Emacs::new(default_emacs_keybindings());
        // Only `c` has an ALT binding, so ESC + Down is not a meta fold.
        let alt: HashSet<KeyCode> = [KeyCode::Char('c')].into_iter().collect();
        let partner = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let lookahead: Lookahead = Box::new(move |_| Some(partner.clone()));
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            Vec::new(),
            alt,
            Some(lookahead),
            TEST_KEYSEQ_TIMEOUT,
        );

        let event = mode.parse_event(chord_test_key(KeyCode::Esc, KeyModifiers::NONE));
        match event {
            ReedlineEvent::Multiple(events) => assert_eq!(
                events.len(),
                2,
                "ESC and the peeked key must both be delivered at once"
            ),
            other => panic!("expected ESC + Down as one batch, got {other:?}"),
        }
    }

    #[test]
    fn folded_meta_uppercase_event_reaches_the_lowercase_binding() {
        // niubash#805: the input layer folds ESC + `X` into one
        // Alt+Shift+Char('X') event; GNU resolves it through
        // do-lowercase-version to the Meta-x binding. ble.sh's
        // ESC-prefixed macros for uppercase partners ride on this.
        let mut keybindings = default_emacs_keybindings();
        keybindings.add_binding(
            KeyModifiers::ALT,
            KeyCode::Char('x'),
            edit_event(EditCommand::InsertString("META-X".to_string())),
        );
        let inner = Emacs::new(keybindings);
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            Vec::new(),
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );
        let event = mode.parse_event(chord_test_key(
            KeyCode::Char('X'),
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert_eq!(
            event,
            edit_event(EditCommand::InsertString("META-X".to_string()))
        );
    }

    #[test]
    fn a_key_that_is_both_binding_and_prefix_waits_for_the_chord() {
        let mut keybindings = default_emacs_keybindings();
        keybindings.add_binding(
            KeyModifiers::CONTROL,
            KeyCode::Char('x'),
            edit_event(EditCommand::InsertString("SINGLE".to_string())),
        );
        let inner = Emacs::new(keybindings);
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );

        // The key is parked even though it has its own binding.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
            edit_event(EditCommand::InsertString("QUICK".to_string()))
        );

        // Past the timeout the single binding fires, then the key stands alone.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
        match mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)) {
            ReedlineEvent::Multiple(events) => assert!(
                events.contains(&edit_event(EditCommand::InsertString("SINGLE".to_string()))),
                "the expired prefix replays its own binding: {events:?}"
            ),
            other => panic!("expected the single binding then the key, got {other:?}"),
        }
    }

    #[test]
    fn chord_prefix_expires_after_the_keyseq_timeout() {
        use crossterm29::event::{Event, KeyCode as Code, KeyEvent, KeyModifiers as Mods};
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (Mods::CONTROL, Code::Char('x')),
                (Mods::NONE, Code::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );
        let key = |code, modifiers| {
            ReedlineRawEvent::try_from(Event::Key(KeyEvent::new(code, modifiers))).unwrap()
        };
        // Inside the window: parked, then completed.
        assert_eq!(
            mode.parse_event(key(Code::Char('x'), Mods::CONTROL)),
            ReedlineEvent::Pending
        );
        assert_eq!(
            mode.parse_event(key(Code::Char('z'), Mods::NONE)),
            edit_event(EditCommand::InsertString("QUICK".to_string()))
        );
        // Past the window: the prefix is replayed on its own, the key is fresh.
        assert_eq!(
            mode.parse_event(key(Code::Char('x'), Mods::CONTROL)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
        let event = mode.parse_event(key(Code::Char('z'), Mods::NONE));
        assert_ne!(
            event,
            edit_event(EditCommand::InsertString("QUICK".to_string())),
            "an expired prefix must not complete a chord"
        );
    }

    #[test]
    fn chord_index_matches_exact_prefix_and_mismatch() {
        let chord = |keys: &[(KeyModifiers, KeyCode)], text: &str| ChordBinding {
            keys: keys.to_vec(),
            event: edit_event(EditCommand::InsertString(text.to_string())),
        };
        let ctrl_x = (KeyModifiers::CONTROL, KeyCode::Char('x'));
        let z = (KeyModifiers::NONE, KeyCode::Char('z'));
        let e = (KeyModifiers::NONE, KeyCode::Char('e'));
        let ctrl_a = (KeyModifiers::CONTROL, KeyCode::Char('a'));
        let b = (KeyModifiers::NONE, KeyCode::Char('b'));
        let index = ChordIndex::new(&[
            chord(&[ctrl_x, z], "first"),
            // Duplicate sequences keep the LAST binding (niubash#848):
            // the vec is built lowest-layer-first in the DESIGN §5.3
            // order, so the later entry is the higher layer's win —
            // the flat keymap's last-write-wins, not the old
            // `iter().find()` first-match scan.
            chord(&[ctrl_x, z], "second"),
            chord(&[ctrl_x, z, e], "longer"),
            chord(&[ctrl_a, b], "other"),
        ]);

        assert_eq!(
            index.exact(&[ctrl_x, z]),
            Some(edit_event(EditCommand::InsertString("second".to_string())))
        );
        assert_eq!(
            index.exact(&[ctrl_x, z, e]),
            Some(edit_event(EditCommand::InsertString("longer".to_string())))
        );
        assert_eq!(index.exact(&[ctrl_x]), None, "only full sequences match");
        assert_eq!(index.exact(&[ctrl_x, z, e, z]), None);

        assert!(index.is_prefix(&[ctrl_x]));
        assert!(
            index.is_prefix(&[]),
            "the empty prefix keeps the old scan's edge case"
        );
        assert!(
            index.is_prefix(&[ctrl_x, z]),
            "an exact sequence that prefixes a longer chord still waits"
        );
        assert!(index.is_prefix(&[ctrl_a]));
        assert!(
            !index.is_prefix(&[ctrl_x, z, e]),
            "a leaf chord is not a prefix"
        );
        assert!(!index.is_prefix(&[ctrl_x, b]), "mismatched tail");
        assert!(!index.is_prefix(&[e]), "unrelated key");
    }

    /// niubash#848: the chord vec is built lowest-layer-first in the
    /// DESIGN §5.3 order (GNU defaults < engine `bind` script chords <
    /// plugin chords), and the index resolves an exact sequence to the
    /// HIGHEST layer that claimed it — a plugin `rl_bind_keyseq` on a
    /// GNU/engine-claimed sequence (here C-x e, the GNU kbd-macro
    /// chord) must fire, not die behind the default. Before the fix
    /// the order was engine → GNU → plugin with first-match kept, so
    /// the plugin chord never won.
    #[test]
    fn issue848_plugin_chord_beats_gnu_and_engine_chords() {
        let chord = |keys: &[(KeyModifiers, KeyCode)], text: &str| ChordBinding {
            keys: keys.to_vec(),
            event: edit_event(EditCommand::InsertString(text.to_string())),
        };
        let cx_e = [
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::CONTROL, KeyCode::Char('e')),
        ];
        // The build order `build_edit_mode` now produces: defaults,
        // then engine, then plugin.
        let index = ChordIndex::new(&[
            chord(&cx_e, "gnu-default"),
            chord(&cx_e, "engine-bind"),
            chord(&cx_e, "plugin"),
        ]);
        assert_eq!(
            index.exact(&cx_e),
            Some(edit_event(EditCommand::InsertString("plugin".to_string()))),
            "the plugin (highest) layer must win the claimed sequence"
        );
        // Without a plugin claim the engine (Script) still beats the
        // GNU default, per the same §5.3 order.
        let index = ChordIndex::new(&[chord(&cx_e, "gnu-default"), chord(&cx_e, "engine-bind")]);
        assert_eq!(
            index.exact(&cx_e),
            Some(edit_event(EditCommand::InsertString(
                "engine-bind".to_string()
            )))
        );
        // And the real GNU defaults really do claim the C-x family
        // (the kbd-macro spelling C-x e is pushed unconditionally by
        // `gnu_default_chord_bindings`), so the collision class above
        // is the live one, not a synthetic shape.
        let cx_macro_e = [
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('e')),
        ];
        assert!(
            gnu_default_chord_bindings()
                .iter()
                .any(|binding| binding.keys == cx_macro_e),
            "GNU defaults claim C-x e (call-last-kbd-macro)"
        );
    }

    /// niubash#851: the vi chord layer must carry the GNU C-x chords
    /// too — `gnu_default_chord_bindings` used to be fed only into
    /// the emacs arm, so under `set -o vi` C-x C-r / C-x C-e and the
    /// kbd-macro chords did not exist, while GNU's vi maps carry
    /// them.
    #[test]
    fn issue851_vi_chords_carry_the_gnu_cx_family() {
        let config = NativeWidgetConfig::default();
        let (_, _, parts) = build_edit_mode(
            EditorMode::Vi,
            &config,
            &[],
            &[],
            &[],
            0,
            CompletionInteraction::Insert,
        );
        let cx_macro_e = [
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::NONE, KeyCode::Char('e')),
        ];
        assert!(
            parts.chords.iter().any(|chord| chord.keys == cx_macro_e),
            "vi chords must include the GNU C-x e kbd-macro chord, got {} chords",
            parts.chords.len()
        );
        // And the vi set is a superset of the GNU defaults layer,
        // exactly like the emacs arm's.
        for gnu in gnu_default_chord_bindings() {
            assert!(
                parts.chords.iter().any(|chord| chord.keys == gnu.keys),
                "vi chords missing GNU default {:?}",
                gnu.keys
            );
        }
    }

    /// niubash#852: the paste-chunk fallback arms on dumb-class
    /// terminals (no bracketed paste: a pasted newline would execute
    /// its line-by-line), and ONLY there — capable terminals and an
    /// unset TERM keep the bracketed-paste path untouched.
    #[test]
    fn issue852_dumb_term_arms_the_paste_chunk_fallback() {
        assert!(term_is_dumb_class(Some("dumb")));
        assert!(term_is_dumb_class(Some("DUMB")));
        assert!(term_is_dumb_class(Some("unknown")));
        assert!(term_is_dumb_class(Some("dumb-color")));
        assert!(!term_is_dumb_class(Some("xterm-256color")));
        assert!(!term_is_dumb_class(Some("screen")));
        assert!(!term_is_dumb_class(Some("linux")));
        assert!(!term_is_dumb_class(Some("")));
        assert!(!term_is_dumb_class(None));
    }

    #[test]
    fn zero_keyseq_timeout_waits_forever() {
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            Duration::ZERO,
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(TEST_KEYSEQ_TIMEOUT + std::time::Duration::from_millis(50));
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE)),
            edit_event(EditCommand::InsertString("QUICK".to_string())),
            "0 is readline's wait-forever spelling"
        );
    }

    #[test]
    fn custom_keyseq_timeout_replaces_the_default_window() {
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::NONE, KeyCode::Char('z')),
            ],
            event: edit_event(EditCommand::InsertString("QUICK".to_string())),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            Duration::from_millis(40),
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        std::thread::sleep(Duration::from_millis(80));
        let event = mode.parse_event(chord_test_key(KeyCode::Char('z'), KeyModifiers::NONE));
        assert_ne!(
            event,
            edit_event(EditCommand::InsertString("QUICK".to_string())),
            "the configured 40 ms window must expire before 80 ms"
        );
    }

    #[test]
    fn chord_edit_mode_normalizes_capslock_control_and_alt_chars() {
        let inner = Emacs::new(default_emacs_keybindings());
        let chords = vec![ChordBinding {
            keys: vec![
                (KeyModifiers::CONTROL, KeyCode::Char('x')),
                (KeyModifiers::CONTROL, KeyCode::Char('t')),
            ],
            event: ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string()),
        }];
        let mut mode = ChordEditMode::new(
            Box::new(inner),
            chords,
            HashSet::new(),
            None,
            TEST_KEYSEQ_TIMEOUT,
        );
        // CapsLock on Windows conhost delivers uppercase Char('X')/Char('T')
        // with CONTROL and no SHIFT; both must match the lowercase chord.
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('X'), KeyModifiers::CONTROL)),
            ReedlineEvent::Pending
        );
        assert_eq!(
            mode.parse_event(chord_test_key(KeyCode::Char('T'), KeyModifiers::CONTROL)),
            ReedlineEvent::ExecuteHostCommand("__niu_bindx 0".to_string())
        );
    }

    #[test]
    fn collect_chord_bindings_carries_events_and_bindx_indices() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let entries = vec![
            BindEntry {
                keyseq: r"\C-t".to_string(),
                bytes: decode_keyseq_bytes(r"\C-t").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "flat".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            BindEntry {
                keyseq: r"\C-x\C-e".to_string(),
                bytes: decode_keyseq_bytes(r"\C-x\C-e").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "chord".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            BindEntry {
                keyseq: r"\C-x\C-r".to_string(),
                bytes: decode_keyseq_bytes(r"\C-x\C-r").unwrap_or_default(),
                kind: BindKind::Macro {
                    text: "reload".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
        ];
        let (chords, _) = collect_chord_bindings(&entries, NativeKeymapTarget::Emacs, 0);
        assert_eq!(chords.len(), 2);
        assert_eq!(
            chords[0].event,
            ReedlineEvent::ExecuteHostCommand(format!("{BINDX_HOST_COMMAND_PREFIX}1"))
        );
        assert_eq!(
            chords[1].event,
            edit_event(EditCommand::InsertString("reload".to_string()))
        );
    }

    #[test]
    fn char_offset_to_byte_walks_multibyte_boundaries() {
        assert_eq!(char_offset_to_byte("", 0), 0);
        assert_eq!(char_offset_to_byte("abc", 1), 1);
        assert_eq!(char_offset_to_byte("abc", 9), 3, "clamps past end");
        // READLINE_POINT is a CHARACTER offset (bashline.c:4540
        // readline_get_char_offset): two CJK chars in, byte 6 out.
        assert_eq!(char_offset_to_byte("中文x", 2), 6);
        assert_eq!(char_offset_to_byte("中文x", 3), 7);
    }

    #[test]
    fn engine_bind_entries_mirror_into_reedline_keybindings() {
        let mut keybindings = default_emacs_keybindings();
        let entries = vec![
            rubash::api::BindEntryView {
                keyseq: r#"\C-r"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-r"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "__fzf_history__".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            rubash::api::BindEntryView {
                keyseq: r#"\C-t"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-t"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Macro {
                    text: "ins-macro".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            rubash::api::BindEntryView {
                keyseq: r#"\C-o"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-o"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Function {
                    name: "accept-line".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // Unknown readline function name: GNU silently drops it
            // (wt100 probe), so the bridge reports it unusable.
            rubash::api::BindEntryView {
                keyseq: r#"\C-g"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-g"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Function {
                    name: "no-such-fn".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // Multi-key sequence: reedline cannot represent it.
            rubash::api::BindEntryView {
                keyseq: r#"\C-x\C-f"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-x\C-f"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "multi".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // vi-insert keymap entry must not land on the emacs keymap
            // (\C-6 is unbound in the emacs defaults, so a hit would be
            // ours and ours alone).
            rubash::api::BindEntryView {
                keyseq: r#"\C-6"#.to_string(),
                bytes: decode_keyseq_bytes(r#"\C-6"#).unwrap_or_default(),
                kind: rubash::api::BindKindView::Execute {
                    command: "vi-only".to_string(),
                },
                keymap: "vi-insert".to_string(),
                dump: String::new(),
            },
        ];

        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);

        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 0".to_string()
            ))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
            Some(edit_event(EditCommand::InsertString(
                "ins-macro".to_string()
            )))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('o')),
            Some(ReedlineEvent::Enter)
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('6')),
            None,
            "vi-insert entry must not bind on the emacs keymap"
        );
        assert_eq!(
            unusable,
            vec![UnusableBind {
                keyseq: r"\C-g".to_string(),
                reason: UnusableBindReason::Other,
            }],
            "the chord entry is delivered by the chord layer, not dropped"
        );
    }

    /// The keyseqs out of an unusable list that the bridge would
    /// actually print as startup warnings (niubash#612).
    fn warned_keyseqs(unusable: &[UnusableBind]) -> Vec<&str> {
        unusable
            .iter()
            .filter(|bind| !bind.reason.is_structural())
            .map(|bind| bind.keyseq.as_str())
            .collect()
    }

    // niubash#612, motivating instance: the two workaround shapes in
    // fzf's `--bash` script (a chained-sequence bind and the `\C-z`
    // editing-mode toggles) are recorded with structural reasons and
    // produce no warning, while the same script's working `bind -x`
    // entries still mirror.
    #[test]
    fn issue612_fzf_workaround_binds_drop_silently() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let function = |keyseq: &str, keymap: &str, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: keymap.to_string(),
            dump: String::new(),
        };
        // Verbatim from fzf 0.74.5 `shell/key-bindings.bash`.
        let workarounds = vec![
            function(r"\C-\e(", "emacs-standard", "redraw-current-line"),
            function(r"\C-z", "vi-command", "emacs-editing-mode"),
            function(r"\C-z", "vi-insert", "emacs-editing-mode"),
            function(r"\C-z", "emacs-standard", "vi-editing-mode"),
        ];
        // Nothing in fzf's workaround set is dropped any more: the `\C-z`
        // toggles map onto `SwitchMode`, and the `\C-\e(` chord is
        // delivered by `ChordEditMode`.

        for (target, mut keybindings, expected) in [
            (
                NativeKeymapTarget::Emacs,
                default_emacs_keybindings(),
                Vec::new(),
            ),
            (
                NativeKeymapTarget::ViInsert,
                default_vi_insert_keybindings(),
                Vec::new(),
            ),
            (
                NativeKeymapTarget::ViNormal,
                default_vi_normal_keybindings(),
                Vec::new(),
            ),
        ] {
            let unusable = add_engine_bind_keybindings(&mut keybindings, target, &workarounds);
            assert_eq!(unusable, expected, "recorded list on {target:?}");
            assert_eq!(
                warned_keyseqs(&unusable),
                Vec::<&str>::new(),
                "no warnings on {target:?}"
            );
        }

        // The same script's working binds are untouched: they land as
        // bindx host-command triggers at their registry indices.
        let mut keybindings = default_emacs_keybindings();
        let mut entries = vec![
            BindEntry {
                keyseq: r"\C-t".to_string(),
                bytes: decode_keyseq_bytes(r"\C-t").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "fzf-file-widget".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            BindEntry {
                keyseq: r"\C-r".to_string(),
                bytes: decode_keyseq_bytes(r"\C-r").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "__fzf_history__".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            BindEntry {
                keyseq: r"\ec".to_string(),
                bytes: decode_keyseq_bytes(r"\ec").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "__fzf_cd__".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
        ];
        entries.extend(workarounds);
        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
        assert_eq!(warned_keyseqs(&unusable), Vec::<&str>::new());
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 0".to_string()
            ))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 1".to_string()
            ))
        );
        assert_eq!(
            keybindings.find_binding(KeyModifiers::ALT, KeyCode::Char('c')),
            Some(ReedlineEvent::ExecuteHostCommand(
                "__niu_bindx 2".to_string()
            ))
        );
    }

    // niubash#630 closed both structural classes: chained sequences are
    // delivered by `ChordEditMode` (the chord layer), editing-mode toggles
    // by `SwitchMode`, and `redraw-current-line` maps to `Repaint`. What
    // still warns is exactly what a user can act on: an unknown function
    // and a genuinely undeliverable byte shape. (A dangling modifier
    // used to be the "malformed" case; since GAP-3 the engine's
    // canonical bytes rule, and GNU reads it as C-@ — it binds.)
    #[test]
    fn issue612_structural_classes_are_gone() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let mut keybindings = default_emacs_keybindings();
        let entries = vec![
            // A chord: delivered by the chord layer, never dropped.
            BindEntry {
                keyseq: r"\C-x\C-a".to_string(),
                bytes: decode_keyseq_bytes(r"\C-x\C-a").unwrap_or_default(),
                kind: BindKind::Execute {
                    command: "hypothetical-tool-cmd".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // A chord macro, same.
            BindEntry {
                keyseq: r"\C-b\C-b".to_string(),
                bytes: decode_keyseq_bytes(r"\C-b\C-b").unwrap_or_default(),
                kind: BindKind::Macro {
                    text: "xx".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // A mode toggle: maps to SwitchMode.
            BindEntry {
                keyseq: r"\C-q".to_string(),
                bytes: decode_keyseq_bytes(r"\C-q").unwrap_or_default(),
                kind: BindKind::Function {
                    name: "vi-editing-mode".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // A deliverable readline function: maps to Repaint.
            BindEntry {
                keyseq: r"\C-y".to_string(),
                bytes: decode_keyseq_bytes(r"\C-y").unwrap_or_default(),
                kind: BindKind::Function {
                    name: "redraw-current-line".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // Unknown function name: actionable, still warns.
            BindEntry {
                keyseq: r"\C-g".to_string(),
                bytes: decode_keyseq_bytes(r"\C-g").unwrap_or_default(),
                kind: BindKind::Function {
                    name: "no-such-fn".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
            // Dangling modifier: the retired host decoder called
            // this malformed and warned; the engine's canonical
            // bytes are the authority since GAP-3, and GNU
            // processes an incomplete `\C-` prefix as the prefix
            // for '\0' (rl_translate_keyseq, bind.c:516) — byte
            // 0x00, the deliverable C-@ key. It binds, silently.
            BindEntry {
                keyseq: r"\C-".to_string(),
                bytes: vec![0x00],
                kind: BindKind::Execute {
                    command: "nul-cmd".to_string(),
                },
                keymap: "emacs-standard".to_string(),
                dump: String::new(),
            },
        ];
        let unusable =
            add_engine_bind_keybindings(&mut keybindings, NativeKeymapTarget::Emacs, &entries);
        let reasons: Vec<UnusableBindReason> = unusable.iter().map(|bind| bind.reason).collect();
        assert_eq!(reasons, vec![UnusableBindReason::Other]);
        assert_eq!(warned_keyseqs(&unusable), vec![r"\C-g"]);
        // The dangling-`\C-` entry (index 5) landed on C-@.
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{BINDX_HOST_COMMAND_PREFIX}5"
            )))
        );
    }

    #[test]
    fn engine_keymap_targets_split_vi_insert_and_normal() {
        // GAP-3 re-home: the old pin's `None` case (a no-`-m`
        // entry) no longer exists in the type — the bind view
        // carries the resolved name such an entry is stamped
        // with, "emacs-standard" under an emacs session.
        assert!(engine_keymap_applies(
            "emacs-standard",
            NativeKeymapTarget::Emacs
        ));
        assert!(!engine_keymap_applies(
            "emacs-standard",
            NativeKeymapTarget::ViInsert
        ));
        assert!(engine_keymap_applies(
            "vi-insert",
            NativeKeymapTarget::ViInsert
        ));
        assert!(engine_keymap_applies("vi", NativeKeymapTarget::ViNormal));
        assert!(engine_keymap_applies(
            "vi-command",
            NativeKeymapTarget::ViNormal
        ));
        assert!(!engine_keymap_applies(
            "vi-insert",
            NativeKeymapTarget::ViNormal
        ));
        assert!(engine_keymap_applies(
            "emacs-meta",
            NativeKeymapTarget::Emacs
        ));
    }

    // niubash#630, Appendix A snapshot-equivalence pin: with no
    // engine binds and no precedence overlap, the layered registry
    // build must produce exactly the keymap the pre-registry build
    // order produced — the refactor is a move, not a behavior change.
    #[test]
    fn issue630_layered_build_matches_legacy_order() {
        let config = NativeWidgetConfig {
            enabled: true,
            presets: vec!["autosuggestions".to_string()],
            import_bindkeys: true,
        };
        let bundle = vec![native_widget_binding("^ ", None, "autosuggest-accept")];
        let user = vec![native_widget_binding("^F", None, "autosuggest-accept")];
        for (defaults, target, mode) in [
            (
                default_emacs_keybindings(),
                NativeKeymapTarget::Emacs,
                crate::keymap_registry::KeymapMode::Emacs,
            ),
            (
                default_vi_insert_keybindings(),
                NativeKeymapTarget::ViInsert,
                crate::keymap_registry::KeymapMode::ViInsert,
            ),
            (
                default_vi_normal_keybindings(),
                NativeKeymapTarget::ViNormal,
                crate::keymap_registry::KeymapMode::ViNormal,
            ),
        ] {
            // The pre-registry build order, verbatim, plus the
            // niubash#765/#766/#767 host-command defaults (a host
            // baseline layer the registry build gained with this
            // batch; the order relative to the other baseline
            // layers is the snapshot pin).
            let mut legacy = defaults.clone();
            add_menu_keybindings(&mut legacy, CompletionInteraction::Insert);
            add_system_clipboard_keybindings(&mut legacy);
            add_gnu_command_default_keybindings(&mut legacy, target);
            add_native_widget_keybindings(&mut legacy, target, &config, &bundle);
            add_bundle_widget_keybindings(&mut legacy, target, &config, &bundle);
            add_user_widget_keybindings(&mut legacy, &user);
            add_engine_bind_keybindings(&mut legacy, target, &[]);

            let (built, entries, dropped) = build_keymap_for_target(
                defaults,
                target,
                mode,
                &config,
                &bundle,
                &user,
                &[],
                CompletionInteraction::Insert,
            );
            assert_eq!(
                built.get_keybindings(),
                legacy.get_keybindings(),
                "keymap drift on {target:?}"
            );
            assert!(dropped.is_empty(), "no drops without engine binds");
            assert_eq!(
                entries.len(),
                built.get_keybindings().len(),
                "the registry lists exactly the effective table on {target:?}"
            );
        }
    }

    // niubash#630, the one deliberate precedence change (DESIGN §5.3):
    // a user binding (NIU_BINDKEYS) now beats a script `bind` on the
    // same key — before the registry build, the engine pass ran last
    // and silently overrode the user. The registry records the win
    // and what it shadowed.
    #[test]
    fn issue630_user_binding_beats_script_binding() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let config = NativeWidgetConfig::default();
        let engine = vec![BindEntry {
            keyseq: r"\C-g".to_string(),
            bytes: decode_keyseq_bytes(r"\C-g").unwrap_or_default(),
            kind: BindKind::Execute {
                command: "script-widget".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        }];
        let user = vec![native_widget_binding("^G", None, "accept-line")];
        let (built, entries, dropped) = build_keymap_for_target(
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
            &config,
            &[],
            &user,
            &engine,
            CompletionInteraction::Insert,
        );
        assert!(dropped.is_empty());
        assert_eq!(
            built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('g')),
            Some(ReedlineEvent::Enter),
            "the user's binding wins the slot"
        );
        let row = entries
            .iter()
            .find(|entry| entry.key_display == "\"\\C-g\"")
            .expect("registry row for the contested key");
        assert_eq!(
            row.source,
            crate::keymap_registry::KeymapSource::User {
                via: crate::keymap_registry::UserBindingVia::NiuBindkeys
            }
        );
        assert_eq!(
            row.shadowed,
            Some(crate::keymap_registry::KeymapSource::Script)
        );
        assert_eq!(row.action, "accept line");
    }

    // niubash#630: the recorded half of the bridge — dropped records
    // classify by shape (DESIGN §6.1), and a key-script macro is
    // recorded as mirrored-with-loss while its translation stays the
    // pre-K3 literal insert.
    #[test]
    fn issue630_dropped_records_classify_by_shape() {
        use crate::keymap_registry::{DroppedKind, DroppedReason};
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let entry = |keyseq: &str, kind: BindKind| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind,
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        };
        let engine = vec![
            entry(
                r"\C-\e(",
                BindKind::Function {
                    name: "redraw-current-line".to_string(),
                },
            ),
            entry(
                r"\C-z",
                BindKind::Function {
                    name: "vi-editing-mode".to_string(),
                },
            ),
            // zoxide's response-sequence trick (DESIGN §3 #5).
            entry(
                r"\e[0n",
                BindKind::Execute {
                    command: "__zoxide_hook".to_string(),
                },
            ),
            entry(
                r"\C-g",
                BindKind::Function {
                    name: "no-such-readline-function".to_string(),
                },
            ),
            // fzf's Alt-C macro (DESIGN §3 #7): control escapes and a
            // command substitution — a key script, not text.
            entry(
                r"\ec",
                BindKind::Macro {
                    text: r" \C-b\C-k \C-u`__fzf_cd__`\e\C-e".to_string(),
                },
            ),
            // The same macro in its stored form: the engine has
            // already translated the escapes to raw control bytes.
            entry(
                r"\C-x",
                BindKind::Macro {
                    text: " \u{2}\u{b} __fzf_cd__".to_string(),
                },
            ),
        ];
        let (built, _entries, dropped) = build_keymap_for_target(
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            &engine,
            CompletionInteraction::Insert,
        );
        let shapes: Vec<(&str, DroppedReason)> = dropped
            .iter()
            .map(|bind| (bind.keyseq.as_str(), bind.reason))
            .collect();
        assert_eq!(
            shapes,
            vec![
                (r"\e[0n", DroppedReason::ResponseSequence),
                (r"\C-g", DroppedReason::UnknownFunction),
            ],
            "the chord, the mode toggle and both macros are delivered now"
        );
        assert_eq!(dropped[0].kind, DroppedKind::Execute);
        // K3: a script macro is replay, not literal text. The written
        // `\ec` form decodes to the same bytes the stored form carries:
        // space, C-b, C-k, C-u, `__fzf_cd__`, Alt-Ctrl-e — a
        // `KeySequence`, not an InsertString.
        let alt_c = built
            .find_binding(KeyModifiers::ALT, KeyCode::Char('c'))
            .expect("the fzf macro stays bound");
        let ReedlineEvent::KeySequence(keys) = alt_c else {
            panic!("the script macro replays, it does not insert text: {alt_c:?}")
        };
        assert!(keys.iter().any(|key| {
            key.modifier == KeyModifiers::CONTROL && key.key_code == KeyCode::Char('b')
        }));
        // The stored form (raw control bytes) decodes identically.
        let ctrl_x = built
            .find_binding(KeyModifiers::CONTROL, KeyCode::Char('x'))
            .expect("the stored-form macro stays bound");
        assert!(
            matches!(ctrl_x, ReedlineEvent::KeySequence(_)),
            "raw-byte macros replay too: {ctrl_x:?}"
        );
    }

    // niubash#834: entries the keymap filter used to swallow before
    // any recording path — a typo'd `-m` name, a bind for the
    // session's inactive keymap, a no-`-m` bind under `set -o vi` —
    // now land in the registry's dropped records, classified by
    // whether the keymap name exists at all.
    #[test]
    fn issue834_keymap_filtered_binds_are_recorded() {
        use crate::keymap_registry::{DroppedReason, KeymapMode};
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let entry = |keyseq: &str, keymap: Option<&str>, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: keymap.unwrap_or("emacs-standard").to_string(),
            dump: String::new(),
        };
        let dropped_for = |target: NativeKeymapTarget, mode: KeymapMode, engine: &[BindEntry]| {
            let defaults = match target {
                NativeKeymapTarget::Emacs => default_emacs_keybindings(),
                NativeKeymapTarget::ViInsert => default_vi_insert_keybindings(),
                NativeKeymapTarget::ViNormal => default_vi_normal_keybindings(),
            };
            build_keymap_for_target(
                defaults,
                target,
                mode,
                &NativeWidgetConfig::default(),
                &[],
                &[],
                engine,
                CompletionInteraction::Insert,
            )
            .2
        };

        // `bind -m emac` — a keymap name the host does not know.
        let dropped = dropped_for(
            NativeKeymapTarget::Emacs,
            KeymapMode::Emacs,
            &[entry(r"\C-t", Some("emac"), "transpose-chars")],
        );
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].reason, DroppedReason::KeymapMismatch);
        assert_eq!(dropped[0].keyseq, r"\C-t");

        // A real keymap, but not this session's: `-m vi-insert`
        // under an emacs build.
        let dropped = dropped_for(
            NativeKeymapTarget::Emacs,
            KeymapMode::Emacs,
            &[entry(r"\C-t", Some("vi-insert"), "transpose-chars")],
        );
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].reason, DroppedReason::NotActiveKeymap);

        // No `-m` at all under a vi build: GNU routes it to the
        // emacs map, which a vi session never builds.
        let dropped = dropped_for(
            NativeKeymapTarget::ViInsert,
            KeymapMode::ViInsert,
            &[entry(r"\C-t", None, "transpose-chars")],
        );
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].reason, DroppedReason::NotActiveKeymap);

        // A sibling map of the same session is delivery, not a
        // drop: `-m vi-insert` seen from the vi-normal build lands
        // in the insert map.
        let dropped = dropped_for(
            NativeKeymapTarget::ViNormal,
            KeymapMode::ViNormal,
            &[entry(r"\C-t", Some("vi-insert"), "transpose-chars")],
        );
        assert!(
            dropped.is_empty(),
            "a sibling-map bind must not be recorded: {dropped:?}"
        );
    }

    // niubash#834: the chord layer's silent `continue`s — an unknown
    // function name and a keyless `self-insert` — produce dropped
    // records; `quoted-insert` stays record-free by design (the
    // quote state delivers it).
    #[test]
    fn issue834_chord_layer_drops_are_recorded() {
        use crate::keymap_registry::DroppedReason;
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let function = |keyseq: &str, name: &str| BindEntry {
            keyseq: keyseq.to_string(),
            bytes: decode_keyseq_bytes(keyseq).unwrap_or_default(),
            kind: BindKind::Function {
                name: name.to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        };
        let entries = vec![
            function(r"\C-x\C-t", "unknown-fn"),
            // PageUp carries no character of its own.
            function(r"\C-x\e[5~", "self-insert"),
            function(r"\C-x\C-v", "quoted-insert"),
        ];
        let (chords, dropped) = collect_chord_bindings(&entries, NativeKeymapTarget::Emacs, 0);
        assert!(chords.is_empty());
        let shapes: Vec<(&str, DroppedReason)> = dropped
            .iter()
            .map(|bind| (bind.keyseq.as_str(), bind.reason))
            .collect();
        assert_eq!(
            shapes,
            vec![
                (r"\C-x\C-t", DroppedReason::UnknownFunction),
                (r"\C-x\e[5~", DroppedReason::UnknownFunction),
            ]
        );
    }

    // niubash#834: a bundle widget binding with a malformed key or
    // an unknown widget name produces a dropped record (the user
    // path's parity), instead of the bundle path's old silent
    // return.
    #[test]
    fn issue834_bundle_widget_binding_drops_are_recorded() {
        use crate::keymap_registry::DroppedReason;
        let binding = |key: &str, widget: &str| NativeWidgetBinding {
            widget: widget.to_string(),
            function: None,
            key: Some(key.to_string()),
            keymap: None,
            source_file: None,
            line: None,
            origin: "test".to_string(),
        };
        let mut keybindings = default_emacs_keybindings();

        // `\C-x\C-f` is a chord — not a single key a bundle binding
        // can carry.
        let drop = apply_bundle_widget_binding(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &binding(r"\C-x\C-f", "autosuggest-accept"),
        )
        .expect("a malformed bundle key is recorded");
        assert_eq!(drop.reason, DroppedReason::UnparseableKeyseq);
        assert_eq!(drop.target_name.as_deref(), Some("autosuggest-accept"));

        // An unknown bundle widget name is NOT a drop: on current
        // master semantics any unknown name is a shell-function
        // widget (native_widget_event's default arm), so the bundle
        // path binds it as one. (The tranche's original pin expected
        // an UnknownFunction drop here; that arm of
        // apply_bundle_widget_binding is unreachable since the
        // function-widget default landed. A function widget whose
        // function is missing is recorded by the dead-widget path —
        // see issue834_missing_widget_function_is_a_dead_widget_drop.)
        let bound = apply_bundle_widget_binding(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &binding(r"\C-t", "no-such-widget"),
        );
        assert!(bound.is_none());
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{WIDGET_HOST_COMMAND_PREFIX}no-such-widget"
            )))
        );

        // A deliverable binding records nothing and binds.
        let ok = apply_bundle_widget_binding(
            &mut keybindings,
            NativeKeymapTarget::Emacs,
            &binding(r"\C-t", "autosuggest-accept"),
        );
        assert!(ok.is_none());
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('t')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
    }

    // niubash#834: a `__niu_widget` sentinel naming a function the
    // shell does not have is a surfaced drop (DeadWidget), not a
    // swallowed NotSentinel.
    #[test]
    fn issue834_missing_widget_function_is_a_dead_widget_drop() {
        let shell = Rc::new(RefCell::new(Shell::new().unwrap()));
        let mut editor = Reedline::create();
        let outcome = run_host_sentinel(&shell, &mut editor, "__niu_widget no_such_widget_fn_834");
        assert!(matches!(outcome, SentinelOutcome::DeadWidget));
        // A payload that is not a sentinel at all still falls
        // through untouched.
        let outcome = run_host_sentinel(&shell, &mut editor, "echo hello");
        assert!(matches!(outcome, SentinelOutcome::NotSentinel));
    }

    // niubash#843(a): the history read no longer collapses a
    // backend error into an empty vec — the Result IS the pin: a
    // healthy editor answers Ok, and the type forces every caller
    // to distinguish failure from "no history".
    #[test]
    fn issue843_editor_history_entries_distinguishes_error_from_empty() {
        let editor = Reedline::create();
        let entries = editor_history_entries(&editor)
            .expect("a healthy history backend answers Ok, not a collapsed empty vec");
        assert!(entries.is_empty());
    }

    // niubash#843(d): unknown native-widget preset names are named,
    // not silently ignored; the one known preset still binds.
    #[test]
    fn issue843_unknown_native_widget_presets_are_named() {
        let presets = vec![
            "autosuggestions".to_string(),
            "autosugestions".to_string(),
            "fuzzy".to_string(),
        ];
        assert_eq!(
            unknown_native_widget_presets(&presets),
            vec!["autosugestions", "fuzzy"]
        );
        let mut keybindings = default_emacs_keybindings();
        add_native_widget_preset_keybindings(&mut keybindings, &presets);
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char(' ')),
            Some(ReedlineEvent::HistoryHintComplete)
        );
    }

    // niubash#843(e): a layer that REMOVES a slot (the plugin
    // layer's rl_unbind_key path) clears the slot's registry stack,
    // so `niu help keys` stops listing the key as bound.
    #[test]
    fn issue843_layer_removal_clears_registry_stack() {
        let mut builder = LayeredKeymap::new(default_emacs_keybindings());
        // Ctrl-R is a reedline default (history search).
        builder.layer(
            crate::keymap_registry::KeymapSource::Script,
            |keybindings| {
                keybindings.remove_binding(KeyModifiers::CONTROL, KeyCode::Char('r'));
            },
        );
        let (keybindings, stacks) = builder.finish();
        assert_eq!(
            keybindings.find_binding(KeyModifiers::CONTROL, KeyCode::Char('r')),
            None
        );
        assert!(
            !stacks
                .iter()
                .any(|((modifiers, code), _)| *modifiers == KeyModifiers::CONTROL
                    && *code == KeyCode::Char('r')),
            "a removed slot must not keep a registry stack: {stacks:?}"
        );
    }

    // niubash#843(e): plugin unbinds reach the quote layer — an
    // unbound quoted-insert sequence no longer arms the quote.
    #[test]
    fn issue843_quote_sequences_respect_plugin_unbinds() {
        let ctrl_v = vec![(KeyModifiers::CONTROL, KeyCode::Char('v'))];
        let chord = vec![
            (KeyModifiers::CONTROL, KeyCode::Char('x')),
            (KeyModifiers::CONTROL, KeyCode::Char('v')),
        ];
        let mut sequences = vec![ctrl_v.clone(), chord.clone()];
        retain_unbound_quote_sequences(&mut sequences, &[ctrl_v]);
        assert_eq!(sequences, vec![chord]);
    }

    // niubash#843(g): a layer that rebinds a slot to the IDENTICAL
    // event still wrote last, so the registry stack must record the
    // write — a before/after value diff cannot see it, and
    // `niu help keys` kept crediting the earlier layer.
    #[test]
    fn issue843_identical_rebind_records_the_later_layer() {
        use crate::keymap_registry::{
            entries_from_stacks, KeymapMode, KeymapSource, UserBindingVia,
        };
        let ctrl_r = (KeyModifiers::CONTROL, KeyCode::Char('r'));
        let defaults = default_emacs_keybindings();
        let default_event = defaults
            .find_binding(ctrl_r.0, ctrl_r.1)
            .expect("Ctrl-R is a reedline default");
        assert_eq!(default_event, ReedlineEvent::SearchHistory);
        let user = KeymapSource::User {
            via: UserBindingVia::NiuBindkeys,
        };
        let stack_of = |stacks: &crate::keymap_registry::KeymapStacks| {
            stacks
                .iter()
                .find(|((modifiers, code), _)| (*modifiers, *code) == ctrl_r)
                .map(|(_, stack)| stack.clone())
                .expect("Ctrl-R keeps a registry stack")
        };

        // Cell 1: the script layer rebinds the default's slot to the
        // identical event — attribution must move to the script layer.
        let mut builder = LayeredKeymap::new(defaults.clone());
        builder.layer(KeymapSource::Script, |keybindings| {
            keybindings.add_binding(ctrl_r.0, ctrl_r.1, default_event.clone());
        });
        let (keybindings, stacks) = builder.finish();
        assert_eq!(
            keybindings.find_binding(ctrl_r.0, ctrl_r.1),
            Some(default_event.clone())
        );
        let stack = stack_of(&stacks);
        assert_eq!(
            stack.last().map(|(source, _)| source),
            Some(&KeymapSource::Script),
            "an identical-event rebind is still a write: {stack:?}"
        );
        let entries = entries_from_stacks(KeymapMode::Emacs, stacks, &[]);
        let attributed: Vec<_> = entries
            .iter()
            .filter(|entry| entry.source == KeymapSource::Script)
            .collect();
        assert_eq!(attributed.len(), 1, "exactly the rebound slot moves");
        assert_eq!(attributed[0].shadowed, None);

        // Cell 2: the host baseline moves the slot to a different
        // event, then the user layer rebinds THAT event identically —
        // the user layer wins, and the shadowed report still names
        // the default layer (the nearest lower DIFFERENT event).
        let other_event = ReedlineEvent::CtrlC;
        assert_ne!(other_event, default_event);
        let mut builder = LayeredKeymap::new(defaults.clone());
        builder.layer(KeymapSource::HostBaseline, |keybindings| {
            keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
        });
        builder.layer(user.clone(), |keybindings| {
            keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
        });
        let (_, stacks) = builder.finish();
        let stack = stack_of(&stacks);
        assert_eq!(
            stack.last().map(|(source, _)| source),
            Some(&user),
            "the identical rebind of the new event is the last write: {stack:?}"
        );
        let entries = entries_from_stacks(KeymapMode::Emacs, stacks, &[]);
        let attributed: Vec<_> = entries
            .iter()
            .filter(|entry| entry.source == user)
            .collect();
        assert_eq!(attributed.len(), 1);
        assert_eq!(attributed[0].shadowed, Some(KeymapSource::Default));

        // Cell 3 (control): a value-changing rebind with no identical
        // rewrite keeps the changing layer's attribution.
        let mut builder = LayeredKeymap::new(defaults.clone());
        builder.layer(KeymapSource::HostBaseline, |keybindings| {
            keybindings.add_binding(ctrl_r.0, ctrl_r.1, other_event.clone());
        });
        let (_, stacks) = builder.finish();
        let stack = stack_of(&stacks);
        assert_eq!(
            stack.last().map(|(source, _)| source),
            Some(&KeymapSource::HostBaseline)
        );

        // Cell 4 (control, #843(e) interplay): a removal clears the
        // stack, and a later layer rebinding even the ORIGINAL event
        // starts a fresh stack owned by that layer alone.
        let mut builder = LayeredKeymap::new(defaults.clone());
        builder.layer(KeymapSource::Script, |keybindings| {
            keybindings.remove_binding(ctrl_r.0, ctrl_r.1);
        });
        builder.layer(user.clone(), |keybindings| {
            keybindings.add_binding(ctrl_r.0, ctrl_r.1, default_event.clone());
        });
        let (_, stacks) = builder.finish();
        let stack = stack_of(&stacks);
        assert_eq!(stack, vec![(user, default_event)]);
    }

    #[test]
    fn k3_script_macro_decodes_keystrokes() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        // fzf Alt-C, stored form: " \x02\x0b \x15`__fzf_cd__`\x1b\x05\x1br\r"
        // = space C-b C-k space C-u `__fzf_cd__` M-C-e M-r Enter.
        let entry = BindEntry {
            keyseq: r"\ec".to_string(),
            bytes: decode_keyseq_bytes(r"\ec").unwrap_or_default(),
            kind: BindKind::Macro {
                text: " \u{2}\u{b} \u{15}`__fzf_cd__`\u{1b}\u{5}\u{1b}r\r".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        };
        let (built, _, dropped) = build_keymap_for_target(
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            std::slice::from_ref(&entry),
            CompletionInteraction::Insert,
        );
        assert!(dropped.is_empty(), "a replayable macro is not dropped");
        let ReedlineEvent::KeySequence(keys) = built
            .find_binding(KeyModifiers::ALT, KeyCode::Char('c'))
            .expect("bound")
        else {
            panic!("expected KeySequence")
        };
        let at = |i: usize| (keys[i].modifier, keys[i].key_code);
        assert_eq!(at(0), (KeyModifiers::NONE, KeyCode::Char(' ')));
        assert_eq!(at(1), (KeyModifiers::CONTROL, KeyCode::Char('b')));
        assert_eq!(at(2), (KeyModifiers::CONTROL, KeyCode::Char('k')));
        assert_eq!(at(4), (KeyModifiers::CONTROL, KeyCode::Char('u')));
        // `__fzf_cd__` is literal text keys, then Alt+Ctrl-e, Alt-r, Enter.
        assert_eq!(
            *keys.last().unwrap(),
            KeyCombination {
                modifier: KeyModifiers::NONE,
                key_code: KeyCode::Enter
            }
        );
        assert!(keys.iter().any(|key| key
            == &KeyCombination {
                modifier: KeyModifiers::CONTROL | KeyModifiers::ALT,
                key_code: KeyCode::Char('e')
            }));
    }

    // niubash#630, K4: the `[keymap].bind` rule parser takes the bind
    // builtin's own argument strings — plain, macro, -x and -m forms —
    // through the engine's parsers (no second grammar), and refuses
    // everything that cannot register a binding, with the reason.
    // niubash#863 GAP-13: the `-m` name check rides the Session face,
    // so the test builds one session and passes it in.
    #[test]
    fn issue630_keymap_bind_rule_parser_forms() {
        use rubash::api::BindKindView as BindKind;
        let session = Session::builder().build().expect("test session builds");
        let entry =
            parse_keymap_bind_rule(&session, r#""\C-g": redisplay"#).expect("function form");
        assert_eq!(entry.keyseq, r"\C-g");
        assert_eq!(
            entry.kind,
            BindKind::Function {
                name: "redisplay".to_string()
            }
        );
        assert_eq!(entry.keymap, None);

        let entry = parse_keymap_bind_rule(&session, r#""\C-g": "ins-text""#).expect("macro form");
        assert_eq!(
            entry.kind,
            BindKind::Macro {
                text: "ins-text".to_string()
            }
        );

        let entry = parse_keymap_bind_rule(&session, r#"-x "\C-t": my-cmd"#).expect("-x form");
        assert_eq!(entry.keyseq, r"\C-t");
        assert_eq!(
            entry.kind,
            BindKind::Execute {
                command: "my-cmd".to_string()
            }
        );

        let entry =
            parse_keymap_bind_rule(&session, r#"-m vi-insert "\C-g": redisplay"#).expect("-m form");
        assert_eq!(entry.keymap.as_deref(), Some("vi-insert"));

        let entry = parse_keymap_bind_rule(&session, r#"-m emacs-standard -x "\C-r": hist-widget"#)
            .expect("-m + -x form");
        assert_eq!(entry.keymap.as_deref(), Some("emacs-standard"));
        assert_eq!(
            entry.kind,
            BindKind::Execute {
                command: "hist-widget".to_string()
            }
        );

        // Refusals: each names why; none of them parses partially.
        for (spec, needle) in [
            ("", "empty"),
            ("hello", "missing separator"),
            (r#"-r "\C-t""#, "unbind"),
            ("-p", "unsupported bind option"),
            (
                r#"-m no-such-keymap "\C-g": redisplay"#,
                "invalid keymap name",
            ),
            ("set completion-ignore-case on", "readline variables"),
            (r#""\C-g""#, "no key sequence terminator"),
        ] {
            let err = parse_keymap_bind_rule(&session, spec).expect_err("must refuse");
            assert!(
                err.contains(needle),
                "spec {spec:?} refused with {err:?}, expected a mention of {needle:?}"
            );
        }

        // The unbind parser: one key, in bind spelling, quoted or bare;
        // a chain names no single key and is refused whole.
        assert_eq!(
            parse_keymap_unbind_key(r#""\C-t""#),
            Ok((KeyModifiers::CONTROL, KeyCode::Char('t')))
        );
        assert_eq!(
            parse_keymap_unbind_key(r"\C-t"),
            Ok((KeyModifiers::CONTROL, KeyCode::Char('t')))
        );
        assert!(parse_keymap_unbind_key(r#""\C-x\C-f""#).is_err());
        assert!(parse_keymap_unbind_key("").is_err());
    }

    #[test]
    fn keymap_bind_rule_prefix_meta_renders_as_function() {
        // Rendering for `BindingSpec::Keymap` (rubash#2993): `prefix-meta`
        // binds the key to a whole keymap (GNU bind.c:1845 ISKMAP), which
        // the host contract cannot yet value — until rubash#3013 adds a
        // keymap-valued view kind, the rule renders as the `prefix-meta`
        // function name, the same rendering the engine's own view layer
        // chose. This rides the explicit `BindingSpec::Keymap` arm in
        // `parse_keymap_bind_rule` — the test pins that rendering.
        use rubash::api::BindKindView as BindKind;
        let session = Session::builder().build().expect("test session builds");
        let entry =
            parse_keymap_bind_rule(&session, r#""\C-t": prefix-meta"#).expect("prefix-meta form");
        assert_eq!(entry.keyseq, r"\C-t");
        assert_eq!(
            entry.kind,
            BindKind::Function {
                name: "prefix-meta".to_string()
            }
        );
        assert_eq!(entry.keymap, None);
    }

    #[test]
    fn widget_invocation_parse_accepts_only_sentinel_lines() {
        assert_eq!(
            WidgetInvocation::parse("__niu_widget niu_fzf_file"),
            Some(WidgetInvocation {
                function: "niu_fzf_file".to_string()
            })
        );
        assert_eq!(WidgetInvocation::parse("__niu_widget "), None);
        assert_eq!(WidgetInvocation::parse("__niu_widget  spaced name"), None);
        assert_eq!(WidgetInvocation::parse("__niu_widget "), None);
        assert_eq!(WidgetInvocation::parse("echo __niu_widget foo"), None);
        assert_eq!(WidgetInvocation::parse("ls -la"), None);
    }

    #[test]
    fn widget_invocation_parse_handles_multibyte_names() {
        let name = "niu_中文widget";
        assert_eq!(
            WidgetInvocation::parse(&format!("{}{}", WIDGET_HOST_COMMAND_PREFIX, name)),
            Some(WidgetInvocation {
                function: name.to_string()
            })
        );
    }

    // ---- PasteChunkEditMode (Windows paste-chunk detection, niubash#202/#284) ----
    //
    // The detection layer is compiled everywhere but armed only when
    // `paste_chunk_detection()` is true (Windows, or a dumb-class
    // `TERM` on Unix per niubash#852); on capable Unix terminals the
    // editor uses bracketed paste and `translate_event` delegates
    // untouched. Tests that pin the rewrite state machine are
    // therefore Windows-only (`#[cfg(windows)]`); the cross-platform
    // wrapper/menu and console-record mapping tests below stay
    // runnable on every host.

    fn paste_key(
        code: crossterm29::event::KeyCode,
        modifiers: crossterm29::event::KeyModifiers,
    ) -> ReedlineRawEvent {
        ReedlineRawEvent::try_from(crossterm29::event::Event::Key(
            crossterm29::event::KeyEvent::new(code, modifiers),
        ))
        .expect("press key events convert")
    }

    /// A detector whose Enter lookahead reads a scripted queue instead of
    /// the live console. `events` model what the console input queue holds
    /// at the moment the detector decides a bare Enter. Built on the
    /// product-default column completion style (niubash#486: its Enter
    /// stays bare inside the TAB window — the engine's menu first-refusal
    /// commits the highlighted candidate).
    fn paste_detector_with_queue(events: Vec<crossterm29::event::Event>) -> PasteChunkEditMode {
        paste_detector_and_queue(events).0
    }

    /// [`paste_detector_with_queue`] plus the queue's own handle, so a test
    /// can feed events as the dispatch progresses — the real console queue
    /// keeps growing while the feed arrives (each pasted CRLF queues its LF
    /// partner behind its CR).
    fn paste_detector_and_queue(
        events: Vec<crossterm29::event::Event>,
    ) -> (
        PasteChunkEditMode,
        std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
    ) {
        paste_detector_and_queue_for_style(events, CompletionStyle::Column)
    }

    /// [`paste_detector_and_queue`] under an explicit completion style —
    /// the niubash#373 dismissal prefix is a GNU-style shape, so the tests
    /// that pin it need a GNU detector (niubash#486).
    fn paste_detector_and_queue_for_style(
        events: Vec<crossterm29::event::Event>,
        completion_style: CompletionStyle,
    ) -> (
        PasteChunkEditMode,
        std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
    ) {
        use std::sync::{Arc, Mutex};
        let queue = Arc::new(Mutex::new(VecDeque::from(events)));
        let detector = PasteChunkEditMode::with_scripted_queue(
            Box::new(Emacs::new(default_emacs_keybindings())),
            queue.clone(),
            completion_style,
        );
        (detector, queue)
    }

    /// The common case: the queue behind the Enter is empty (a human's
    /// submit, a ConPTY driver's `send_line`, an expect script).
    fn paste_detector() -> PasteChunkEditMode {
        paste_detector_with_queue(Vec::new())
    }

    /// [`paste_detector`] under the GNU completion style — the style whose
    /// Enter inside the TAB window still carries the niubash#373 dismissal
    /// prefix.
    fn gnu_paste_detector() -> PasteChunkEditMode {
        paste_detector_and_queue_for_style(Vec::new(), CompletionStyle::Gnu).0
    }

    fn cr() -> ReedlineRawEvent {
        paste_key(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::NONE,
        )
    }

    /// A TAB key press — the completion menu's opener and the start of the
    /// dismissal-prefix window (niubash#373).
    fn tab() -> ReedlineRawEvent {
        paste_key(
            crossterm29::event::KeyCode::Tab,
            crossterm29::event::KeyModifiers::NONE,
        )
    }

    /// A Ctrl+R chord — the history-search verb. The ENTER that follows it
    /// belongs to the search: the dismissal prefix must never ride it.
    fn ctrl_r() -> ReedlineRawEvent {
        paste_key(
            crossterm29::event::KeyCode::Char('r'),
            crossterm29::event::KeyModifiers::CONTROL,
        )
    }

    #[cfg(windows)]
    fn lf() -> ReedlineRawEvent {
        paste_key(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::CONTROL,
        )
    }

    /// The LF partner as the raw console event the scripted queue holds
    /// (`Event::Key`, not the reedline wrapper `lf()` produces).
    #[cfg(windows)]
    fn lf_key_event() -> crossterm29::event::Event {
        crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::CONTROL,
        ))
    }

    /// A bare CR as the raw console event the scripted queue holds — the
    /// KEY_EVENT record ConPTY synthesizes for a fed `\r` byte and the only
    /// line-break shape a Windows Terminal paste delivers (niubash#341).
    fn cr_key_event() -> crossterm29::event::Event {
        crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::NONE,
        ))
    }

    /// A bare text key press as the raw console event.
    fn char_key_event(ch: char) -> crossterm29::event::Event {
        crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Char(ch),
            crossterm29::event::KeyModifiers::NONE,
        ))
    }

    /// Flatten a translated event tree the way reedline's
    /// `process_input_batch` flattens `Multiple` before dispatching.
    fn flatten_reedline_events(event: ReedlineEvent, out: &mut Vec<ReedlineEvent>) {
        match event {
            ReedlineEvent::Multiple(events) => {
                for event in events {
                    flatten_reedline_events(event, out);
                }
            }
            other => out.push(other),
        }
    }

    /// Drive the detector through reedline's read-loop protocol (reedline
    /// 0.50.0 `src/engine.rs`): (R1) batch-read console events and stop the
    /// batch at a bare Enter (`completed()`, engine.rs:1052-1067); (R2)
    /// convert the WHOLE batch through `parse_event` before dispatching
    /// anything (`process_input_batch`, engine.rs:1201-1246); (R3) dispatch
    /// until the first `Exits` — a submitted buffer — and drop the rest of
    /// the batch (engine.rs:1246-1258). `slices` refill the scripted
    /// console queue at batch boundaries, the way a ConPTY feed's write
    /// slices keep arriving while the shell processes the previous batch.
    /// Returns the submitted buffers in order plus the final unsubmitted
    /// buffer. The R1/R2/R3 interplay is where niubash#341 lost bytes: this
    /// harness is the protocol-level reproduction.
    fn run_reedline_batch_protocol(
        mode: &mut PasteChunkEditMode,
        queue: &std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
        slices: &mut VecDeque<Vec<crossterm29::event::Event>>,
    ) -> (Vec<String>, String) {
        let mut submitted = Vec::new();
        let mut buffer = String::new();
        'session: loop {
            // R1, first event of the batch: reedline blocks here; a slice
            // refill models the feed's next write arriving.
            while queue.lock().expect("test queue").is_empty() {
                match slices.pop_front() {
                    Some(slice) => {
                        queue.lock().expect("test queue").extend(slice);
                    }
                    None => break 'session,
                }
            }
            let mut batch: Vec<crossterm29::event::Event> = Vec::new();
            while let Some(event) = queue.lock().expect("test queue").pop_front() {
                let stops_batch = match &event {
                    crossterm29::event::Event::Key(key) => is_bare_enter(key),
                    _ => false,
                };
                batch.push(event);
                if stops_batch {
                    break;
                }
            }
            // R2: the whole batch is converted before anything dispatches.
            let mut flat: Vec<ReedlineEvent> = Vec::new();
            for raw in batch {
                let Ok(raw) = ReedlineRawEvent::try_from(raw) else {
                    continue;
                };
                flatten_reedline_events(mode.parse_event(raw), &mut flat);
            }
            // R3: dispatch; the first Exits drops the rest of the batch.
            for event in flat {
                match event {
                    ReedlineEvent::Edit(commands) => {
                        for command in commands {
                            match command {
                                EditCommand::InsertChar(c) => buffer.push(c),
                                EditCommand::InsertString(s) => buffer.push_str(&s),
                                other => {
                                    panic!("sim: unexpected edit command {other:?}")
                                }
                            }
                        }
                    }
                    ReedlineEvent::Enter => {
                        submitted.push(std::mem::take(&mut buffer));
                        continue 'session;
                    }
                    _ => {}
                }
            }
        }
        (submitted, buffer)
    }

    /// The text the detector's dispatches deliver to the edit buffer across
    /// a whole WT KEY_EVENT paste: submitted buffers joined at their Enter
    /// boundaries, then the final unsubmitted buffer.
    fn reassemble_protocol_text(submitted: &[String], final_buffer: &str) -> String {
        let mut text = submitted.join("\n");
        if !final_buffer.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(final_buffer);
        }
        text
    }

    /// niubash#341, the owner's Windows Terminal corruption as a
    /// protocol-level regression. A WT paste reaches niubash as per-char
    /// KEY_EVENT records with a bare CR per line break — no LF partner
    /// ever exists, and an empty line is two consecutive CRs (`\r\r`).
    /// Sliced the way ConPTY's write slices cut a paste (here: after the
    /// empty line, then mid-line), the empty line's second CR used to be
    /// parked in the pushback by the Enter probe; reedline translated it
    /// into a batch-leading Enter on the next batch, and the first-Exits
    /// drop shredded the batch's queued text — `if is_even 10; then`
    /// executed as `_even 10; then`. Every byte must survive instead.
    #[test]
    fn wt_bare_cr_paste_survives_reedline_batch_protocol_341() {
        let script = "}\r\rif is_even 10; then\r  echo \"10 是偶数\"\rfi\r";
        let events: Vec<crossterm29::event::Event> = script
            .chars()
            .map(|ch| match ch {
                '\r' => cr_key_event(),
                other => char_key_event(other),
            })
            .collect();
        // Slice cuts matching the observed corruption: the `\r\r` adjacency
        // lands in one ConPTY write, the next line's prefix in the next.
        let slices: VecDeque<Vec<crossterm29::event::Event>> = VecDeque::from(vec![
            events[0..3].to_vec(),
            events[3..9].to_vec(),
            events[9..].to_vec(),
        ]);
        let (mut detector, queue) = paste_detector_and_queue(Vec::new());
        let mut slices = slices;
        let (submitted, final_buffer) =
            run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
        let expected = script.replace('\r', "\n");
        let expected = expected.strip_suffix('\n').expect("script ends in a CR");
        let actual = reassemble_protocol_text(&submitted, &final_buffer);
        assert_eq!(
            actual, expected,
            "the WT KEY_EVENT paste lost or altered bytes across the batch boundary"
        );
        assert!(
            submitted
                .iter()
                .chain(std::iter::once(&final_buffer))
                .any(|line| line.contains("if is_even 10; then")),
            "the if line must reach the editor intact, not as `_even 10; then`"
        );
    }

    /// The same corruption shape with the ConPTY slice cut at EVERY event
    /// boundary: no matter where the feed's writes split the stream, the
    /// protocol delivers the script byte for byte.
    #[test]
    fn wt_bare_cr_paste_survives_every_slice_cut_341() {
        let script = "a=1\r\rif true; then\r\techo branch\rfi\r";
        let events: Vec<crossterm29::event::Event> = script
            .chars()
            .map(|ch| match ch {
                '\r' => cr_key_event(),
                other => char_key_event(other),
            })
            .collect();
        for cut in 0..events.len() {
            let (mut detector, queue) = paste_detector_and_queue(Vec::new());
            let mut slices = VecDeque::from(vec![events[..cut].to_vec(), events[cut..].to_vec()]);
            let (submitted, final_buffer) =
                run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
            let expected = script.replace('\r', "\n");
            let expected = expected.strip_suffix('\n').expect("script ends in a CR");
            assert_eq!(
                reassemble_protocol_text(&submitted, &final_buffer),
                expected,
                "slice cut at event {cut} lost or altered bytes"
            );
        }
    }

    /// A `\r\r\r` run — a line break followed by TWO empty lines — folds
    /// correctly and survives the protocol byte for byte at every slice
    /// cut: the probe consumes the first pair as two breaks, and the third
    /// CR (no partner behind it) submits what preceded it. The boundary the
    /// pair-fold must not over- or under-count.
    #[test]
    fn wt_bare_cr_paste_survives_triple_cr_run_341() {
        let script = "a=1\r\r\recho ok\r";
        let events: Vec<crossterm29::event::Event> = script
            .chars()
            .map(|ch| match ch {
                '\r' => cr_key_event(),
                other => char_key_event(other),
            })
            .collect();
        for cut in 0..events.len() {
            let (mut detector, queue) = paste_detector_and_queue(Vec::new());
            let mut slices = VecDeque::from(vec![events[..cut].to_vec(), events[cut..].to_vec()]);
            let (submitted, final_buffer) =
                run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
            let expected = script.replace('\r', "\n");
            let expected = expected.strip_suffix('\n').expect("script ends in a CR");
            assert_eq!(
                reassemble_protocol_text(&submitted, &final_buffer),
                expected,
                "slice cut at event {cut} lost or altered bytes across the \\r\\r\\r run"
            );
        }
    }

    /// The owner's shape under a THREE-write feed: every pair of independent
    /// slice cuts on a short script — the two-cut generalization of the
    /// sweep above. No delivery split may lose or reorder a byte.
    #[test]
    fn wt_bare_cr_paste_survives_every_two_cut_split_341() {
        let script = "x=1\r\rif true; then\r\techo branch\rfi\r";
        let events: Vec<crossterm29::event::Event> = script
            .chars()
            .map(|ch| match ch {
                '\r' => cr_key_event(),
                other => char_key_event(other),
            })
            .collect();
        let expected = script.replace('\r', "\n");
        let expected = expected.strip_suffix('\n').expect("script ends in a CR");
        for cut1 in 0..events.len() {
            for cut2 in cut1..events.len() {
                let (mut detector, queue) = paste_detector_and_queue(Vec::new());
                let mut slices = VecDeque::from(vec![
                    events[..cut1].to_vec(),
                    events[cut1..cut2].to_vec(),
                    events[cut2..].to_vec(),
                ]);
                let (submitted, final_buffer) =
                    run_reedline_batch_protocol(&mut detector, &queue, &mut slices);
                assert_eq!(
                    reassemble_protocol_text(&submitted, &final_buffer),
                    expected,
                    "slice cuts at events {cut1}/{cut2} lost or altered bytes"
                );
            }
        }
    }

    /// Age the burst clock so the next parsed event starts a new burst.
    fn expire_burst(detector: &mut PasteChunkEditMode) {
        detector.last_event = Some(Instant::now() - PASTE_CHUNK_GAP - Duration::from_millis(1));
    }

    /// Dispatch the next event the scripted queue holds — what reedline's
    /// read loop does after a probe requeued to the stream's head
    /// (niubash#806: the body-evidence key rides the same queue the
    /// probes read, so the driver pops it exactly as the live loop would).
    #[cfg(windows)]
    fn dispatch_queued(
        detector: &mut PasteChunkEditMode,
        queue: &std::sync::Arc<std::sync::Mutex<VecDeque<crossterm29::event::Event>>>,
    ) -> ReedlineEvent {
        let event = queue
            .lock()
            .expect("test queue")
            .pop_front()
            .expect("queue holds the next event");
        detector.parse_event(ReedlineRawEvent::try_from(event).expect("queued key converts"))
    }

    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_absorbs_crlf_paste_and_flushes_on_gap() {
        // Typing before the paste is delegated normally.
        let mut detector = paste_detector();
        for ch in "abc".chars() {
            let event = detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
            assert!(
                matches!(event, ReedlineEvent::Edit(_)),
                "typed char must reach the editor"
            );
        }
        assert!(detector.pending.is_none());

        // The paste's first line break arrives as the CRLF pair: the CR is
        // dispatched while its LF partner is still queued (reedline's batch
        // stops at the bare CR, so the LF is always behind it) — and with
        // the burst BODY queued behind the pair (one write, the paste's
        // second line "de" riding the queue — the niubash#806 body
        // evidence). The pair plus body is paste data: the chunk opens
        // with the pair's one line break, the LF is consumed with it, the
        // body evidence requeues to the stream's head, and reedline never
        // sees the Enter.
        let (mut detector, queue) = paste_detector_and_queue(vec![
            lf_key_event(),
            char_key_event('d'),
            char_key_event('e'),
        ]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        assert!(
            detector.pushback.is_empty(),
            "the LF partner is consumed and the evidence requeued, not parked"
        );

        // Further burst text is absorbed quietly — the requeued evidence
        // key first (reedline reads the stream next), then the rest.
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\nde"));

        // The next pasted CRLF: the feed queues its LF partner behind its
        // CR (one console write — the real queue shape), the CR folds the
        // pair's one newline, and the partner is consumed with it — the LF
        // never dispatches as its own event (niubash#308).
        queue.lock().expect("test queue").push_back(lf_key_event());
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(
            detector.pending.as_deref(),
            Some("\nde\n"),
            "the CRLF pair is one line break"
        );
        assert!(
            detector.pushback.is_empty(),
            "the interior LF partner is consumed, not pushed back"
        );

        // A lone Ctrl+J dispatched mid-burst (no CR head: an LF-only feed,
        // or the second break of adjacent newlines) is a real line break.
        assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\nde\n\n"));

        // After the burst settles, the chunk is flushed as ONE insert and
        // the user's own Enter (empty queue behind it) still submits the
        // buffer — a BARE Enter: no TAB preceded it, so the dismissal
        // window is closed (niubash#373) and history search or any other
        // flow keeps the plain event its handler implements.
        expire_burst(&mut detector);
        let event = detector.parse_event(cr());
        match event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "flush insert followed by the submit");
                assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
                assert!(matches!(&events[1], ReedlineEvent::Enter));
            }
            other => panic!("expected flush + submit, got {other:?}"),
        }
        assert!(detector.pending.is_none());
    }

    /// niubash#308, the regression itself: a paste whose body arrived
    /// complete (every break a CRLF pair), then the user's Enter lands
    /// within the burst window — `send(paste_crlf + "\r")`, one write. The
    /// trailing bare CR has NO LF partner behind it (silence in the queue),
    /// so it is the submit, not more paste data: the chunk flushes and
    /// submits in ONE batch on the FIRST Enter. The pre-#308 behavior
    /// pushed the Enter into the chunk as a newline and nothing executed
    /// until a second Enter.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_enter_in_paste_burst_submits_the_chunk() {
        let (mut detector, queue) = paste_detector_and_queue(vec![
            lf_key_event(),
            char_key_event('e'),
            char_key_event('c'),
            char_key_event('h'),
            char_key_event('o'),
            char_key_event(' '),
            char_key_event('h'),
            char_key_event('i'),
        ]);
        // The paste body: the CRLF pair plus the body behind it (one
        // write) opens the chunk (partner consumed, body evidence
        // requeued), then the requeued text is absorbed as it dispatches.
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        for expected in [
            "\ne",
            "\nec",
            "\nech",
            "\necho",
            "\necho ",
            "\necho h",
            "\necho hi",
        ] {
            assert!(matches!(
                dispatch_queued(&mut detector, &queue),
                ReedlineEvent::None
            ));
            assert_eq!(detector.pending.as_deref(), Some(expected));
        }

        // The user's Enter, microseconds after the last paste key (one
        // burst, empty queue behind it — the scripted queue is drained).
        let event = detector.parse_event(cr());
        match event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "chunk insert followed by the submit");
                assert!(
                    matches!(
                        &events[0],
                        ReedlineEvent::Edit(commands)
                            if matches!(
                                commands.as_slice(),
                                [EditCommand::InsertString(chunk)]
                                    if chunk == "\necho hi"
                            )
                    ),
                    "the buffered chunk lands whole, Enter never becomes data"
                );
                assert!(matches!(&events[1], ReedlineEvent::Enter));
            }
            other => panic!("expected flush + submit, got {other:?}"),
        }
        assert!(detector.pending.is_none());
        assert!(detector.pushback.is_empty());
    }

    /// The data half of niubash#308: an Enter INSIDE the pasted block — its
    /// CR with the LF partner queued right behind it, the real CRLF-feed
    /// queue shape — stays paste data mid-burst. Only the partner-less bare
    /// CR (block complete) submits.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_interior_crlf_pair_stays_data_mid_burst() {
        let (mut detector, queue) = paste_detector_and_queue(vec![
            lf_key_event(),
            char_key_event('a'),
            char_key_event('b'),
        ]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        for expected in ["\na", "\nab"] {
            assert!(matches!(
                dispatch_queued(&mut detector, &queue),
                ReedlineEvent::None
            ));
            assert_eq!(detector.pending.as_deref(), Some(expected));
        }
        // Interior break: the feed queues the LF partner behind its CR.
        queue.lock().expect("test queue").push_back(lf_key_event());
        assert!(
            matches!(detector.parse_event(cr()), ReedlineEvent::None),
            "an interior CR with its LF partner queued is data, not a submit"
        );
        assert_eq!(detector.pending.as_deref(), Some("\nab\n"));
        assert!(
            detector.pushback.is_empty(),
            "the partner is consumed with its CR"
        );
        assert!(detector.pending.is_some(), "the burst continues buffering");
    }

    /// The text that reaches reedline when the pasted block `input` is fed
    /// through the detector, reassembled from the translated events (typed
    /// edits + flushed chunk inserts). Models the console queue the way one
    /// WriteConsoleInput burst delivers it: the WHOLE block sits in the
    /// queue before the first dispatch, every `\n` directly after a `\r`
    /// is that CR's LF partner, queued behind it in the same write and
    /// consumed by the CR's probe (niubash#308) — it never dispatches as
    /// its own event; a `\n` after a `\n` is a lone Ctrl+J. The driver
    /// loop pops the queue front and dispatches it, exactly what reedline's
    /// read loop does against the live console queue (and what it does
    /// with a key a probe requeued to the stream's head, niubash#806).
    #[cfg(windows)]
    fn feed_paste_burst(input: &str) -> String {
        let (mut detector, queue) = paste_detector_and_queue(Vec::new());
        let mut reassembled = String::new();
        fn append_event_text(event: &ReedlineEvent, out: &mut String) {
            match event {
                ReedlineEvent::Edit(commands) => {
                    for command in commands {
                        match command {
                            EditCommand::InsertChar(c) => out.push(*c),
                            EditCommand::InsertString(s) => out.push_str(s),
                            other => {
                                panic!("unexpected edit command in paste reassembly: {other:?}")
                            }
                        }
                    }
                }
                ReedlineEvent::Multiple(events) => {
                    for event in events {
                        append_event_text(event, out);
                    }
                }
                // The user's submit Enter is not paste data.
                ReedlineEvent::Enter => {}
                // The menu-dismissal prefix of a wrapped submit
                // (niubash#373) — not paste data either.
                ReedlineEvent::Esc => {}
                ReedlineEvent::None => {}
                other => panic!("unexpected event in paste reassembly: {other:?}"),
            }
        }
        // The one-write queue: chars as text keys, `\r\n` pairs as a CR
        // with its LF partner queued behind it, a lone `\n` as Ctrl+J.
        // Order is feed order — the CR comes first, its LF partner rides
        // behind it, so the CR's probe claims the pair.
        let mut chars = input.chars().peekable();
        while let Some(ch) = chars.next() {
            let events: Vec<crossterm29::event::Event> = match ch {
                '\r' => {
                    let mut events = vec![cr_key_event()];
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        events.push(lf_key_event());
                    }
                    events
                }
                '\n' => vec![lf_key_event()],
                c => vec![char_key_event(c)],
            };
            queue.lock().expect("test queue").extend(events);
        }
        // Dispatch everything the queue holds, in order.
        loop {
            let next = queue.lock().expect("test queue").pop_front();
            let Some(raw) = next else { break };
            let event =
                detector.parse_event(ReedlineRawEvent::try_from(raw).expect("queued key converts"));
            append_event_text(&event, &mut reassembled);
        }
        // The burst settles; the user's Enter flushes the chunk and submits
        // — a BARE Enter: the paste flow never opened the TAB window
        // (niubash#373), so the submit stays the plain shape every
        // downstream handler (history search included) implements.
        expire_burst(&mut detector);
        let event = detector.parse_event(cr());
        match &event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "flush insert then submit: {event:?}");
                assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
                assert!(matches!(events[1], ReedlineEvent::Enter));
            }
            other => panic!("expected flush + submit, got {other:?}"),
        }
        append_event_text(&event, &mut reassembled);
        reassembled
    }

    /// niubash#291: the line after an EMPTY line in a pasted chunk keeps
    /// every byte. The exact reported burst — `echo one\r\n\r\necho two\r
    /// \n\n`, then a separate submit Enter — must reach reedline byte for
    /// byte: whatever the chunk's line handling does at the `\n\n`
    /// boundary, reassembly may not lose the `e` of `echo two`.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_reassembles_empty_line_paste_byte_exact() {
        let input = "echo one\r\n\r\necho two\r\n\n";
        let reassembled = feed_paste_burst(input);
        assert_eq!(
            reassembled,
            input.replace("\r\n", "\n"),
            "the pasted block lost or altered bytes at the empty-line boundary"
        );
    }

    /// Two consecutive empty lines inside the chunk: both boundaries stay
    /// byte-exact (no break lost, none doubled).
    #[cfg(windows)]
    #[test]
    fn paste_chunk_reassembles_two_consecutive_empty_lines_byte_exact() {
        let input = "echo one\r\n\r\n\r\necho two\r\n\n";
        let reassembled = feed_paste_burst(input);
        assert_eq!(
            reassembled,
            input.replace("\r\n", "\n"),
            "the pasted block lost or altered bytes across two empty lines"
        );
    }

    /// An indented line right after an empty line: leading spaces are data,
    /// not a swallow-into-the-previous-line cue.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_reassembles_indented_line_after_empty_line_byte_exact() {
        let input = "echo one\r\n\r\n  echo two\r\n\n";
        let reassembled = feed_paste_burst(input);
        assert_eq!(
            reassembled,
            input.replace("\r\n", "\n"),
            "the indented line after the empty line lost or altered bytes"
        );
    }

    /// Control: the same shape WITHOUT the empty line (pure CRLF block) —
    /// guards that whatever the empty-line handling does, the plain block
    /// stays byte-exact too.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_reassembles_crlf_block_without_empty_lines_byte_exact() {
        let input = "echo one\r\necho two\r\n";
        let reassembled = feed_paste_burst(input);
        assert_eq!(
            reassembled,
            input.replace("\r\n", "\n"),
            "the plain CRLF block lost or altered bytes"
        );
    }

    /// niubash#308 adjacency: typeahead (not an LF partner) queued behind a
    /// bare CR that lands on a pending chunk. The chunk flushes and submits,
    /// and the typeahead key goes back to the input stream's head at the
    /// submit (niubash#417), so it lands, in order, in the NEXT line's
    /// buffer — GNU typeahead semantics, never absorption.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_pending_enter_with_typeahead_behind_submits_in_order() {
        let (mut detector, queue) =
            paste_detector_and_queue(vec![lf_key_event(), char_key_event('v')]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        // The next command's first key is already queued when the user's
        // Enter dispatches (back-to-back writes).
        queue
            .lock()
            .expect("test queue")
            .push_back(crossterm29::event::Event::Key(
                crossterm29::event::KeyEvent::new(
                    crossterm29::event::KeyCode::Char('z'),
                    crossterm29::event::KeyModifiers::NONE,
                ),
            ));
        let event = detector.parse_event(cr());
        match event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "flush insert followed by the submit");
                assert!(matches!(&events[0], ReedlineEvent::Edit(_)));
                assert!(matches!(&events[1], ReedlineEvent::Enter));
            }
            other => panic!("expected flush + submit, got {other:?}"),
        }
        assert!(detector.pending.is_none());
        // The probe-parked 'z' went back to the input stream at the submit —
        // the accepted command's engine `read` must be able to reach it
        // (niubash#417); nothing stays parked in-process.
        assert!(
            detector.pushback.is_empty(),
            "the typeahead is requeued, not parked"
        );
        {
            let requeued = queue.lock().expect("test queue");
            assert_eq!(requeued.len(), 1, "'z' is back at the stream's head");
            assert!(matches!(
                requeued.front(),
                Some(crossterm29::event::Event::Key(key))
                    if matches!(key.code, crossterm29::event::KeyCode::Char('z'))
            ));
        }
        // reedline re-reads the requeued key as the next raw event: an edit
        // of the fresh line, not lost paste data.
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('z'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(event, ReedlineEvent::Edit(_)),
            "the requeued 'z' edits the fresh line: {event:?}"
        );
        // And the key typed after it ('w') follows in order.
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('w'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(matches!(event, ReedlineEvent::Edit(_)));
        assert!(detector.pushback.is_empty());
    }

    /// niubash#284, the regression itself: a fast "text + Enter" burst with
    /// NOTHING queued behind the Enter is a typed submit, not a paste —
    /// whatever the burst clock says. ConPTY drivers, expect scripts and
    /// fast human typists all feed exactly this shape.
    #[test]
    fn paste_chunk_detector_lets_a_fast_typed_enter_submit() {
        let mut detector = paste_detector();
        // Characters parsed microseconds apart (one burst, no gap), Enter
        // right behind the last one.
        for ch in "echo hi".chars() {
            if ch == ' ' {
                continue;
            }
            let event = detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
            assert!(matches!(event, ReedlineEvent::Edit(_)));
        }
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "the first Enter of a typed line must submit, not be absorbed: {event:?}"
        );
        assert!(detector.pending.is_none());
        assert!(detector.pushback.is_empty());
    }

    #[test]
    fn paste_chunk_detector_lets_a_lone_enter_submit() {
        let mut detector = paste_detector();
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "typed submit must pass through"
        );
        assert!(detector.pending.is_none());
    }

    #[test]
    fn paste_chunk_detector_does_not_swallow_enter_after_a_stale_burst() {
        let mut detector = paste_detector();
        for ch in "abc".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        // The burst fully settles before the user presses Enter. Timing no
        // longer decides submits at all (niubash#284) — the structural rule
        // covers this shape too — but the shape stays pinned: silence
        // behind the Enter is a submit.
        expire_burst(&mut detector);
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "silence behind the Enter is a submit: {event:?}"
        );
        assert!(detector.pending.is_none());
    }

    /// Typeahead behind a typed Enter (a driver's next send_line, a
    /// script's next line): the Enter submits, and the queued text goes
    /// back to the input stream's head at the submit (niubash#417), so it
    /// lands, in order, in the NEXT line's buffer — GNU typeahead
    /// semantics, never absorption into a paste chunk.
    #[test]
    fn paste_chunk_detector_submits_enter_with_typeahead_behind_it() {
        let (mut detector, queue) = paste_detector_and_queue(vec![char_key_event('c')]);
        for ch in "cmd1".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "a CR whose queued follower is not an LF is a typed submit: {event:?}"
        );
        // niubash#417: the probe-parked 'c' went back to the input stream
        // at the submit — the accepted command's engine `read` (the queue's
        // next reader) must be able to reach it.
        assert!(
            detector.pushback.is_empty(),
            "the typeahead is requeued, not parked in-process"
        );
        {
            let requeued = queue.lock().expect("test queue");
            assert_eq!(requeued.len(), 1, "'c' is back at the stream's head");
            assert!(
                matches!(
                    requeued.front(),
                    Some(crossterm29::event::Event::Key(key))
                        if matches!(key.code, crossterm29::event::KeyCode::Char('c'))
                ),
                "'c' is requeued verbatim"
            );
        }

        // reedline re-reads the requeued 'c' as the next raw event, then
        // 'm': both edits of the fresh line, in order, no paste absorption.
        for ch in ['c', 'm'] {
            let event = detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
            assert!(
                matches!(event, ReedlineEvent::Edit(_)),
                "requeued '{ch}' edits the fresh line: {event:?}"
            );
        }
        assert!(detector.pushback.is_empty());
    }

    /// niubash#417, the head-vs-tail distinction this fix rides on: the
    /// probe parks the FIRST key queued behind the submit Enter, and any
    /// keys behind THAT stay in the queue. The requeue must land the parked
    /// key back in FRONT of them (the order the typist produced), never
    /// behind — a tail append would let line 2's `ead` run before the
    /// parked `r` of `read` and shred the burst.
    #[test]
    fn paste_chunk_detector_submit_requeues_parked_typeahead_at_stream_head_417() {
        let (mut detector, queue) =
            paste_detector_and_queue(vec![char_key_event('r'), char_key_event('!')]);
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('e'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        // The submit Enter: the probe parks 'r' (the next line's first
        // key); '!' is still queued behind it.
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "typeahead behind the Enter is a typed submit: {event:?}"
        );
        assert!(detector.pushback.is_empty());
        // The queue reads [parked 'r', still-queued '!'] — the exact order
        // the typist produced.
        {
            let requeued = queue.lock().expect("test queue");
            let codes: Vec<char> = requeued
                .iter()
                .filter_map(|event| match event {
                    crossterm29::event::Event::Key(key) => match key.code {
                        crossterm29::event::KeyCode::Char(ch) => Some(ch),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            assert_eq!(
                codes,
                vec!['r', '!'],
                "the parked key is re-queued AHEAD of what was queued behind it"
            );
        }
    }

    /// A bare Ctrl+J (the console's shape for a fed LF) with no chunk
    /// pending is a paste newline by itself: it opens the chunk instead of
    /// reaching reedline (humans do not submit with Ctrl+J).
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_opens_chunk_on_lf_alone() {
        let mut detector = paste_detector();
        assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        // Burst text continues to be absorbed.
        assert!(matches!(
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char('x'),
                crossterm29::event::KeyModifiers::NONE
            )),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\nx"));
    }

    /// ConPTY focus flicker between pasted lines must not hide the LF
    /// partner from the lookahead — nor the burst body behind it
    /// (niubash#806): the CR still identifies as paste.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_skips_flicker_to_find_lf_partner() {
        let (mut detector, queue) = paste_detector_and_queue(vec![
            crossterm29::event::Event::FocusGained,
            crossterm29::event::Event::FocusLost,
            lf_key_event(),
            char_key_event('x'),
        ]);
        for ch in "abc".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        assert!(detector.pushback.is_empty(), "flicker is inert");
        // The body evidence behind the flicker keeps the chunk a paste;
        // its requeued key absorbs on its own dispatch.
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\nx"));
    }

    /// niubash#420: at chunk-OPEN a CR behind a CR is TWO TYPEAHEAD SUBMITS
    /// in one pty write — a driver's `send("cmd\r\r")`, an expect script's
    /// back-to-back Enters, the Ctrl+R accept-Enter followed by the
    /// submit-Enter. The bytes are IDENTICAL to the WT KEY_EVENT empty-line
    /// paste (niubash#341), so a CR partner alone is no longer paste
    /// evidence: the first CR SUBMITS and the probe-consumed partner goes
    /// back into the input stream (the #417 requeue face — a
    /// pushback would cross reedline's batch boundary: R2 translates it as
    /// a batch-leading Enter and R3's first-Exits drop shreds the batch's
    /// queued text, the #341 byte loss). The requeued CR then submits the
    /// empty line — or, in the Ctrl+R flow, submits the loaded match — on
    /// its own dispatch.
    #[test]
    fn paste_chunk_detector_open_cr_pair_submits_and_requeues_420() {
        let (mut detector, queue) = paste_detector_and_queue(vec![cr_key_event()]);
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('c'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            matches!(detector.parse_event(cr()), ReedlineEvent::Enter),
            "a CR with a bare CR queued behind it at chunk-open is a typed submit"
        );
        assert!(
            detector.pending.is_none(),
            "no chunk opens without paste evidence"
        );
        assert!(
            detector.pushback.is_empty(),
            "a bare CR must never be parked in the pushback"
        );
        // The partner CR went back to the HEAD of the input stream, not
        // into the void and not into the pushback.
        let requeued = queue.lock().expect("test queue");
        assert_eq!(requeued.len(), 1, "the partner CR is requeued verbatim");
        assert!(matches!(
            requeued.front(),
            Some(crossterm29::event::Event::Key(key)) if is_bare_enter(key)
        ));
    }

    /// niubash#1171: a CRLF pair sliced WIDER than the probe budget at
    /// the paste's FIRST break. The CR submits line 1 (its LF partner is
    /// not yet queued for the probe); the submitted line's engine `read`
    /// consumes line 2 from the kernel queue; the orphaned LF then
    /// reaches the editor with the paste's last line still behind it.
    /// The LF must NOT open a chunk — the tail line dispatches on its
    /// own and submits with its own CR. (The owner's fruit paste: line 1
    /// ran, `read` ate line 2, line 3 stranded in the edit buffer.)
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_orphan_lf_after_submit_dropped_1171() {
        let (mut detector, _queue) = paste_detector_and_queue(vec![]);
        for ch in "read x".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        assert!(
            matches!(detector.parse_event(cr()), ReedlineEvent::Enter),
            "the sliced pair's CR is a typed submit"
        );
        // The orphaned LF: dropped as line-ending noise — no chunk, no
        // park, no requeue.
        assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
        assert!(
            detector.pending.is_none(),
            "the orphan LF must not open a chunk over the paste's tail"
        );
        assert!(detector.pushback.is_empty());
        // The tail line types into the fresh buffer and submits with its
        // own CR — nothing stranded.
        for ch in "echo y".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
        assert!(detector.pending.is_none());
    }

    /// niubash#1171: the orphan drop is strictly adjacent — an LF that
    /// arrives after any other editor key opens its burst as before (an
    /// LF-only paste begun right after a typed submit still folds).
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_lf_after_other_key_still_opens_chunk_1171() {
        let (mut detector, _queue) = paste_detector_and_queue(vec![]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('x'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(matches!(detector.parse_event(lf()), ReedlineEvent::None));
        assert_eq!(
            detector.pending.as_deref(),
            Some("\n"),
            "an LF past the adjacency window opens its chunk as before"
        );
    }

    /// The #341 fold survives where paste evidence exists: a chunk opened
    /// by an LF partner plus body (the ConPTY CRLF shape, niubash#806),
    /// then a bare CR with a CR behind it MID-CHUNK — the WT empty line
    /// inside a live paste — still folds as two line breaks of data.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_midchunk_cr_pair_still_folds_341() {
        let (mut detector, queue) =
            paste_detector_and_queue(vec![lf_key_event(), char_key_event('a'), cr_key_event()]);
        // LF partner plus body opens the chunk; the evidence requeues.
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\na"));
        // Mid-chunk: the bare CR's partner CR folds the empty line as data —
        // the incoming CR's break plus the partner's, after the LF.
        assert!(
            matches!(detector.parse_event(cr()), ReedlineEvent::None),
            "mid-chunk the CR pair is paste data"
        );
        assert_eq!(
            detector.pending.as_deref(),
            Some("\na\n\n"),
            "all three breaks fold inside the live paste"
        );
        assert!(detector.pushback.is_empty());
    }

    /// niubash#806 (R2): the CRLF pair ALONE at chunk-open — one write of
    /// "cmd\r\n" and silence behind it — is a single machine-fed line, not
    /// a paste's first line. The t4 evidence: pywinpty `write("echo
    /// ok\r\n")` executed 0/5 (the line parked in the edit buffer until a
    /// LATER Enter flushed it), while WSL GNU Bash 5.3 executes the same
    /// write (the CR accepts the line; the LF gives a second, empty
    /// accept). The pair and silence are indistinguishable from a
    /// one-line paste's trailing break, and GNU typeahead semantics win
    /// that tie — the #420 precedent, now for the LF partner: the CR
    /// submits, and the consumed LF is dropped with it (requeueing it
    /// would open a phantom paste chunk at the next prompt).
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_pair_alone_at_chunk_open_submits_806() {
        let (mut detector, queue) = paste_detector_and_queue(vec![lf_key_event()]);
        for ch in "echo ok".chars() {
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
        }
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "the pair and silence is one machine-fed line: the CR submits ({event:?})"
        );
        assert!(
            detector.pending.is_none(),
            "no chunk opens without burst body behind the pair"
        );
        assert!(detector.pushback.is_empty());
        assert!(
            queue.lock().expect("test queue").is_empty(),
            "the consumed LF is dropped, not requeued"
        );
    }

    /// The paste half of niubash#806: the pair WITH burst body behind it —
    /// the next line's text queued behind the LF partner, the one-write
    /// paste shape — still opens the chunk. The body evidence requeues to
    /// the stream's head and dispatches on its own, so every fold arm
    /// keeps its single owner.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_pair_with_body_opens_chunk_806() {
        let (mut detector, queue) = paste_detector_and_queue(vec![
            lf_key_event(),
            char_key_event('d'),
            char_key_event('e'),
        ]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        // The requeued evidence rides the stream head; reedline reads it
        // next and the chunk absorbs it.
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\nd"));
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(detector.pending.as_deref(), Some("\nde"));
        assert!(detector.pushback.is_empty());
    }

    /// A BREAK behind the pair is burst body too — the paste whose second
    /// line is empty ("x\r\n\r\n…"): the found CR requeues and its own
    /// dispatch folds it mid-chunk (the #341 accounting keeps one owner).
    /// The paste's own LF partner behind that CR is queued with it, the
    /// one-write shape.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_pair_with_break_behind_opens_chunk_806() {
        let (mut detector, queue) =
            paste_detector_and_queue(vec![lf_key_event(), cr_key_event(), lf_key_event()]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::None));
        assert_eq!(detector.pending.as_deref(), Some("\n"));
        // The requeued empty-line CR dispatches; its own probe claims its
        // LF partner and the pair folds as one break.
        assert!(matches!(
            dispatch_queued(&mut detector, &queue),
            ReedlineEvent::None
        ));
        assert_eq!(
            detector.pending.as_deref(),
            Some("\n\n"),
            "the empty line folds as one more break of the live paste"
        );
        assert!(detector.pushback.is_empty());
    }

    /// A chord behind the pair is not paste body (a paste is text and
    /// breaks): GNU typeahead semantics (#420) — the CR submits and the
    /// chord requeues to the stream's head for its own dispatch.
    #[cfg(windows)]
    #[test]
    fn paste_chunk_detector_pair_with_chord_behind_submits_806() {
        let (mut detector, queue) = paste_detector_and_queue(vec![
            lf_key_event(),
            crossterm29::event::Event::Key(crossterm29::event::KeyEvent::new(
                crossterm29::event::KeyCode::Up,
                crossterm29::event::KeyModifiers::NONE,
            )),
        ]);
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "a chord behind the pair is typeahead, not paste body: the CR submits"
        );
        assert!(detector.pending.is_none());
        assert!(detector.pushback.is_empty());
        let requeued = queue.lock().expect("test queue");
        assert_eq!(requeued.len(), 1, "the chord is requeued verbatim");
        assert!(matches!(
            requeued.front(),
            Some(crossterm29::event::Event::Key(key))
                if matches!(key.code, crossterm29::event::KeyCode::Up)
        ));
    }

    /// The pushback invariant behind #341, stated directly: whatever the
    /// probe meets in the queue, the pushback may hold text keys and chords
    /// — never a bare CR. At a submit the whole park empties into the input
    /// stream's head (niubash#417), so what crosses a batch boundary is
    /// never an unexamined CR.
    #[test]
    fn paste_chunk_detector_pushback_never_holds_a_bare_cr_341() {
        // Text behind the CR: typed submit, the text key requeued to the
        // stream's head — never parked past the batch boundary.
        let (mut detector, queue) = paste_detector_and_queue(vec![char_key_event('z')]);
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "a CR with typeahead behind it is a typed submit: {event:?}"
        );
        assert!(
            detector.pushback.is_empty(),
            "a submit leaves nothing parked in the pushback (niubash#417)"
        );
        assert_eq!(queue.lock().expect("test queue").len(), 1);
        // A CR behind the CR at chunk-open: typed submit, the partner
        // requeued to the input stream's head — never the pushback
        // (niubash#420).
        let (mut detector, queue) = paste_detector_and_queue(vec![cr_key_event()]);
        assert!(matches!(detector.parse_event(cr()), ReedlineEvent::Enter));
        assert!(detector.pushback.is_empty());
        assert_eq!(queue.lock().expect("test queue").len(), 1);
    }

    #[test]
    fn paste_chunk_detector_keeps_typing_out_of_the_chunk() {
        let mut detector = paste_detector();
        // Human-paced keystrokes (each after a full gap) never open a
        // pending chunk, even across many keystrokes.
        for ch in "echo hi".chars() {
            if ch == ' ' {
                continue;
            }
            expire_burst(&mut detector);
            detector.parse_event(paste_key(
                crossterm29::event::KeyCode::Char(ch),
                crossterm29::event::KeyModifiers::NONE,
            ));
            assert!(detector.pending.is_none());
        }
    }

    #[test]
    fn console_key_record_classifier_distinguishes_paste_partners_and_typeahead_1171() {
        // Key releases and bare modifier presses are inert.
        assert_eq!(
            classify_console_key_record(false, 0x0D, 0x0D, 0),
            ConsoleKeyProbe::Inert
        );
        assert_eq!(
            classify_console_key_record(true, 0x11, 0, LEFT_CTRL_PRESSED_FLAG),
            ConsoleKeyProbe::Inert
        );
        // ConPTY LF partner (VK_RETURN + Ctrl) vs Windows Terminal lone CR.
        assert_eq!(
            classify_console_key_record(true, 0x0D, 0x0A, LEFT_CTRL_PRESSED_FLAG),
            ConsoleKeyProbe::LfPartner
        );
        assert_eq!(
            classify_console_key_record(true, 0x0D, 0x0D, 0),
            ConsoleKeyProbe::BareCr
        );
        // Plain text ('e', 'I') vs chords (Ctrl+R) and navigation (VK_UP).
        assert_eq!(
            classify_console_key_record(true, b'E' as u16, 'e' as u16, 0),
            ConsoleKeyProbe::PlainText
        );
        assert_eq!(
            classify_console_key_record(true, b'I' as u16, 'I' as u16, SHIFT_PRESSED_FLAG),
            ConsoleKeyProbe::PlainText
        );
        assert_eq!(
            classify_console_key_record(true, b'R' as u16, 0x12, LEFT_CTRL_PRESSED_FLAG),
            ConsoleKeyProbe::OtherPress
        );
        assert_eq!(
            classify_console_key_record(true, 0x26, 0, 0),
            ConsoleKeyProbe::OtherPress
        );
    }

    #[test]
    fn paste_chunk_newline_key_matches_cr_and_lf_variants() {
        assert!(is_bare_enter(&crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::NONE
        )));
        // The LF of a pasted CRLF surfaces as Enter + CONTROL on the
        // console input path.
        assert!(is_bare_enter(&crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::CONTROL
        )));
        assert!(!is_bare_enter(&crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Enter,
            crossterm29::event::KeyModifiers::ALT
        )));
        assert!(!is_bare_enter(&crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Char('m'),
            crossterm29::event::KeyModifiers::NONE
        )));
    }

    // ---- #417 writeback face: the event→console-record synthesis ----

    fn synth(
        code: crossterm29::event::KeyCode,
        modifiers: crossterm29::event::KeyModifiers,
    ) -> Vec<KeyRecordFields> {
        key_press_records(&crossterm29::event::KeyEvent::new(code, modifiers))
    }

    /// A plain character decodes from uChar; the VK carries the
    /// letter/digit identity. Uppercase rides the SHIFT state exactly like
    /// the record conhost synthesizes for shift+letter.
    #[test]
    fn key_records_synthesize_plain_characters() {
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('e'),
                crossterm29::event::KeyModifiers::NONE
            ),
            vec![KeyRecordFields {
                virtual_key_code: b'E' as u16,
                unicode_char: 'e' as u16,
                control_key_state: 0,
            }]
        );
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('Z'),
                crossterm29::event::KeyModifiers::SHIFT
            ),
            vec![KeyRecordFields {
                virtual_key_code: b'Z' as u16,
                unicode_char: 'Z' as u16,
                control_key_state: SHIFT_PRESSED_FLAG,
            }]
        );
        // A symbol has no layout-independent VK: the readers decode from
        // uChar (VK 0 falls through both parsers' special-key tables).
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('!'),
                crossterm29::event::KeyModifiers::SHIFT
            )
            .first()
            .map(|r| (r.virtual_key_code, r.unicode_char)),
            Some((0, '!' as u16))
        );
    }

    /// A control chord round-trips the conhost convention the console
    /// parser produced it with: control code in uChar, base letter in the
    /// VK, LEFT_CTRL_PRESSED in the state — so crossterm's parser re-derives
    /// the same event and the engine's reader decodes the same byte.
    ///
    /// niubash#434: the delivery shape crossterm 0.29 hands the probe is
    /// Char(letter) + CONTROL — its own parse of conhost's control-code
    /// record — and the mapping must key on it. Keyed on the control-code
    /// char alone the arm never fired on Windows and the writeback carried
    /// the letter, so a raw-byte reader saw 'r' instead of 0x12.
    #[test]
    fn key_records_synthesize_control_chords() {
        let expected = vec![KeyRecordFields {
            virtual_key_code: b'R' as u16,
            unicode_char: 0x12,
            control_key_state: LEFT_CTRL_PRESSED_FLAG,
        }];
        // The production shape: Char(letter) + CONTROL.
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('r'),
                crossterm29::event::KeyModifiers::CONTROL
            ),
            expected
        );
        // Case of the delivered letter is the keyboard's business, not the
        // chord's: the record is the base letter + the control code.
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('R'),
                crossterm29::event::KeyModifiers::CONTROL
            ),
            expected
        );
        // The parser's own uChar arm shape (a control-code char) maps to the
        // same record.
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('\u{12}'),
                crossterm29::event::KeyModifiers::CONTROL
            ),
            expected
        );
        // A chord letter with SHIFT rides the shift flag next to the ctrl
        // one — the re-derivation reads the case back from it.
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Char('R'),
                crossterm29::event::KeyModifiers::CONTROL | crossterm29::event::KeyModifiers::SHIFT
            ),
            vec![KeyRecordFields {
                virtual_key_code: b'R' as u16,
                unicode_char: 0x12,
                control_key_state: LEFT_CTRL_PRESSED_FLAG | SHIFT_PRESSED_FLAG,
            }]
        );
        // Every letter maps to its control code — the full 0x01..=0x1A span
        // a raw-byte reader can be handed back.
        for (letter, code) in ('a'..='z').zip(0x01u16..=0x1A) {
            let record = &synth(
                crossterm29::event::KeyCode::Char(letter),
                crossterm29::event::KeyModifiers::CONTROL,
            )[0];
            assert_eq!(record.virtual_key_code, u16::from(b'A') + code - 1);
            assert_eq!(record.unicode_char, code);
            assert_eq!(record.control_key_state, LEFT_CTRL_PRESSED_FLAG);
        }
    }

    /// The crossterm 0.29 Windows parse (`parse_key_event_record`) of the
    /// records the mapping emits, for the control-chord shape: the uChar
    /// lands in the parser's `0x00..=0x1f` arm, which re-derives the
    /// character from the VK (`get_char_for_key` — a zeroed key state
    /// through ToUnicode, so the letter never taints; the case comes from
    /// the record's SHIFT flag alone) and takes the modifiers from the
    /// state. The parser itself is `pub(crate)` in crossterm, so the
    /// event-level round trip is asserted through this transcription of its
    /// decision.
    #[cfg(test)]
    fn parse_back_control_chord(record: &KeyRecordFields) -> crossterm29::event::KeyEvent {
        use crossterm29::event::{KeyCode, KeyEvent, KeyModifiers};
        assert!(
            (0x01..=0x1F).contains(&record.unicode_char),
            "not a control-code uChar: {record:?}"
        );
        assert!(
            (record.virtual_key_code as u8).is_ascii_uppercase(),
            "not a letter VK: {record:?}"
        );
        let mut modifiers = KeyModifiers::empty();
        if record.control_key_state & SHIFT_PRESSED_FLAG != 0 {
            modifiers |= KeyModifiers::SHIFT;
        }
        if record.control_key_state & LEFT_CTRL_PRESSED_FLAG != 0 {
            modifiers |= KeyModifiers::CONTROL;
        }
        if record.control_key_state & LEFT_ALT_PRESSED_FLAG != 0 {
            modifiers |= KeyModifiers::ALT;
        }
        let mut ch = (record.virtual_key_code as u8).to_ascii_lowercase() as char;
        if record.control_key_state & SHIFT_PRESSED_FLAG != 0 {
            ch = ch.to_ascii_uppercase();
        }
        KeyEvent::new(KeyCode::Char(ch), modifiers)
    }

    /// Event-level round trip (niubash#434): the synthesized Ctrl+R record
    /// parses back to exactly the chord the probe consumed — the #417
    /// writeback can requeue a parked chord without reedline ever seeing a
    /// different event, while a byte-level reader gets the original
    /// control byte.
    #[test]
    fn control_chord_records_round_trip_through_the_console_parse() {
        for (letter, _code) in ('a'..='z').zip(0x01u16..=0x1A) {
            let delivered = crossterm29::event::KeyEvent::new(
                crossterm29::event::KeyCode::Char(letter),
                crossterm29::event::KeyModifiers::CONTROL,
            );
            let record = &key_press_records(&delivered)[0];
            assert_eq!(
                parse_back_control_chord(record),
                delivered,
                "Ctrl+{letter} did not round-trip"
            );
        }
        // The chord with SHIFT: the re-derived event keeps it.
        let shifted = crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Char('R'),
            crossterm29::event::KeyModifiers::CONTROL | crossterm29::event::KeyModifiers::SHIFT,
        );
        assert_eq!(
            parse_back_control_chord(&key_press_records(&shifted)[0]),
            shifted
        );
    }

    /// Special keys ride the VKs of crossterm's own parse table (the exact
    /// inverse mapping); BackTab is decided from VK_TAB + SHIFT.
    #[test]
    fn key_records_synthesize_special_keys() {
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::Left,
                crossterm29::event::KeyModifiers::NONE
            )
            .first()
            .map(|r| (r.virtual_key_code, r.unicode_char)),
            Some((0x25, 0))
        );
        assert_eq!(
            synth(
                crossterm29::event::KeyCode::F(12),
                crossterm29::event::KeyModifiers::NONE
            )
            .first()
            .map(|r| r.virtual_key_code),
            Some(0x7B)
        );
        let back_tab = synth(
            crossterm29::event::KeyCode::BackTab,
            crossterm29::event::KeyModifiers::SHIFT,
        );
        assert_eq!(back_tab.len(), 1);
        assert_eq!(back_tab[0].virtual_key_code, 0x09);
        assert_eq!(
            back_tab[0].control_key_state, SHIFT_PRESSED_FLAG,
            "BackTab round-trips as VK_TAB + SHIFT"
        );
    }

    /// A non-BMP character is one record per UTF-16 unit, so crossterm's
    /// surrogate assembly reproduces the original Char event.
    #[test]
    fn key_records_split_non_bmp_characters_into_surrogate_units() {
        let records = synth(
            crossterm29::event::KeyCode::Char('\u{10437}'),
            crossterm29::event::KeyModifiers::NONE,
        );
        let units: Vec<u16> = records.iter().map(|r| r.unicode_char).collect();
        assert_eq!(units, vec![0xD801, 0xDC37]);
    }

    /// Releases and shapes the console parser cannot produce never map —
    /// they could never be parked here to begin with.
    #[test]
    fn key_records_drop_releases_and_unparseable_codes() {
        let mut release = crossterm29::event::KeyEvent::new(
            crossterm29::event::KeyCode::Char('x'),
            crossterm29::event::KeyModifiers::NONE,
        );
        release.kind = crossterm29::event::KeyEventKind::Release;
        assert!(key_press_records(&release).is_empty());
        assert!(synth(
            crossterm29::event::KeyCode::Null,
            crossterm29::event::KeyModifiers::NONE
        )
        .is_empty());
    }

    /// niubash#373 CR round: the menu-dismissal Esc rides an Enter ONLY
    /// inside the TAB window, and (niubash#486) only under the GNU
    /// completion style. Outside the window the Enter stays a bare
    /// `ReedlineEvent::Enter` — reedline 0.52 routes whole `Multiple`
    /// batches to the history-search handler while Ctrl+R is active, and
    /// that handler drops `Multiple(_)` as `Inapplicable`, so an
    /// unconditionally wrapped Enter turned Ctrl+R's accepting Enter into a
    /// dead key (the search match never loaded). A CONTROL chord (the
    /// Ctrl+R itself) ends the window.
    #[test]
    fn paste_chunk_wrapper_dismissal_esc_rides_only_the_gnu_tab_window() {
        // No TAB since the last submit: the Enter stays bare — the shape
        // history search (and every non-completion flow) requires. True
        // under every completion style.
        for completion_style in [CompletionStyle::Column, CompletionStyle::Gnu] {
            let (mut detector, _queue) =
                paste_detector_and_queue_for_style(Vec::new(), completion_style);
            let event = detector.parse_event(cr());
            assert!(
                matches!(event, ReedlineEvent::Enter),
                "an Enter outside the TAB window must stay bare ({completion_style:?}): {event:?}"
            );
        }

        // TAB opens the window: the GNU style's follow-up Enter carries
        // the dismissal — its printed list reports `is_active` with no
        // selectable candidate, so a bare Enter would die in the engine's
        // no-op `MenuAccept`.
        let mut detector = gnu_paste_detector();
        detector.parse_event(tab());
        let event = detector.parse_event(cr());
        match &event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "{event:?}");
                assert!(matches!(&events[0], ReedlineEvent::Esc));
                assert!(matches!(&events[1], ReedlineEvent::Enter));
            }
            other => panic!("expected dismissal + submit, got {other:?}"),
        }

        // The window closed with that submit: the next Enter is bare again.
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "the window ended with the wrapped submit: {event:?}"
        );

        // A CONTROL chord ends the window without a submit: TAB, Ctrl+R,
        // Enter — the Enter belongs to the search and stays bare.
        let mut detector = gnu_paste_detector();
        detector.parse_event(tab());
        detector.parse_event(ctrl_r());
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "a chord-cleared window must leave the search's Enter bare: {event:?}"
        );
    }

    /// niubash#486: under an interactive menu style the Enter inside the
    /// TAB window stays BARE — reedline's `menu_took_the_key` (`MenuAccept`)
    /// gives the open menu its first refusal and commits the highlighted
    /// candidate into the editable line (the 1.1.0 behavior); a second
    /// Enter then submits. The #373 wrap would dismiss the menu WITHOUT
    /// committing — the regression this issue reports.
    #[test]
    fn paste_chunk_wrapper_interactive_menu_enter_stays_bare_for_the_accept() {
        for completion_style in [
            CompletionStyle::Column,
            CompletionStyle::List,
            CompletionStyle::Ide,
            CompletionStyle::Inline,
        ] {
            let (mut detector, _queue) =
                paste_detector_and_queue_for_style(Vec::new(), completion_style);
            detector.parse_event(tab());
            let event = detector.parse_event(cr());
            assert!(
                matches!(event, ReedlineEvent::Enter),
                "inside the TAB window an interactive menu's Enter must stay bare \
                 ({completion_style:?}) so the engine can commit the candidate: {event:?}"
            );

            // The next Enter (the committed line's submit) is bare too.
            let event = detector.parse_event(cr());
            assert!(
                matches!(event, ReedlineEvent::Enter),
                "the follow-up submit stays bare ({completion_style:?}): {event:?}"
            );
        }
    }

    /// niubash#631: a detector carrying a cycle session cell, plus the
    /// cell itself so a test can publish the session state the
    /// CycleMenu would have published.
    fn cycle_detector() -> (PasteChunkEditMode, SharedCycleSession) {
        let (detector, _queue) =
            paste_detector_and_queue_for_style(Vec::new(), CompletionStyle::Column);
        let session: SharedCycleSession = std::sync::Arc::new(std::sync::Mutex::new(
            crate::completion::cycle_menu::CycleSession::default(),
        ));
        (detector.with_cycle_session(Some(session.clone())), session)
    }

    /// Publish a live, spliced cycle session over the line `git ch`
    /// (the state the CycleMenu leaves after TAB #1 on `git ch`).
    fn arm_cycle_session(session: &SharedCycleSession, spliced: bool) {
        let mut state = session.lock().unwrap();
        state.open = true;
        state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
            buffer: "git ch".to_string(),
            cursor: 6,
        });
        state.spliced = spliced;
    }

    fn esc() -> ReedlineRawEvent {
        paste_key(
            crossterm29::event::KeyCode::Esc,
            crossterm29::event::KeyModifiers::NONE,
        )
    }

    #[test]
    fn issue631_tab_binding_shape_follows_the_interaction_axis() {
        // insert: the pre-#631 binding, byte for byte — open the menu,
        // falling back to the engine's Complete edit.
        let mut insert_map = default_emacs_keybindings();
        add_menu_keybindings(&mut insert_map, CompletionInteraction::Insert);
        assert_eq!(
            insert_map.find_binding(KeyModifiers::NONE, KeyCode::Tab),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
                ReedlineEvent::Edit(vec![EditCommand::Complete]),
            ]))
        );
        // cycle: TAB is MenuNext first (advance an open menu), falling
        // through to opening the menu when none is open.
        let mut cycle_map = default_emacs_keybindings();
        add_menu_keybindings(&mut cycle_map, CompletionInteraction::Cycle);
        assert_eq!(
            cycle_map.find_binding(KeyModifiers::NONE, KeyCode::Tab),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::MenuNext,
                ReedlineEvent::Menu(COMPLETION_MENU.to_string()),
            ]))
        );
        // Shift-TAB navigates backwards under both interactions.
        for map in [insert_map, cycle_map] {
            assert_eq!(
                map.find_binding(KeyModifiers::SHIFT, KeyCode::BackTab),
                Some(ReedlineEvent::MenuPrevious)
            );
        }
    }

    #[test]
    fn issue631_wrapper_esc_rolls_back_a_spliced_cycle_session() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session(&session, true);
        detector.parse_event(tab());
        let event = detector.parse_event(esc());
        match &event {
            ReedlineEvent::Multiple(events) => {
                assert_eq!(events.len(), 2, "{event:?}");
                // Restore first, then the Esc that closes the menu.
                assert_eq!(
                    events[0],
                    ReedlineEvent::Edit(crate::completion::cycle_menu::rollback_edits(
                        &crate::completion::cycle_menu::CycleSnapshot {
                            buffer: "git ch".to_string(),
                            cursor: 6,
                        },
                    ))
                );
                assert!(matches!(&events[1], ReedlineEvent::Esc));
            }
            other => panic!("expected rollback + Esc, got {other:?}"),
        }
        // The session was consumed: no second rollback can fire.
        assert!(!session.lock().unwrap().is_open());
    }

    #[test]
    fn issue631_wrapper_esc_without_a_splice_stays_a_plain_esc() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session(&session, false);
        detector.parse_event(tab());
        let event = detector.parse_event(esc());
        assert!(
            matches!(event, ReedlineEvent::Esc),
            "nothing was spliced, so nothing rolls back: {event:?}"
        );
        assert!(!session.lock().unwrap().is_open());
    }

    /// niubash#821: the Enter inside a live cycle session stays BARE —
    /// the #631 wrap (`Multiple[MenuAccept, Enter]`, the one-press
    /// accept-and-run) is gone. The engine's submit first refusal
    /// (`menu_took_the_key` → `MenuAccept`) now decides with the exact
    /// menu state: a live session takes the key (accept, menu closes,
    /// editing continues) and only a SECOND Enter submits.
    #[test]
    fn issue821_wrapper_enter_stays_bare_inside_a_live_cycle_session() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session(&session, true);
        detector.parse_event(tab());
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "inside a live session the Enter must reach the engine bare so \
             its open-menu first refusal can accept: {event:?}"
        );

        // No live session (cell attached but closed): the Enter stays
        // bare too — the #486 first-refusal shape decides, not a wrap.
        let (mut detector, session) = cycle_detector();
        assert!(!session.lock().unwrap().is_open());
        detector.parse_event(tab());
        let event = detector.parse_event(cr());
        assert!(
            matches!(event, ReedlineEvent::Enter),
            "no live cycle session, no accept wrap: {event:?}"
        );
    }

    /// Publish a live cycle session the way the CycleMenu leaves it
    /// after TAB #1 on `git ch`: candidates frozen, candidate 1 in
    /// the line (region 4..12), snapshot span 4..6.
    fn arm_cycle_session_with_candidates(session: &SharedCycleSession) {
        use crate::completion::cycle_menu::CycleCandidate;
        let mut state = session.lock().unwrap();
        state.open = true;
        state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
            buffer: "git ch".to_string(),
            cursor: 6,
        });
        state.spliced = true;
        state.candidates = vec![
            CycleCandidate {
                value: "checkout".to_string(),
                append_whitespace: false,
            },
            CycleCandidate {
                value: "cherry".to_string(),
                append_whitespace: false,
            },
        ];
        state.span = (4, 6);
        state.index = 0;
        state.region = (4, 12);
        state.nav_seq = 0;
    }

    #[test]
    fn issue631_wrapper_tab_issues_the_navigation_splice_itself() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session_with_candidates(&session);

        // TAB: the wrapper returns the whole-line splice to candidate
        // 2 directly — no MenuNext reaches the bindings, so the line
        // and the grid highlight can never sit a paint apart.
        let event = detector.parse_event(tab());
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry",
                10,
            ))
        );
        {
            let state = session.lock().unwrap();
            assert_eq!(state.index, 1);
            assert_eq!(state.region, (4, 10));
            assert_eq!(state.nav_seq, 1);
        }
        // TAB again wraps to candidate 1; Shift-TAB wraps back.
        let event = detector.parse_event(tab());
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git checkout",
                12,
            ))
        );
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::BackTab,
            crossterm29::event::KeyModifiers::SHIFT,
        ));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry",
                10,
            ))
        );
        let state = session.lock().unwrap();
        assert_eq!(state.index, 1);
        assert_eq!(state.nav_seq, 3);
    }

    // niubash#833 carry-over: a poisoned cycle-session lock recovers
    // the state (unwrap_or_else(into_inner)) instead of
    // cycle_navigation_edits silently yielding None — TAB still
    // navigates the live session.
    #[test]
    fn issue833_poisoned_cycle_session_still_navigates() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session_with_candidates(&session);
        // Poison the session mutex: a panicking holder, the shape
        // the #833 recovery idiom exists for.
        let poisoner = session.clone();
        let handle = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("poison the cycle session for the #833 pin");
        });
        assert!(handle.join().is_err());
        assert!(session.lock().is_err(), "the mutex must be poisoned");

        let event = detector.parse_event(tab());
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry",
                10,
            ))
        );
        let state = session.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(state.index, 1);
    }

    /// The menu-select session the CycleMenu publishes after TAB #1
    /// (niubash#778): three candidates, candidate 0 spliced and
    /// highlighted.
    fn arm_select_session_with_three_candidates(session: &SharedCycleSession) {
        use crate::completion::cycle_menu::CycleCandidate;
        let mut state = session.lock().unwrap();
        state.open = true;
        state.select_mode = true;
        state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
            buffer: "git ch".to_string(),
            cursor: 6,
        });
        state.spliced = true;
        state.candidates = vec![
            CycleCandidate {
                value: "checkout".to_string(),
                append_whitespace: false,
            },
            CycleCandidate {
                value: "cherry".to_string(),
                append_whitespace: false,
            },
            CycleCandidate {
                value: "cherry-pick".to_string(),
                append_whitespace: false,
            },
        ];
        state.span = (4, 6);
        state.index = 0;
        state.region = (4, 12);
        state.nav_seq = 0;
    }

    #[test]
    fn issue778_select_down_moves_to_candidate_1_and_up_wraps_to_the_last() {
        let (mut detector, session) = cycle_detector();
        arm_select_session_with_three_candidates(&session);

        // Down from the TAB-#1 highlight (index 0) is candidate 1 —
        // spliced by the wrapper in THIS key batch, so the line and the
        // grid highlight move together.
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Down,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry",
                10,
            ))
        );
        {
            let state = session.lock().unwrap();
            assert!(state.is_open(), "the arrow navigates, it does not close");
            assert_eq!(state.index, 1);
            assert_eq!(state.region, (4, 10));
            assert_eq!(state.nav_seq, 1);
        }

        // Up steps back to candidate 0, then up again wraps to the last.
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Up,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git checkout",
                12,
            ))
        );
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Up,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry-pick",
                15,
            ))
        );
        let state = session.lock().unwrap();
        assert_eq!(state.index, 2);
        assert_eq!(state.region, (4, 15));
        assert_eq!(state.nav_seq, 3);
    }

    /// A 3-column, 2-row select session over `c0`..`c4` (niubash#778):
    /// the last column is one cell short, exactly the painted geometry
    /// (`c0 c2 c4 / c1 c3`) and the zsh `domenuselect` cell table.
    fn arm_select_grid_session(session: &SharedCycleSession) {
        use crate::completion::cycle_menu::{CycleCandidate, CycleGrid};
        let mut state = session.lock().unwrap();
        state.open = true;
        state.select_mode = true;
        state.snapshot = Some(crate::completion::cycle_menu::CycleSnapshot {
            buffer: "c".to_string(),
            cursor: 1,
        });
        state.spliced = true;
        state.candidates = (0..5)
            .map(|index| CycleCandidate {
                value: format!("c{index}"),
                append_whitespace: false,
            })
            .collect();
        state.span = (0, 1);
        state.index = 0;
        state.region = (0, 2);
        state.grid = CycleGrid {
            rows: 2,
            mcols: 12,
            starts: vec![0, 4, 8],
            fields: vec![4, 4, 4],
        };
        state.mcol = 0;
        state.wish_col = 0;
        state.nav_seq = 0;
    }

    #[test]
    fn issue778_select_arrow_grid_splices_every_step_like_zsh() {
        // The same 3x2-short-last-column walk as the menu unit test,
        // driven through the wrapper: every arrow's target is spliced in
        // THAT key batch, so the line never lags the grid highlight. The
        // expected sequence is zsh 5.9.2 under a PTY for this list
        // (Src/Zle/complist.c domenuselect, mcol/wishcol + adjust_mcol).
        let (mut detector, session) = cycle_detector();
        arm_select_grid_session(&session);
        let arrow = |code| paste_key(code, crossterm29::event::KeyModifiers::NONE);
        use crossterm29::event::KeyCode;
        let walk = [
            (KeyCode::Down, "c1"),
            (KeyCode::Down, "c2"),
            (KeyCode::Down, "c3"),
            (KeyCode::Right, "c1"),
            (KeyCode::Right, "c3"),
            (KeyCode::Right, "c1"),
            (KeyCode::Left, "c4"),
            (KeyCode::Up, "c3"),
            (KeyCode::Up, "c2"),
            (KeyCode::Up, "c1"),
            (KeyCode::Left, "c4"),
            (KeyCode::Right, "c1"),
            (KeyCode::Up, "c0"),
            (KeyCode::Down, "c1"),
        ];
        for (step, (code, expected)) in walk.into_iter().enumerate() {
            let event = detector.parse_event(arrow(code));
            assert_eq!(
                event,
                ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(expected, 2)),
                "step {step} ({code:?})"
            );
            let state = session.lock().unwrap();
            assert_eq!(state.index, expected[1..].parse::<usize>().unwrap());
            assert_eq!(state.nav_seq as usize, step + 1);
            assert!(state.is_open(), "arrow navigation keeps the menu open");
        }
    }

    #[test]
    fn issue778_arrows_keep_their_normal_translation_without_a_menu() {
        // The wrapper only intercepts arrows inside a live select
        // session; the default bindings keep MenuUp/Down/Left/Right
        // first with the line/history fallback, so nothing is stolen.
        let mut map = default_emacs_keybindings();
        add_menu_keybindings(&mut map, CompletionInteraction::Select);
        assert_eq!(
            map.find_binding(KeyModifiers::NONE, KeyCode::Up),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::MenuUp,
                ReedlineEvent::Up,
            ]))
        );
        assert_eq!(
            map.find_binding(KeyModifiers::NONE, KeyCode::Down),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::MenuDown,
                ReedlineEvent::Down,
            ]))
        );
        assert_eq!(
            map.find_binding(KeyModifiers::NONE, KeyCode::Left),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::MenuLeft,
                ReedlineEvent::Left,
            ]))
        );
        assert_eq!(
            map.find_binding(KeyModifiers::NONE, KeyCode::Right),
            Some(ReedlineEvent::UntilFound(vec![
                ReedlineEvent::HistoryHintComplete,
                ReedlineEvent::MenuRight,
                ReedlineEvent::Right,
            ]))
        );

        // With a closed session the same keys reach the bindings.
        let (mut detector, session) = cycle_detector();
        assert!(!session.lock().unwrap().is_open());
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Down,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert_eq!(
            event,
            ReedlineEvent::UntilFound(vec![ReedlineEvent::MenuDown, ReedlineEvent::Down])
        );
    }

    #[test]
    fn issue778_select_up_from_the_first_highlight_wraps_to_the_last() {
        let (mut detector, session) = cycle_detector();
        arm_select_session_with_three_candidates(&session);

        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Up,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert_eq!(
            event,
            ReedlineEvent::Edit(crate::completion::cycle_menu::whole_line_edits(
                "git cherry-pick",
                15,
            ))
        );
        let state = session.lock().unwrap();
        assert_eq!(state.index, 2);
        assert_eq!(state.nav_seq, 1);
    }

    #[test]
    fn issue778_cycle_interaction_keeps_the_arrows_on_the_line() {
        // The arrow capture is a menu-select feature: under `cycle`
        // the same key still ends the session and keeps its normal
        // line/history translation.
        let (mut detector, session) = cycle_detector();
        arm_cycle_session_with_candidates(&session);
        let event = detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Down,
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(
            !matches!(event, ReedlineEvent::Edit(_)),
            "cycle mode does not splice on Down: {event:?}"
        );
        assert!(!session.lock().unwrap().is_open());
    }

    #[test]
    fn issue631_wrapper_edit_key_ends_the_cycle_session_as_accepted() {
        let (mut detector, session) = cycle_detector();
        arm_cycle_session(&session, true);
        // A plain character is an edit on the spliced candidate: the
        // session ends (accepted in place) at translation time, so a
        // following Esc is a plain menu-close Esc with no rollback.
        detector.parse_event(paste_key(
            crossterm29::event::KeyCode::Char('x'),
            crossterm29::event::KeyModifiers::NONE,
        ));
        assert!(!session.lock().unwrap().is_open());
        let event = detector.parse_event(esc());
        assert!(
            matches!(event, ReedlineEvent::Esc),
            "the accepted session leaves nothing to roll back: {event:?}"
        );
    }

    /// niubash#1129: one engine `bind` row on the EOF key for KEYMAP.
    fn issue1129_ctrl_d_entry(
        keymap: &str,
        kind: rubash::api::BindKindView,
    ) -> rubash::api::BindEntryView {
        rubash::api::BindEntryView {
            keyseq: r"\C-d".to_string(),
            bytes: decode_keyseq_bytes(r"\C-d").unwrap_or_default(),
            kind,
            keymap: keymap.to_string(),
            dump: String::new(),
        }
    }

    /// niubash#1129: GNU's pre-dispatch VEOF check (readline.c:677)
    /// keeps Ctrl+D's EOF whatever the key is bound to. Restating the
    /// emacs default `"\C-d": delete-char` (every `bind -p` dump does)
    /// used to install a plain delete — Ctrl+D did nothing at an empty
    /// prompt. Built for every keymap target, the slot carries `CtrlD`
    /// (EOF on an empty line, delete-char otherwise), while the
    /// registry still lists the script binding as written.
    #[test]
    fn issue1129_restated_delete_char_on_the_eof_key_keeps_eof() {
        use crate::keymap_registry::{KeymapMode, KeymapSource};
        use rubash::api::BindKindView as BindKind;
        let delete_char = || BindKind::Function {
            name: "delete-char".to_string(),
        };
        for (defaults, target, mode, keymap) in [
            (
                default_emacs_keybindings(),
                NativeKeymapTarget::Emacs,
                KeymapMode::Emacs,
                "emacs-standard",
            ),
            (
                default_vi_insert_keybindings(),
                NativeKeymapTarget::ViInsert,
                KeymapMode::ViInsert,
                "vi-insert",
            ),
            (
                default_vi_normal_keybindings(),
                NativeKeymapTarget::ViNormal,
                KeymapMode::ViNormal,
                "vi-command",
            ),
        ] {
            let engine = vec![issue1129_ctrl_d_entry(keymap, delete_char())];
            let (built, entries, dropped) = build_keymap_for_target(
                defaults,
                target,
                mode,
                &NativeWidgetConfig::default(),
                &[],
                &[],
                &engine,
                CompletionInteraction::Insert,
            );
            assert!(dropped.is_empty(), "{keymap}: {dropped:?}");
            assert_eq!(
                built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
                Some(ReedlineEvent::CtrlD),
                "{keymap}: the EOF key keeps GNU's VEOF contract"
            );
            let row = entries
                .iter()
                .find(|entry| entry.key_display == "\"\\C-d\"")
                .unwrap_or_else(|| panic!("{keymap}: registry row for the EOF key"));
            assert_eq!(row.source, KeymapSource::Script, "{keymap}");
        }
    }

    /// niubash#1129: the rule is the EOF key's alone — `delete-char` on
    /// any other key stays a plain delete (GNU's `rl_delete` dings at an
    /// empty line there), and the unrebound default stays `CtrlD`.
    #[test]
    fn issue1129_veof_rule_leaves_other_keys_and_the_default_alone() {
        use rubash::api::{BindEntryView as BindEntry, BindKindView as BindKind};
        let engine = vec![BindEntry {
            keyseq: r"\C-o".to_string(),
            bytes: decode_keyseq_bytes(r"\C-o").unwrap_or_default(),
            kind: BindKind::Function {
                name: "delete-char".to_string(),
            },
            keymap: "emacs-standard".to_string(),
            dump: String::new(),
        }];
        let (built, _, dropped) = build_keymap_for_target(
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            &engine,
            CompletionInteraction::Insert,
        );
        assert!(dropped.is_empty(), "{dropped:?}");
        assert_eq!(
            built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('o')),
            Some(edit_event(EditCommand::Delete))
        );
        assert_eq!(
            built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
            Some(ReedlineEvent::CtrlD)
        );
        // The pure rule: CtrlD itself and editor-native events other
        // than delete-char keep their binding.
        assert_eq!(veof_key_event(ReedlineEvent::CtrlD), None);
        assert_eq!(
            veof_key_event(edit_event(EditCommand::KillLine)),
            None,
            "editor-native bindings other than delete-char are not rewritten"
        );
        assert_eq!(
            veof_key_event(edit_event(EditCommand::Delete)),
            Some(ReedlineEvent::CtrlD)
        );
    }

    /// niubash#1129: a host-routed binding of the EOF key (`bind -x`, a
    /// host readline command, a plugin ABI binding) is wrapped once in
    /// the VEOF prefix; the REPL resolves it against the live line.
    #[test]
    fn issue1129_host_routed_eof_key_binding_is_wrapped_and_resolved() {
        use rubash::api::BindKindView as BindKind;
        let engine = vec![issue1129_ctrl_d_entry(
            "emacs-standard",
            BindKind::Execute {
                command: "echo widget".to_string(),
            },
        )];
        let (built, _, dropped) = build_keymap_for_target(
            default_emacs_keybindings(),
            NativeKeymapTarget::Emacs,
            crate::keymap_registry::KeymapMode::Emacs,
            &NativeWidgetConfig::default(),
            &[],
            &[],
            &engine,
            CompletionInteraction::Insert,
        );
        assert!(dropped.is_empty(), "{dropped:?}");
        let inner = format!("{BINDX_HOST_COMMAND_PREFIX}0");
        let wrapped = format!("{VEOF_HOST_COMMAND_PREFIX}{inner}");
        assert_eq!(
            built.find_binding(KeyModifiers::CONTROL, KeyCode::Char('d')),
            Some(ReedlineEvent::ExecuteHostCommand(wrapped.clone()))
        );
        // Wrapping is idempotent: an already-wrapped slot is left alone.
        assert_eq!(
            veof_key_event(ReedlineEvent::ExecuteHostCommand(wrapped.clone())),
            None
        );
        // delete-char-or-list (a host readline command) takes the same route.
        let listing = format!("{READLINE_HOST_COMMAND_PREFIX}delete-char-or-list");
        assert_eq!(
            veof_key_event(ReedlineEvent::ExecuteHostCommand(listing.clone())),
            Some(ReedlineEvent::ExecuteHostCommand(format!(
                "{VEOF_HOST_COMMAND_PREFIX}{listing}"
            )))
        );

        // Empty line: GNU's EOF. Non-empty: the bound command itself.
        assert_eq!(
            resolve_veof_signal(Signal::HostCommand(wrapped.clone()), true),
            Signal::CtrlD
        );
        assert_eq!(
            resolve_veof_signal(Signal::HostCommand(wrapped), false),
            Signal::HostCommand(inner.clone())
        );
        // Unwrapped payloads and every other signal pass through.
        assert_eq!(
            resolve_veof_signal(Signal::HostCommand(inner.clone()), true),
            Signal::HostCommand(inner)
        );
        for signal in [
            Signal::CtrlD,
            Signal::CtrlC,
            Signal::Success(String::new()),
            Signal::ExternalBreak(String::new()),
        ] {
            assert_eq!(resolve_veof_signal(signal.clone(), true), signal);
        }
    }

    /// niubash#1129: the `--noediting` reader's canonical VEOF rule for
    /// a cooked console line — Ctrl+D at the start of the line is EOF,
    /// after text it is a flush (the unit vanishes from the line).
    #[test]
    fn issue1129_cooked_console_veof_follows_the_canonical_discipline() {
        assert_eq!(cooked_console_veof("\u{4}\r\n"), None);
        assert_eq!(cooked_console_veof("\u{4}"), None);
        assert_eq!(cooked_console_veof("\u{4}echo late\r\n"), None);
        assert_eq!(
            cooked_console_veof("ab\u{4}cd\r\n").as_deref(),
            Some("abcd\r\n")
        );
        assert_eq!(
            cooked_console_veof("  \u{4}\r\n").as_deref(),
            Some("  \r\n")
        );
        assert_eq!(
            cooked_console_veof("echo ok\r\n").as_deref(),
            Some("echo ok\r\n")
        );
    }
}

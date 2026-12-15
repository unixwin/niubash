//! Shell state and execution entry point
//!
//! Wraps a `rubash::api::Session` (the 1.5.0 Session contract) and
//! provides the interactive shell machinery (prompt, history,
//! completion). All shell language semantics are delegated to
//! rubash; this layer only adds the Windows-facing UX. Every engine
//! reach is a `rubash::api` contract face: the tier-C executor seam
//! this layer used to hold behind `crate::engine_seam` (niubash#1121)
//! retired onto the rubash#4249 Phase-1 contract faces, and the
//! `tests/api_seam_ratchet.rs` structure ratchet keeps it retired.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rubash::api::{
    AstRunOutcome, BindEntryView, BindKindView, FinishDuties, PreparedLine, RunOptions, Session,
    SessionHistoryWrite,
};
use rubash::{decode_to_visible_text, lexer::tokenize, parser::parse, Ast, Token, TokenKind};
use ruline::Reedline;

use crate::completion::{
    CompletionBehavior, CompletionHostFaces, CompletionState, NiubashCompleter,
};
use crate::config::{
    load as load_config, AutosuggestConfig, CommandNotFoundHint, EditorMode, HookConfig,
    MenuConfig, NativeWidgetBinding, NativeWidgetConfig, SyntaxHighlightConfig,
};
use crate::path_utils::{shell_home_dir, shell_path_to_host_path, split_shell_path_list};
use crate::prompt::{
    strip_readline_ignore_markers, BashPrompt, FloorDecoration, NiubashPrompt, PromptBackend,
};
use crate::prompt_segments::{
    SegmentId, SegmentPreset, SegmentPrompt, SegmentPromptAdapter, SegmentPromptConfig,
};

use crate::winuxcmd;

const COMPATIBLE_SHELL_PATH_ENV: &str = "NIU_COMPATIBLE_SHELL_PATH";
const NIU_RC_FILE: &str = ".niubashrc";
/// Niubash-native non-interactive environment file variable. Takes precedence
/// over `BASH_ENV` so an agent shell can point at a dedicated init file.
const NIU_ENV_VAR: &str = "NIU_ENV";
/// GNU bash non-interactive environment file variable. Sourced by default for
/// non-interactive shells; kept for bash compatibility (OpenCode and other
/// agents already use BASH_ENV).
const BASH_ENV_VAR: &str = "BASH_ENV";

/// GNU bash's compiled-in default primary prompt, used when the
/// environment carries no PS1 at all (niubash#672). Verified against
/// the GNU 5.3.20 oracle: an interactive shell started with PS1 unset
/// reports `PS1=[\s-\v\$ ]` (and renders `bash-5.3$ ` / `bash-5.3# `).
const GNU_DEFAULT_PS1: &str = "\\s-\\v\\$ ";

/// Split a PS1 value around the seeded GNU default (niubash#1125):
/// `Some((prefix, suffix))` when the value carries the skeleton exactly
/// once — verbatim (`("", "")`), or with additive wrapper text around it,
/// the shape a Python venv `activate` (`PS1="(env) ${PS1:-}"`) or VS Code
/// shell integration (`PS1="\[<OSC 633;A>\]$PS1\[<OSC 633;B>\]"`) leaves
/// behind. `None` when the skeleton is absent, when it appears twice
/// (`PS1="$PS1$PS1"` composes, it does not wrap), or when the match is
/// not a real escape run: an odd backslash run right before it makes the
/// skeleton's leading backslash the second half of an escaped `\\`.
fn split_seeded_ps1(value: &str) -> Option<(&str, &str)> {
    let start = value.find(GNU_DEFAULT_PS1)?;
    let (prefix, rest) = value.split_at(start);
    let suffix = &rest[GNU_DEFAULT_PS1.len()..];
    let backslashes_before = prefix.bytes().rev().take_while(|b| *b == b'\\').count();
    if backslashes_before % 2 == 1 || suffix.contains(GNU_DEFAULT_PS1) {
        return None;
    }
    Some((prefix, suffix))
}

/// Editor outcome produced by a shell-function widget.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WidgetOutcome {
    /// Replacement buffer text; `None` keeps the buffer unchanged. An empty
    /// string is a valid replacement (it clears the line).
    pub buffer: Option<String>,
    /// Byte offset for the cursor inside the (possibly new) buffer; ignored
    /// when absent.
    pub cursor: Option<usize>,
    /// Submit the buffer after applying the outcome.
    pub accept: bool,
    /// niubash#977: true when this run was unwound by an UNTRAPPED
    /// SIGINT — the engine's `BindXRunOutcome::interrupted` verdict,
    /// passed through. The REPL discards the edit line when it is
    /// true (and settles `$?` = 1). Only the `bind -x` route sets
    /// it; widget functions have no discard record on their route
    /// and always leave it false.
    pub interrupted: bool,
}

/// GAP-7 (niubash#863): the editor callbacks' handle on the REPL's
/// shell — the structural settlement of the completion `Send`
/// question, replacing the retired thread-local bridge
/// (`COMPLETION_BRIDGE` / `SCOPED_COMPLETION_BRIDGE`).
///
/// reedline's completion callbacks are invoked synchronously inside
/// `Reedline::read_line`, on the REPL's main thread, while the
/// shell's `Rc<RefCell<Shell>>` borrow lives in the REPL caller
/// frame — and every callback slot is `Send`-bound
/// (`Reedline::with_completer` takes `Box<dyn Completer + Send>`,
/// the menus carry `Box<dyn Completer + Send>` too, and
/// `Highlighter: Send`), while `Session` is deliberately `!Send`
/// (its `PhantomData<Rc<()>>` marker) and `Shell` carries `Rc`
/// state. The callbacks therefore cannot own or borrow the session
/// across the `read_line` call, and ruline exposes no hook that
/// would let the host service a completion from outside the read.
/// What a callback CAN do is hold the REPL's own
/// `Rc<RefCell<Shell>>` and, at the moment it is invoked (when the
/// session legitimately lives on this thread), borrow it and open
/// one `Session::begin_completion_attempt` guard per completion.
/// This handle is that `Rc`, wrapped for the `Send` bound.
///
/// The handle is never `Sync`: a completer or highlighter is only
/// ever reached through `&mut` / `&` calls reedline makes on the
/// thread driving the editor, never shared between threads.
///
/// SAFETY (the `unsafe impl Send` below): the handle records the
/// thread that created it, and every access asserts the current
/// thread is that home thread, so a violation of the confinement
/// invariant panics instead of racing an `Rc` refcount. The
/// invariant itself is the REPL's construction: handles are
/// created only in `build_line_editor` (and test drivers) from the
/// REPL loop's own `Rc`; the editor receiving the callbacks is
/// created, driven (`read_line`) and dropped on that same thread;
/// and no niubash code moves a `Reedline`, completer, menu or
/// highlighter to another thread — background workers (git prompt
/// cache, segment refresh, idle repaint) receive only `Arc`-shared
/// state, never the editor. The wrapped `Rc` therefore never
/// leaves its home thread and its refcount is only touched there.
#[derive(Clone)]
pub(crate) struct EditorShellHandle {
    shell: Rc<RefCell<Shell>>,
    home: std::thread::ThreadId,
}

// SAFETY: see the type documentation — the handle is confined to
// its recorded home thread by an assertion on every access, and
// the editor that carries it never leaves that thread.
unsafe impl Send for EditorShellHandle {}

impl EditorShellHandle {
    pub(crate) fn new(shell: Rc<RefCell<Shell>>) -> Self {
        Self {
            shell,
            home: std::thread::current().id(),
        }
    }

    fn assert_home_thread(&self) {
        assert_eq!(
            std::thread::current().id(),
            self.home,
            "editor shell handle used off its home thread: the handle must stay \
             on the thread that built the line editor"
        );
    }

    /// Run `f` with the shell mutably borrowed — the editor
    /// flavor's entry into the attempt drivers
    /// (`Shell::drive_completion` and siblings).
    pub(crate) fn with_shell_mut<R>(&self, f: impl FnOnce(&mut Shell) -> R) -> R {
        self.assert_home_thread();
        f(&mut self.shell.borrow_mut())
    }

    /// Borrow the shell mutably for one attempt-scoped read (the
    /// highlighter's live-view read opens a short attempt on this
    /// borrow).
    pub(crate) fn borrow_mut(&self) -> std::cell::RefMut<'_, Shell> {
        self.assert_home_thread();
        self.shell.borrow_mut()
    }
}

/// Top-level shell state.
/// Source of an interactive session-exit attempt at the REPL prompt
/// (niubash#1131).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractiveExitSource {
    /// Interactive EOF (`^D` at an empty prompt).
    Eof,
    /// Interactive `exit` / `logout` command line.
    ExitBuiltin,
}

// A shell can run interactive startup files and hooks without ever reading
// an editor line (-C, -i script). Keep that independent of prompt semantics.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartupMode {
    Editor,
    Command,
    OneShot,
}

pub struct Shell {
    /// The engine session this shell drives (the 1.5.0 Session
    /// contract). Finish routes drive the session's finish guard
    /// ([`Session::begin_finish`], niubash#863 GAP-8) on this
    /// borrow and never consume it, so the session stays live
    /// after a finish and the accessors below keep reading it —
    /// the sanctioned post-finish read is
    /// [`Shell::current_host_cwd`], whose post-trap `PWD` read is
    /// the #668 value the finish outcome reports as `final_cwd`.
    /// `None` only transiently during construction; the accessors
    /// panic on use before that point, which is a host bug by
    /// construction.
    pub session: Option<Session>,
    pub completion_state: Arc<Mutex<CompletionState>>,
    /// niubash#840: the completion behavior this shell currently
    /// resolves — the config layer's value at construction, re-resolved
    /// by [`Shell::sync_niu_environment_from_engine`] alongside the menu
    /// / autosuggest / highlighting settings. [`Shell::update_completion_state`]
    /// copies it into the shared state on every sync; the state used to
    /// be seeded once at construction and never re-synced, so a
    /// mid-session change never reached the completer.
    completion_behavior: CompletionBehavior,
    pub prompt: PromptBackend,
    /// Product floor prompt (defaults-as-floor, design §14.5): the
    /// config-derived native prompt that renders only while the prompt slot
    /// is unclaimed. A claim is a non-empty PS1 in the executor environment
    /// — set by the user's own rc, an enabled external framework
    /// (oh-my-bash theme, `starship init bash`), or a runtime command.
    /// `sync_bash_prompt_from_env` swaps in the bash-compatible channel on
    /// claim and restores this floor on release; the floor itself never
    /// writes PS1, so it can never fight an active claim.
    floor_prompt: PromptBackend,
    /// Windows factory-default "Git Bash compatible" prompt is active:
    /// every prompt rebuild re-renders it from the current directory until
    /// a PS1/theme claim displaces it (the claim check lives in
    /// `prompt_for_display`). Never set for one-shot shells.
    /// off-Windows the field is write-only (the refresh site is cfg'd out)
    /// — the allow keeps the -D warnings unix lanes clean.
    #[cfg_attr(not(windows), allow(dead_code))]
    gitbash_prompt_active: bool,
    /// niubash#947: the raw NIU_PROMPT_* selection the floor prompt was
    /// last built from. `sync_niu_environment_from_engine` rebuilds the
    /// floor only when the mirrored selection differs, so an unchanged
    /// rc costs one comparison per line and an invalid value warns once.
    prompt_selection: crate::config::PromptSelection,
    /// niubash#592 (S2): sequence number of the most recent prompt pass
    /// whose clone `prompt_for_display` stamped with a computed Vcs
    /// value. Incremented only alongside a stamp; the number is
    /// probe/debugging identity for "which pass computed this value",
    /// never a freshness input — every pass recomputes unconditionally.
    /// Written only on the Windows surface (the segments Vcs computation
    /// is cfg'd there), like `gitbash_prompt_active` above.
    #[cfg_attr(not(windows), allow(dead_code))]
    vcs_pass_seq: u64,
    /// niubash#672: this shell seeded PS1 with the GNU compiled-in
    /// default at interactive entry because the environment carried no
    /// PS1 at all. While the variable still holds exactly that seeded
    /// value it is NOT a prompt claim: the product floor keeps
    /// rendering (design §14.5), exactly as if PS1 were unset. Any
    /// write by the user changes the value and claims the slot through
    /// the ordinary path; a user who deliberately assigns the default
    /// string verbatim keeps the floor (accepted, documented edge —
    /// the value alone cannot distinguish the two authors).
    /// niubash#1125 widens the unclaimed shapes to the skeleton wrapped
    /// by additive text (`split_seeded_ps1`): a venv/conda prefix or VS
    /// Code's OSC 633 marks render around the floor instead of
    /// displacing it. The same edge applies — a hand-written PS1 that
    /// embeds the default verbatim (`PS1='[\t] \s-\v\$ '`) decorates the
    /// floor rather than claiming the slot.
    ps1_seeded_default: bool,
    /// niubash#1215: last non-zero `(columns, rows)` observed by
    /// [`Shell::refresh_winsize_variables`]. Windows has no kernel SIGWINCH
    /// signal, so a change from a previously observed size synthesizes a
    /// WINCH trap delivery when a WINCH trap is active.
    last_terminal_size: Option<(u16, u16)>,
    pub home_dir: PathBuf,
    pub shell_root: Option<PathBuf>,
    /// niubash#1144 §4.4: the machine layer's winuxcmd root in a
    /// per-machine install (`None` in every single-layer mode). `/etc`
    /// reads fall back to it per file; it is never written.
    pub machine_shell_root: Option<PathBuf>,
    pub history_path: PathBuf,
    pub history_max_size: usize,
    pub history_ignore_space_prefixed: bool,
    /// Handle to the hosted history provider, retained so a host can run
    /// the session-end write explicitly (see
    /// [`Shell::flush_session_history`]). The standard one-shot funnel does
    /// NOT call this: since #281 its rc-0 exits return from main normally,
    /// so the provider's own Drop flush runs — this exists for embedding
    /// hosts that terminate through `std::process::exit` on paths the
    /// funnel does not own. `None` in test constructions that never touch
    /// history.
    history_provider: Option<Rc<RefCell<crate::history::RubashHistoryProvider>>>,
    /// niubash#661: armed at the end of `enter_interactive`, once the
    /// host has pointed `HISTFILE` at the history path chosen at
    /// construction. While armed, `refresh_history_settings` treats a
    /// live `HISTFILE` naming a different file as a redirect of the
    /// session stream. Before arming, an inherited `HISTFILE` must NOT
    /// redirect anything through this watch: it already had its one
    /// say at construction, where a non-empty value seeded the file of
    /// record when no configured path exists (niubash#888); only an
    /// assignment made inside the session counts as a redirect.
    history_redirect_armed: bool,
    /// niubash#661: a redirect was applied to the provider and
    /// `history_path` by the last refresh; the REPL loop consumes this
    /// to rebuild the line editor, whose history instance still backs
    /// the old file. Taken by `take_history_redirect`.
    history_redirect_pending_editor_rebuild: bool,
    pub menu_config: MenuConfig,
    pub editor_mode: EditorMode,
    /// Command-not-found package-search hint policy (niubash#249): off by
    /// default — a typo prints only the GNU one-liner;
    /// `NIU_COMMAND_NOT_FOUND_HINT=wpm` opts in to a wpm-only near-miss
    /// suggestion.
    pub command_not_found_hint: CommandNotFoundHint,
    /// Last observed engine `set -o emacs` / `set -o vi` flag pair, used by
    /// [`Shell::refresh_edit_mode`] to recover which of the two the user
    /// flipped last (GNU's editing-mode is one shared state; the engine
    /// stores the two options as independent flags). `None` until the first
    /// observation.
    edit_flags_seen: Option<(bool, bool)>,
    pub autosuggest: AutosuggestConfig,
    pub syntax_highlighting: SyntaxHighlightConfig,
    pub native_widgets: NativeWidgetConfig,
    pub native_widget_bindings: Vec<NativeWidgetBinding>,
    /// User-declared widget bindings parsed from `NIU_BINDKEYS` in the
    /// startup rc. Applied regardless of the native-widget pack gate.
    pub user_widget_bindings: Vec<NativeWidgetBinding>,
    /// Engine-registered `bind` bindings (the `Session::bind_view`
    /// snapshot taken after rc sourcing / at the last keymap
    /// rebuild). The reedline keymaps mirror these; `bind -x`
    /// entries trigger through the `__niu_bindx` sentinel and run
    /// via [`Shell::run_bind_x_command`].
    pub engine_bindings: Vec<BindEntryView>,
    /// Registry generation at snapshot time; compared against
    /// the registry's live generation (the bind view's
    /// `generation`) between prompts so a runtime `bind` call
    /// rebuilds the mirrored keymaps (GNU takes effect
    /// immediately; reedline keymaps are baked at editor build
    /// time).
    pub engine_bind_generation: u64,
    /// The `NIU_BINDKEYS` text the last `load_user_widget_bindings` call
    /// parsed (niubash#849): the staleness probe compares the live
    /// variable against this snapshot, so a re-sourced rc (setup
    /// re-apply, a wizard edit, a plain `source`) that changes the
    /// declarations is noticed instead of waiting for an unrelated
    /// engine-bind generation bump.
    user_bindkeys_seen: Option<String>,
    /// The `NIU_COMPDEFS` text the last `load_user_compdefs` call
    /// parsed (niubash#849); same staleness role as `user_bindkeys_seen`.
    user_compdefs_seen: Option<String>,
    /// Set when `apply_setup_config_if_pending` consumed an edit-mode
    /// flip itself (niubash#849): `refresh_edit_mode` normalizes the
    /// observed flags as it resolves, so the REPL loop's own
    /// `refresh_edit_mode` probe would see "no change" afterwards and
    /// never rebuild the editor. The flag carries the change across.
    edit_mode_rebuild_pending: bool,
    /// User-declared completion functions parsed from `NIU_COMPDEFS` in the
    /// startup rc: `(command, function)` pairs.
    pub compdefs: Vec<(String, String)>,
    /// Config-layer completion directories (`FullConfig::completion_dirs`),
    /// recorded at construction so the post-rc `load_user_compdefs` reload
    /// (NIU_COMPDEFS directory entries, issue #306) rebuilds the union
    /// instead of dropping the config surface.
    config_completion_dirs: Vec<PathBuf>,
    pub hooks: HookConfig,
    pub aliases: HashMap<String, String>,
    pub last_interactive_command: Option<String>,
    pub last_interactive_exit_code: Option<i32>,
    /// niubash#846: wall-clock duration of the last executed
    /// interactive line, measured by the host around the engine call.
    /// This is the REAL producer behind the prompt's
    /// `NIU_CMD_EXEC_TIME_MS` / `NIU_LAST_COMMAND_DURATION` channels:
    /// `run_precmd_hooks` publishes it to the process env the prompt
    /// segments read, once per prompt pass. `None` until a line has
    /// actually executed (a discarded line measures nothing).
    pub last_command_duration_ms: Option<u64>,
    pub line_editor: Option<Reedline>,
    bash_prompt_command_running: bool,
    interactive_lines_read: usize,
    // True once this shell enters the interactive REPL. Easter eggs are
    // routed only from here so `niu -c`, script files, and piped stdin stay
    // quiet and deterministic.
    pub interactive: bool,
    // --norc: do not source the interactive startup file.
    pub no_rc: bool,
    // --noprofile: do not run login-profile startup.
    pub no_profile: bool,
    // --rcfile / --init-file: alternate startup file.
    pub rc_file: Option<PathBuf>,
    // --noediting: disable readline-style line editing in the REPL.
    pub no_editing: bool,
    // rubash#2129 (niu companion): this session's login classification,
    // owned by the host and derived ONLY from this process's own
    // invocation — the argv[0] `-` seed recorded at construction, the
    // `ShellInvocation` parse recorded by
    // `apply_invocation_before_startup`, or the legacy `-c -l` mark
    // (`mark_own_login_shell`). `login_shell_active` reads this field;
    // the executor's `__RUBASH_LOGIN_SHELL` carrier is a write-only
    // projection of it for engine faces (the `logout` builtin, the
    // `login_shell` shopt) and is never read back: the carrier is
    // exported, so a child that merely inherits it (a procsub respawn
    // out of an rc file — the fzf completion.bash shape) would
    // otherwise adopt the parent's login shape and re-run the profile
    // chain without bound.
    own_login_shell: bool,
    // rubash#2129 (niu companion): this process is a respawned internal
    // child of another session (the engine's procsub / `&` / coproc
    // transports), snapshotted once at construction from the same
    // marker pair the engine tests at `Executor::new`. A respawned
    // child is GNU's forked subshell: the parent session already ran
    // startup, so the startup funnel sources nothing for it.
    respawned_child: bool,
    // niubash#400: `Shell::new` found the rbash invocation face (argv[0]
    // basename or the shim-forwarded NIU_INVOKED_AS). Only the mark lives
    // here; `finish_startup` turns it into `set -o restricted` at the same
    // point the `-r`/`--restricted` flag form activates — after the startup
    // files (rubash invocation.rs ShellInvocation::finish_startup) — so a
    // BASH_ENV / profile / ENV chain sources unrestricted exactly like the
    // flag form and GNU.
    invoked_as_rbash: bool,
    // niubash#402: set by `execute_script_inner` when a script the host
    // ran ended in a top-level `exit` (the engine's `ExitCode` unwind, GNU
    // jump_to_top_level EXITPROG). The startup-file sourcer consumes it so an
    // `exit` in the rc terminates the invocation with that status instead of
    // being flattened to a plain status that lets the command line run.
    script_exit_jump: bool,
    // niubash R1: set by the interactive submission paths when the engine
    // unwound the submitted line/script with a top-level jump — the
    // `ExecuteError::ExitCode` / `FatalFunctionError` unwind (a real
    // `exit` inside a list, function, or alias expansion; the errexit
    // break), or the grouped reader route reporting one. The REPL consumes
    // it right after the submission finishes and ends the session with this
    // status, the same shape as GNU's jump_to_top_level unwinding
    // reader_loop (evalstring.c:618-619). A parse-abort `ExitCode(2)` is
    // excluded at the set sites (`take_parse_error`), so an interactive
    // syntax error still only discards its own group.
    session_exit_jump: Option<i32>,
    // niubash#1131: consecutive interactive EOF (^D) presses observed while
    // `ignoreeof` is enabled; reset on any submitted command line.
    ignoreeof_eof_count: usize,
    // niubash#1131: armed when an interactive `exit`/`logout` is deferred by
    // the stopped-jobs check so the next consecutive `exit`/`logout` proceeds;
    // reset on any intervening command line.
    exit_stopped_jobs_warned: bool,
    // Non-interactive fast path (`Shell::new_one_shot`,
    // `Shell::new_for_stdin_script_fast`): the shell serves a non-interactive
    // run that can never reach the REPL, so REPL-only state is never
    // initialized and the prompt backend stays a bare placeholder. Bash
    // renders no prompt and reads no completion state when non-interactive;
    // the history provider and managed aliases still stay (both pinned by
    // contract tests for -c).
    pub one_shot: bool,
}

/// Build the product floor prompt (design §14.5) from the resolved shell
/// configuration, returning the backend and whether it is the Windows
/// factory "Git Bash compatible" face (which `prompt_for_display`
/// re-renders from the cwd every pass). niubash#947: shared by
/// construction and by the post-rc / per-line re-resolution in
/// `sync_niu_environment_from_engine`, so `export NIU_PROMPT_STYLE=...`
/// selects the same backend in both places.
///
/// `read_vcs` says whether the factory face's baked text may read the git
/// segment (niubash#352). Construction passes `false`: in a fresh process
/// the segment cache is always cold, and a cold read returns `None` at
/// once (niubash#685), so the read never contributed a branch to the baked
/// text. Its only effect was launching the cache's background
/// `git status` from every full constructor, including `niu script.sh`,
/// the `bash script` face git hooks reach, and the stdin route: runs that
/// never render a prompt. In a console-less session that child also took
/// a console of its own. The REPL warms the cache at `enter_interactive`
/// instead, and `prompt_for_display` re-renders the face with the live
/// segment on every pass. The mid-session re-resolution passes `true`, as
/// before.
fn build_floor_prompt(shell: &crate::config::ShellConfig, read_vcs: bool) -> (PromptBackend, bool) {
    // The template engine is the default backend off-Windows; the segment
    // engine is selected with NIU_PROMPT_STYLE=segments.
    // Factory default (owner adjudication 2026-10-12): on Windows an
    // unstyled shell renders the built-in "Git Bash compatible" prompt
    // (src/git_prompt.rs — green user@host, yellow cwd, cyan branch,
    // no git child process). Explicit styles win; PS1/theme claims
    // still displace it per prompt (see prompt_for_display).
    #[cfg(windows)]
    let factory_style = "gitbash";
    #[cfg(not(windows))]
    let factory_style = "template";
    let prompt_style = shell.prompt_style.as_deref().unwrap_or(factory_style);
    let gitbash_prompt_active = cfg!(windows) && prompt_style == "gitbash";
    let prompt = if prompt_style == "gitbash" {
        #[cfg(windows)]
        {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let branch = if read_vcs {
                crate::git_prompt::branch_segment(&cwd)
            } else {
                None
            };
            PromptBackend::Bash(BashPrompt::new(
                crate::git_prompt::render_with_segment(&cwd, branch.as_deref()),
                String::new(),
            ))
        }
        #[cfg(not(windows))]
        {
            // A config that names "gitbash" off-Windows falls back to the
            // template floor: the theme is a Windows-only surface (owner
            // adjudication) and src/git_prompt.rs does not compile there.
            let _ = read_vcs;
            PromptBackend::Template(NiubashPrompt::new(None, None))
        }
    } else if prompt_style == "segments" {
        let preset_name = shell.segment_preset.as_deref().unwrap_or("classic");
        let preset = SegmentPreset::from_name(preset_name).unwrap_or(SegmentPreset::Classic);
        let mut seg_config = SegmentPromptConfig::from_preset(preset, &shell.prompt_symbol);
        if let Some(ref left) = shell.left_prompt_elements {
            seg_config.left_elements = left
                .iter()
                .filter_map(|s| SegmentId::from_name(s))
                .collect();
        }
        if let Some(ref right) = shell.right_prompt_elements {
            seg_config.right_elements = right
                .iter()
                .filter_map(|s| SegmentId::from_name(s))
                .collect();
        }
        PromptBackend::Segments(SegmentPromptAdapter::new(SegmentPrompt::new(seg_config)))
    } else {
        PromptBackend::Template(NiubashPrompt::new_with_symbol(
            shell.prompt_format.clone(),
            shell.right_prompt_format.clone(),
            shell.prompt_indicators.clone(),
            shell.prompt_symbol.clone(),
        ))
    };
    (prompt, gitbash_prompt_active)
}

pub struct StdinCurrentShellChild {
    script_name: String,
    script_path: PathBuf,
    positional_params: Vec<String>,
}

/// The `$0` a fresh shell starts with. GNU shell.c set_shell_name uses the
/// invocation name: when the process was reached through a shell shim the
/// shim forwards its argv[0] stem in NIU_INVOKED_AS, so `sh -c 'echo $0'`
/// prints `sh` (or `-sh` for a login-marked name), not niu — and since
/// rubash#598 the same forward carries the bash/rbash faces, so
/// `bash -c 'echo $0'` prints `bash`. Without a shim, argv[0] supplies
/// the face. Other invocations keep the historical `niu` default.
fn default_script_name() -> String {
    let forwarded = std::env::var("NIU_INVOKED_AS").ok().or_else(|| {
        std::env::args_os()
            .next()
            .map(|arg| arg.to_string_lossy().into_owned())
    });
    default_script_name_from(forwarded)
}

/// Consume the shim-forwarded invocation name out of the process
/// environment, removing it in the same breath: it describes how THIS
/// process was invoked, not a setting children should inherit. Without the
/// removal a nested `sh -c 'niu ...'` would hand the plain-niu child the
/// `sh` contract (POSIX mode, `$0` = sh) that GNU keys off argv[0] alone.
fn invoked_as_from_env() -> Option<String> {
    let invoked_as = std::env::var("NIU_INVOKED_AS").ok()?;
    std::env::remove_var("NIU_INVOKED_AS");
    Some(invoked_as)
}

fn default_script_name_from(raw: Option<String>) -> String {
    let Some(raw) = raw else {
        return "niu".to_string();
    };
    let basename = raw.rsplit(['/', '\\']).next().unwrap_or(&raw);
    let lowered = basename.to_ascii_lowercase();
    let stem = lowered.strip_suffix(".exe").unwrap_or(&lowered);
    let unmarked = stem.strip_prefix('-').unwrap_or(stem);
    // The four faces the shim forwards (rubash#598): sh/ash key the POSIX
    // contract, bash/rbash only need `$0` to read the invocation name
    // (GNU shell.c set_shell_name binds dollar_vars[0] to argv[0] for
    // every face; shell.c:1258-1299 keys rbash off it). Every other
    // name binds its basename verbatim below.
    if matches!(unmarked, "sh" | "ash" | "bash" | "rbash") {
        return stem.to_string();
    }
    // GNU shell.c:1797-1799 set_shell_name binds dollar_vars[0] to
    // argv[0]'s basename VERBATIM — the name is not filtered to known
    // faces — so `exec -a ohio-state bash -c 'echo $0'` prints
    // `ohio-state` (exec5.sub). The only bytes dropped are the
    // Windows `.exe` executable suffix — a platform artifact, not part
    // of the invoked name (the face path above and the
    // __RUBASH_SHELL_NAME seed strip it the same way), so `niu.exe`
    // still reports `niu`. The leading '-' login mark stays in $0
    // exactly as GNU keeps it: shell.c strips it only from the
    // shell_name copy that keys login_shell and the face checks,
    // and niubash's own face contract keeps it too (`-sh` -> `-sh`).
    // niubash#3605: the previous "niu" fallback made every
    // non-face argv[0] report $0 = niu.
    let name = strip_exe_suffix(basename);
    if name.is_empty() {
        "niu".to_string()
    } else {
        name.to_string()
    }
}

/// The basename minus a trailing `.exe` in any letter case. Windows
/// argv[0] always carries the executable suffix (`niu.exe`); it is a
/// platform artifact, not part of the invoked name, so $0 binds
/// without it while every other byte stays verbatim.
fn strip_exe_suffix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

/// niubash#888: choose the session's history backing file, once, at
/// construction — the one place a backing file is chosen. Precedence:
/// an explicitly configured path wins; else a non-empty inherited
/// `HISTFILE` seeds the file of record (owner decision D6, 2026-11-04:
/// the exported variable is a legitimate startup seed); else the
/// product default under the home directory. The seed is consumed
/// here and never re-read: what the file holds afterwards is governed
/// by the provider's load-once session semantics (niubash#773), and
/// later in-session `HISTFILE` assignments redirect through the #661
/// watch, not through this choice. An empty inherited value does not
/// seed: like the #661 watch it names no file, and the host's
/// single-stream doctrine needs a backing file. Seeding here keeps
/// `enter_interactive`'s `HISTFILE := history_path` assignment a
/// value no-op for the seeded case, so the watch arms on exactly the
/// file the user named.
fn resolve_history_path(
    configured: Option<PathBuf>,
    inherited_histfile: Option<String>,
    home_dir: &Path,
) -> PathBuf {
    if let Some(path) = configured {
        return path;
    }
    if let Some(value) = inherited_histfile {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    home_dir.join(".niubash_history")
}

/// niubash#918: the scoped drive-letter wordbreak repair for one
/// completion attempt, installed by
/// `Shell::install_drive_wordbreak_scope` and consumed by
/// `Shell::restore_drive_wordbreak_scope`.
struct DriveWordbreakScope {
    /// The session's `COMP_WORDBREAKS` before the attempt;
    /// `None` when the variable was unbound (the engine then
    /// falls back to its compiled-in default).
    original: Option<String>,
    /// The value installed for the attempt's duration: the
    /// effective breaks with the colon removed.
    scoped: String,
}

impl Shell {
    /// The live engine session (the 1.5.0 Session contract).
    pub fn session(&self) -> &Session {
        self.session.as_ref().expect("shell session already closed")
    }

    /// The live engine session, mutable.
    pub fn session_mut(&mut self) -> &mut Session {
        self.session.as_mut().expect("shell session already closed")
    }

    /// Whether the engine recorded an untrapped hangup death during the last
    /// submission (niubash#985 / #988). The contract face
    /// (`Session::hangup_death_pending`, rubash#4249 Phase 1) retired the
    /// niubash#1121 seam row behind it.
    pub fn hangup_death_pending(&self) -> bool {
        self.session().hangup_death_pending()
    }

    /// GNU shell.c:1587-1601 (open_shell_script): the `$PATH` search for
    /// a script operand that is not found as given and carries no path
    /// separator, over this session's PATH. The contract face
    /// (`Session::find_script_on_path`, rubash#4249 Phase 1) retired the
    /// niubash#1121 seam row behind it.
    pub fn find_script_on_path(&self, name: &str) -> Option<PathBuf> {
        self.session().find_script_on_path(name)
    }

    /// The next command-source line when the script's fd 0 has been
    /// retargeted (a permanent `exec 0<file`, GNU input.c bash_input):
    /// `None` while fd 0 is still the process's real stdin, `Some(n)`
    /// for a line of `n` bytes appended to `output`, `Some(0)` at end of
    /// input. The contract face (`Session::script_fd0_line`, rubash#4249
    /// Phase 1) retired the niubash#1121 seam row behind it.
    pub fn script_fd0_line(&mut self, output: &mut String) -> Option<usize> {
        self.session_mut().script_fd0_line(output)
    }

    /// Construct a fresh shell: load config, install Ctrl+C handler, inject
    /// winuxcmd onto PATH, set up completion state and history.
    pub fn new() -> anyhow::Result<Self> {
        // `niu` is the sole public executable. Keep `$0` aligned with the
        // user-facing command; explicit script and `-c` names still override
        // `niu` is the sole public executable. Keep `$0` aligned with the
        // user-facing command; explicit script and `-c` names still override
        // this value at their call sites. When the process was reached
        // through the sh.exe shim (the shim forwards its argv[0] stem via
        // NIU_INVOKED_AS), GNU shell.c set_shell_name shows the invocation
        // name instead: `sh -c 'echo $0'` prints `sh`, never niu. The
        // one-shot `-c` path (new_one_shot) carries the same name: the shim
        // contract keys off the invocation, not off interactivity.
        Self::new_with_script_name(Some(default_script_name().as_str()), StartupMode::Editor)
    }

    /// CLI command or script with ordinary startup and prompt semantics.
    /// Callers that may enter the editor or probe completions use [`Shell::new`].
    #[doc(hidden)]
    pub fn new_for_command() -> anyhow::Result<Self> {
        Self::new_with_script_name(Some(default_script_name().as_str()), StartupMode::Command)
    }

    /// Construct a shell for scripts arriving on process stdin.
    ///
    /// This is the full constructor: a stdin shell built here can still be
    /// promoted to the REPL by its caller (`-i`, or a terminal stdio set),
    /// so the prompt backend and completion state are initialized eagerly.
    pub fn new_for_stdin_script() -> anyhow::Result<Self> {
        Self::new_with_script_name(None, StartupMode::Editor)
    }

    /// Construct a shell for scripts arriving on process stdin when the
    /// invocation is provably non-interactive (niubash#562): no `-i`, and
    /// the stdio set is not a terminal, so the caller will never promote
    /// this shell to the REPL or the interactive stdin driver.
    ///
    /// Same stdin naming contract as [`Shell::new_for_stdin_script`] (no
    /// script name is pre-bound; the caller binds argv\[0\] itself), but
    /// the REPL-only initialization is skipped exactly as in
    /// [`Shell::new_one_shot`] — the full prompt backend, the completion
    /// directory scan, and the completion snapshot. The startup-file
    /// behavior is untouched: the login profile chain and BASH_ENV are
    /// sourced by the caller after construction, driven by executor marks
    /// and shell fields both constructors produce identically.
    pub fn new_for_stdin_script_fast() -> anyhow::Result<Self> {
        Self::new_with_script_name(None, StartupMode::OneShot)
    }

    /// Construct a minimal shell for non-interactive one-shot execution
    /// (`niu -c`, agent and CI harnesses).
    ///
    /// Skips everything only the interactive REPL reads — the prompt/theme
    /// backend, the completion directory scan, and the final completion
    /// snapshot. Bash itself renders no prompt and expands no completions
    /// when non-interactive, so the one-shot surface matches those
    /// semantics; managed aliases stay, while the history provider is
    /// installed only on interactive entry. The shim-forwarded invocation
    /// name applies here too: `sh -c ...` is a one-shot `sh`, and GNU
    /// shell.c set_shell_name keys the `$0`/POSIX contract off the
    /// invocation name, not off interactivity.
    pub fn new_one_shot() -> anyhow::Result<Self> {
        Self::new_with_script_name(Some(default_script_name().as_str()), StartupMode::OneShot)
    }

    fn new_with_script_name(script_name: Option<&str>, mode: StartupMode) -> anyhow::Result<Self> {
        let one_shot = mode == StartupMode::OneShot;
        // Consume the shim-forwarded invocation name before anything else
        // reads it: it must not leak into child processes. The `$0` default
        // above peeked at the same value (removal happens after that peek),
        // and the shell-name block below reuses `invoked_as` rather than
        // re-reading the now-cleared environment.
        let invoked_as = invoked_as_from_env();
        // rubash#2129 (niu companion): snapshot the engine's internal
        // respawn markers BEFORE the Session builder's `Executor::new`
        // consumes them — the same pair the engine itself tests there
        // (rubash executor/init.rs: `__RUBASH_COPROC_CHILD == "1"` or a
        // present `__RUBASH_SHELL_PID`). Read once, here, into host
        // state; the startup funnel never re-reads the raw markers.
        let respawned_child = std::env::var("__RUBASH_COPROC_CHILD").as_deref() == Ok("1")
            || std::env::var_os("__RUBASH_SHELL_PID").is_some();
        // niubash#495: an MSIX package root is read-only, so the default
        // shell-root resolution fails every session with os error 5. Point
        // NIU_ROOT at the package's private LocalCache before the root is
        // prepared — and before winuxcmd activation, which roots the link
        // family under the same writable tree.
        crate::msix::apply_writable_shell_root();
        // 1. Load runtime defaults and environment-backed state.
        // (niubash#572: HistoryConfig has no env overrides anymore — the
        // retired NIU_HISTORY_MODE switch is gone, so there is nothing to
        // apply here.)
        let config = load_config();
        // niubash#249: resolve the opt-in hint policy once at startup
        // (NIU_COMMAND_NOT_FOUND_HINT only; there is no config file).
        let command_not_found_hint = crate::config::resolve_command_not_found_hint();
        crate::startup_trace::tick("config loaded");

        // 2. Select the WinuxCmd installation and use its real directory tree
        // before constructing the executor.
        let home_dir = shell_home_dir().unwrap_or_else(|| PathBuf::from("."));
        let selected_winuxcmd_path = if config.winuxcmd_enabled {
            match winuxcmd::prepare_winuxcmd_with_override(None) {
                Ok(path) => Some(path),
                Err(e) => {
                    log::debug!("winuxcmd not on PATH: {}", e);
                    None
                }
            }
        } else {
            log::debug!("winuxcmd PATH injection disabled by config");
            None
        };
        crate::startup_trace::tick("winuxcmd selected");
        let shell_root = prepare_shell_root(selected_winuxcmd_path.as_deref())?;
        let machine_shell_root = machine_layer_root(selected_winuxcmd_path.as_deref());
        publish_process_shell_root(shell_root.as_deref());
        crate::startup_trace::tick("shell root prepared");

        // 3. Build rubash Executor after host path selection.
        let shell_was_missing = std::env::var_os("SHELL").is_none();
        let default_shell_path = if cfg!(windows) && shell_was_missing {
            std::env::current_exe()
                .ok()
                .map(|exe| exe.to_string_lossy().replace('\\', "/"))
        } else {
            None
        };
        // NIU_SHELL_PATH_STYLE is no longer set
        // here: rubash#556 (P0 #537) retired the engine-side readers, so the
        // var is inert and only misinformed child processes. The engine now
        // renders $PWD/`pwd` in the POSIX persona form unconditionally; native
        // spelling is a spawn-boundary concern the host handles below.
        if let Some(shell_path) = &default_shell_path {
            std::env::set_var("SHELL", shell_path);
        }
        // The engine session is assembled through the 1.5.0
        // Session contract's builder (rubash::api::SessionBuilder):
        // the configuration the host used to write onto a bare
        // Executor after construction is builder input here, in
        // the same relative order. The process-exit role stays at
        // its default (library role): niubash's exit semantics are
        // the host funnels', exactly as when the executor was
        // constructed directly (the consumption audit's
        // adapted-equivalent row).
        let mut builder = Session::builder();
        crate::startup_trace::tick("executor created");
        // Script-mode history data plane stays with the engine: set -H,
        // fc, and the history builtin must behave in scripts exactly as
        // they do under rubash/GNU (errors10.sub: `history abcde` -> rc 2).
        // Reedline is the interactive history owner; enter_interactive()
        // turns the engine's machinery back off on the REPL path so
        // HISTFILE cannot create a second, competing history stream.
        // (Consequence for the builder: no history provider is
        // injected at construction — the provider is installed at
        // interactive entry, through the Session face
        // (`Session::set_history_provider`, niubash#863 GAP-10), so
        // the single-stream discipline above is preserved.)
        // Niubash delegates Windows elevation to external providers such as the
        // WPM gsudo package. The experimental Rubash builtin is opt-in only.
        if std::env::var("NIU_ENABLE_RUBASH_SUDO").as_deref() != Ok("1") {
            builder = builder.disable_builtin("sudo");
        }
        // niubash#578: argv[0] via args_os + lossy, never env::args() —
        // a non-Unicode face name (byte-named link, unpaired surrogate)
        // must not panic Shell construction; the lossy form is what the
        // face/$0 contract can show for such a name.
        let shell_name = invoked_as.or_else(|| {
            std::env::args_os()
                .next()
                .map(|arg| arg.to_string_lossy().into_owned())
        });
        let mut invoked_as_rbash = false;
        // rubash#2129 (niu companion): the host-owned login
        // classification (see the `own_login_shell` field). The only
        // construction-time source is the argv[0] `-` mark in the
        // shell-name block below — the same seed that arms the
        // builder's login funnel; the parse-based source joins in
        // `apply_invocation_before_startup`.
        let mut own_login_shell = false;
        // The posix *option* half of the sh/ash seed pair is applied
        // after build (the env half is a builder seed below): the
        // engine option store does not exist before the session
        // does, and nothing between here and build reads it.
        let mut posix_option_seed = false;
        if let Some(shell_name) = shell_name {
            let invoked_name = shell_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&shell_name)
                .trim_end_matches(".exe")
                .to_ascii_lowercase();
            builder = builder.env("__RUBASH_SHELL_NAME", invoked_name.as_str());
            // GNU shell.c set_shell_name: a leading `-' on argv[0] marks a
            // login shell independent of --login/-l; the stripped name drives
            // the POSIX-mode contract below.
            let unmarked_name = invoked_name.strip_prefix('-').unwrap_or(&invoked_name);
            if unmarked_name.len() < invoked_name.len() {
                // The builder's login seed is the engine's own
                // login funnel (the env + shopt pair
                // `Executor::mark_login_shell` writes), replacing
                // the host's hand copy of that pair. The pin this
                // builds against carries the Session contract, so
                // the funnel is available on every supported rev.
                builder = builder.login_shell(true);
                own_login_shell = true;
            }
            if matches!(unmarked_name, "sh" | "ash") {
                builder = builder.env("__RUBASH_POSIX_MODE", "1");
                posix_option_seed = true;
            }
            // niubash#400: a shell invoked under the name `rbash' starts
            // restricted (GNU shell.c:1258-1299 shell_is_restricted /
            // maybe_make_restricted key the face off the argv[0] basename,
            // after the `-' login marker is stripped). Only the MARK is taken
            // here: the option itself is written in `finish_startup`, the
            // same point the `-r`/`--restricted` flag form activates (rubash
            // invocation.rs `ShellInvocation::finish_startup`, "after the
            // host finishes startup files") — the startup files must see the
            // unrestricted shell so a BASH_ENV/profile/ENV chain sources
            // exactly like the flag form and GNU.
            invoked_as_rbash = unmarked_name == "rbash";
        }
        // Starship is initialized through its Bash integration even when
        // Niubash is invoked through the sh/bash command shims.
        builder = builder.env("STARSHIP_SHELL", "bash");
        if let Some(shell_path) = &default_shell_path {
            builder = builder.env("SHELL", shell_path.as_str());
        }
        // Bash sets $BASH to the full pathname used to execute the current
        // instance (bash(1), BASH variable); scripts probe it to detect bash.
        // Forward-slash spelling matches rubash's own standalone main.rs.
        // niubash#655: seed WITHOUT the export attribute, like GNU
        // (variables.c: BASH is a plain shell variable) and rubash's own
        // main (rubash#1325) — exporting it leaked BASH into every child
        // process's environment. (Builder env seeds carry no export
        // attribute, the same shape.)
        if let Ok(exe) = std::env::current_exe() {
            builder = builder.env("BASH", exe.to_string_lossy().replace('\\', "/"));
        }
        // P1 spawn takeover: leave the engine's external-file builtins (cat,
        // /bin/cat, mkdir, ...) at the rubash default (enabled) so script
        // suites under a POSIX PATH (=/usr/bin:/bin) resolve commands through
        // the engine's own external_command machinery exactly like rubash;
        // disabling it here used to force every such spawn through the
        // host command-not-found handler (rc=127).
        if let Some(root) = &shell_root {
            builder = builder.shell_root(root.clone());
        }
        if let Some(winuxcmd_path) = &selected_winuxcmd_path {
            builder = builder.winuxcmd_path(winuxcmd_path.clone());
        }
        if let Some(shell_path) = compatible_shell_path_from_env() {
            builder = builder.compatible_shell_path(shell_path);
        }
        if let Some(script_name) = script_name {
            // The builder's argv0 seed writes `__RUBASH_SCRIPT_NAME`;
            // the host's second name for it rides as a plain env
            // seed (the builder has no BASH_ARGV0 knob, and needs
            // none — it is an ordinary seed).
            builder = builder.argv0(script_name);
            builder = builder.env("BASH_ARGV0", script_name);
        }
        builder = builder.env("NIU_PROMPT_SYMBOL", config.shell.prompt_symbol.as_str());
        let mut session = builder
            .build()
            .map_err(|error| anyhow::anyhow!("session build failed: {error:?}"))?;
        if posix_option_seed {
            session.options().set("posix", true);
        }
        // rubash#2129 (niu companion): carrier normalization. The
        // executor the builder just assembled imported the process
        // environment wholesale, so it can carry a parent session's
        // exported startup-shape carriers — and shape is decided by
        // THIS process's own invocation, never by inheritance (GNU
        // decides from the invocation itself: shell.c:497-503 login,
        // shell.c:540-549 interactive). Unless the argv[0] `-` seed
        // above earned login, an inherited `__RUBASH_LOGIN_SHELL` is
        // removed before any startup funnel can see it; this session's
        // own login, when its parse earns it, is (re)written later by
        // `apply_invocation_before_startup` / `mark_own_login_shell`.
        // `__RUBASH_INTERACTIVE` is scrubbed unconditionally: no
        // construction path seeds it, so a copy present here is
        // inherited by construction — and every host face that earns
        // the interactive shape (enter_interactive, the piped `-i`
        // route, the theme-preview channel) writes it after
        // classification, from the session's own parse.
        // niubash#863 GAP-12: both removals ride the contract face
        // `Session::remove_env` (Q-C(i)) — the restore-grade
        // removal, not the unset builtin's leaf.
        if !own_login_shell {
            session.remove_env("__RUBASH_LOGIN_SHELL");
        }
        session.remove_env("__RUBASH_INTERACTIVE");
        // GNU bash defaults expand_aliases on only for interactive shells
        // (shell.c init_interactive()/init_interactive_script()); -c,
        // script-file, and stdin runs keep the engine default (off).
        // enter_interactive() enables it for the REPL entry points.
        session.options().set("expand_aliases", false);
        sync_executor_path_from_process_path(&mut session);

        crate::startup_trace::tick("executor env ready");

        // 5. Apply managed aliases so explicit machine state remains
        // authoritative when names collide.
        let mut aliases = HashMap::new();
        for (name, value) in &config.aliases {
            if apply_alias(&mut session, name, value) {
                aliases.insert(name.clone(), value.clone());
            } else {
                log::warn!("Skipping invalid alias from config: {}", name);
            }
        }

        crate::startup_trace::tick("aliases");

        // 6. Prompt + theme (see `build_floor_prompt`). One-shot shells
        // never render a prompt: use the cheapest backend instead of
        // compiling the template or the segment engine.
        // niubash#947: the floor backend is selectable through the
        // NIU_PROMPT_* knobs (config::PromptSelection). One-shot shells
        // never read them: they render no prompt, and an invalid value
        // must not print a diagnostic into a `niu -c` run.
        let prompt_selection = if one_shot {
            crate::config::PromptSelection::default()
        } else {
            crate::config::PromptSelection::from_env()
        };
        let mut shell_config = config.shell.clone();
        prompt_selection.apply_to(&mut shell_config);
        let (prompt, gitbash_prompt_active) = if one_shot {
            // One-shot shells never render a prompt. Keep the backend
            // terminal-free: BashPrompt::new probes terminal width during
            // construction and can spawn `tput` twice on non-tty Unix
            // invocations (niubash#351).
            (
                PromptBackend::Template(NiubashPrompt::new(Some(String::new()), None)),
                false,
            )
        } else {
            build_floor_prompt(&shell_config, false)
        };

        crate::startup_trace::tick("prompt backend");

        // 7. User-local state files.
        normalize_executor_home_env(&mut session, &home_dir);
        ensure_windows_profile_env(&mut session, &home_dir);
        ensure_prompt_terminal_env(&mut session);
        ensure_git_terminal_prompt_env(&mut session);
        let history_path = resolve_history_path(
            config.history.path.clone(),
            std::env::var("HISTFILE").ok(),
            &home_dir,
        );
        // 8. Completion state.
        let mut initial_completion_state = CompletionState::new(
            std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
        );
        initial_completion_state.behavior = config.completion_behavior;
        let completion_state = Arc::new(Mutex::new(initial_completion_state));

        crate::startup_trace::tick("completion state");

        // 9. Even an empty directory list parses and installs the embedded
        // applet definitions. Only the editor and completion probe use these
        // plugins. Shell-level complete/compgen stay in the engine.
        if mode == StartupMode::Editor {
            let mut s = completion_state.lock().unwrap();
            s.load_completion_dirs(&config.completion_dirs);
        } else if mode == StartupMode::Command {
            // Startup files can observe the cache directory created by
            // ExternalCompletionPlugin::new even before any editor query.
            let _ = crate::completion::external::resolve_cache_dir();
        }

        let native_widgets = config.native_widgets.clone();

        let mut shell = Self {
            session: Some(session),
            completion_state,
            completion_behavior: config.completion_behavior,
            prompt: prompt.clone(),
            gitbash_prompt_active,
            prompt_selection,
            vcs_pass_seq: 0,
            ps1_seeded_default: false,
            last_terminal_size: None,
            floor_prompt: prompt,
            home_dir,
            shell_root,
            machine_shell_root,
            history_path,
            history_max_size: config.history.max_size,
            history_ignore_space_prefixed: config.history.ignore_space_prefixed,
            history_provider: None,
            history_redirect_armed: false,
            history_redirect_pending_editor_rebuild: false,
            menu_config: config.menus.with_env_overrides(),
            editor_mode: config.editor.edit_mode,
            command_not_found_hint,
            edit_flags_seen: None,
            autosuggest: config.autosuggest.with_env_overrides(),
            syntax_highlighting: config.syntax_highlighting.with_env_overrides(),
            native_widgets,
            native_widget_bindings: Vec::new(),
            user_widget_bindings: Vec::new(),
            engine_bindings: Vec::new(),
            engine_bind_generation: 0,
            user_bindkeys_seen: None,
            user_compdefs_seen: None,
            edit_mode_rebuild_pending: false,
            compdefs: Vec::new(),
            config_completion_dirs: config.completion_dirs.clone(),
            hooks: config.hooks,
            aliases,
            last_interactive_command: None,
            last_interactive_exit_code: None,
            last_command_duration_ms: None,
            line_editor: None,
            bash_prompt_command_running: false,
            interactive_lines_read: 0,
            interactive: false,
            no_rc: false,
            no_profile: false,
            rc_file: None,
            no_editing: false,
            own_login_shell,
            respawned_child,
            invoked_as_rbash,
            script_exit_jump: false,
            session_exit_jump: None,
            ignoreeof_eof_count: 0,
            exit_stopped_jobs_warned: false,
            one_shot,
        };
        crate::startup_trace::tick("completion + widgets");
        shell.sync_executor_pwd_from_process_cwd();
        if !one_shot {
            shell.update_completion_state();
        }
        crate::startup_trace::tick("Shell::new done");
        Ok(shell)
    }

    /// Whether the PS1 currently in the executor environment is a foreign
    /// Git Bash session value inherited from the process environment (see
    /// `enter_interactive`). Detection is a class check over the session
    /// machinery (`is_foreign_git_bash_ps1`), applied only before any user
    /// startup file has run, so the value here is provenance-guaranteed to
    /// be the inherited one.
    pub fn discard_foreign_inherited_prompt(&mut self) {
        if let Some(value) = self.session_mut().variables().resolved_value("PS1") {
            if !value.is_empty() && crate::prompt::is_foreign_git_bash_ps1(&value) {
                self.session_mut().variables().unset("PS1");
            }
        }
    }

    pub fn set_script_name(&mut self, script_name: &str) {
        self.session_mut()
            .variables()
            .set("__RUBASH_SCRIPT_NAME", script_name);
        self.session_mut()
            .variables()
            .set("BASH_ARGV0", script_name);
    }

    pub fn stdin_current_shell_child(&self, command: &str) -> Option<StdinCurrentShellChild> {
        let tokens = tokenize(command);
        if tokens.is_empty() {
            return None;
        }
        let ast = parse(&tokens);
        let [cmd] = ast.commands.as_slice() else {
            return None;
        };
        if !is_plain_simple_command(cmd) || command_has_redirects(cmd) || cmd.words.len() < 2 {
            return None;
        }
        let command_name = cmd.words.first()?;
        let is_this_shell = matches!(command_name.as_str(), "$THIS_SH" | "${THIS_SH}")
            || self
                .session()
                .variable_value("THIS_SH")
                .is_some_and(|this_sh| same_shell_dir(&this_sh, command_name));
        if !is_this_shell {
            return None;
        }

        let script_name = decode_to_visible_text(&cmd.words[1]);
        let script_path = self.session().resolve_shell_path(&script_name);
        if !script_path.is_file() {
            return None;
        }

        Some(StdinCurrentShellChild {
            script_name,
            script_path,
            positional_params: decoded_words(&cmd.words[1..]),
        })
    }

    pub fn execute_stdin_current_shell_child(
        &mut self,
        child: StdinCurrentShellChild,
        stdin_line: &str,
    ) -> anyhow::Result<i32> {
        let script = std::fs::read_to_string(&child.script_path)?;

        let saved_script_name = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SCRIPT_NAME");
        let saved_bash_argv0 = self.session_mut().variables().resolved_value("BASH_ARGV0");
        let saved_function_stdin = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_FUNCTION_STDIN");
        let saved_function_stdin_offset = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_FUNCTION_STDIN_OFFSET");

        self.set_script_name(&child.script_name);
        self.session_mut()
            .variables()
            .set("__RUBASH_FUNCTION_STDIN", stdin_line);
        self.session_mut()
            .variables()
            .set("__RUBASH_FUNCTION_STDIN_OFFSET", "0");
        self.session_mut().set_positional(child.positional_params);

        let code = self.execute_script(&script)?;

        restore_executor_env(
            self.session_mut(),
            "__RUBASH_SCRIPT_NAME",
            saved_script_name,
        );
        restore_executor_env(self.session_mut(), "BASH_ARGV0", saved_bash_argv0);
        restore_executor_env(
            self.session_mut(),
            "__RUBASH_FUNCTION_STDIN",
            saved_function_stdin,
        );
        restore_executor_env(
            self.session_mut(),
            "__RUBASH_FUNCTION_STDIN_OFFSET",
            saved_function_stdin_offset,
        );

        Ok(code)
    }

    /// Mark this shell as interactive.
    ///
    /// Two consequences: easter eggs become routable, and rubash diagnostics
    /// are prefixed with the shell name (niu) without a line segment, which
    /// is what bash does for errors at an interactive prompt (GNU error.c
    /// report_prolog: interactive shells print only get_name_for_error()).
    /// The name goes to __RUBASH_SHELL_NAME — NOT __RUBASH_SCRIPT_NAME,
    /// which owns the script-path/$0 slot; polluting it here used to make
    /// interactive diagnostics read "niu: line 1: ..." like a -c run.
    /// Assert GNU's shell_initialize HISTFILE default (variables.c:
    /// `set_if_not`) for an interactive route that does not pass through
    /// [`Shell::enter_interactive`]. The engine's interactive stdin
    /// driver deliberately leaves the default to the host (its load
    /// site reads whatever $HISTFILE holds after the startup files);
    /// without it the piped `-i`, `-i -c` and `-i script` routes ran
    /// with HISTFILE unset — no history file was loaded or written and
    /// the bare `history -a/-w/-r/-n` forms failed with "HISTFILE:
    /// parameter null or not set" (deep-audit A4-01). Only an UNSET
    /// variable is defaulted: an inherited value (including an empty
    /// one) is the user's word, and the startup files may still change
    /// or unset it before the driver's load runs.
    pub fn default_histfile_if_unset(&mut self) {
        if self
            .session_mut()
            .variables()
            .resolved_value("HISTFILE")
            .is_none()
        {
            let history_file = self.history_path.to_string_lossy().into_owned();
            self.session_mut()
                .variables()
                .set("HISTFILE", &history_file);
        }
    }

    /// Assert GNU's interactive histexpand default for a one-shot
    /// interactive route (`-i -c`, `-i script`).
    ///
    /// GNU shell.c:1839 `init_interactive` sets `histexp_flag =
    /// history_expansion` (HISTEXPAND_DEFAULT, on) and shell.c:1866
    /// `init_interactive_script` carries the same interactive default
    /// for the one-shot forms — `bash -i -c 'echo $-'` shows `hiBHc`
    /// exactly like the REPL forms. The REPL entry asserts it in
    /// `enter_interactive`; these routes never pass through there, so
    /// they showed `hiB`/`hiBc` (niubash#956). Call this BEFORE the
    /// startup rc runs, so a user's own `set +H` in the rc still wins
    /// (same ordering argument as `enter_interactive`). An explicit
    /// startup transport value (`+H`/`-H`, `-o`/`+o histexpand` ->
    /// `__RUBASH_SETOPT_histexpand`) is the user's word and stands
    /// (GNU: `bash +H -i -c 'echo $-'` -> `hiBc`).
    pub fn assert_interactive_histexpand_default(&mut self) {
        if self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_histexpand")
            .is_none()
        {
            self.session_mut().options().set("histexpand", true);
        }
    }

    pub fn enter_interactive(&mut self) {
        self.interactive = true;
        // niubash#352: the factory floor face shows the git branch, and
        // its cache read never waits (niubash#685) — a cold read launches
        // the background refresh and the segment lands on a later pass.
        // Launch it now, at interactive entry, so the refresh overlaps the
        // startup files and the first prompt finds the segment ready, as
        // when the construction-time render launched it. Only the REPL
        // gets here; scripts and one-shot runs never spawn the probe.
        #[cfg(windows)]
        if self.gitbash_prompt_active {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let _ = crate::git_prompt::branch_segment(&cwd);
        }
        if self.history_provider.is_none() {
            let provider = Rc::new(RefCell::new(
                crate::history::RubashHistoryProvider::with_file(
                    self.history_max_size,
                    self.history_path.clone(),
                ),
            ));
            self.session_mut().set_history_provider(provider.clone());
            self.history_provider = Some(provider);
        }
        // niubash#660: GNU interactive shells default the `history`
        // option ON (bashhist.c: remember_on_history starts enabled;
        // rubash's own main.rs asserts the same initial value at its
        // interactive entry). The engine table defaults it off because
        // scripts must not record, so assert the interactive default
        // here — but only when nothing has set the option yet: an
        // explicit startup setting (`niu +o history`, an embedding
        // host) is the user's word and stands. From here on the option
        // is live user state: `set +o history` / `set -o history` at
        // the prompt flip it, and `refresh_history_settings` snapshots
        // it into the settings cell the editor's record funnel
        // consults. (Entry used to force the option OFF so the
        // engine's machinery stayed down; that also froze the toggle
        // in the host's chosen position, which is the #660 bug. The
        // machinery stays down without it: the executor never creates
        // a session list while a provider is installed, so the option
        // being on cannot start a second stream.)
        if self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_history")
            .is_none()
        {
            self.session_mut().options().set("history", true);
        }
        // niubash#646: snapshot the inherited HIST* values into the
        // settings cell; the REPL loops refresh it at every prompt
        // boundary, so values the startup files set land there before
        // the first line is recorded.
        self.refresh_history_settings();
        self.session_mut()
            .variables()
            .set("__RUBASH_SHELL_NAME", "niu");
        // unixwin/niubash#117: a PS1 inherited from the process environment
        // (Git for Windows exports its session PS1 into every child) carries
        // machinery that only exists inside that Git Bash session — the
        // `__git_ps1` function, `$MSYSTEM`, the bracketed OSC title skeleton.
        // Discard it before the startup files run so (a) the shell's own
        // theme renders, and (b) the machinery is never expanded into a
        // per-prompt "command not found" error. Runs before any rc so a PS1
        // the user sets in their own startup file keeps full effect; `niu -c`
        // and script mode never pass through here, so env-var visibility for
        // non-interactive children stays GNU-identical.
        self.discard_foreign_inherited_prompt();
        // niubash#672: GNU seeds PS1 with its compiled-in default when
        // the environment carries none, so an interactive shell always
        // HAS a PS1 value (probes like ${PS1:+...} and `declare -p PS1`
        // must see it). Seed after the foreign-PS1 discard above: a
        // surviving inherited PS1 is a genuine claim and is never
        // overwritten, and rc files have not run yet, so a user PS1
        // still lands on top. The seed is a plain variable (never
        // exported, matching GNU) and `ps1_seeded_default` keeps it
        // from claiming the prompt slot away from the product floor.
        if self
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .is_none()
        {
            self.session_mut().variables().set("PS1", GNU_DEFAULT_PS1);
            self.ps1_seeded_default = true;
        }
        // `$-` must contain `i` while startup files run: GNU sets
        // forced_interactive before run_startup_files (shell.c:672; flags.c:174
        // renders it in `$-`), so rc-level `case $- in *i*)` guards
        // (oh-my-bash, starship init, nvm) pass inside ~/.niubashrc. The
        // engine reads this marker in shell_option_flags (prompt_expansion.rs
        // `'i'` table arm); without it the marker only existed on the rubash
        // `-i` argv path, which the niubash REPL (no argv flags) never took.
        self.session_mut()
            .variables()
            .set("__RUBASH_INTERACTIVE", "1");
        // Job control must exist for every interactive session, whoever
        // drives it: GNU initialize_job_control ends with jobs.c:4869
        // `change_flag ('m', job_control ? '-' : '+')`, which keeps `m` for
        // an interactive shell (WSL GNU bash 5.3.x: `bash -i -c 'echo $-'`
        // -> `himBHc`). The engine applies that default at its own
        // interactive stdin entry (rubash script_driver.rs:4203-4209,
        // rubash#1991) — which only the piped `niu -i` face reaches. The
        // REPL faces drive lines through execute_interactive_line instead,
        // so without this mirror their `monitor` stayed off and `fg`/`bg`
        // with no jobs refused with the NON-interactive wording `fg: no
        // job control` (rubash job_builtins.rs:2332-2337, the fg_bg.def:
        // 108-113 `job_control == 0` branch) where GNU prints `fg: current:
        // no such job` (job_builtins.rs:2659-2671 write_job_not_found).
        // niubash#683. Same gate as the engine's: an explicit startup
        // transport value (`-m`/`+m`, `-o`/`+o monitor` ->
        // `__RUBASH_SETOPT_monitor`) is the user's word and stands; a
        // later `set +o monitor` in the rc or at the prompt wins over this
        // default because the key then exists.
        if self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_monitor")
            .is_none()
        {
            self.session_mut().options().set("monitor", true);
        }
        // niubash#804: GNU's `set -o emacs` view is get_edit_mode
        // (set.def:448-452 `no_line_editing == 0 && rl_editing_mode ==
        // 1`); only init_noninteractive sets no_line_editing
        // (shell.c:1854), so an interactive shell keeps readline's
        // emacs default and reports emacs ON (probed on WSL GNU bash
        // 5.3: `bash -i -c 'set -o | grep emacs'` -> on, `bash -c` ->
        // off). ble.sh hard-gates its loader on `! -o emacs && ! -o
        // vi` (out/ble.sh:729), so an off default rejects the whole
        // framework. Same gate discipline as monitor above: an explicit
        // startup transport value (`-o vi`, `+o emacs`) is the user's
        // word and stands, and a later `set -o vi` still flips the pair
        // (the shared setter keeps the mutual exclusion, set.def:421-
        // 446). The editor itself is ruline either way — this is only
        // the option's default state and report.
        if self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_emacs")
            .is_none()
            && self
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_SETOPT_vi")
                .is_none()
        {
            self.session_mut().options().set("emacs", true);
        }
        // GNU init_interactive (shell.c): interactive shells default
        // expand_aliases on so ~/.niubashrc aliases expand without a
        // user shopt line. Non-interactive entry points never call
        // this, keeping the GNU off default for scripts and -c.
        // niubash#863 GAP-12 follow-up (rubash#2848): the retained
        // invocation's explicit flag, read through the Session face —
        // Some(true/false) is the invocation's word, None (silent or
        // no apply) falls back to GNU's interactive default (on).
        let expand_aliases = self
            .session()
            .applied_invocation_shopt_flag("expand_aliases")
            .unwrap_or(true);
        self.session_mut()
            .options()
            .set("expand_aliases", expand_aliases);
        // Reedline owns interactive history (see the construction-site note):
        // the engine's own list machinery stays off on the REPL path
        // because the executor never creates a session list while a
        // history provider is installed, so HISTFILE cannot create a
        // second, competing history stream. HISTFILE itself now
        // defaults to the host history's backing file (niubash#571)
        // instead of being unset. GNU interactive shells always have a
        // HISTFILE default (~/.bash_history), and the bare `history -a/-w/
        // -r/-n` forms resolve their filename from it — with HISTFILE unset
        // the provider dispatch reported `filename not specified` and every
        // bash-it-style per-prompt hook (`history -a; history -c; history
        // -r`) broke at the first leg. Pointing HISTFILE at the provider's
        // own backing file keeps exactly one stream: the builtins resolve
        // to the file the provider already owns, and the provider's
        // backing-file fast paths serve them. The file of record was
        // chosen at construction (see `resolve_history_path`): a
        // configured path when one exists, else the HISTFILE the user
        // exported before launch as the startup seed (niubash#888,
        // owner decision D6), else the default under the home
        // directory — so for the seeded case the assignment below
        // writes back the very value the user launched with. An
        // assignment made inside the session is a different matter and
        // does redirect the stream (niubash#661, armed below).
        let history_file = self.history_path.to_string_lossy().into_owned();
        self.session_mut()
            .variables()
            .set("HISTFILE", &history_file);
        // rubash#1248: assert the other half of the interactive history
        // contract. GNU init_interactive turns histexpand ON by default
        // (bashhist.c:288 HISTEXPAND_DEFAULT), and the engine's per-line
        // expansion entry (script_driver::pre_process_interactive_line,
        // which execute_interactive_line drives) gates on it alone - the
        // `history` flag above is deliberately not consulted there, because
        // the host owns the list. Without this assertion the flag could be
        // inherited off (a prior `set +H` in a shared executor, an
        // invocation that pre-set it), and `!!` would stay dead even with
        // the host driving expansion. A user's own `set +H` in rc or at
        // the prompt still wins: it lands after this, in line order.
        self.session_mut().options().set("histexpand", true);
        // niubash#661: HISTFILE now names the file of record, so a
        // later in-session assignment is unambiguously a redirect of
        // the history stream: arm the live-HISTFILE watch that
        // `refresh_history_settings` runs at every prompt boundary.
        self.history_redirect_armed = true;
    }

    /// Route a one-command AST to an easter egg when this shell is
    /// interactive. Returns the egg's exit code, or `None` so the caller keeps
    /// ordinary command resolution.
    fn easter_egg_exit(&self, commands: &[rubash::parser::CommandNode]) -> Option<i32> {
        if !self.interactive || commands.len() != 1 {
            return None;
        }
        let words = decoded_words(&commands[0].words);
        let head = words.first()?;
        if !crate::easter_eggs::is_registered(head) {
            return None;
        }
        crate::easter_eggs::dispatch(true, &words).ok().flatten()
    }

    /// Execute a single input line via rubash. Returns the exit code.
    pub fn execute_line(&mut self, line: &str) -> anyhow::Result<i32> {
        self.execute_line_with_options(line, false, 0)
    }

    /// Read alias-bearing interactive input through the engine's grouped reader.
    /// Each submission is a fresh read boundary, even when its line number is one.
    ///
    /// #863 slice 2 migration, landed with GAP-1 (rubash#2795): the
    /// stop signal is the grouped driver's published classification,
    /// not its folded stop bool. The driver decomposes its own stop
    /// into `GroupedRunClassification.stop` — `ExitJump` for a real
    /// `exit`/fatal jump that counts (a jump riding a parse abort is
    /// a discard and does not count), `ErrexitBreak` for the errexit
    /// verdict (including a parse error whose status trips it) —
    /// computed once inside the engine from the marked raise sites
    /// and the shared `errexit_break_verdict`. The REPL consumes
    /// exactly one signal from it — `session_exit_jump`; the loop has
    /// no second stop predicate of its own (repl.rs's consumption
    /// sites), and the host derives nothing from status + flags any
    /// more: stop iff `classification.stop.is_some()`, with the run's
    /// own status. (The slice-2 stop, PR #880, existed because the
    /// contract then had no such surface: `Session::run`'s `Flow`
    /// folded every errexit stop into `Flow::Completed`, and the bool
    /// could not be reconstructed host-side.) The
    /// `issue863_reader_batch_*` pins below lock the stop semantics
    /// per outcome class against this mapping.
    fn execute_interactive_reader_batch(
        &mut self,
        script: &str,
        tokens: &[Token],
        line_offset: usize,
    ) -> Option<i32> {
        if !self.interactive || self.session_mut().options().get("expand_aliases") != Some(true) {
            return None;
        }
        let needs_reader = tokens.iter().any(|token| {
            matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Keyword
            ) || self.aliases.contains_key(&token.value)
        });
        if !needs_reader {
            return None;
        }
        let mut options = RunOptions::default();
        options.interactive = true;
        options.line_offset = line_offset;
        let outcome = self.session_mut().run(script, &options).ok()?;
        if outcome.classification.unwind.is_some()
            || matches!(outcome.flow, rubash::api::Flow::Cancelled)
        {
            // The classification already excluded the parse-abort discard
            // (niubash R1): the engine unwound this submission for real —
            // `true; exit 3`, an alias expanding to `exit`, errexit — so the
            // REPL must end the session instead of prompting again.
            self.session_exit_jump = Some(outcome.status);
        }
        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
        Some(outcome.status)
    }

    /// Record that an execution surfaced a top-level exit jump, unless the
    /// `ExitCode`/`FatalFunctionError` was raised by a parse abort
    /// (niubash R1): interactive syntax errors print the diagnostic and
    /// discard their own group only — GNU keeps prompting (eval.c:202-205),
    /// and the session contract's `take_classification` drains `parse_error`.
    fn note_session_exit_jump(&mut self, code: i32) {
        if !self.session_mut().take_classification().parse_error {
            self.session_exit_jump = Some(code);
        }
    }

    /// Classify an `ExecuteError::ExitCode` unwind surfacing from an
    /// interactive submission (niubash#610). The engine's grouped driver
    /// makes this exact split (script_driver.rs, rubash#1662): a signal
    /// DISCARD — an untrapped SIGINT delivered to an interactive shell,
    /// drained via `Session::take_classification` (`signal_discard`) —
    /// is not a jump_to_top_level exit; the submission simply ends with
    /// `$? = code` and the reader prompts again. Only a non-discard
    /// unwind (a real top-level `exit`, errexit, ...) arms the session
    /// jump, excluding parse aborts (`parse_error`, niubash R1).
    fn note_exit_code_unwind(&mut self, code: i32) {
        let classification = self.session_mut().take_classification();
        if classification.signal_discard {
            return;
        }
        if !classification.parse_error {
            self.session_exit_jump = Some(code);
        }
    }

    /// Take the pending interactive exit jump (niubash R1): `Some(status)`
    /// means the last submission ended in a top-level `exit`/errexit unwind
    /// and the REPL must end the session with that status.
    pub fn take_session_exit_jump(&mut self) -> Option<i32> {
        self.session_exit_jump.take()
    }

    /// Reset interactive exit deferral counters (`ignoreeof` consecutive EOF
    /// count and the first-`exit` stopped-jobs warning latch) when an
    /// ordinary command line is submitted (niubash#1131).
    pub fn reset_interactive_exit_deferrals(&mut self) {
        self.ignoreeof_eof_count = 0;
        self.exit_stopped_jobs_warned = false;
    }

    /// Whether the session currently holds at least one stopped background
    /// job (niubash#1131). Runs `builtin jobs -sp` via nofork prompt
    /// expansion only when `background_job_count` is non-zero, refreshing
    /// deferred stop marks while preserving `$?` and synchronizing the
    /// engine's last-builtin class with `exit_stopped_jobs_warned`.
    pub fn has_stopped_background_jobs(&mut self) -> bool {
        if self.session_mut().background_job_count() == 0 {
            return false;
        }
        let saved_status = self.session().last_status();
        let had_promptvars = self.session_mut().options().get("promptvars") != Some(false);
        if !had_promptvars {
            let _ = self.session_mut().options().set("promptvars", true);
        }
        let probe = if self.exit_stopped_jobs_warned {
            "${ builtin jobs -sp; }"
        } else {
            "${ builtin jobs -sp; :; }"
        };
        let mut stopped_pids = self.session_mut().expand_prompt(probe);
        if stopped_pids.trim().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(6));
            stopped_pids = self.session_mut().expand_prompt(probe);
        }
        if !had_promptvars {
            let _ = self.session_mut().options().set("promptvars", false);
        }
        self.session_mut().set_last_status(saved_status);
        !stopped_pids.trim().is_empty()
    }

    fn last_command_words_in_submission(script: &str) -> Vec<&str> {
        let Some(last_seg) = script
            .split([';', '\n'])
            .map(str::trim)
            .rfind(|seg| !seg.is_empty())
        else {
            return Vec::new();
        };
        let mut words: Vec<&str> = last_seg.split_whitespace().collect();
        while matches!(words.first(), Some(&"builtin" | &"command")) {
            words.remove(0);
        }
        words
    }

    fn submission_ends_with_jobs_listing_stopped(script: &str) -> bool {
        let words = Self::last_command_words_in_submission(script);
        if words.first() != Some(&"jobs") {
            return false;
        }
        let mut has_r = false;
        let mut has_s = false;
        for &arg in &words[1..] {
            if arg == "--" || !arg.starts_with('-') || arg == "-" {
                break;
            }
            for ch in arg[1..].chars() {
                if ch == 'x' {
                    return false;
                }
                if ch == 'r' {
                    has_r = true;
                }
                if ch == 's' {
                    has_s = true;
                }
            }
        }
        !(has_r && !has_s)
    }

    fn submission_deferred_engine_exit(&mut self, script: &str) -> bool {
        let words = Self::last_command_words_in_submission(script);
        let Some(&cmd) = words.first() else {
            return false;
        };
        if matches!(cmd, "exit" | "logout") {
            return true;
        }
        if !self.session_mut().views().has_function(cmd) {
            return false;
        }
        let mentions_exit = |text: &str| {
            text.split_whitespace().any(|w| {
                let trimmed = w.trim_matches([';', '{', '}', '(', ')']);
                matches!(trimmed, "exit" | "logout")
            })
        };
        if mentions_exit(script) {
            return true;
        }
        let saved_status = self.session().last_status();
        let had_promptvars = self.session_mut().options().get("promptvars") != Some(false);
        if !had_promptvars {
            let _ = self.session_mut().options().set("promptvars", true);
        }
        let decl = self
            .session_mut()
            .expand_prompt(&format!("${{ builtin declare -f {cmd}; :; }}"));
        if !had_promptvars {
            let _ = self.session_mut().options().set("promptvars", false);
        }
        self.session_mut().set_last_status(saved_status);
        mentions_exit(&decl)
    }

    fn reconcile_stopped_jobs_after_submission(
        &mut self,
        script: &str,
        code: i32,
        had_warned: bool,
    ) -> i32 {
        if self.session_mut().background_job_count() == 0 {
            self.exit_stopped_jobs_warned = false;
            return code;
        }
        if self.session_exit_jump.is_some() && !self.hangup_death_pending() {
            if !had_warned
                && self.submission_deferred_engine_exit(script)
                && self.has_stopped_background_jobs()
            {
                self.session_exit_jump = None;
                self.exit_stopped_jobs_warned = true;
                self.session_mut().set_last_status(1);
                eprintln!("There are stopped jobs.");
                return 1;
            }
            return code;
        }
        if self.has_stopped_background_jobs()
            && (Self::submission_ends_with_jobs_listing_stopped(script)
                || (code == 1 && self.submission_deferred_engine_exit(script)))
        {
            self.exit_stopped_jobs_warned = true;
            let _ = self.has_stopped_background_jobs();
        }
        code
    }

    pub fn should_defer_interactive_exit(&mut self, source: InteractiveExitSource) -> bool {
        match source {
            InteractiveExitSource::Eof => {
                if self.session_mut().options().get("ignoreeof") != Some(true) {
                    self.ignoreeof_eof_count = 0;
                    return false;
                }
                let limit = self
                    .session_mut()
                    .variables()
                    .resolved_value("IGNOREEOF")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(10);
                self.ignoreeof_eof_count += 1;
                if self.ignoreeof_eof_count <= limit {
                    let leave_cmd = if self.own_login_shell {
                        "logout"
                    } else {
                        "exit"
                    };
                    eprintln!("Use \"{leave_cmd}\" to leave the shell.");
                    return true;
                }
                self.ignoreeof_eof_count = 0;
                false
            }
            InteractiveExitSource::ExitBuiltin => {
                self.ignoreeof_eof_count = 0;
                if self.exit_stopped_jobs_warned {
                    self.exit_stopped_jobs_warned = false;
                    return false;
                }
                if self.has_stopped_background_jobs() {
                    self.exit_stopped_jobs_warned = true;
                    self.session_mut().set_last_status(1);
                    eprintln!("There are stopped jobs.");
                    return true;
                }
                false
            }
        }
    }

    /// niubash#616: run the engine's pending-signal dispatch for a prompt
    /// Ctrl+C. GNU runs a trapped INT at the prompt immediately (the trap
    /// observes `$?` = 130 on entry and `$?` is 130 again afterwards);
    /// reedline's raw mode produces no kernel SIGINT there, so the caller
    /// first delivers one through `ctrl_c::queue_prompt_sigint` and this
    /// method then gives the executor a single boundary poll — an empty
    /// program, so nothing executes, nothing is recorded, and no DEBUG
    /// trap or hook observes a synthetic command; only the poll at the
    /// tail of `execute_ast` runs. The unwind classification mirrors a
    /// real submission's (`note_exit_code_unwind`): an untrapped delivery
    /// is a DISCARD (no jump, no diagnostic), while a trap action that
    /// itself exits arms the session jump for the REPL to consume.
    pub fn dispatch_prompt_interrupt(&mut self) {
        self.session_exit_jump = None;
        // The trap (and the post-interrupt state) observes 130, as for a
        // command killed by SIGINT; the engine's dispatch preserves this
        // value into the action (`saved_exit` in run_pending_signal_traps).
        self.session_mut().set_last_status(130);
        self.run_boundary_trap_poll();
        // GNU leaves `$?` = 128+SIGINT after a prompt interrupt whether or
        // not a trap ran and whatever the trap's own last status was.
        if self.session_exit_jump.is_none() {
            self.session_mut().set_last_status(130);
        }
        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
    }

    /// niubash#977: settle an untrapped-SIGINT widget interrupt. The
    /// mirror of [`Shell::dispatch_prompt_interrupt`] for the discard
    /// the engine reports on `BindXRunOutcome::interrupted`, with one
    /// cell different: GNU settles this shape to `$?` = 1, not 130
    /// (eval.c:111, the DISCARD arm of `parse_and_execute`: a discard
    /// whose status was 0 becomes EXECUTION_FAILURE; the engine keeps
    /// the 130 discard verdict internally and the host settles the
    /// prompt-visible status). The empty-program boundary poll is the
    /// same shape as the prompt path's — an empty AST, so nothing
    /// executes and only the tail poll of `execute_ast` runs, letting
    /// any still-pending trap action run exactly once (an INT trap
    /// cannot be pending here: `interrupted` is true only when the
    /// SIGINT was untrapped). No synthetic redelivery: the kernel
    /// SIGINT really arrived and the engine already drained it, so
    /// raising another would risk running a trapped INT twice.
    pub fn dispatch_widget_interrupt(&mut self) {
        self.session_exit_jump = None;
        // The trap (and the post-interrupt state) observes 1, as for a
        // command discarded by SIGINT; the engine's dispatch preserves
        // this value into the action (`saved_exit` in
        // run_pending_signal_traps).
        self.session_mut().set_last_status(1);
        self.run_boundary_trap_poll();
        // GNU leaves `$?` = 1 after an untrapped widget interrupt
        // whether or not a trap ran and whatever the trap's own last
        // status was.
        if self.session_exit_jump.is_none() {
            self.session_mut().set_last_status(1);
        }
        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
    }

    /// niubash#974: run the engine's pending-signal dispatch for a
    /// prompt hangup. A SIGHUP delivered while the prompt was parked in
    /// the editor sits in the engine's queue with no command boundary
    /// to drain it; the doorbell (`ctrl_c::install_hangup_doorbell`)
    /// made the editor return, and this method gives the executor the
    /// same single boundary poll `dispatch_prompt_interrupt` gives a
    /// prompt Ctrl+C — an empty program, so nothing executes and only
    /// the tail poll of `execute_ast` runs. The engine adjudicates:
    /// a trapped HUP runs its action now (the session continues), an
    /// ignored one drops, and an untrapped one records the termsig
    /// death and unwinds as `ExitCode(128 + SIGHUP)`, which the
    /// classification below arms as the session exit jump (it is NOT
    /// the DISCARD class — `take_signal_discard_pending` stays down
    /// for a termsig, rubash#2233). Unlike the SIGINT path there is
    /// no status seeding or forcing: GNU gives a prompt hangup no
    /// synthetic `$?`, the trap (if any) observes the live status,
    /// and the death's own 129 reaches the finish through the jump.
    pub fn dispatch_prompt_hangup(&mut self) {
        self.session_exit_jump = None;
        self.run_boundary_trap_poll();
        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
    }

    /// The boundary poll the three prompt dispatches share: the
    /// engine's command-boundary signal poll over an empty program
    /// (`Session::poll_pending_traps`, the rubash#4249 Phase-1 face the
    /// niubash#1121 seam row retired behind), with the unwind classified
    /// the way a real submission's is. An `ExitCode` unwind (a trap
    /// action that itself exits, or an untrapped termsig death) settles
    /// `$?` and goes through `note_exit_code_unwind`, which drops a
    /// signal DISCARD and arms the session jump otherwise; a SIGINT
    /// discard settles `$?` at 130. Every other outcome leaves the
    /// status the caller seeded.
    fn run_boundary_trap_poll(&mut self) {
        match self.session_mut().poll_pending_traps() {
            AstRunOutcome::ExitCode(code) => {
                self.session_mut().set_last_status(code);
                self.note_exit_code_unwind(code);
            }
            AstRunOutcome::SigintUnwind => {
                self.session_mut().set_last_status(130);
            }
            _ => {}
        }
    }

    /// niubash#974: the session finish for an adjudicated hangup
    /// death, composed on ONE finish guard so the termsig mark the
    /// trap step takes is still on the pass when the duties step
    /// resolves it — the two-guard composition of
    /// [`Shell::finish_exit_trap`] + [`Shell::finish_stream_end_duties`]
    /// drops the mark with the first guard and would exit 129 instead
    /// of dying by the signal. The caller (the REPL's hangup route)
    /// runs the host history flush BEFORE this call: on a termsig
    /// death GNU saves history first (sig.c:613-618
    /// `maybe_save_shell_history` at the head of `termsig_handler`),
    /// the reverse of the plain `exit_shell` order. Inside the pass
    /// the engine keeps its own termsig order: hangup of the jobs,
    /// then the EXIT trap (with the death's trap-entry status), then
    /// the stream-end duties, whose tail restores `SIG_DFL` and
    /// re-raises the hangup (`die_by_signal`, sig.c:649-667
    /// `kill_shell`) — so on the death this function does not return
    /// at all. It returns the resolved status for the shapes that are
    /// not a signal death (a HUP trap action that itself exited: the
    /// jump came from the trap, no mark is pending, and the exit is
    /// the trap's plain status). The engine history write is gated
    /// `Skip`: the route's store is the host provider's, flushed by
    /// the caller (niubash#642).
    pub fn finish_session_on_hangup(&mut self, status: i32) -> i32 {
        self.run_zshexit_hooks();
        let mut finish = self.session_mut().begin_finish(status);
        let _ = finish.run_exit_trap();
        finish.run_stream_end_duties(FinishDuties {
            history: SessionHistoryWrite::Skip,
        });
        finish.finish_all().status
    }

    fn execute_line_with_options(
        &mut self,
        line: &str,
        interactive_terminal_colors: bool,
        line_offset: usize,
    ) -> anyhow::Result<i32> {
        let line = if interactive_terminal_colors {
            line
        } else {
            line.trim()
        };
        if line.is_empty() {
            return Ok(0);
        }

        let line = normalize_native_windows_path_literals(line);
        let mut tokens = tokenize(&line);
        // niubash#513: tokenize's shopt simulation leaves the parse-time
        // extglob gate at the line's final state; restore the entry state
        // before parsing this line (see resync_parse_extglob_gate).
        self.resync_parse_extglob_gate();
        if tokens.is_empty() {
            return Ok(0);
        }
        if let Some(code) = self.execute_interactive_reader_batch(&line, &tokens, line_offset) {
            return Ok(code);
        }
        for token in &mut tokens {
            token.position += line_offset;
            token.column += line_offset;
            token.logical_line += line_offset;
        }
        rewrite_winuxcmd_command_shims(&mut tokens, interactive_terminal_colors);

        // parse() returns Ast directly (not Result) in rubash.
        let mut ast = parse(&tokens);
        normalize_bare_windows_drive_commands(&mut ast);
        normalize_cd_windows_drive_args(&mut ast);
        normalize_winuxcmd_slash_drive_args(&mut ast);

        let mut printed_command_not_found_hints = false;
        let code = if let Some(exit) = self.easter_egg_exit(&ast.commands) {
            exit
        } else {
            // niubash#796: the host-synced per-command bypass that used to
            // sit here (see the script-path note in execute_script_inner)
            // leaked rubash's word-expansion comsub `$?` overlay past its
            // one-command scope, so `X=$(exit 5); cd /tmp; false; echo $?`
            // printed 5. Every line now runs through the engine's own list
            // walker; the tail syncs below keep the host cwd/PATH current.
            // The rewritten parse runs through the contract's AST face
            // (`Session::execute_ast`, rubash#4249 Phase 1): the recorded
            // form of the API ledger §3.2 gap, retired from the engine
            // seam (niubash#1121).
            match self.session_mut().execute_ast(&ast) {
                AstRunOutcome::Completed => self.session().last_status(),
                AstRunOutcome::ExitCode(code) => {
                    self.session_mut().set_last_status(code);
                    self.note_exit_code_unwind(code);
                    code
                }
                AstRunOutcome::Cancelled => self.session().last_status(),
                AstRunOutcome::Return(code) => code,
                AstRunOutcome::ExpansionFailure(code) => code,
                AstRunOutcome::FatalFunctionError(code) => {
                    self.note_session_exit_jump(code);
                    code
                }
                AstRunOutcome::SigintUnwind => {
                    // rubash#1639 DISCARD verdict (the engine's grouped
                    // driver maps it identically): the foreground job
                    // died of SIGINT, the line is discarded, the reader
                    // prompts again with $? = 130 — no diagnostic, no
                    // session jump (niubash#610).
                    self.session_mut().set_last_status(130);
                    130
                }
                AstRunOutcome::CommandNotFound(cmd) => {
                    eprintln!("niubash: {}: command not found", cmd);
                    self.print_command_not_found_hints(&cmd);
                    printed_command_not_found_hints = true;
                    127
                }
                AstRunOutcome::Failed {
                    message,
                    broken_pipe,
                } => {
                    if !broken_pipe {
                        eprintln!("niubash: {}", message);
                    }
                    1
                }
                // The classification is #[non_exhaustive]: a future
                // contract variant the host does not route yet ends the
                // walk the way the engine's drivers leave it — the
                // status is the engine's own, nothing printed.
                _ => self.session().last_status(),
            }
        };

        if code == 127 && !printed_command_not_found_hints {
            self.print_command_not_found_hints_if_missing(&ast);
        }

        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
        Ok(code)
    }

    /// Execute a line as an interactive REPL command, including native hook
    /// points for prompt, command, and directory-change lifecycle behavior.
    pub fn execute_interactive_line(&mut self, line: &str) -> anyhow::Result<i32> {
        // Drop any jump recorded outside this submission (a mid-session rc
        // re-source, niubash#180) so only a jump raised below is consumed
        // when the REPL checks right after this call (niubash R1).
        self.session_exit_jump = None;
        let had_warned = self.exit_stopped_jobs_warned;
        self.reset_interactive_exit_deferrals();
        if self.session_mut().background_job_count() > 0 {
            let _ = self.has_stopped_background_jobs();
        }
        let old_pwd = self.session_mut().variables().resolved_value("PWD");
        self.run_preexec_hooks(line);
        let line_offset = self.interactive_lines_read;
        self.interactive_lines_read += line.split_inclusive('\n').count().max(1);
        // rubash#1248: run the accepted line through the engine's
        // interactive history expansion (bashhist.c pre_process_line)
        // before anything tokenizes it. Until now the host handed the
        // engine the RAW line, so `!!` / `!n` / `!$` / `^a^b` reached
        // the tokenizer literally and died as "command not found" -
        // the engine-side state was always self-consistent; the host
        // simply never drove the entry point built for reedline-style
        // hosts. The expansion resolves against the history provider
        // enter_interactive installed (the live list reedline records
        // into), echoes the expanded line to stderr like GNU, and
        // rewrites the recorded entry to the expansion. Hooks and
        // bookkeeping keep receiving the RAW line, exactly as they
        // did before; only execution sees the expansion. A Discard
        // (failed expansion, or the `:p` print-only modifier)
        // executes nothing and leaves `$?` untouched, which is GNU's
        // behavior for both.
        //
        // 1.5.0 migration: the entry point is the Session contract's
        // prepare_line (the tier-A form of the script_driver entry
        // this used to call directly; same funnel, same outcomes).
        let code = match self.session_mut().prepare_line(line) {
            PreparedLine::Execute(expanded) => {
                // niubash#846: measure the line's wall-clock duration
                // here, where the execution actually happens — the
                // prompt's execution-time channels are published from
                // this measurement in `run_precmd_hooks`.
                let started = std::time::Instant::now();
                let outcome = self.execute_line_with_options(&expanded, true, line_offset);
                self.last_command_duration_ms = Some(started.elapsed().as_millis() as u64);
                let code = outcome?;
                let code =
                    self.reconcile_stopped_jobs_after_submission(&expanded, code, had_warned);
                self.invalidate_command_probe_after_line(&expanded);
                self.invalidate_git_prompt_after_line();
                code
            }
            PreparedLine::Discard => self.session().last_status(),
            // PreparedLine is non_exhaustive; an unknown future
            // outcome is treated as Discard (execute nothing,
            // leave `$?` untouched) until the host adopts it.
            _ => self.session().last_status(),
        };
        self.run_postcmd_hooks(code);
        self.run_zshaddhistory_hooks(line);
        self.remember_interactive_command(line, code);
        let new_pwd = self.session_mut().variables().resolved_value("PWD");
        if let (Some(old_pwd), Some(new_pwd)) = (old_pwd, new_pwd) {
            self.run_chpwd_hooks_if_changed(&old_pwd, &new_pwd);
        }
        // niubash#846: re-run the NIU_* env sync after every
        // interactive line — an interactive `export
        // NIU_COMPLETION_STYLE=gnu` (or `NIU_SEGMENT_*`, or any knob
        // on the sync list) must take effect in THIS session from the
        // next prompt, not only in child processes / the next launch.
        self.sync_niu_environment_from_engine();
        self.update_completion_state();
        Ok(code)
    }

    /// Execute a complete multi-line interactive input block via rubash script
    /// execution while preserving REPL lifecycle hooks.
    ///
    /// rubash#1248: history expansion is deliberately NOT applied to the
    /// block as a whole. GNU expands per accepted LINE as it is read, and
    /// never inside heredoc bodies or compound-command continuations the
    /// reader has already grouped; a block-level pass here would rewrite
    /// text GNU leaves literal. Single-line submissions (the overwhelming
    /// interactive case) go through execute_interactive_line and expand.
    pub fn execute_interactive_script(&mut self, script: &str) -> anyhow::Result<i32> {
        // Same stale-jump drop as execute_interactive_line (niubash R1).
        self.session_exit_jump = None;
        let had_warned = self.exit_stopped_jobs_warned;
        self.reset_interactive_exit_deferrals();
        if self.session_mut().background_job_count() > 0 {
            let _ = self.has_stopped_background_jobs();
        }
        let old_pwd = self.session_mut().variables().resolved_value("PWD");
        self.run_preexec_hooks(script);
        let line_offset = self.interactive_lines_read;
        self.interactive_lines_read += script.split_inclusive('\n').count().max(1);
        let started = std::time::Instant::now();
        let outcome = self.execute_script_with_options(script, true, line_offset);
        self.last_command_duration_ms = Some(started.elapsed().as_millis() as u64);
        let code = outcome?;
        let code = self.reconcile_stopped_jobs_after_submission(script, code, had_warned);
        self.invalidate_command_probe_after_line(script);
        self.invalidate_git_prompt_after_line();
        self.remember_interactive_command(script, code);
        let new_pwd = self.session_mut().variables().resolved_value("PWD");
        if let (Some(old_pwd), Some(new_pwd)) = (old_pwd, new_pwd) {
            self.run_chpwd_hooks_if_changed(&old_pwd, &new_pwd);
        }
        // niubash#846: re-run the NIU_* env sync after every
        // interactive line — an interactive `export
        // NIU_COMPLETION_STYLE=gnu` (or `NIU_SEGMENT_*`, or any knob
        // on the sync list) must take effect in THIS session from the
        // next prompt, not only in child processes / the next launch.
        self.sync_niu_environment_from_engine();
        self.update_completion_state();
        Ok(code)
    }

    pub fn apply_invocation_before_startup(
        &mut self,
        invocation: &rubash::invocation::ShellInvocation,
    ) -> Result<(), String> {
        // niubash#863 GAP-12: the apply face (Q-A(i)) — the Session
        // retains the invocation for the second phase, and absorbs
        // the hop the host used to write by hand (the typed
        // interactive flag via set_invocation_shape, niubash#806:
        // GNU's `-i` sets forced_interactive during option parsing,
        // so `$-` gains `i` — the face is now the single writer of
        // the applied shape).
        self.session_mut()
            .apply_invocation_before_startup(invocation)?;
        // rubash#2129 (niu companion): the parse is this process's own
        // word on its shape. An earned `--login`/`-l` joins the
        // construction-time argv[0] seed in the host classification
        // the startup funnel reads (`login_shell_active`); the engine
        // apply above has already written the carrier projection for
        // it (`mark_login_shell`). An invocation that did not earn
        // login leaves the classification — and the executor
        // construction scrubbed of any inherited carrier — exactly as
        // they are.
        if invocation.login {
            self.own_login_shell = true;
        }
        // The Session retains the invocation (see the apply face
        // above); `enter_interactive` reads its explicit shopt
        // flags through `Session::applied_invocation_shopt_flag`
        // (rubash#2848) — no host clone is kept.
        Ok(())
    }

    /// Record that this process's own invocation earned the login
    /// shape on a route whose parse never reaches `ShellInvocation`
    /// (the launcher's legacy `niu -c -l` route, niubash#587): the
    /// host classification (`own_login_shell`) and the engine's
    /// carrier + `login_shell` shopt projection
    /// (`Session::mark_login_shell`, so `$-` gains `l`) move
    /// together, here only — each reader takes its own side.
    pub fn mark_own_login_shell(&mut self) {
        self.own_login_shell = true;
        self.session_mut().mark_login_shell();
    }

    fn finish_startup(&mut self) {
        // niubash#863 GAP-12: the second phase now runs the Session
        // face (Q-A(i)) — the Session retained the applied
        // invocation, so there is no host take anymore; the face is
        // a no-op without an apply and idempotent on repeat.
        self.session_mut().finish_invocation_startup();
        // niubash#400: the rbash face activates HERE — the same point the
        // `-r`/`--restricted` flag write lands (the engine's
        // ShellInvocation::finish_startup, "after the host finishes startup
        // files") and after every startup file has been sourced. Activating
        // in `Shell::new` instead would arm the restricted `.`/slash gates
        // before the chain runs: a BASH_ENV file or the whole login profile
        // chain would be refused (`.: <path>: restricted`) where the flag
        // form and GNU load them fine. `set_shell_option` is idempotent, so
        // the extra `finish_startup` passes on the REPL paths are harmless.
        if self.invoked_as_rbash {
            // Through the session options view: `restricted` is a
            // flag-only option in the engine (GNU: `set -r`, never
            // a `set -o` enumeration entry), and since rubash#2040
            // the view routes flag-only names to the same
            // `set_shell_option` machinery the `set -r` branch
            // resolves in the set machinery itself, including the
            // maybe_make_restricted readonly marks. (The pre-#2040
            // view fell through both families as unknown and
            // reported false with no state change.) Guarded by
            // tests/rc_readonly_loader.rs
            // rbash_named_session_loads_the_generated_loader_then_restricts.
            self.session_mut().options().set("restricted", true);
        }
    }

    /// Source the user's REPL startup file once before the first prompt.
    ///
    /// `~/.niubashrc` is the automatic interactive rc entry point. Under
    /// the default `NIU_RC_POLICY=primary-only` a missing primary leaves
    /// native defaults and no other rc is searched; an explicit
    /// `NIU_RC_POLICY=bashrc-fallback` makes `~/.bashrc` eligible only
    /// when the primary is genuinely absent (niubash#359; the two never
    /// stack).
    /// The rc is ordinary shell code: the built-in plugin/theme
    /// stack is retired (niubash#145), so NIU_PLUGINS / NIU_THEME lines in
    /// an old rc are inert assignments the host no longer reads. Returns
    /// `Some(status)` when the rc ended with a top-level `exit`
    /// (niubash#402); the caller must then end the invocation with that
    /// status instead of drawing a prompt or running the command line.
    pub fn run_startup_rc(&mut self) -> Option<i32> {
        let exit = self.run_startup_files(true);
        self.sync_niu_environment_from_engine();
        self.finish_startup();
        exit
    }

    /// Mirror the niu-proprietary `NIU_*` knobs the rc assigned into the
    /// process environment, then re-resolve the settings computed before
    /// the rc ran. This is what makes `export NIU_COMPLETION_STYLE=...`
    /// (and the migration's `export NIU_*` lines) take effect in the
    /// session that sourced them, not only in child processes.
    ///
    /// niubash#846: this used to run ONLY here at startup (plus the
    /// setup re-apply), so an interactive `export NIU_COMPLETION_STYLE=
    /// ...` written to the engine env mid-session was never observed
    /// by the process-env readers. It now also runs after every
    /// interactive line and at the end of every precmd pass.
    pub fn sync_niu_environment_from_engine(&mut self) {
        const NAMES: &[&str] = &[
            "NIU_COMPLETION_STYLE",
            "NIU_COMPLETION_INTERACTION",
            "NIU_COMMAND_NOT_FOUND_HINT",
            "NIU_RC_POLICY",
            "NIU_PROMPT_CWD_STYLE",
            "NIU_AUTOSUGGEST_STRATEGY",
            "NIU_AUTOSUGGEST_HIGHLIGHT_STYLE",
            "NIU_AUTOSUGGEST_BUFFER_MAX_SIZE",
            "NIU_HIGHLIGHT_HIGHLIGHTERS",
            "NIU_HIGHLIGHT_MAXLENGTH",
            "NIU_HIGHLIGHT_STYLES",
        ];
        for name in NAMES {
            if let Some(value) = self.session_mut().variables().resolved_value(name) {
                if !value.is_empty() {
                    std::env::set_var(name, value);
                }
            }
        }
        // niubash#846: `NIU_SEGMENT_<NAME>` is an OPEN family (the
        // prompt's Custom segment reads `NIU_SEGMENT_<NAME>` from the
        // process env), so it cannot ride the fixed list above.
        // Mirror the whole family from the session env, reconciling
        // removals: a name the session unset must stop feeding the
        // segment instead of lingering in the process env forever.
        // The session env starts as a superset of the inherited
        // process env, so a value exported before launch is mirrored
        // (unchanged), never deleted by this reconciliation.
        let segment_values: Vec<(String, String)> = self
            .session()
            .environment_full()
            .iter()
            .filter(|(name, _)| name.starts_with("NIU_SEGMENT_"))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        for (name, value) in &segment_values {
            std::env::set_var(name, value);
        }
        let mirrored: std::collections::HashSet<&str> = segment_values
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let process_segment_names: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| name.starts_with("NIU_SEGMENT_"))
            .collect();
        for name in process_segment_names {
            if !mirrored.contains(name.as_str()) {
                std::env::remove_var(&name);
            }
        }
        // niubash#947: the floor-prompt selection family. Unlike the
        // fixed list above it reconciles removals (an `unset
        // NIU_PROMPT_STYLE` restores the factory floor), the same rule
        // as the NIU_SEGMENT_ family: the session env starts as a
        // superset of the inherited process env, so a value exported
        // before launch is mirrored unchanged, never deleted here.
        for name in crate::config::PROMPT_SELECTION_ENVS {
            match self
                .session_mut()
                .variables()
                .resolved_value(name)
                .filter(|value| !value.trim().is_empty())
            {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
        self.refresh_floor_prompt_selection();
        self.menu_config = self.menu_config.with_env_overrides();
        self.command_not_found_hint = crate::config::resolve_command_not_found_hint();
        self.autosuggest = self.autosuggest.clone().with_env_overrides();
        self.syntax_highlighting = self.syntax_highlighting.clone().with_env_overrides();
        // niubash#840: the completion behavior re-resolves with its
        // sibling settings; `update_completion_state` carries it into
        // the shared state from here.
        self.completion_behavior = load_config().completion_behavior;
    }

    /// niubash#947: rebuild the product floor prompt when the mirrored
    /// NIU_PROMPT_* selection changed since it was last built. The new
    /// floor renders at once unless a PS1 claim owns the slot — a claim
    /// still wins (design §14.5); releasing it later restores the newly
    /// selected floor through `sync_bash_prompt_from_env`. One-shot
    /// shells never render a prompt and keep their placeholder.
    fn refresh_floor_prompt_selection(&mut self) {
        if self.one_shot {
            return;
        }
        let selection = crate::config::PromptSelection::from_env();
        if selection == self.prompt_selection {
            return;
        }
        let mut shell_config = load_config().shell;
        selection.apply_to(&mut shell_config);
        self.prompt_selection = selection;
        let (floor, gitbash_prompt_active) = build_floor_prompt(&shell_config, true);
        self.gitbash_prompt_active = gitbash_prompt_active;
        if !self.prompt_slot_claimed() {
            self.prompt = floor.clone();
        }
        self.floor_prompt = floor;
    }

    /// niubash#180 session side: a finished `niu setup` run (a child
    /// process — the wizard cannot reach this session's executor state)
    /// leaves the one-shot marker `~/.niubash/setup-apply-pending`; when
    /// the live REPL draws its next prompt it consumes the marker and
    /// re-sources the startup rc in-process — the exact equivalent of the
    /// `source ~/.niubashrc` the finish screen names. No prompt machinery
    /// is duplicated here: the next `run_precmd_hooks` executes the fresh
    /// `PROMPT_COMMAND` and `sync_bash_prompt_from_env` re-reads `PS1`, so
    /// the new theme renders on that same prompt. The marker is consumed
    /// first (`setup_wizard::take_apply_pending_marker`), so a broken rc
    /// degrades to the honest warning instead of looping the REPL, and a
    /// hand-edited rc alone never triggers a re-source — only the wizard's
    /// own handoff does.
    pub fn apply_setup_config_if_pending(&mut self) {
        if !crate::setup_wizard::take_apply_pending_marker(&self.home_dir) {
            return;
        }
        let failed = || eprintln!("{}", crate::setup_wizard::session_apply_failed_notice());
        let Some(path) = self.startup_rc_path() else {
            failed();
            return;
        };
        if !path.is_file() {
            failed();
            return;
        }
        ensure_prompt_terminal_env(self.session_mut());
        // niubash#359: a finished `niu setup` may have published a new
        // generated-loader generation; re-source it with the same decision
        // logic before the rc re-apply (the wizard's rc carries no managed
        // markers, so a clean machine resolves to Load — the same re-source
        // semantics the rc itself has always had here). Same ordering as
        // run_startup_files: loader first, then the NIU_REPL_STARTUP
        // marker, then the rc.
        let _ = self.load_generated_plugin_loader(Some(&path));
        self.session_mut().variables().set("NIU_REPL_STARTUP", "1");
        let outcome = self.source_file_into_current_shell(&path);
        self.session_mut().variables().unset("NIU_REPL_STARTUP");
        match outcome {
            // GNU maybe_execute_file discipline (evalfile.c:339, the same
            // contract source_startup_file implements): a failed or
            // nonzero-exiting re-source warns but never aborts the shell —
            // the session keeps running, with the old state where the new
            // rc did not take.
            Ok(0) => {
                self.sync_process_path_from_executor_path();
                self.sync_niu_environment_from_engine();
                // niubash#849: the re-sourced rc's declarations must be
                // re-read here, exactly as startup reads them after the
                // first rc source (repl.rs run_repl). Without this, a
                // wizard/theme that adds NIU_BINDKEYS / NIU_COMPDEFS
                // lines produces an rc whose declarations stay inert
                // until some unrelated engine-bind change happens to
                // trigger a rebuild. An edit-mode flip consumed here is
                // flagged so the REPL still rebuilds the editor (see
                // `edit_mode_rebuild_pending`).
                self.load_user_widget_bindings();
                self.load_user_compdefs();
                self.load_engine_bindings();
                if self.refresh_edit_mode().is_some() {
                    self.edit_mode_rebuild_pending = true;
                }
                self.update_completion_state();
                println!("{}", crate::setup_wizard::session_apply_notice());
            }
            Ok(code) => {
                self.session_exit_jump = None;
                log::warn!(
                    "{} exited with status {} during the setup re-apply",
                    path.display(),
                    code
                );
                eprintln!("{}", crate::setup_wizard::session_apply_failed_notice());
            }
            Err(err) => {
                self.session_exit_jump = None;
                log::warn!(
                    "{} failed during the setup re-apply: {}",
                    path.display(),
                    err
                );
                eprintln!("{}", crate::setup_wizard::session_apply_failed_notice());
            }
        }
    }

    /// Interactive startup files for a non-REPL interactive dispatch
    /// (`niu -i -c 'cmd'`, `niu -i script`). GNU shell.c: `-i` sets
    /// forced_interactive during option parsing, so run_startup_files
    /// (shell.c:1147) takes the interactive branch — rc file, not BASH_ENV —
    /// without any of the REPL-only markers. Returns `Some(status)` when the
    /// rc ended with a top-level `exit` (niubash#402); the caller must then
    /// terminate instead of running the command line.
    pub fn run_interactive_startup_rc(&mut self) -> Option<i32> {
        let exit = self.run_startup_files(false);
        self.sync_niu_environment_from_engine();
        self.finish_startup();
        exit
    }

    /// True when this session is a login shell BY ITS OWN INVOCATION:
    /// `--login`/`-l` in the host's own parse
    /// (`apply_invocation_before_startup` records it), the legacy
    /// `-c -l` mark (`mark_own_login_shell`), or an argv[0] whose
    /// basename starts with `-` (shell.c set_shell_name; Shell::new
    /// records the same seed that arms the builder's login funnel).
    /// The login profile chain then replaces the interactive-RC
    /// branch of the startup path (niubash#399); the env-file gates are
    /// independent of it (see `source_non_interactive_env`).
    ///
    /// rubash#2129 (niu companion): this used to read the executor's
    /// `__RUBASH_LOGIN_SHELL` carrier back — but the carrier is an
    /// exported projection, so a child that merely inherited it (the
    /// procsub respawn out of an rc file, fzf's completion.bash shape)
    /// adopted the parent's login shape and re-ran the profile chain,
    /// recursing without bound. The classification is host state now
    /// (`own_login_shell`); the carrier is written for engine faces
    /// and never read back here.
    pub fn login_shell_active(&self) -> bool {
        self.own_login_shell
    }

    /// The login profile chain (GNU shell.c:1836-1880
    /// run_login_profile_files, the same order the engine's
    /// `invocation::login_profile_files` implements): /etc/profile —
    /// resolved through the shell root on Windows, so the winuxcmd tree's
    /// `etc` directory answers when one ships — then the FIRST EXISTING of
    /// ~/.bash_profile, ~/.bash_login, ~/.profile. A missing candidate is
    /// skipped silently (open_startup_file's failed fopen is not an error).
    fn login_profile_paths(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        // niubash#1144 §4.4 (D7): /etc/profile resolves through the one
        // shared dual-layer function — user layer first, machine layer
        // as the per-file fallback.
        let resolved_profile = self.session().resolve_shell_path("/etc/profile");
        let system_profile = match (&self.machine_shell_root, &self.shell_root) {
            (Some(machine_root), Some(user_root)) => {
                crate::dual_layer::resolve_etc_file(user_root, machine_root, "profile")
                    .unwrap_or(resolved_profile)
            }
            _ => resolved_profile,
        };
        if system_profile.exists() {
            files.push(system_profile);
        }
        for name in [".bash_profile", ".bash_login", ".profile"] {
            let candidate = self.home_dir.join(name);
            // GNU execute_profile_file (shell.c:1124-1126) chains on
            // maybe_execute_file's result: only an ENOENT (missing) file
            // falls through to the next candidate — a candidate that
            // EXISTS but cannot be sourced (a directory, unreadable)
            // ends the chain with a warning (rubash#1160). Existence,
            // not is_file, is therefore the selection test.
            if candidate.exists() {
                files.push(candidate);
                break;
            }
        }
        files
    }

    /// Source the login profile chain (see [`Self::login_profile_paths`]),
    /// honouring `--noprofile`. Returns `Some(status)` when a profile ended
    /// with a top-level `exit` (the niubash#402 unwind, niubash#399). The
    /// chain replaces only the rc branch of the startup path; the env-file
    /// gates run independently of login (see the callers).
    fn source_login_profile_files(&mut self) -> Option<i32> {
        if self.no_profile {
            return None;
        }
        for path in self.login_profile_paths() {
            if !path.is_file() {
                // GNU evalfile.c:126-140: an existing-but-unsourceable
                // startup file warns (`is a directory`) instead of
                // failing silently (rubash#1160) — the same shape the
                // env-file paths below already use.
                eprintln!("niu: {}: Is a directory", path.display());
                continue;
            }
            if let Some(status) = self.source_startup_file(&path) {
                return Some(status);
            }
        }
        None
    }

    fn run_startup_files(&mut self, repl: bool) -> Option<i32> {
        // 1.5.0 migration adjudication: the Session contract's
        // source_startup_files / RcPolicy is deliberately NOT adopted
        // for this chain. The contract sources engine-selected files
        // per class and propagates a read failure as an error; this
        // chain's file selection is host policy (primary-only rc
        // resolution, the login chain, host-expanded $ENV), the
        // generated plugin loader interleaves at three
        // branch-specific slots under a guard keyed on the rc text,
        // failures warn and continue per file (GNU maybe_execute_file
        // semantics), and the branch tails (marker pairing,
        // completion snapshot, greeting) interleave between files.
        // No class decomposition expresses that without behavior
        // change, so the per-file funnel below stays the host's,
        // over the tier-C seam (see the migration report).
        // rubash#2129 (niu companion): the respawn door. A respawned
        // internal child is GNU's forked subshell (execute_cmd.c:1576
        // execute_in_subshell): the parent session already ran startup
        // and this process inherits its post-startup state, so the
        // funnel sources NOTHING for it — no profile chain, no rc, no
        // $ENV. The engine applies the same door in its own
        // run_startup_files; without it, a startup file that respawns
        // the shell (the fzf procsub shape) re-enters this funnel in
        // every generation.
        if self.respawned_child {
            return None;
        }
        // niubash#180 baseline: this session sources the current rc right
        // now, so a marker left by a setup that ran before this session
        // started is stale by definition — consume it here so only a setup
        // that runs while the session is live triggers the next-prompt
        // re-apply (apply_setup_config_if_pending).
        crate::setup_wizard::clear_stale_apply_pending_marker(&self.home_dir);
        let home_dir = self.home_dir.clone();
        normalize_executor_home_env(self.session_mut(), &home_dir);
        ensure_windows_profile_env(self.session_mut(), &home_dir);
        ensure_prompt_terminal_env(self.session_mut());
        drop_inherited_prompt_env(self.session_mut());
        // GNU shell.c:1833 run_startup_files: the login profile chain is
        // checked first and replaces the interactive-RC alternative — a
        // login shell sources /etc/profile and the first user profile
        // whether or not it is interactive, and --rcfile (a bashrc_file
        // concept) is never consulted on it. niubash#399: an `exit` in a
        // profile ends the invocation with the profile's status before any
        // prompt or command line, like every other startup file
        // (niubash#402).
        let login = self.login_shell_active();
        // niubash#1057: on Windows the login marker no longer diverts the
        // ORDINARY interactive face onto the GNU profile chain. The
        // CHANGELOG's standing contract is "Windows accepts the flags
        // with unchanged behavior (no login concept)" (since 1.4.0), and
        // on a bare Windows home none of /etc/profile, ~/.bash_profile,
        // ~/.bash_login, ~/.profile exists — `niu --login -i` sourced
        // NOTHING instead of ~/.niubashrc. GNU shell.c:1833's "the login
        // profile chain replaces the interactive-RC alternative" is
        // therefore a deliberate product fork here, not a
        // GNU-alignment gap: this funnel treats `-l`/`--login` exactly
        // like no flag — generated loader -> ~/.niubashrc (--rcfile and
        // NIU_RC_POLICY apply unchanged) -> completion -> greeting. The
        // classification itself is untouched (`shopt login_shell`, the
        // `-` argv[0] seed), and the non-interactive `-c` funnel keeps
        // the GNU chain per niubash#399/#587/#602. POSIX mode is the one
        // face that keeps the chain on Windows: it is the GNU/POSIX-compat
        // face whose documented contract is GNU-faithful user-file
        // selection (advanced-usage.md — "a login shell reads the profile
        // chain"), and it has no rc to divert from ($ENV holds the rc
        // seat) — so the `if login` tail inside the posix branch below
        // stays keyed on the raw classification.
        let login_diverts = login && (!cfg!(windows) || self.posix_mode_active());
        if login_diverts {
            if repl {
                self.session_mut().variables().set("NIU_REPL_STARTUP", "1");
            }
            let exit = self.source_login_profile_files();
            if let Some(status) = exit {
                // niubash#402 discipline: the jump's status must survive the
                // marker cleanup, and none of the remaining startup steps run.
                if repl {
                    self.session_mut().variables().unset("NIU_REPL_STARTUP");
                }
                return Some(status);
            }
            if repl {
                self.session_mut().variables().unset("NIU_REPL_STARTUP");
            }
        }
        // GNU shell.c:1241-1246 (bash --posix) and shell.c:1238-1239 (invoked
        // as sh, which Shell::new turns into posix mode): the interactive
        // startup file is `$ENV`, not the bash rc file, and an unset `$ENV`
        // sources nothing. The $ENV gate is INDEPENDENT of login state —
        // `sh -l -i -c` sources the profile chain and $ENV alike
        // (niubash#412 review of the #399 PR). --rcfile is a bashrc_file
        // concept and is ignored in this branch. An `exit` in the file ends
        // the invocation with its status (niubash#399).
        if self.posix_mode_active() {
            // niubash#603: the generated plugin loader is niu's own
            // activation plane, not a user file — posix mode governs the
            // choice and order of USER files (the profile chain above,
            // then $ENV), not whether the product integration loads; the
            // mode flag must not silently strip it (the #590 defect
            // class, which the login branch below already fixed for
            // ordinary shells). The slot mirrors the ordinary branch's
            // relative order: a login shell has just sourced the profile
            // chain, so the loader lands after it — the #590 slot — and
            // before $ENV, the posix rc face, which is where the loader
            // sits relative to the rc on the non-login branch (loader
            // first, so the user file's lines win). An `exit` inside
            // unwinds like any startup file, before $ENV and the login
            // tail run. No rc is sourced in this mode at all, so the
            // double-execution guard has no rc text to scan (None), as
            // on the login branch.
            if let Some(status) = self.load_generated_plugin_loader(None) {
                return Some(status);
            }
            let exit = self.execute_env_file("ENV");
            if let Some(status) = exit {
                // niubash#422: an ENV `exit` is a startup-file jump like any
                // other (niubash#402) — return the status before the login
                // tail runs. Letting the tail through made `sh -l -i` emit
                // greeting output AFTER the ENV file had already ended the
                // invocation; GNU (WSL bash 5.3.0 oracle: `sh -l -i`, $ENV =
                // "echo ENV-RAN; exit 7") terminates silently with rc 7 and
                // never renders the first prompt (the control run without
                // the exit does). The same early return the profile and rc
                // exit paths above take.
                return Some(status);
            }
            if login {
                self.update_completion_state();
                if repl {
                    self.finish_startup();
                    self.run_greeting_hooks();
                }
            }
            return None;
        }
        if login_diverts {
            // The profile chain replaces the rc branch only (shell.c:1833);
            // the env files above are not part of that exchange.
            // niubash#1057: `login_diverts` is the gate — on Windows the
            // ordinary face never takes this tail (the rc branch below
            // runs instead); only posix mode keeps the GNU chain there.
            // niubash#590: the generated plugin loader is niu's own
            // activation plane, not the rc — the docs promise the host
            // sources it with no login exception, and returning here
            // silently disabled every plugin and theme for login shells.
            // Load it after the profile, before the completion snapshot
            // (so loader-provided definitions and NIU_* registrations
            // reach the REPL like they do on the rc branch); an `exit`
            // inside unwinds like any startup file. Nothing else is
            // sourced on this branch, so the double-execution guard has
            // no rc text to scan (None). The rc itself stays skipped —
            // that half is GNU login parity.
            if let Some(status) = self.load_generated_plugin_loader(None) {
                return Some(status);
            }
            self.update_completion_state();
            if repl {
                self.finish_startup();
                self.run_greeting_hooks();
            }
            return None;
        }
        if self.no_rc {
            return None;
        }
        let rc_path = self.startup_rc_path();
        // niubash#359: the generated plugin loader is the host-owned,
        // read-only activation channel. It sources BEFORE the user rc so
        // user overrides (PS1/alias/function) win, and only when the rc
        // text carries no superseded managed-block marker (the
        // double-execution guard — an old block in the rc is the live path,
        // and loading both would execute the plugin set twice) and the
        // rollback switch (NIU_PLUGIN_LOADER=off) allows loading. The step
        // is zero-write by construction: it reads bytes and sources a file
        // niu generated under an explicit verb.
        if let Some(status) = self.load_generated_plugin_loader(rc_path.as_deref()) {
            return Some(status);
        }
        let path = rc_path?;
        if !path.exists() {
            // GNU maybe_execute_file passes FEVAL_ENOENTOK (evalfile.c:345):
            // a missing --rcfile is silent, exactly like a missing default.
            return None;
        }
        if !path.is_file() {
            // GNU evalfile.c:126-140: an existing-but-unsourceable rc
            // (a directory) warns and the shell runs without it — the
            // old is_file filter dropped it silently (rubash#1160).
            eprintln!("niu: {}: Is a directory", path.display());
            self.update_completion_state();
            if repl {
                self.finish_startup();
                self.run_greeting_hooks();
            }
            return None;
        }

        if repl {
            self.session_mut().variables().set("NIU_REPL_STARTUP", "1");
        }
        let exit = self.source_startup_file(&path);
        if let Some(status) = exit {
            // niubash#402: the rc ended with `exit` — the invocation
            // terminates with that status and none of the remaining startup
            // steps (completion sync, greeting) or the caller's command line
            // run (GNU jump_to_top_level unwinds reader_loop). Unset the
            // marker directly so the cleanup cannot overwrite the jump's
            // status.
            if repl {
                self.session_mut().variables().unset("NIU_REPL_STARTUP");
            }
            return Some(status);
        }
        if repl {
            self.session_mut().variables().unset("NIU_REPL_STARTUP");
        }

        self.update_completion_state();
        if repl {
            self.finish_startup();
            self.run_greeting_hooks();
        }
        None
    }

    /// The generated plugin loader step of the rc startup branch
    /// (niubash#359): decide read-only whether the host loads
    /// `~/.niubash/generated/plugins.niu` this startup, source it before
    /// the user rc when allowed, and serve the one-time migration hint
    /// when the rc still carries a superseded managed block. Returns
    /// `Some(status)` only when the loader ended with a top-level `exit`
    /// (the same niubash#402 unwind as any startup file).
    fn load_generated_plugin_loader(&mut self, rc_path: Option<&Path>) -> Option<i32> {
        let rc_text = rc_path.and_then(|path| std::fs::read_to_string(path).ok());
        let loader_text = crate::plugins::loader::read_loader_text();
        if loader_text.is_none() {
            // niubash#586 (secondary face): read_loader_text folds an
            // unreadable or non-UTF-8 loader into the same None as a
            // missing one, so a corrupt loader failed silently. A file
            // that exists but cannot be read as text is diagnosed, not
            // loaded and not mistaken for "no plugins yet".
            let path = crate::plugins::loader::loader_path();
            if path.is_file() {
                eprintln!(
                    "niu: warning: the generated plugin loader exists but could not be read \
                     as text, so it was not loaded: {}; regenerate it with `niu plugin sync`",
                    path.display()
                );
            }
        }
        match crate::plugins::loader::startup_decision(rc_text.as_deref(), loader_text.as_deref()) {
            crate::plugins::loader::StartupDecision::Missing
            | crate::plugins::loader::StartupDecision::OptedOut => None,
            crate::plugins::loader::StartupDecision::SupersededBlockPresent => {
                // The old managed block in the user rc is the live
                // activation path; the loader stays off (double-execution
                // guard). One-time read-only hint (design §4 mitigation):
                // the marker write is config-dir internal and best-effort,
                // never blocking, and only ever happens in this
                // legacy-block situation — the clean-home startup matrix
                // stays byte-for-byte untouched.
                if crate::plugins::loader::should_show_legacy_hint() {
                    eprintln!(
                        "niubash: your rc still carries an old managed plugin block, so the \
                         generated plugin loader stays off; review the migration with:  \
                         niu plugin migrate-rc"
                    );
                }
                None
            }
            crate::plugins::loader::StartupDecision::Invalid(reason) => {
                // niubash#586: a truncated or foreign loader is never
                // sourced (the validate() gate in startup_decision).
                // Warn with the path and the regeneration verb, and
                // keep the shell fully usable without the loader.
                eprintln!(
                    "niu: warning: the generated plugin loader failed validation and was \
                     not loaded ({reason}): {}; regenerate it with `niu plugin sync`",
                    crate::plugins::loader::loader_path().display()
                );
                None
            }
            crate::plugins::loader::StartupDecision::Load => {
                let path = crate::plugins::loader::loader_path();
                self.source_startup_file(&path)
            }
        }
    }

    /// Source one startup file with GNU maybe_execute_file semantics:
    /// failures warn but never abort the shell (evalfile.c:339). Returns
    /// `Some(status)` only when the file ended with a top-level `exit`
    /// (niubash#402) — an ordinary nonzero status is logged and ignored,
    /// exactly as GNU keeps reading after a failing command.
    fn source_startup_file(&mut self, path: &Path) -> Option<i32> {
        let code = match self.source_file_into_current_shell(path) {
            Ok(code) => code,
            Err(err) => {
                log::warn!("{} failed: {}", path.display(), err);
                1
            }
        };
        self.sync_process_path_from_executor_path();
        // niubash#402: an `exit` executed while the startup file is sourced
        // terminates the invoking shell with that status (GNU
        // jump_to_top_level unwinds reader_loop), so hand it to the caller
        // to end the invocation; a plain failing command is not a jump and
        // only warns.
        if self.script_exit_jump {
            self.script_exit_jump = false;
            return Some(code);
        }
        if code != 0 {
            log::warn!("{} exited with status {}", path.display(), code);
        }
        None
    }

    /// Re-sync the engine's parse-time extglob gate with the executor's
    /// live shopt state after a whole-text `tokenize` (niubash#513).
    ///
    /// rubash's tokenizer simulates GNU's per-line `shopt -s/-u extglob`
    /// flips as it lexes (lexer `line_extglob_mode_change`), so when
    /// `tokenize` returns, the process-global parse gate holds the
    /// script's FINAL simulated state. rubash's own driver parses each
    /// complete command before later text is tokenized, so it never
    /// observes that end state; this host tokenizes the whole input first
    /// and parses afterwards, so a flip anywhere in the text would leak
    /// BACKWARD into earlier commands: `case` patterns the lexer split at
    /// `(` under a closed gate were reassembled by the parser's live-gate
    /// check, and the parse-error fallback driver re-parsed its first
    /// group under the leaked gate (`niu -c` ran `+(...)` patterns before
    /// the `shopt -s extglob` that lexically follows them). GNU decides at
    /// read time (parse.y:5466 `read_token_word`; `reset_parser`
    /// parse.y:3502 syncs the gate from the CURRENT shopt state), so
    /// restore the gate to the state the executor carries on entry before
    /// parsing: a flip the input itself performs takes effect when its
    /// `shopt` command executes — the builtin re-syncs the gate — which
    /// is GNU's cadence for the NEXT read. The executor state is the
    /// engine's `__RUBASH_SHOPT_STATE` carrier (the same read
    /// script_driver's `shopt_state_enabled` performs); an absent carrier
    /// means the default state, where extglob is off.
    fn resync_parse_extglob_gate(&mut self) {
        let enabled = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SHOPT_STATE")
            .is_some_and(|state| state.split('\u{1f}').any(|entry| entry == "extglob"));
        self.session_mut().options().set("extglob", enabled);
    }

    /// True when this shell runs in POSIX mode. All three sources flip it
    /// before startup files run: invoked as sh/ash (Shell::new),
    /// `--posix`, and `-o posix` (ShellInvocation::apply_to_executor).
    fn posix_mode_active(&self) -> bool {
        self.session()
            .variable_value("__RUBASH_POSIX_MODE")
            .as_deref()
            == Some("1")
    }

    /// GNU shell.c:1103 execute_env_file: an unset or empty variable sources
    /// nothing; otherwise the value is expanded and the file executed with
    /// FEVAL_ENOENTOK (a missing file is silently skipped, evalfile.c:120).
    /// Returns `Some(status)` when the file ended with a top-level `exit`
    /// (niubash#399: GNU ends the shell with that status — an `exit` in a
    /// posix `$ENV` file under `-i -c` terminates the invocation).
    fn execute_env_file(&mut self, name: &str) -> Option<i32> {
        // GNU get_string_value reads the shell variable table, which at
        // startup-file time is the inherited environment; prefer the
        // executor table so an earlier startup file could export it.
        let raw = self
            .session_mut()
            .variables()
            .resolved_value(name)
            .or_else(|| std::env::var(name).ok())
            .filter(|value| !value.trim().is_empty());
        let raw = raw?;

        let home_dir = self.home_dir.clone();
        normalize_executor_home_env(self.session_mut(), &home_dir);
        let path = self.resolve_non_interactive_env_path(&raw);
        if !path.exists() {
            // GNU evalfile.c:120: ENOENT with FEVAL_ENOENTOK is silent.
            return None;
        }
        // GNU maybe_execute_file (evalfile.c) only refuses directories;
        // every other existing path is opened and read, so a character
        // device like /dev/null sources as an empty file (niubash#512:
        // `!path.is_file()` misreported /dev/null as a directory).
        if path.is_dir() {
            eprintln!("niu: {}: Is a directory", path.display());
            return None;
        }
        let exit = self.source_startup_file(&path);
        self.update_completion_state();
        exit
    }

    /// Source the non-interactive startup files. GNU shell.c:722
    /// run_startup_files: a login shell sources the login profile chain
    /// first (niubash#399), whether or not a command string follows. The
    /// BASH_ENV / NIU_ENV gate below is INDEPENDENT of login —
    /// shell.c:1214-1220 keys on interactivity and posix mode, never on
    /// login state, so `bash -l -c` sources the profile chain AND the env
    /// file (niubash#412 review of the #399 PR). Returns `Some(status)`
    /// when a startup file ended with a top-level `exit` (the niubash#402
    /// unwind): the caller must end the invocation with that status instead
    /// of running its command line or script — GNU ends the shell for a
    /// profile `exit` and for a BASH_ENV `exit` alike.
    ///
    /// The env-file branch mirrors GNU bash's BASH_ENV behavior
    /// (shell.c:1214-1220): a non-interactive, non-posix, bash-mode shell
    /// sources the file named by the environment variable before running
    /// its command or script. POSIX mode and sh-invoked shells source no
    /// environment file at all — `$ENV` is interactive-only under POSIX
    /// (shell.c:1244). Niubash adds a dedicated NIU_ENV variable that takes
    /// precedence over BASH_ENV in every mode, so an agent shell can point
    /// at a dedicated init file without touching the bash-compatible name.
    ///
    /// GNU's sshd/rshd special case (shell.c:1156-1180, `-c` over ssh
    /// sourcing the bashrc file) does not apply: its `SSH_CLIENT`/
    /// `SSH2_CLIENT` half is compiled out in the reference build
    /// (`config-top.h:108`, `SSH_SOURCE_BASHRC` commented out, so
    /// `run_by_ssh = 0`), and its other half needs isnetconn(stdin) — a
    /// socket on stdin, which a Windows spawn never hands the shell.
    /// Verified against the WSL GNU Bash 5.3.0 baseline: `SSH_CLIENT=...`
    /// `bash -c` sources `$BASH_ENV`, not `~/.bashrc`.
    ///
    /// Neither variable set is a no-op, preserving the zero-load fast path
    /// that keeps `niu -c` fast and deterministic. Only the user's single init
    /// file is sourced: no plugins, prompts, or completion machinery is loaded,
    /// so interactive-only content stays out of the one-shot execution path.
    pub fn source_non_interactive_env(&mut self) -> Option<i32> {
        // rubash#2129 (niu companion): the respawn door, as in
        // run_startup_files — a respawned internal child (the procsub
        // `niu -c 'complete -p ...'` generation is exactly this route)
        // sources no profile chain and no BASH_ENV/NIU_ENV file; the
        // parent session's startup is the only one. finish_startup
        // still runs so the route tails keep their shape.
        if self.respawned_child {
            self.finish_startup();
            return None;
        }
        let mut exit = if self.login_shell_active() {
            self.source_login_profile_files()
        } else {
            None
        };
        if exit.is_none() {
            exit = self.source_non_interactive_startup_file();
        }
        self.finish_startup();
        exit
    }

    fn source_non_interactive_startup_file(&mut self) -> Option<i32> {
        // niubash#588: GNU reads the shell variable table, which by the
        // time the env file is considered already carries whatever the
        // login profile exported (source_non_interactive_env runs the
        // profile chain first, this gate second) — a profile that
        // exports BASH_ENV points the shell at the file. Mirror the
        // $ENV read in execute_env_file: executor table first, process
        // environment as fallback. NIU_ENV keeps precedence over
        // BASH_ENV in both sources.
        let niu_raw = self
            .session_mut()
            .variables()
            .resolved_value(NIU_ENV_VAR)
            .or_else(|| std::env::var(NIU_ENV_VAR).ok())
            .filter(|value| !value.trim().is_empty());
        // GNU shell.c:1216 gates BASH_ENV on posixly_correct == 0 and
        // act_like_sh == 0; NIU_ENV stays available as the niubash extension
        // (agents invoke `niu -c`, never the sh shim).
        let bash_raw = if self.posix_mode_active() {
            None
        } else {
            self.session_mut()
                .variables()
                .resolved_value(BASH_ENV_VAR)
                .or_else(|| std::env::var(BASH_ENV_VAR).ok())
                .filter(|value| !value.trim().is_empty())
        };
        let raw = niu_raw.or(bash_raw)?;

        let home_dir = self.home_dir.clone();
        normalize_executor_home_env(self.session_mut(), &home_dir);
        let path = self.resolve_non_interactive_env_path(&raw);
        if !path.exists() {
            // GNU maybe_execute_file passes FEVAL_ENOENTOK (evalfile.c:345):
            // a missing BASH_ENV file is skipped silently, keeping `-c`
            // stdout/stderr byte-stable for one-shot agents.
            return None;
        }
        // Only a directory is refused (see execute_env_file, niubash#512):
        // /dev/null and other non-regular files are read like GNU does.
        if path.is_dir() {
            eprintln!("niu: {}: Is a directory", path.display());
            return None;
        }
        // niubash#399: an `exit` in the env file is a jump like any other
        // startup file's (GNU ends the shell with its status); propagate it
        // so the invoker terminates before the command line runs.
        let exit = self.source_startup_file(&path);
        self.update_completion_state();
        exit
    }

    /// Resolve a non-interactive environment file path from the raw value of
    /// NIU_ENV or BASH_ENV. A leading ~ expands against the shell home
    /// directory; the remainder goes through the executor's path resolver so
    /// /c/..., C:/..., and native backslash spellings all work.
    fn resolve_non_interactive_env_path(&self, raw: &str) -> PathBuf {
        // niubash#589: GNU expands the env-file value before opening it
        // (tilde + parameter expansion against the shell variable
        // table); the old resolver expanded only "~" and "~/" and let
        // `$HOME/...`, `${VAR}`, `~user` and `~\` fall through to the
        // path resolver literally, where the missing file was then
        // skipped silently — the startup file simply never ran.
        let expanded = self.expand_env_file_value(raw);
        let path = if expanded == "~" {
            self.home_dir.clone()
        } else if let Some(rest) = expanded.strip_prefix("~/") {
            self.home_dir.join(rest)
        } else if let Some(rest) = expanded.strip_prefix("~\\") {
            self.home_dir.join(rest)
        } else {
            PathBuf::from(shell_path_to_host_path(&expanded))
        };
        self.session().resolve_shell_path(&path.to_string_lossy())
    }

    /// Expand an env-file value (NIU_ENV / BASH_ENV / $ENV) the way GNU
    /// expands it before maybe_execute_file: a leading `~user` resolves
    /// against that user's home, then `$VAR` / `${VAR}` substitute from
    /// the executor variable table (process environment as fallback —
    /// the same read order as the variable lookup itself, niubash#588).
    /// Only the plain forms are expanded; a braced form that is not a
    /// plain name is left literal rather than half-expanded, and an
    /// unresolvable `~user` stays literal too (GNU leaves the tilde in
    /// place when no home can be found). Expansion is a single pass:
    /// substituted values are data, never re-expanded.
    fn expand_env_file_value(&self, raw: &str) -> String {
        let after_tilde = self.expand_env_file_tilde_user(raw);
        expand_env_file_params(&after_tilde, |name| {
            self.session()
                .variable_value(name)
                .or_else(|| std::env::var(name).ok())
                .unwrap_or_default()
        })
    }

    /// Resolve a leading `~user` prefix (niubash#589). The bare forms
    /// ("~", "~/", "~\") name the shell's own home, which the caller
    /// resolves against home_dir — leave those untouched here.
    fn expand_env_file_tilde_user(&self, raw: &str) -> String {
        let Some(rest) = raw.strip_prefix('~') else {
            return raw.to_string();
        };
        // The tilde prefix runs to the first separator, '/' or '\'
        // alike (the Windows-first spelling `~\` is a filed shape).
        let sep = rest.find(['/', '\\']).unwrap_or(rest.len());
        let user = &rest[..sep];
        if user.is_empty() {
            return raw.to_string();
        }
        let home = if current_login_user().as_deref() == Some(user) {
            Some(self.home_dir.clone())
        } else {
            passwd_home_dir(user)
        };
        match home {
            Some(home) => format!("{}{}", home.to_string_lossy(), &rest[sep..]),
            None => raw.to_string(),
        }
    }

    fn startup_rc_path(&self) -> Option<PathBuf> {
        if let Some(file) = &self.rc_file {
            return Some(file.clone());
        }
        let primary = self.home_dir.join(NIU_RC_FILE);
        if primary.exists() {
            return Some(primary);
        }
        // niubash#359 `NIU_RC_POLICY`: only an explicit `bashrc-fallback`
        // environment pick lets ~/.bashrc fill the personal-rc slot,
        // and only when the primary is GENUINELY absent — symlink_metadata
        // does not follow the final entry away, so a dangling/cyclic
        // .niubashrc symlink still owns the slot, and any non-NotFound
        // error (permission, traversal, IO) is ambiguous presence rather
        // than absence. `primary.exists()` was already false for both
        // cases; keep it as the first gate and resolve the ambiguity only
        // when the opt-in is on. A missing/broken .bashrc leaves defaults;
        // its later open/source failure never selects another file.
        if crate::config::resolve_rc_policy() == crate::config::RcPolicy::BashrcFallback {
            match std::fs::symlink_metadata(&primary) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let bashrc = self.home_dir.join(".bashrc");
                    if bashrc.exists() {
                        return Some(bashrc);
                    }
                }
                // Any other outcome (Ok metadata or an ambiguous error)
                // means the primary slot is occupied — no fallback.
                _ => return Some(primary),
            }
        }
        None
    }

    /// Whether the prompt slot is currently claimed (defaults-as-floor,
    /// design §14.5). The claim token is a non-empty `PS1` — the same token
    /// GNU bash renders (`parse.y:6150 prompt_again` reads PS1 fresh every
    /// render), so whoever sets PS1 last owns the prompt: the user's rc, an
    /// enabled external framework, or a runtime command. `PROMPT_COMMAND`
    /// is deliberately NOT a claim: it is a pre-prompt hook (the engine
    /// executes it regardless of the prompt string), and hook-only users —
    /// oh-my-bash's `history` plugin, title setters — must not displace the
    /// product floor. A hook that intends to own the prompt sets PS1 itself
    /// (starship's `starship_precmd` does exactly that), and because
    /// `run_precmd_hooks` runs the hook before syncing, the claim is already
    /// visible when the backend is chosen.
    fn prompt_slot_claimed(&self) -> bool {
        match self.session().variable_value("PS1") {
            Some(value) if !value.is_empty() => {
                // niubash#672: the host-seeded GNU default is not a claim
                // while the variable still carries the seeded skeleton —
                // verbatim, or (niubash#1125) wrapped by additive text
                // that left it intact (a venv `(env) ` prefix, VS Code's
                // OSC 633 marks); the floor then renders inside the
                // wrapper, see `floor_decoration`.
                !(self.ps1_seeded_default && split_seeded_ps1(&value).is_some())
            }
            _ => false,
        }
    }

    /// The wrapper text around the seeded skeleton in the current PS1,
    /// prompt-expanded for this pass (niubash#1125): `None` when PS1 is
    /// the bare seed, unset/empty, or a claim. Each half is expanded
    /// exactly once per call and the single production caller is the
    /// pre-prompt sync, so a wrapper's `$(...)`/`$((...))` runs once per
    /// prompt, as GNU's one decode of the whole PS1 per prompt does
    /// (parse.y prompt_again). The readline ignore markers come off here:
    /// the floor faces print the halves straight to the editor.
    fn floor_decoration(&mut self) -> Option<FloorDecoration> {
        if !self.ps1_seeded_default {
            return None;
        }
        let value = self.session().variable_value("PS1")?;
        let (prefix, suffix) = split_seeded_ps1(&value)?;
        if prefix.is_empty() && suffix.is_empty() {
            return None;
        }
        let mut expand = |text: &str| {
            if text.is_empty() {
                String::new()
            } else {
                strip_readline_ignore_markers(&self.session_mut().expand_prompt(text))
            }
        };
        Some(FloorDecoration {
            prefix: expand(prefix),
            suffix: expand(suffix),
        })
    }

    /// Execute `PROMPT_COMMAND` through the engine and report whether the
    /// run ended in a TOP-LEVEL EXIT JUMP (niubash#191): the engine re-arms
    /// `exit_jump_pending` when the PC text raised one (rubash#433,
    /// evalstring.c:396-403 + :618-619 — parse_and_execute catches
    /// EXITPROG/ERREXIT at its own setjmp and RE-RAISES after the `out:`
    /// cleanup), exactly like GNU's jump unwinding execute_variable_command
    /// into reader_loop. The caller (the REPL's pre-prompt hook) must consume
    /// the jump and end the session instead of rendering another prompt. The
    /// returned status lives in `last_exit_code`: parse.y:7313/:7315's
    /// normal-return restore is skipped when the jump unwinds, so `exit 5`
    /// keeps rc 5. A plain failing PC or a parse error re-arms nothing: the
    /// caller restores the pre-PC `$?` and prompts again.
    fn run_bash_prompt_command(&mut self, last_exit_code: i32) -> bool {
        if self.bash_prompt_command_running {
            return false;
        }

        self.bash_prompt_command_running = true;
        ensure_prompt_terminal_env(self.session_mut());
        self.session_mut().set_last_status(last_exit_code);
        // The engine owns the GNU semantics (eval.c:305
        // execute_prompt_command): indexed-array elements in order,
        // associative arrays refused, scalar string once. The host only
        // triggers the pre-prompt hook; PROMPT_COMMAND itself may be an
        // array under bash >= 5.1 (oh-my-bash installs one), which the
        // engine dispatches without the host re-implementing it.
        self.session_mut().run_prompt_command();
        // GAP-2 (rubash#2800): the jump is read as a contract
        // value, not polled off the executor — take_classification
        // drains the pendings and reports the jump exactly as
        // armed (`exit_jump_raw`: either unwind class re-raises,
        // the #191 semantics above), with the parse-error and
        // signal-discard facts riding the same drain as values.
        let exit_jump = self.session_mut().take_classification().exit_jump_raw;
        if !exit_jump {
            // Normal return: the pre-PC `$?` is restored (the engine already
            // rolled its own snapshot back; this keeps the host view in
            // sync). On the jump path the restore is skipped — the jump's
            // status IS the session status (parse.y:3021's restore line is
            // longjmped past in GNU).
            self.session_mut().set_last_status(last_exit_code);
        }
        self.bash_prompt_command_running = false;
        exit_jump
    }

    /// The prompt the next REPL read should render. On the Windows factory
    /// default ("gitbash") this re-renders from the current directory every
    /// call — the branch/dirty segment follows `cd` without any PS1 claim.
    /// A PS1/theme claim (prompt_slot_claimed) always wins: the claim path
    /// rewrites `self.prompt`, so the flag check alone is not enough — an
    /// active flag with a live claim renders the claimed prompt untouched.
    ///
    /// On the segments face, the clone handed out here is stamped with
    /// this pass's Vcs value (niubash#592, S2): the value is read from
    /// the cross-pass segment cache in this call — which the REPL
    /// makes after `run_precmd_hooks` — and the pass's repaints
    /// re-read the stamp instead of touching the cache again. The
    /// same clone is stamped with this pass's background-job count
    /// (rubash#2859), read from the Session in this call when the
    /// configuration draws the BackgroundJobs segment. Since
    /// niubash#787 both faces carry the stamp as a live cell: a
    /// refresh landing mid-pass re-stamps the cell, and the host
    /// requests one editor repaint so the segment reaches an idle
    /// line without a keypress.
    /// Since niubash#685 the read never computes and never waits: on a
    /// cold or stale entry this call launches a background refresh and
    /// stamps the cached value as-is, so a hook that changes the
    /// repository is reflected from the NEXT pass (the fingerprint
    /// detects the change here; the fresh value lands asynchronously).
    /// `self.prompt` itself is never stamped, so no stamped value can
    /// outlive its pass.
    pub(crate) fn prompt_for_display(&mut self) -> PromptBackend {
        #[cfg(windows)]
        if self.gitbash_prompt_active && !self.prompt_slot_claimed() {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let value = crate::git_prompt::branch_segment(&cwd);
            let left = crate::git_prompt::render_with_segment(&cwd, value.as_deref());
            let mut prompt = BashPrompt::new(left, String::new());
            // niubash#787: attach the pass's live Vcs cell, so a
            // segment refresh landing mid-pass re-stamps the prompt
            // and one editor repaint carries the segment to the
            // idle line instead of waiting for the first keypress.
            if crate::git_prompt_cache::find_worktree(&cwd).is_some() {
                let rebuild_cwd = cwd.clone();
                prompt = prompt.with_live_vcs(
                    std::sync::Arc::new(crate::idle_repaint::LiveVcsCell::new(value.clone())),
                    value,
                    std::sync::Arc::new(move |segment: &Option<String>| {
                        crate::git_prompt::render_with_segment(&rebuild_cwd, segment.as_deref())
                    }),
                );
            }
            // niubash#1125: the rebuilt face keeps the wrapper text this
            // pass's `sync_bash_prompt_from_env` already expanded (a venv
            // prefix, VS Code's OSC 633 marks) — carried over, never
            // re-expanded here, so the wrapper's expansions run once per
            // prompt.
            let decoration = self.prompt.floor_decoration().cloned();
            let mut rebuilt = PromptBackend::Bash(prompt);
            rebuilt.set_floor_decoration(decoration);
            self.prompt = rebuilt;
        }
        let mut prompt = self.prompt.clone();
        #[cfg(windows)]
        if let PromptBackend::Segments(adapter) = &mut prompt {
            if adapter.inner.config_has_vcs() {
                self.vcs_pass_seq += 1;
                let seq = self.vcs_pass_seq;
                let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
                let value = crate::git_prompt::branch_segment(&cwd);
                let worktree = crate::git_prompt_cache::find_worktree(&cwd);
                adapter.inner.stamp_vcs(seq, value, worktree);
            }
        }
        if let PromptBackend::Segments(adapter) = &mut prompt {
            if adapter.inner.config_has_background_jobs() {
                // rubash#2859: stamp this pass's background-job
                // count from the Session — the read runs the
                // engine's dead-job cleanup at prompt time (GNU
                // jobs.c:1303), and the stamped count is the
                // BackgroundJobs segment's only input (the
                // NIU_BACKGROUND_JOBS env read niubash#846 deleted
                // stays deleted).
                let count = self.session_mut().background_job_count();
                adapter.inner.stamp_jobs(count);
            }
        }
        prompt
    }

    fn sync_bash_prompt_from_env(&mut self) {
        if self.prompt_slot_claimed() {
            let ps1 = self
                .session_mut()
                .variables()
                .resolved_value("PS1")
                .unwrap_or_else(|| "\\$ ".to_string())
                .to_string();
            let ps2 = self
                .session_mut()
                .variables()
                .resolved_value("PS2")
                .unwrap_or_else(|| "> ".to_string())
                .to_string();
            let left = self.session_mut().expand_prompt(&ps1);
            let multiline = self.session_mut().expand_prompt(&ps2);
            self.prompt = PromptBackend::Bash(BashPrompt::new(left, multiline));
        } else {
            if !matches!(
                self.prompt,
                PromptBackend::Template(_) | PromptBackend::Segments(_)
            ) {
                // Claim released (PS1 unset/emptied — framework disabled, theme
                // switched off, plain `unset PS1`): the product floor renders
                // again. GNU renders an empty prompt in this case (parse.y:6150
                // maps a missing PS1 to ""); niubash's contract is stronger —
                // the native floor is the floor (§14.5), so releasing the slot
                // restores it instead of freezing the last claimed face.
                self.prompt = self.floor_prompt.clone();
            }
            // niubash#1125: an additive wrapper around the seeded default
            // (venv/conda prefix, VS Code's OSC 633 marks) renders around
            // the floor. Expanded here — once per pre-prompt pass, after
            // PROMPT_COMMAND, like a claimed PS1 above — and carried on
            // `self.prompt`, which the no-editing reader renders directly
            // and `prompt_for_display` hands out (its per-pass gitbash
            // rebuild carries the decoration over). A cleared wrapper
            // (`deactivate` restores the bare seed) clears it here too.
            let decoration = self.floor_decoration();
            self.prompt.set_floor_decoration(decoration);
        }
    }

    fn run_bash_ps0_preexec(&mut self) {
        let Some(ps0) = self
            .session_mut()
            .variables()
            .resolved_value("PS0")
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        let last_exit_code = self.session().last_status();
        self.session_mut().variables().set("PS0", &ps0);
        let rendered = self.session_mut().expand_prompt(&ps0);
        // GNU writes the decoded PS0 to stderr (eval.c:164-176 fprintf),
        // never stdout: `2>/dev/null` drops the bytes, `2>&1` captures them,
        // and redirected stdout stays clean (unixwin/niubash#190).
        if !rendered.is_empty() {
            shell_channel_write(ShellChannel::Stderr, rendered.as_bytes());
        }
        self.session_mut().set_last_status(last_exit_code);
    }

    /// niubash#170 theme-preview channel: run the interactive pre-prompt
    /// pipeline once — the native hooks plus `PROMPT_COMMAND` through the
    /// engine's `execute_prompt_command` (exactly [`Shell::run_precmd_hooks`])
    /// — then print the rendered PS1 between the preview markers. The
    /// expansion is the same `expand_prompt_string_mut` call
    /// `sync_bash_prompt_from_env` makes for every interactive prompt, so a
    /// gallery preview shows the face the session would actually draw.
    ///
    /// Gated by `plugins::theme_preview::PRINT_RENDERED_PS1_ENV` on a
    /// `niu -c` child (`src/main.rs` -c route): the theme-gallery preview
    /// sources the theme's managed block in a throwaway child and reads the
    /// marked bytes. When no PS1 is claimed — the block failed, or the theme
    /// set no prompt — nothing is printed and the parent degrades the
    /// preview; a claimed-but-foreign PS1 cannot occur because the preview
    /// child strips PS1/PROMPT_COMMAND from its environment.
    pub fn print_rendered_prompt_for_preview(&mut self) {
        self.run_precmd_hooks();
        let Some(ps1) = self
            .session_mut()
            .variables()
            .resolved_value("PS1")
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        let rendered = self.session_mut().expand_prompt(&ps1);
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let _ = out.write_all(crate::plugins::theme_preview::PS1_BEGIN_MARKER.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.write_all(rendered.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.write_all(crate::plugins::theme_preview::PS1_END_MARKER.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }

    fn source_file_into_current_shell(&mut self, path: &Path) -> anyhow::Result<i32> {
        let shell_path = host_path_to_shell_path(&path.to_string_lossy());
        // niubash#402: clear before sourcing so only this file's own
        // top-level `exit` (recorded by `execute_script_inner`) is observed
        // by the caller below. The `. <path>` command is one simple command
        // with no history/alias/heredoc content of its own, so the grouped
        // readers are bypassed: they would flatten the `exit` into a plain
        // status before it can be seen.
        self.script_exit_jump = false;
        self.execute_script_inner(&format!(". {}", shell_quote(&shell_path)), false, 0, false)
    }

    /// Run native hooks before rendering the next prompt.
    ///
    /// Returns whether the run ended in a top-level EXIT JUMP (niubash#191):
    /// `PROMPT_COMMAND` raised `exit`/an errexit unwind, the engine re-armed
    /// the jump (rubash#433), and the driving REPL must end the session with
    /// `last_exit_code` instead of rendering another prompt — GNU's
    /// jump_to_top_level unwinds reader_loop directly (evalstring.c:618-619).
    /// `false` (the common case) means the session continues.
    pub fn run_precmd_hooks(&mut self) -> bool {
        let last_exit_code = self.session().last_status();
        let hooks = std::rc::Rc::clone(&self.hooks.precmd);
        let last_exit_code_string = last_exit_code.to_string();
        // Set in process env so segment prompt can read it via std::env::var.
        std::env::set_var("NIU_LAST_EXIT_CODE", &last_exit_code_string);
        let context = [("NIU_LAST_EXIT_CODE", last_exit_code_string)];
        self.run_hook_scripts(&hooks, &context);
        let pc_exit_jump = self.run_bash_prompt_command(last_exit_code);
        if pc_exit_jump {
            // The unwind skips everything a normal pre-prompt pass would
            // still do (prompt re-sync, title hooks): GNU longjmps out of
            // execute_variable_command into the reader's top level.
            return true;
        }
        // niubash#685: hooks are commands too — a precmd script or
        // PROMPT_COMMAND can rewrite worktree files the git segment's
        // fingerprint cannot see, so a cycle that actually ran one
        // marks the cached segment dirty. The refresh stays in the
        // background; the pass below still never waits on git. A cycle
        // with no user hook content marks nothing, so idle passes in a
        // hook-less shell stay spawn-free.
        if !hooks.is_empty()
            || self
                .session_mut()
                .variables()
                .resolved_value("PROMPT_COMMAND")
                .is_some_and(|value| !value.is_empty())
        {
            self.invalidate_git_prompt_after_line();
        }
        // niubash#846: publish the prompt channels the shell core
        // genuinely owns, through the same process-env surface the
        // existing NIU_LAST_EXIT_CODE producer above already uses.
        // The duration is the host's own measurement of the last
        // executed line (see `execute_interactive_line`); both
        // historical spellings are written because two readers exist
        // (the segment engine reads NIU_CMD_EXEC_TIME_MS, the
        // template prompt reads NIU_LAST_COMMAND_DURATION first).
        // Before this, neither name had any writer anywhere: both
        // readers were orphans and the segments were permanently
        // empty.
        if let Some(duration_ms) = self.last_command_duration_ms {
            let duration = duration_ms.to_string();
            std::env::set_var("NIU_CMD_EXEC_TIME_MS", &duration);
            std::env::set_var("NIU_LAST_COMMAND_DURATION", &duration);
        }
        // A precmd hook / PROMPT_COMMAND can itself export NIU_*
        // knobs or NIU_SEGMENT_* values; re-run the sync so this same
        // prompt pass already observes them.
        self.sync_niu_environment_from_engine();
        self.sync_bash_prompt_from_env();
        let title = self.resolve_title_value();
        self.run_title_hooks(&title);
        false
    }

    /// Fold the live terminal size into `$COLUMNS`/`$LINES` (niubash#799).
    ///
    /// GNU port notes. The SIGWINCH handler itself only latches a flag
    /// (sig.c:745 `sigwinch_sighandler` -> `sigwinch_received`); the bind
    /// runs `get_new_window_size` (lib/sh/winsize.c:87), which reads the
    /// tty winsize and writes both variables through
    /// `sh_set_lines_and_columns` (variables.c:1040), from two sites:
    /// `shell_getc`'s `CHECK_WINCH` before the next command line is
    /// parsed (parse.y:2484), and `wait_for` after every foreground job
    /// while `checkwinsize` is on (jobs.c:3285/3297/3365/3372; default
    /// on, config-top.h:148). niubash's equivalent points are the REPL
    /// loop top (before the prompt — the post-job face) and the moment a
    /// read returns (before the line executes — the `shell_getc` face);
    /// both funnel through here. The `checkwinsize` gate mirrors
    /// jobs.c's guard exactly, and the bind goes through the Session
    /// contract's `notify_terminal_size`, which writes `LINES` then
    /// `COLUMNS` as plain (non-exported) shell variables the same way
    /// `bind_variable` does in the C.
    pub(crate) fn refresh_winsize_variables(&mut self) -> Option<i32> {
        let (columns, rows) = crate::terminal::terminal_size()?;
        self.apply_terminal_size_observation(columns, rows, cfg!(not(unix)))
    }

    /// Linux / Windows mailbox wire number for `SIGWINCH` (matches
    /// `rubash::signals::table` and Unix `libc::SIGWINCH` on Linux/macOS).
    const SIGWINCH_WIRE_NUMBER: i32 = 28;

    /// Whether the shell currently has a non-empty, non-reset `WINCH` trap
    /// installed (`trap 'action' WINCH`). An unset or ignored (`trap '' WINCH`)
    /// disposition returns `false` so synthetic resize notifications never
    /// enter the engine's untrapped-signal abort path.
    fn has_active_winch_trap(&self) -> bool {
        let Some(action) = self.session().variable_value("__RUBASH_TRAP_SIGWINCH") else {
            return false;
        };
        if action.is_empty() {
            return false;
        }
        if let Some(reset) = self.session().variable_value("__RUBASH_TRAP_RESET") {
            if reset.split(':').any(|entry| entry == "SIGWINCH") {
                return false;
            }
        }
        true
    }

    /// Observe a terminal `(columns, rows)` sample: bind `$COLUMNS`/`$LINES`
    /// when `checkwinsize` is enabled (niubash#799), and when the size changed
    /// from a prior observation and a `WINCH` trap is active (niubash#1215),
    /// queue `SIGWINCH` (on platforms without kernel `SIGWINCH` delivery) and
    /// drain pending traps immediately so even an empty Enter after a resize
    /// runs the trap before the next prompt.
    pub(crate) fn apply_terminal_size_observation(
        &mut self,
        columns: u16,
        rows: u16,
        synthesize_winch_on_resize: bool,
    ) -> Option<i32> {
        if columns == 0 || rows == 0 {
            return None;
        }
        let resized = self
            .last_terminal_size
            .is_some_and(|prev| prev != (columns, rows));
        self.last_terminal_size = Some((columns, rows));

        if self.session_mut().options().get("checkwinsize") != Some(false) {
            self.session_mut()
                .notify_terminal_size(i32::from(columns), i32::from(rows));
        }

        if resized && self.has_active_winch_trap() {
            let prior_jump = self.session_exit_jump.take();
            if synthesize_winch_on_resize {
                self.session_mut().inject_signal(Self::SIGWINCH_WIRE_NUMBER);
            }
            self.run_boundary_trap_poll();
            self.sync_process_cwd_from_executor_pwd();
            self.sync_process_path_from_executor_path();
            self.sync_alias_mirror_from_executor();
            use std::io::Write as _;
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            let poll_jump = self.session_exit_jump.take();
            if poll_jump.is_none() {
                self.session_exit_jump = prior_jump;
            }
            return poll_jump;
        }
        None
    }

    /// Compute the current title for `run_title_hooks`.
    ///
    /// Resolution order: `NIU_TITLE` env var (set by plugins or users) wins,
    /// then the current `PWD` path, then a plain dot. Title hooks may use this
    /// value to write a terminal title via OSC escape sequences.
    fn resolve_title_value(&self) -> String {
        if let Some(title) = self.session().variable_value("NIU_TITLE") {
            if !title.is_empty() {
                return title.to_string();
            }
        }
        self.session()
            .variable_value("PWD")
            .unwrap_or_else(|| ".".to_string())
    }

    /// Load user widget bindings from the `NIU_BINDKEYS` variable declared in
    /// the startup rc. Each line is `keyspec:widget`; unknown widget names
    /// become shell-function widgets at trigger time. Called after the rc has
    /// been sourced and before the line editor is built.
    pub fn load_user_widget_bindings(&mut self) {
        let value = self
            .session_mut()
            .variables()
            .resolved_value("NIU_BINDKEYS")
            .unwrap_or_default();
        self.user_bindkeys_seen = Some(value.clone());
        self.user_widget_bindings = crate::repl::parse_user_bindkeys(&value);
    }

    /// Whether the rc-declared binding/completion variables
    /// (`NIU_BINDKEYS`, `NIU_COMPDEFS`) have moved since the readers
    /// last parsed them (niubash#849). This joins the REPL's
    /// between-prompts staleness check alongside
    /// [`Shell::engine_bindings_stale`]: previously only the engine
    /// bind registry's generation was probed, so a changed
    /// `NIU_BINDKEYS` alone never rebuilt the editor. A shell whose
    /// readers have never run (both snapshots unset) is not stale —
    /// startup performs the first load unconditionally.
    pub fn user_declarations_stale(&mut self) -> bool {
        if self.user_bindkeys_seen.is_none() && self.user_compdefs_seen.is_none() {
            return false;
        }
        let bindkeys = self
            .session_mut()
            .variables()
            .resolved_value("NIU_BINDKEYS")
            .unwrap_or_default();
        if self.user_bindkeys_seen.as_deref() != Some(bindkeys.as_str()) {
            return true;
        }
        let compdefs = self
            .session_mut()
            .variables()
            .resolved_value("NIU_COMPDEFS")
            .unwrap_or_default();
        self.user_compdefs_seen.as_deref() != Some(compdefs.as_str())
    }

    /// Consume the edit-mode rebuild flag a setup re-apply set
    /// (niubash#849; see `edit_mode_rebuild_pending`).
    pub fn take_edit_mode_rebuild_pending(&mut self) -> bool {
        std::mem::take(&mut self.edit_mode_rebuild_pending)
    }

    /// Re-resolve the live editing mode from the engine's `set -o emacs` /
    /// `set -o vi` flags. Returns `Some(new_mode)` when the effective mode
    /// changed (the REPL rebuilds the line editor for it), `None` otherwise.
    ///
    /// GNU semantics being modeled: `set -o emacs` and `set -o vi` are both
    /// routed to one editing-mode state — bash's o_options table
    /// (builtins/set.def:200, set.def:235) gives both entries
    /// `set_edit_mode` (builtins/set.def:424), which calls
    /// `rl_variable_bind("editing-mode", ...)` (set.def:427); readline binds
    /// that variable to `sv_editmode` (lib/readline/bind.c:2001), which
    /// swaps the active keymap immediately (bind.c:2092
    /// `_rl_keymap = vi_insertion_keymap` / bind.c:2104
    /// `emacs_standard_keymap`). The switch is therefore live and
    /// mid-session: it takes effect at the next prompt, and the last
    /// `set -o` wins. Neither option is listed in SHELLOPTS
    /// (rubash set/options.rs `shellopts_includes_option` mirrors GNU's
    /// exclusion), so the flags live in the engine env under
    /// `__RUBASH_SETOPT_<name>` (rubash set/options.rs `shell_option_key`).
    ///
    /// Because the engine keeps the two flags independent while GNU keeps
    /// one state, the last writer is recovered by diffing against the
    /// previously observed pair, and the resolved state is written back
    /// exclusively (the winner's flag on, the other off) — without that
    /// normalization the pair would freeze at both-on after
    /// `set -o emacs` (vi stays flagged on), and a later `set -o vi` could
    /// never be observed as a change. The write goes through the sanctioned
    /// `Executor::set_shell_option` (the same mutator the `set` builtin
    /// uses); emacs/vi are excluded from SHELLOPTS, so the write touches
    /// only the two option keys and makes `set -o` listings exclusive the
    /// way GNU reports them. A pair where both flags turned on in one
    /// inter-prompt gap (`set -o emacs; set -o vi` on a single command
    /// line) is unrecoverable and resolves to vi — the canonical bashrc
    /// idiom ends there, and re-asserting emacs is one explicit command
    /// away. GNU's `set +o <active mode>` disables line editing entirely
    /// (set.def:433-441 `no_line_editing`); that path is not wired here yet
    /// — a disable-only flip keeps the current mode instead (documented
    /// follow-up, niubash#184).
    ///
    /// inputrc: GNU seeds the editing mode from readline's
    /// `set editing-mode` in INPUTRC (~/.inputrc, bound.c:2992), read
    /// after the rc. The engine exposes the value through the
    /// bind view's `editing_mode` (niubash#863 GAP-3); it feeds
    /// the same initial observation (the `None` branch below),
    /// with the rc's `set -o` flags as the fallback.
    pub fn refresh_edit_mode(&mut self) -> Option<EditorMode> {
        // Value check mirrors rubash set/options.rs shell_option_enabled:
        // the key holds "1"/"0" and a missing key falls back to the option
        // default (both emacs and vi default to off).
        let emacs_on = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_emacs")
            .as_deref()
            == Some("1");
        let vi_on = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_vi")
            .as_deref()
            == Some("1");
        let now = (emacs_on, vi_on);
        // readline's inputrc `set editing-mode` is read after the rc and
        // therefore wins over the rc's `set -o vi|emacs` flags on the
        // first observation (GNU order: startup files, then inputrc).
        let inputrc_mode = self
            .session()
            .bind_view()
            .editing_mode
            .and_then(|value| EditorMode::parse(&value));
        let resolved = match self.edit_flags_seen.replace(now) {
            // First observation (startup, after the rc has run): inputrc
            // `set editing-mode` first, then the bashrc idiom `set -o vi`;
            // an emacs-only flag or the all-off default keeps the
            // configured mode.
            None => {
                if let Some(mode) = inputrc_mode {
                    mode
                } else if vi_on {
                    EditorMode::Vi
                } else if emacs_on {
                    EditorMode::Emacs
                } else {
                    return None;
                }
            }
            Some(previous) if previous == now => return None,
            Some((emacs_was, vi_was)) => {
                match (emacs_on && !emacs_was, vi_on && !vi_was) {
                    // Only disables (or no-op `set +o` on the inactive
                    // option) — no new writer, keep the current mode.
                    (false, false) => return None,
                    (true, false) => EditorMode::Emacs,
                    (false, true) => EditorMode::Vi,
                    // Both flags flipped within one gap: order unknowable,
                    // resolved toward vi (see the doc comment above).
                    (true, true) => EditorMode::Vi,
                }
            }
        };
        self.normalize_edit_mode(resolved);
        if resolved == self.editor_mode {
            None
        } else {
            self.editor_mode = resolved;
            Some(resolved)
        }
    }

    /// Write `mode` back to the engine flags exclusively (GNU models emacs
    /// and vi as views of one editing-mode state, so exactly one is on) and
    /// sync the observed-pair cache to the written state.
    fn normalize_edit_mode(&mut self, mode: EditorMode) {
        let pair = match mode {
            EditorMode::Emacs => (true, false),
            EditorMode::Vi => (false, true),
        };
        self.session_mut().options().set("emacs", pair.0);
        self.session_mut().options().set("vi", pair.1);
        self.edit_flags_seen = Some(pair);
    }

    /// Snapshot the engine's `bind` registry for the line editor
    /// (niubash#185). Called after the rc has been sourced and before the
    /// line editor is built, and again whenever the registry generation
    /// moved so a runtime `bind` call mirrors into the next prompt.
    pub fn load_engine_bindings(&mut self) {
        // GNU's readline initialization order (bashline.c:451): the
        // inputrc file ($INPUTRC, else ~/.inputrc) is read once per
        // process, AFTER the startup files, so rc `bind` commands run
        // first and inputrc overrides them. The Session
        // `initialize_readline` face (niubash#863 GAP-13) is
        // idempotent; calling it here — after the rc, before the
        // snapshot — is what makes inputrc variables and bindings
        // visible to the mirrored keymaps. Ordering stays the
        // caller's duty (the face documents it); this call site
        // keeps the rc-then-inputrc-then-snapshot order.
        self.session_mut().initialize_readline();
        // The snapshot is the tier-A bind view (niubash#863
        // GAP-3): one owned capture of the registry — entries
        // with the engine's canonical bytes, the `bind -r`
        // tombstones and the mutation generation — replacing
        // the gated Tier C reads and the niu-owned mirror
        // conversion that used to run here (PLAN row 11, M-3).
        let view = self.session().bind_view();
        let removals = view.removals;
        self.engine_bindings = view.entries;
        self.engine_bind_generation = view.generation;
        // niubash#775: the same engine bindings are the host keymap half of
        // the in-process readline ABI.  Mirroring them into the exported
        // `emacs_standard_keymap` / vi keymaps is what lets a loadable
        // builtin's `rl_function_of_keyseq` see a host `bind` / `bind -x` /
        // macro (and a `bind -r`, through the engine's tombstones).
        crate::readline_live::sync_host_keymap(&self.engine_bindings, &removals);
    }

    /// Route one macro a plugin bound with `rl_macro_bind` into the engine's
    /// readline registry (the host macro/chord data plane).  The next editor
    /// build installs it through the ordinary engine `bind` path and the
    /// host mirror copies it back into the ABI keymap.
    pub fn register_macro_binding(&mut self, keyseq: &str, text: &str, keymap: &str) -> bool {
        if keyseq.is_empty() {
            return false;
        }
        // niubash#863 GAP-13: the registration rides the Session
        // face — the engine constructs the entry itself, so the host
        // never names the engine's internal registry types on this
        // path. The entry lands in the same registry the `bind`
        // builtin writes, so the next snapshot mirrors it into the
        // editor keymap.
        self.session_mut().register_binding(
            keyseq,
            BindKindView::Macro {
                text: text.to_string(),
            },
            Some(keymap),
        );
        true
    }

    /// Whether the engine's bind registry has moved since the
    /// last snapshot (the REPL's between-prompts staleness
    /// probe, read off the bind view's generation).
    pub fn engine_bindings_stale(&self) -> bool {
        self.session().bind_view().generation != self.engine_bind_generation
    }

    /// Run an engine `bind -x` command for a keypress and produce the
    /// editor outcome (niubash#185).
    ///
    /// The engine implements GNU's protocol (bashline.c:4593
    /// bash_execute_unix_command): the command runs with
    /// READLINE_LINE/READLINE_POINT/READLINE_MARK set (read back and
    /// unbound afterwards); a changed READLINE_LINE replaces the buffer
    /// (maybe_make_readline_line, bashline.c:2808) and READLINE_POINT —
    /// a CHARACTER offset, possibly the pre-change one when the command
    /// did not set it — lands the cursor, clamped to the buffer.
    ///
    /// `cursor_byte` is the reedline insertion point (byte offset) in
    /// `buffer`; read-back offsets convert back to byte offsets. A
    /// `bind -x` keypress never submits the line (GNU returns to
    /// editing), so `accept` is always false.
    pub fn run_bind_x_command(
        &mut self,
        index: usize,
        buffer: &str,
        cursor_byte: usize,
    ) -> WidgetOutcome {
        // The engine snapshot is the one resolution list: rc `bind` and
        // inputrc rules both live in it, at the indices the editor build
        // baked into the triggers.
        let entry = self.engine_bindings.get(index);
        let Some(entry) = entry else {
            return WidgetOutcome::default();
        };
        let BindKindView::Execute { command } = &entry.kind else {
            return WidgetOutcome::default();
        };
        let command = command.clone();
        // GNU reports READLINE_POINT as a CHARACTER offset (bashline.c:4540
        // readline_get_char_offset). Clamp to the buffer end and walk back to
        // a UTF-8 boundary; `char_indices().max()` has no entry at len(), so
        // the old form reported len-1 at end-of-line and moved the editor
        // cursor back one column after every bind -x command.
        let mut safe_cursor = cursor_byte.min(buffer.len());
        while safe_cursor > 0 && !buffer.is_char_boundary(safe_cursor) {
            safe_cursor -= 1;
        }
        let old_point = buffer[..safe_cursor].chars().count();
        // The READLINE_* protocol runs through the contract
        // (`Session::run_bind_x_command`, the rubash#4249 Phase-1 face the
        // niubash#1121 seam row retired behind).
        let outcome = self
            .session_mut()
            .run_bind_x_command(&command, buffer, old_point, old_point);

        // niubash#977: the engine's untrapped-SIGINT verdict travels
        // with the outcome even when the widget left no line behind
        // (an interrupted widget never sets READLINE_LINE) — take it
        // before the early return below.
        let interrupted = outcome.interrupted;

        // Read-back semantics (bashline.c:4692-4703).
        let (buffer_out, base) = match outcome.line {
            Some(new_line) if new_line != buffer => (Some(new_line), None),
            _ => (None, Some(buffer)),
        };
        let base_str = buffer_out.as_deref().unwrap_or_else(|| base.unwrap());
        // GNU applies READLINE_POINT even when READLINE_LINE was unset
        // (maybe_make_readline_line(0) is a no-op, then bashline.c:4695 runs).
        let cursor = outcome.point.map(|point_chars| {
            let clamped = point_chars.min(base_str.chars().count());
            crate::repl::char_offset_to_byte(base_str, clamped)
        });
        WidgetOutcome {
            buffer: buffer_out,
            cursor,
            accept: false,
            interrupted,
        }
    }

    /// True when the named widget function exists in the shell engine.
    /// GAP-4b (niubash#863): the `&self` Session face — the tier-C
    /// `executor().has_function(name)` read this replaces is retired.
    pub fn widget_function_available(&self, name: &str) -> bool {
        self.session().has_function(name)
    }

    /// Re-read the keybinding files — the host face of GNU
    /// `re-read-init-file` (lib/readline/bind.c:1025
    /// `rl_re_read_init_file` re-reads `$INPUTRC` / `~/.inputrc`).
    /// GNU's inputrc leg runs first through the engine's `bind -f`;
    /// niu then re-runs the startup rc's top-level `bind` lines because
    /// its bindings also live in `~/.niubashrc` (niubash#765). The
    /// lines run against the live engine, so edited bindings land in
    /// the bind registry; the REPL's between-prompts staleness rebuild
    /// re-mirrors them into the editor before the next prompt. The rest
    /// of the rc (aliases, exports, arbitrary commands) is startup
    /// state, not keybinding state, and does not re-run. Returns how
    /// many rc bind lines ran (the inputrc leg is reported by `bind`).
    pub fn reread_init_file_bindings(&mut self) -> usize {
        // GNU rl_re_read_init_file re-reads the inputrc first
        // (bind.c:1025 -> rl_read_init_file(NULL)); that is $INPUTRC,
        // else ~/.inputrc. Niu also re-runs the startup rc's top-level
        // `bind` lines because its bindings live there. The inputrc
        // leg goes through the engine's own `bind -f`, so its parser
        // and diagnostics stay the single source of truth.
        let inputrc = self
            .session_mut()
            .variables()
            .resolved_value("INPUTRC")
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| self.home_dir.join(".inputrc"));
        if inputrc.is_file() {
            let quoted = format!("'{}'", inputrc.display().to_string().replace('\'', "'\\''"));
            let _ = self.execute_line(&format!("bind -f {quoted}"));
        }

        let Some(path) = self.startup_rc_path() else {
            return 0;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return 0;
        };
        let mut applied = 0;
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            if trimmed.split_whitespace().next() != Some("bind") {
                continue;
            }
            if self.execute_line(trimmed).is_ok() {
                applied += 1;
            }
        }
        applied
    }

    /// Expand a line the way GNU `shell-expand-line` does
    /// (bashline.c:2982 `shell_expand_line`), for the REPL's
    /// host-command face (niubash#767): history expansion first
    /// (bashline.c:2989, skipped when the session has histexpand
    /// off), then alias expansion (bashline.c:3003-3011), then
    /// `expand_word` + `string_list` against live session state:
    /// unquoted expansions field-split on IFS and the fields rejoin
    /// with single spaces (rubash `Session::expand_shell_words`).
    /// Filename globbing is NOT part of the pipeline — GNU's
    /// `expand_word`/`expand_string` comment reserves globbing for
    /// command expansion (subst.c). `history_entries` are the
    /// interactive history (oldest first) from the editor — the
    /// engine's own list machinery is off on the REPL path.
    /// Returns `None` when history expansion errors, where GNU
    /// fails the command and keeps the line (bashline.c:3058).
    ///
    /// One GNU step has no host entry yet and is a documented gap,
    /// not a silent one: the `$"..."` locale translation
    /// (expand_string_dollar_quote) is skipped. The explicit-argument
    /// form (which would suppress command/process substitution) is
    /// unreachable here: prefix arguments do not travel through the
    /// host-command channel.
    pub fn shell_expand_line(&mut self, line: &str, history_entries: &[String]) -> Option<String> {
        let mut text = line.to_string();
        if self
            .session_mut()
            .options()
            .get("histexpand")
            .unwrap_or(true)
        {
            let histchars = self.session_mut().variables().resolved_value("histchars");
            let posix = self
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_POSIX_MODE")
                .is_some_and(|value| value == "1");
            text = crate::readline_commands::history_expand_line(
                &text,
                history_entries,
                histchars.as_deref(),
                posix,
            )?;
        }
        let aliases = self.session().aliases();
        text = crate::readline_commands::expand_alias_positions(&text, &aliases);
        // GNU expand_word field-splits unquoted expansions and
        // string_list rejoins with one space; globbing is not part of
        // word/string expansion. The engine owns both halves (rubash
        // Session::expand_shell_words).
        Some(self.session().expand_shell_words(&text))
    }

    /// GNU bash `history-expand-line` (bashline.c:2902): run only the
    /// history-expansion stage of [`Self::shell_expand_line`]
    /// (`pre_process_line`, bashhist.c:562) and leave aliases and
    /// words untouched. The `histexpand` shell option gates it, as it
    /// gates `pre_process_line`; an expansion error returns `None`
    /// and the line stays as it was.
    pub fn history_expand_line(
        &mut self,
        line: &str,
        history_entries: &[String],
    ) -> Option<String> {
        if !self
            .session_mut()
            .options()
            .get("histexpand")
            .unwrap_or(true)
        {
            return Some(line.to_string());
        }
        let histchars = self.session_mut().variables().resolved_value("histchars");
        let posix = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_POSIX_MODE")
            .is_some_and(|value| value == "1");
        crate::readline_commands::history_expand_line(
            line,
            history_entries,
            histchars.as_deref(),
            posix,
        )
    }

    /// Load user completion declarations from the `NIU_COMPDEFS` variable
    /// declared in the startup rc. Each line is `command:function`, or —
    /// since issue #306 — a path to an existing directory holding
    /// completion-definition files: `<cmd>.toml` (the same schema as the
    /// embedded applet definitions) and `<cmd>.bash` (statically parsed, the
    /// file body is never executed). Directory lines are resolved first so a
    /// Windows drive-letter path (`D:/defs`) is never misread as a
    /// `command:function` pair; declared directories are loaded into the
    /// completion state together with the config-layer directories.
    pub fn load_user_compdefs(&mut self) {
        let value = self
            .session_mut()
            .variables()
            .resolved_value("NIU_COMPDEFS")
            .unwrap_or_default();
        // niubash#849: snapshot for `user_declarations_stale`.
        self.user_compdefs_seen = Some(value.clone());
        let mut compdefs = Vec::new();
        let mut compdef_dirs: Vec<PathBuf> = Vec::new();
        for entry in value.lines().map(str::trim) {
            if entry.is_empty() || entry.starts_with('#') {
                continue;
            }
            let candidate = self.resolve_non_interactive_env_path(entry);
            if candidate.is_dir() {
                compdef_dirs.push(candidate);
                continue;
            }
            if let Some((command, function)) = entry.split_once(':') {
                let command = command.trim();
                let function = function.trim();
                if command.is_empty() || function.is_empty() {
                    continue;
                }
                compdefs.push((command.to_string(), function.to_string()));
            }
        }
        self.compdefs = compdefs;
        if !compdef_dirs.is_empty() {
            let mut dirs = self.config_completion_dirs.clone();
            dirs.extend(compdef_dirs);
            // niubash#833: recover from a poisoned completion_state
            // lock instead of skipping the update — one panic while
            // holding the lock must not freeze the snapshot forever.
            let mut state = self
                .completion_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.load_completion_dirs(&dirs);
        }
    }

    /// Run a shell-function widget and collect its editor outcome.
    ///
    /// The function sees the current editor state through `NIU_WIDGET_BUFFER`
    /// and `NIU_WIDGET_CURSOR`. It may write back `NIU_WIDGET_RESULT` (a
    /// replacement buffer; setting it to the empty string clears the line),
    /// `NIU_WIDGET_CURSOR_RESULT` (byte offset in the new buffer), and
    /// `NIU_WIDGET_ACCEPT=1` (submit the buffer afterwards). All widget
    /// variables are unset again before returning.
    pub fn run_widget_function(
        &mut self,
        function: &str,
        buffer: &str,
        cursor: usize,
    ) -> WidgetOutcome {
        if let Err(err) = self.session_mut().call_function_with_env(
            function,
            std::iter::empty::<String>(),
            [
                ("NIU_WIDGET_BUFFER", buffer),
                ("NIU_WIDGET_CURSOR", cursor.to_string().as_str()),
            ],
        ) {
            log::warn!("widget function '{}' failed: {}", function, err);
        }

        let result = self
            .session_mut()
            .variables()
            .resolved_value("NIU_WIDGET_RESULT");
        let accept = self
            .session_mut()
            .variables()
            .resolved_value("NIU_WIDGET_ACCEPT");
        let cursor_result = self
            .session_mut()
            .variables()
            .resolved_value("NIU_WIDGET_CURSOR_RESULT")
            .and_then(|value| value.trim().parse::<usize>().ok());

        self.session_mut().variables().unset("NIU_WIDGET_RESULT");
        self.session_mut().variables().unset("NIU_WIDGET_ACCEPT");
        self.session_mut()
            .variables()
            .unset("NIU_WIDGET_CURSOR_RESULT");

        WidgetOutcome {
            buffer: result,
            cursor: cursor_result,
            accept: accept.as_deref() == Some("1"),
            // niubash#977: the widget-function route runs through
            // `call_function_with_env`, not the bind-x driver, so no
            // discard record is consumed here and the flag stays
            // false. (Whether that route needs its own surfacing is
            // a separate question for the captain, not this PR: the
            // engine flag lives on the bind-x outcome only.)
            interrupted: false,
        }
    }

    /// Run native hooks immediately before the user's interactive command.
    pub fn run_preexec_hooks(&mut self, command: &str) {
        let command = command.trim();
        if command.is_empty() {
            return;
        }
        let hooks = std::rc::Rc::clone(&self.hooks.preexec);
        let context = [("NIU_PREEXEC_COMMAND", command.to_string())];
        self.run_hook_scripts(&hooks, &context);
        self.run_bash_ps0_preexec();
    }

    /// Run native hooks when the interactive command changed directories.
    pub fn run_chpwd_hooks_if_changed(&mut self, old_pwd: &str, new_pwd: &str) {
        if same_shell_dir(old_pwd, new_pwd) {
            return;
        }
        let hooks = std::rc::Rc::clone(&self.hooks.chpwd);
        let context = [
            ("NIU_OLDPWD", old_pwd.to_string()),
            ("NIU_PWD", new_pwd.to_string()),
        ];
        self.run_hook_scripts(&hooks, &context);
    }

    /// Run postcmd hooks after command execution.
    pub fn run_postcmd_hooks(&mut self, exit_code: i32) {
        let hooks = std::rc::Rc::clone(&self.hooks.postcmd);
        let exit_code_string = exit_code.to_string();
        let context = [("NIU_LAST_EXIT_CODE", exit_code_string)];
        self.run_hook_scripts(&hooks, &context);
    }

    /// Run zshaddhistory hooks after command is added to history.
    pub fn run_zshaddhistory_hooks(&mut self, command: &str) {
        let hooks = std::rc::Rc::clone(&self.hooks.zshaddhistory);
        let context = [("NIU_HISTORY_COMMAND", command.to_string())];
        self.run_hook_scripts(&hooks, &context);
    }

    /// Run zshexit hooks when shell exits.
    pub fn run_zshexit_hooks(&mut self) {
        let hooks = std::rc::Rc::clone(&self.hooks.zshexit);
        self.run_hook_scripts(&hooks, &[]);
    }

    /// Run greeting hooks at startup.
    pub fn run_greeting_hooks(&mut self) {
        let hooks = std::rc::Rc::clone(&self.hooks.greeting);
        self.run_hook_scripts(&hooks, &[]);
    }

    /// Run title hooks to set terminal title.
    pub fn run_title_hooks(&mut self, title: &str) {
        let hooks = std::rc::Rc::clone(&self.hooks.title);
        let context = [("NIU_TITLE", title.to_string())];
        self.run_hook_scripts(&hooks, &context);
    }

    fn print_command_not_found_hints_if_missing(&self, ast: &Ast) {
        let Some(command) = single_command_word(ast) else {
            return;
        };
        let command = decode_to_visible_text(command);
        if resolve_native_command_path(&command).is_some() {
            return;
        }

        self.print_command_not_found_hints(&command);
    }

    fn print_command_not_found_hints(&self, command: &str) {
        for line in native_command_not_found_hint_lines_with_policy(
            command,
            |candidate| resolve_native_command_path(candidate).is_some(),
            self.command_not_found_hint,
        ) {
            // Routed through the shell channel (not a bare eprintln!) so
            // the cfg(test) capture seam observes hint emission.
            shell_channel_write(ShellChannel::Stderr, format!("{line}\n").as_bytes());
        }
    }

    fn sync_alias_mirror_from_executor(&mut self) {
        self.aliases = self.session().aliases().into_iter().collect();
    }

    fn remember_interactive_command(&mut self, line: &str, code: i32) {
        let line = line.trim();
        if line.is_empty() || first_command_word(line).is_some_and(|word| word == "fuck") {
            return;
        }
        self.last_interactive_command = Some(line.to_string());
        self.last_interactive_exit_code = Some(code);
    }

    fn run_hook_scripts(&mut self, hooks: &[String], context: &[(&str, String)]) {
        if hooks.is_empty() {
            return;
        }

        for (name, value) in context {
            self.session_mut().variables().set(name, value);
        }

        for hook in hooks {
            match self.execute_script(hook) {
                Ok(0) => {}
                Ok(code) => log::warn!("native hook exited with status {}", code),
                Err(err) => log::warn!("native hook failed: {}", err),
            }
        }

        if !context.is_empty() {
            for (name, _) in context {
                self.session_mut().variables().unset(name);
            }
        }
    }

    /// niubash#574: forget the highlighter's memoized live-probe answers
    /// after a submitted line that can move command resolution without
    /// moving the probe fingerprint — `hash` (every form mutates or clears
    /// the table) and `wpm` (install/remove/update change the filesystem
    /// while PATH stays byte-identical). Per-command exit status is not
    /// visible once a compound line runs, so the memo — only a cache — is
    /// cleared unconditionally on detection; a spurious clear just means
    /// the next paint re-probes.
    fn invalidate_command_probe_after_line(&self, text: &str) {
        if self.one_shot || !line_touches_command_resolution(&tokenize(text)) {
            return;
        }
        // niubash#833: poison recovery, as in `update_completion_state`.
        let mut state = self
            .completion_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.command_probe.clear();
        // Audit item C1: the completion PATH caches share the probe's
        // blind spot — the filesystem changed while the env fingerprint
        // (PATH + PATHEXT) stayed byte-identical — so they retire on
        // the same lines.
        crate::completion::command::CommandCompleter::invalidate_command_caches();
    }

    /// niubash#685: a completed interactive command cycle can have
    /// rewritten worktree files without touching HEAD or the index —
    /// the two things the git prompt segment's fingerprint can see —
    /// so the cached segment for the (post-command) current repository
    /// is marked dirty. The next prompt pass serves the cached value
    /// and refreshes it in the background; no pass ever waits on git.
    /// Called from the same two post-line sites as the command-probe
    /// invalidation above (the interactive line and script funnels);
    /// an empty submission never reaches either site, so it costs
    /// nothing.
    fn invalidate_git_prompt_after_line(&self) {
        // niubash#842: this body used to be `#[cfg(windows)]`-only, so
        // on Unix the command-cycle mark never landed and the cached
        // segment could serve a stale clean/dirty state indefinitely.
        // The un-gating rests on a verified negative: the cache's
        // fingerprint (`git_prompt_cache::RepoFingerprint`) covers
        // ONLY the HEAD contents and the index stat — the cache core's
        // own freshness contract states a command "can rewrite
        // worktree files without touching HEAD or the index — exactly
        // what the fingerprint cannot see", which is why the cycle
        // mark exists. Worktree content mtimes are not fingerprinted
        // on any platform, so the mark must land on every platform.
        if self.one_shot {
            return;
        }
        if let Ok(cwd) = std::env::current_dir() {
            crate::git_prompt_cache::invalidate_segment_for_cwd(&cwd);
        }
    }

    /// GAP-7 (niubash#863): the host-spelled faces of one
    /// completion call, captured before the attempt opens (the
    /// GAP-4 capture's host half; its engine half — the
    /// `Session::completion_view` — is now read through the open
    /// attempt). The current directory in host form (the view's
    /// cwd is physical), the `/tmp` base through the engine
    /// resolver (GAP-5's face — deliberately NOT in the view), the
    /// resolved behavior, the host's alias names, and the compdef
    /// registry.
    pub(crate) fn completion_host_faces(&self) -> CompletionHostFaces {
        let current_dir = self
            .executor_pwd_host_path()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| {
                let state = self
                    .completion_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                fallback_recorded_dir(&state.current_dir)
            });
        CompletionHostFaces {
            current_dir,
            tmp_base: self.session().resolve_shell_path("/tmp"),
            behavior: self.completion_behavior,
            aliases: self.aliases.keys().cloned().collect(),
            compdefs: self.compdefs.clone(),
        }
    }

    /// niubash#918: when the word under the cursor is a Windows
    /// drive-letter word (`C:/...`, `C:\...`, drive-relative `C:x`),
    /// the default `COMP_WORDBREAKS` — which contains `:` (GNU
    /// bashline.c:313) — makes the engine's completion split cut
    /// the word at the drive colon, so the current word becomes the
    /// post-drive fragment and the real path completes to nothing
    /// (the engine side of this face is rubash#2846). Drive letters
    /// are a host platform shape, not a GNU one, so the host
    /// repairs the split for exactly one attempt: the colon leaves
    /// `COMP_WORDBREAKS` while the attempt runs — the governing
    /// compspec, its function and the candidate generation all stay
    /// the engine's — and the user's value is restored verbatim
    /// when the attempt ends. Any other word shape returns `None`
    /// and the session value is never touched.
    fn install_drive_wordbreak_scope(
        &mut self,
        input: &str,
        cursor_pos: usize,
    ) -> Option<DriveWordbreakScope> {
        let cursor_pos = cursor_pos.min(input.len());
        let word = self
            .session()
            .token_view(input)
            .word_at(cursor_pos)
            .map(|span| span.value.clone())?;
        let bytes = word.as_bytes();
        if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return None;
        }
        let original = self.session().variable_value("COMP_WORDBREAKS");
        // Unbound means the engine falls back to the default set
        // (bashline.c:313, bound at startup by the engine's init);
        // spell it here so the scoped value is that set minus the
        // colon, and restoration unbinds again.
        let effective = original
            .clone()
            .unwrap_or_else(|| " \t\n\"'@><=;|&(:".to_string());
        if !effective.contains(':') {
            return None;
        }
        let scoped: String = effective.chars().filter(|ch| *ch != ':').collect();
        self.session_mut()
            .variables()
            .set("COMP_WORDBREAKS", &scoped);
        Some(DriveWordbreakScope { original, scoped })
    }

    /// Restore the `COMP_WORDBREAKS` an attempt's drive scope
    /// replaced — but only when the value is still the scoped one:
    /// a completion function that deliberately rebound the variable
    /// during the attempt keeps its own binding.
    fn restore_drive_wordbreak_scope(&mut self, scope: DriveWordbreakScope) {
        let current = self.session().variable_value("COMP_WORDBREAKS");
        if current.as_deref() != Some(scope.scoped.as_str()) {
            return;
        }
        match &scope.original {
            Some(original) => {
                self.session_mut()
                    .variables()
                    .set("COMP_WORDBREAKS", original);
            }
            None => {
                self.session_mut().variables().unset("COMP_WORDBREAKS");
            }
        }
    }

    /// GAP-7 (niubash#863): drive one ordinary completion through
    /// a single completion attempt on this shell — capture the
    /// host faces, open the guard, run the completer through it,
    /// and clear the compdef result channel once the attempt has
    /// dropped (the guard exposes no post-call mutation face, so
    /// `NIU_COMP_RESULT` is unset here, before any later command
    /// can observe it; the retired host method unset it inside the
    /// call). Every driver that holds `&mut Shell` — the probe
    /// surface, the editor flavor through its handle — funnels
    /// through here, so the attempt discipline lives in one place.
    pub(crate) fn drive_completion(
        &mut self,
        completer: &mut NiubashCompleter,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<ruline::Suggestion> {
        let faces = self.completion_host_faces();
        let drive_scope = self.install_drive_wordbreak_scope(input, cursor_pos);
        let suggestions = {
            let mut attempt = self.session_mut().begin_completion_attempt();
            completer.complete_with_attempt(&mut attempt, &faces, input, cursor_pos)
        };
        if let Some(scope) = drive_scope {
            self.restore_drive_wordbreak_scope(scope);
        }
        self.session_mut().variables().unset("NIU_COMP_RESULT");
        suggestions
    }

    /// GAP-7 (niubash#863): [`Self::drive_completion`] for one
    /// context-specific completion (`complete-command` and
    /// siblings).
    pub(crate) fn drive_completion_specific(
        &mut self,
        completer: &mut NiubashCompleter,
        mode: crate::completion::SpecificCompletion,
        input: &str,
        cursor_pos: usize,
    ) -> Vec<ruline::Suggestion> {
        let faces = self.completion_host_faces();
        let drive_scope = self.install_drive_wordbreak_scope(input, cursor_pos);
        let suggestions = {
            let mut attempt = self.session_mut().begin_completion_attempt();
            completer.complete_specific_with_attempt(&mut attempt, &faces, mode, input, cursor_pos)
        };
        if let Some(scope) = drive_scope {
            self.restore_drive_wordbreak_scope(scope);
        }
        self.session_mut().variables().unset("NIU_COMP_RESULT");
        suggestions
    }

    /// Refresh the host-carried completion faces from the current
    /// shell state. GAP-4 (niubash#863): the engine snapshot this
    /// used to re-synchronize every line (variable table, function
    /// names, open fds, niubash#594 fingerprint gates) is retired —
    /// the completer captures those live through
    /// `Session::completion_view`. What remains is host-owned:
    /// the resolved behavior (niubash#840), the alias names, the
    /// `/tmp` base (niubash#627 G2), and the host-spelled current
    /// directory (the attempt-less fallback's read).
    pub fn update_completion_state(&self) {
        // One-shot shells have no REPL that reads completion state;
        // the refresh would be pure startup overhead.
        if self.one_shot {
            return;
        }
        self.sync_completion_state();
    }

    fn sync_completion_state(&self) {
        // niubash#627 G2: the /tmp backing directory, resolved by
        // the engine from the SESSION env through the Session
        // seam, so state-carrying readers follow a session
        // `TMPDIR=/x` on the very next line. (The completer itself
        // resolves it live at completion time.)
        let tmp_base = self.session().resolve_shell_path("/tmp");
        // niubash#833: a poisoned lock (a panic while a writer held
        // it) must not skip this update forever — recover the guard
        // and refresh as usual.
        let mut state = self
            .completion_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // niubash#840: re-sync the behavior on every update — a
        // small `Copy` struct, no gate needed; seeding it only at
        // construction made readers blind to later resolutions.
        state.behavior = self.completion_behavior;
        state.current_dir = self
            .executor_pwd_host_path()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| fallback_recorded_dir(&state.current_dir));
        // Alias names are the host's own map; compare against the
        // stored set directly — the niubash#594 sorted-name
        // bookkeeping retired with the snapshot.
        let alias_names: std::collections::HashSet<String> = self.aliases.keys().cloned().collect();
        if state.aliases != alias_names {
            state.aliases = alias_names;
        }
        if state.tmp_base != tmp_base {
            state.tmp_base = tmp_base;
        }
    }

    /// Return completion candidates using the same completer state as the REPL.
    ///
    /// This is primarily a deterministic probe surface for binary tests and
    /// agent diagnostics; it avoids trying to drive reedline through a TTY.
    ///
    /// niubash#831: the probe mirrors the REPL sequence exactly — the
    /// rc-declared `NIU_COMPDEFS` are (re)loaded before the completer
    /// runs, and the state sync runs even on one-shot shells. Before
    /// this, the library probe had neither: the compspec gate
    /// collapsed to `false`, the path fallback was not suppressed,
    /// and the probe returned candidates exactly where the REPL
    /// showed zero (the surface mismatch that made a probe "work"
    /// while the REPL was broken during the #828 diagnosis). The CLI
    /// verb (`niu --completion-probe`) calls this surface; the
    /// library carries the whole contract itself.
    ///
    /// GAP-7 (niubash#863): the completer runs through
    /// [`Self::drive_completion`] — one completion attempt opened
    /// from this `&mut Shell`, with candidate generation re-entering
    /// the engine through the guard (compspec gate,
    /// `complete_detailed`, compdef hooks), exactly as at a live
    /// Tab. The scoped raw-pointer bridge that used to lend this
    /// borrow to the completer is retired with the rest of the
    /// thread-local machinery.
    pub fn completion_probe(&mut self, input: &str, cursor_pos: usize) -> Vec<String> {
        self.load_user_compdefs();
        // niubash#831: the refresh runs even on one-shot shells —
        // probes are a completion surface in their own right, and
        // the host faces must not silently vanish from exactly
        // the surface agents diagnose completion through. (The
        // engine-owned candidates come from the live view the
        // attempt serves, not from this refresh.)
        self.sync_completion_state();
        let state = self.completion_state.clone();
        let mut completer = NiubashCompleter::new(state);
        let cursor_pos = cursor_pos.min(input.len());
        self.drive_completion(&mut completer, input, cursor_pos)
            .into_iter()
            .map(|suggestion| suggestion.value)
            .collect()
    }

    /// The directory this shell considers current: the engine `PWD` when it
    /// resolves to an existing host directory, else the process cwd.
    ///
    /// `execute_script` syncs the process cwd to the shell's final `PWD`
    /// before returning, and an EXIT trap's `cd` only updates `PWD`, so
    /// `PWD` is the truth for "where did this invocation end" — the value
    /// the `--cwd-state` host contract records.
    pub fn current_host_cwd(&self) -> PathBuf {
        // The finish routes never consume the session (GAP-8), so
        // the post-finish read is the live one: once the EXIT trap
        // has run, `PWD` holds the trap's final directory — the
        // value the finish guard's outcome reports as `final_cwd`,
        // which the retired parked `finish_cwd` field used to carry
        // across a consuming close.
        if self.session.is_none() {
            return std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        }
        self.executor_pwd_host_path()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    fn executor_pwd_host_path(&self) -> Option<PathBuf> {
        let pwd = self.session().variable_value("PWD")?;
        let host_path = self.session().resolve_shell_path(&pwd);
        host_path.is_dir().then_some(host_path)
    }

    /// The engine-canonical persona rendering of a host path, used everywhere
    /// the host (re)stamps the executor's `PWD`: rubash#556 (P0 #537) made the
    /// engine render `$PWD`/`pwd` in the POSIX persona form (`/c/...`)
    /// unconditionally, so a host-side stamp in native drive form would bend
    /// shell-visible PWD back into the retired style and make the form depend
    /// on which route (simple sequence vs compound line) executed last. The
    /// root mapping still applies first so isolated-root layouts keep their
    /// `/...` spelling; native drive spelling stays a spawn-boundary concern
    /// (process cwd, child argv, PATH translation).
    fn persona_pwd_from_host_path(&self, host_path: &str) -> String {
        Session::shell_pwd_display_path(&host_path_to_shell_path_with_root(
            host_path,
            self.shell_root.as_deref(),
        ))
    }

    fn sync_executor_pwd_from_process_cwd(&mut self) {
        let Ok(cwd) = std::env::current_dir() else {
            return;
        };
        let normalized_pwd = self.persona_pwd_from_host_path(&cwd.to_string_lossy());
        self.session_mut().variables().set("PWD", &normalized_pwd);
    }

    fn sync_process_path_from_executor_path(&mut self) {
        let Some(path) = self.session_mut().variables().resolved_value("PATH") else {
            return;
        };
        let process_path = process_path_from_shell_path_list(&path, self.session());
        std::env::set_var("PATH", process_path.as_ref());
        if cfg!(windows) && process_path != path {
            self.session_mut().variables().set("PATH", &process_path);
        }
    }

    fn sync_process_cwd_from_executor_pwd(&mut self) {
        let pwd = match self.session_mut().variables().resolved_value("PWD") {
            Some(p) => p.to_string(),
            None => {
                let cwd = std::env::current_dir().unwrap_or_default();
                let pwd = self.persona_pwd_from_host_path(&cwd.to_string_lossy());
                self.session_mut().variables().set("PWD", &pwd);
                return;
            }
        };
        let host_pwd = self.session().resolve_shell_path(&pwd);
        let target = host_pwd.clone();
        if !target.is_dir() {
            let cwd = std::env::current_dir().unwrap_or_default();
            let pwd = self.persona_pwd_from_host_path(&cwd.to_string_lossy());
            self.session_mut().variables().set("PWD", &pwd);
            return;
        }
        if std::env::set_current_dir(&target).is_err() {
            let cwd = std::env::current_dir().unwrap_or_default();
            let pwd = self.persona_pwd_from_host_path(&cwd.to_string_lossy());
            self.session_mut().variables().set("PWD", &pwd);
            return;
        }
        let normalized_pwd = self.persona_pwd_from_host_path(&host_pwd.to_string_lossy());
        self.session_mut().variables().set("PWD", &normalized_pwd);
        if let Some(old_pwd) = self.session_mut().variables().resolved_value("OLDPWD") {
            let normalized_old_pwd = normalize_shell_visible_path(&old_pwd);
            if normalized_old_pwd != old_pwd {
                self.session_mut()
                    .variables()
                    .set("OLDPWD", &normalized_old_pwd);
            }
        }
    }

    /// Last exit code from rubash executor.
    pub fn last_exit_code(&self) -> i32 {
        self.session().last_status()
    }

    /// niubash#863 GAP-8: the non-consuming finish's trap step, for
    /// the routes that interleave host duties inside the finish or
    /// never consume the session (REPL session end, startup-file
    /// exits). The host's zshexit hooks run first — the retained
    /// host step, before the trap exactly as the retired
    /// `finish_with_exit_trap` funnel ran them — then the engine
    /// finish guard's EXIT trap step runs with `status` as the
    /// pending status (the step also carries the pass's termsig
    /// marks, SIGHUP hangup, and end-of-stream job-notification
    /// flush). Returns the trap step's resolved status: the trap's
    /// own `exit` overrides, plain completion keeps `status`. The
    /// session is NOT consumed; the finish's remaining duties are
    /// the caller's to run through
    /// [`Shell::finish_stream_end_duties`] once its interleaved
    /// duties are done.
    pub fn finish_exit_trap(&mut self, status: i32) -> i32 {
        self.run_zshexit_hooks();
        self.session_mut().begin_finish(status).run_exit_trap()
    }

    /// niubash#863 GAP-8: the non-consuming finish's duties step —
    /// the stream-end duties (the engine session-history write,
    /// gated per route; the debugger exit note; the persistent
    /// output process-substitution close, niubash#652 / rubash#1336;
    /// the huponexit hangup) through the engine finish guard,
    /// opened with the finish's resolved status. Pass
    /// [`SessionHistoryWrite::Skip`] when the route's history store
    /// is the host provider's (the interactive routes, whose
    /// session-end write is the provider flush — the engine write
    /// would double-write, niubash#642) and
    /// [`SessionHistoryWrite::Run`] when the engine list is the
    /// route's store. Once-only inside the pass, and the trap step
    /// is not re-run: paired with [`Shell::finish_exit_trap`] this
    /// completes the finish the retired hand funnels composed.
    pub fn finish_stream_end_duties(&mut self, status: i32, history: SessionHistoryWrite) {
        let duties = FinishDuties { history };
        self.session_mut()
            .begin_finish(status)
            .run_stream_end_duties(duties);
    }

    /// niubash#652 / niubash#863 GAP-8: teardown for the one-shot
    /// and host-driven stream routes (script file, -c, the host
    /// stdin driver) through the engine finish guard's one-call
    /// pass — the same single finish implementation
    /// `script_driver::finish_shell` performs at rubash's own route
    /// tails and `Session::close` is re-based on: the EXIT trap,
    /// the session-history write (inert on these routes unless the
    /// script itself armed history, rubash#1049 parity), the
    /// end-of-stream job-notification flush (rubash#1853), the
    /// debugger exit note, and the persistent output procsub close
    /// (rubash#1336). These routes once ran only the trap, so the
    /// flush and the close never happened: a signal death reaped
    /// during the last command stayed silent, and
    /// `exec > >(cat > LOG)` lost the whole log.
    ///
    /// The guard is opened with the route's status as a value —
    /// the pending status the retired composition injected through
    /// `set_last_status` before a consuming `close` — and the
    /// session is NOT consumed, so the binary's `--cwd-state`
    /// recorder still reads the post-trap directory through
    /// [`Shell::current_host_cwd`] after this funnel returns
    /// (docs/cwd-state.md §3: the record reflects the EXIT trap's
    /// `cd`, which updates `PWD` but not the process cwd — the
    /// #668 value the guard's outcome reports as `final_cwd`, no
    /// longer parked in a field across a consuming close). The
    /// single pass also retires the retired composition's recorded
    /// ordering delta: trap, history write, and job flush now run
    /// in the pass's canonical order (captain adjudication D1),
    /// not split across two funnels. REPL exits do NOT come here:
    /// the REPL's history write is the ledger-reconciled provider
    /// flush in end_repl_session (#642/#649), which must stay
    /// after the trap.
    pub fn finish_with_engine_finish(&mut self, status: i32) -> i32 {
        self.run_zshexit_hooks();
        self.session_mut().begin_finish(status).finish_all().status
    }

    /// niubash#576: whether the most recent script run through this
    /// shell unwound via a top-level jump — GNU jump_to_top_level
    /// (EXITPROG for `exit`, ERREXIT for an errexit abort) — rather
    /// than ending on an ordinary command status.
    /// `execute_script_inner` records the jump in `script_exit_jump`
    /// when it flattens the engine's `ExitCode` unwind into a plain
    /// status (niubash#402); batch-feeding drivers (the host's stdin
    /// reader) must observe it to stop feeding, exactly as GNU's
    /// reader_loop is unwound by the jump. Take-style: each check
    /// clears the flag, like `Executor::take_exit_jump_pending`.
    pub fn take_script_exit_jump(&mut self) -> bool {
        std::mem::take(&mut self.script_exit_jump)
    }

    /// Run the session-end history write on demand (GNU exit_shell ->
    /// write_history, bashhist.c).
    ///
    /// The standard exit paths do NOT need this: the one-shot funnel's rc-0
    /// exits return from main normally (#281), so the provider's Drop flush
    /// runs, and interactive sessions unwind the same way. This exists for
    /// embedding hosts that terminate through `std::process::exit` on a
    /// path the funnel does not own — a hard exit skips Drop, so the write
    /// must be made explicitly. Best-effort exactly like every
    /// history-file write: never fails, never reaches stderr.
    pub fn flush_session_history(&self) {
        let Some(handle) = self.history_provider.as_ref() else {
            return;
        };
        if let Ok(mut provider) = handle.try_borrow_mut() {
            provider.flush_at_session_end();
        }
    }

    /// niubash#985: record one accepted interactive submission into
    /// the shared history (the provider's list) — the save-at-accept
    /// the engine's dispatch contract expects from the host reader
    /// (rubash's `pre_process_interactive_line` observes the host's
    /// add; the line-editor path gets it from reedline's accept).
    /// The `--noediting` fallback loop has no editor to perform it,
    /// so it calls this at its own accept points; without it a
    /// fallback session's lines reach neither the `history` list,
    /// nor history expansion, nor the session-end write (measured:
    /// a `--noediting` session's `history` showed only the entries
    /// loaded at startup). Recording is memory-only (niubash#773):
    /// the entry reaches the file at a write face. No provider
    /// (non-interactive entry) is a no-op.
    pub fn record_accepted_history_line(&mut self, line: &str) {
        let Some(handle) = self.history_provider.as_ref() else {
            return;
        };
        use rubash::api::HistoryProvider;
        let provider = handle.clone();
        let borrowed = provider.try_borrow_mut();
        if let Ok(mut provider) = borrowed {
            let _ = provider.append(line.to_string());
        }
    }

    /// The history ledger shared with the provider instance, if
    /// interactive entry installed one (niubash#569). The editor history
    /// instance adopts it so provider-side -c/-a/-w and the session-end
    /// write account for lines the editor records. `None` when no
    /// provider is installed (the editor then keeps its own ledger).
    pub(crate) fn history_ledger(&self) -> Option<Arc<Mutex<crate::history::SessionLedger>>> {
        self.history_provider
            .as_ref()
            .and_then(|provider| provider.try_borrow().ok())
            .map(|provider| provider.ledger())
    }

    /// The HIST* settings cell shared with the provider instance, if
    /// interactive entry installed one (niubash#646). The editor
    /// history instance adopts it, mirroring `history_ledger`.
    pub(crate) fn history_settings(&self) -> Option<Arc<Mutex<crate::history::HistorySettings>>> {
        self.history_provider
            .as_ref()
            .and_then(|provider| provider.try_borrow().ok())
            .map(|provider| provider.settings())
    }

    /// The provider instance's history state — the session's one
    /// history list (niubash#773). The editor twin is built over it so
    /// the builtin faces and line editing read and record the same
    /// in-memory list, as in GNU. `None` when no provider is
    /// installed (the editor then loads its own store).
    pub(crate) fn history_state(&self) -> Option<Arc<Mutex<crate::history::HistoryState>>> {
        self.history_provider
            .as_ref()
            .and_then(|provider| provider.try_borrow().ok())
            .map(|provider| provider.shared_state())
    }

    /// The session-end flush handle (niubash#971), if interactive entry
    /// installed a provider: the same write the session-end funnel
    /// performs, as cloned `Arc` state the Windows console-close path
    /// can run off the REPL thread (see `ctrl_c`). `None` when no
    /// provider is installed.
    pub(crate) fn session_end_flush_handle(
        &self,
    ) -> Option<Arc<crate::history::SessionEndFlushHandle>> {
        self.history_provider
            .as_ref()
            .and_then(|provider| provider.try_borrow().ok())
            .map(|provider| Arc::new(provider.session_end_flush_handle()))
    }

    /// Refresh the shared HIST* settings cell from the executor's
    /// current state (niubash#646).
    ///
    /// GNU reads each history variable at the moment of the operation
    /// it governs — HISTCONTROL/HISTIGNORE when a line is recorded
    /// (bashhist.c check_history_control/history_should_ignore),
    /// HISTSIZE when the list is stifled, HISTFILESIZE and histappend
    /// at the session-end write (maybe_save_shell_history) — so the
    /// host re-snapshots the cell at every prompt boundary (both REPL
    /// loops), at interactive entry, and once more after the EXIT trap
    /// inside `end_repl_session`, and the history objects consult the
    /// snapshot. The size variables go through the engine's own
    /// `SessionHistory::size_limit` mapping (variables.c sv_histsize:
    /// unset/empty/negative/non-numeric means no limit); histappend is
    /// read from the engine's `__RUBASH_SHOPT_STATE` carrier, the same
    /// read `resync_parse_extglob_gate` performs for extglob.
    /// HISTTIMEFORMAT's arming for the engine-driven faces is not
    /// snapshotted: it is decided by the engine, which invokes the
    /// provider's timestamped faces only while the variable exists.
    /// The arming bit IS snapshotted (niubash#734) for the two
    /// host-driven write faces the engine never invokes — the live
    /// sync and the session-end flush's write path (see
    /// `HistorySettings`).
    ///
    /// Two live-state faces ride along (niubash#660/#661): the
    /// `history` shell option is snapshotted into the same cell (the
    /// editor's record funnel drops lines while it is off), and a
    /// `HISTFILE` assignment made inside the session redirects the
    /// history stream to the new file (see `apply_history_redirect`).
    pub fn refresh_history_settings(&mut self) {
        let Some(settings) = self.history_settings() else {
            return;
        };
        // niubash#734: the HISTTIMEFORMAT arming bit. Presence is the
        // whole predicate — variables.c sv_histtimefmt arms
        // history_write_timestamps when the variable exists,
        // set-but-empty included — the same `is_some()` the engine
        // checks for the faces it drives (rubash job_builtins'
        // write_ts).
        let histtimeformat_armed = self
            .session_mut()
            .variables()
            .resolved_value("HISTTIMEFORMAT")
            .is_some();
        let histcontrol = self
            .session_mut()
            .variables()
            .resolved_value("HISTCONTROL")
            .unwrap_or_default();
        let histignore = self
            .session_mut()
            .variables()
            .resolved_value("HISTIGNORE")
            .unwrap_or_default();
        let histsize = rubash::api::history_size_limit(
            self.session_mut()
                .variables()
                .resolved_value("HISTSIZE")
                .as_deref(),
        );
        let histfilesize = rubash::api::history_size_limit(
            self.session_mut()
                .variables()
                .resolved_value("HISTFILESIZE")
                .as_deref(),
        );
        let histappend = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SHOPT_STATE")
            .is_some_and(|state| state.split('\u{1f}').any(|entry| entry == "histappend"));
        // niubash#660: the `history` shell option, read from the
        // engine's own option store (the `__RUBASH_SETOPT_` carrier
        // `refresh_edit_mode` reads for emacs/vi). An absent key counts
        // as enabled: this cell exists only on the interactive path,
        // where GNU's default is on and `enter_interactive` writes the
        // key explicitly, so absence means a construction that never
        // passed through interactive entry — fail open to recording
        // rather than silently swallow a session's lines.
        let history_enabled = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SETOPT_history")
            .as_deref()
            != Some("0");
        if let Ok(mut settings) = settings.lock() {
            settings.histcontrol = histcontrol;
            settings.histignore = histignore;
            settings.histsize = histsize;
            settings.histfilesize = histfilesize;
            settings.histappend = histappend;
            settings.history_enabled = history_enabled;
            settings.histtimeformat_armed = histtimeformat_armed;
        }
        self.apply_history_redirect();
    }

    /// niubash#661: follow a live `HISTFILE` redirect. GNU reads
    /// HISTFILE at the moment of each operation it governs, so an
    /// in-session `export HISTFILE=<new>` moves the session's history
    /// stream: the provider retargets its backing file (settling the
    /// old file first), `history_path` follows, and the REPL loop is
    /// signalled to rebuild the line editor, whose history instance
    /// still backs the old file.
    ///
    /// Deliberate non-redirects: `HISTFILE` unset or empty keeps the
    /// file of record (GNU's unset-erases-history-file face is not
    /// part of this change; the host's single-stream doctrine needs a
    /// backing file), and while the watch is unarmed (before
    /// `enter_interactive` completes) an inherited value never
    /// redirects — the path chosen at construction is the startup
    /// file of record (niubash#571, seeded per niubash#888).
    fn apply_history_redirect(&mut self) {
        if !self.history_redirect_armed {
            return;
        }
        let Some(live) = self.session_mut().variables().resolved_value("HISTFILE") else {
            return;
        };
        if live.is_empty() {
            return;
        }
        let live_path = PathBuf::from(&live);
        if live_path == self.history_path {
            return;
        }
        let Some(provider) = self.history_provider.as_ref() else {
            return;
        };
        if let Ok(mut provider) = provider.try_borrow_mut() {
            provider.retarget(live_path.clone());
        }
        // Adopt the redirect only when the provider actually moved:
        // its retarget is atomic on failure, and pointing
        // `history_path` at a file the provider does not back would
        // split the two instances onto different files.
        let adopted = provider
            .try_borrow()
            .map(|provider| provider.backing_file() == Some(live_path.clone()))
            .unwrap_or(false);
        if adopted {
            self.history_path = live_path;
            self.history_redirect_pending_editor_rebuild = true;
        }
    }

    /// niubash#661: consume the editor-rebuild signal a `HISTFILE`
    /// redirect left for the REPL loop (see `apply_history_redirect`).
    pub(crate) fn take_history_redirect(&mut self) -> bool {
        std::mem::take(&mut self.history_redirect_pending_editor_rebuild)
    }

    /// Execute an entire script (multi-line) via rubash full AST execution.
    ///
    /// Unlike `execute_line` which tokenizes/parses/executes each line
    /// independently, this method tokenizes the whole script at once.
    /// This enables heredocs, line continuations (backslash-newline),
    /// and multi-line compound commands (if/for/while across lines).
    pub fn execute_script(&mut self, script: &str) -> anyhow::Result<i32> {
        self.execute_script_with_options(script, false, 0)
    }

    /// Execute a script whose physical lines continue an input stream that
    /// started `line_offset` lines earlier. The host stdin-script reader
    /// (main.rs run_stdin_script) gathers complete batches and executes them
    /// one at a time; GNU's reader_loop keeps ONE physical line counter
    /// across the whole stream, so a diagnostic in the third gathered batch
    /// still reports `line 3`, never a per-batch `line 1`
    /// (unixwin/niubash#431).
    pub fn execute_script_at_line_offset(
        &mut self,
        script: &str,
        line_offset: usize,
    ) -> anyhow::Result<i32> {
        self.execute_script_with_options(script, false, line_offset)
    }

    fn execute_script_with_options(
        &mut self,
        script: &str,
        interactive_terminal_colors: bool,
        line_offset: usize,
    ) -> anyhow::Result<i32> {
        self.execute_script_inner(script, interactive_terminal_colors, line_offset, true)
    }

    /// The body of [`execute_script_with_options`]. `allow_grouped_readers`
    /// is false only for the startup-file `. <path>` source (niubash#402):
    /// the engine's grouped readers flatten a top-level `exit` into a plain
    /// status before the caller can observe it, so the source path forces the
    /// tokenize+parse+execute_ast route, whose `ExitCode` unwind is recorded
    /// in `script_exit_jump`.
    fn execute_script_inner(
        &mut self,
        script: &str,
        interactive_terminal_colors: bool,
        line_offset: usize,
        allow_grouped_readers: bool,
    ) -> anyhow::Result<i32> {
        // rubash#3605 class B: GNU parse.y's `line_number` increments on
        // every newline the reader consumes, so leading blank lines still
        // count for error reporting — `bash -c '\ndo echo x'` reports
        // line 2, not line 1. trim() dropped those lines without charging
        // `line_offset`, shifting every diagnostic down by the skipped
        // blanks (alias7.sub reported line 6 for a `do` on physical
        // line 7). Keep the trim but credit the removed leading newlines.
        //
        // Only the LEADING edge may be trimmed: GNU keeps trailing
        // whitespace, and a script-final `\<newline>` is a line
        // continuation that joins with end-of-input (parse.y:2842
        // shell_getc — the `\<newline>` pair is elided and the read
        // continues past the physical line end; parse.y:2739-2743 keeps
        // only a backslash sitting at bare EOF), so `echo AAA\`+`\n`
        // prints `AAA` while the unterminated `echo AAA\` keeps the
        // backslash and prints `AAA\`. trim() erased the final newline
        // and turned the first form into the second (run-parser
        // parser1.sub).
        let (script, line_offset) = if interactive_terminal_colors {
            (script, line_offset)
        } else {
            let head = script.len() - script.trim_start().len();
            let head_newlines = script[..head].bytes().filter(|byte| *byte == b'\n').count();
            (script.trim_start(), line_offset + head_newlines)
        };
        if script.is_empty() {
            return Ok(0);
        }

        // P2: keep the engine's history data plane active for scripts so
        // `set -H`/`set -o history`, fc, and the history builtin behave as
        // under rubash/GNU. The interactive path still disables it in
        // enter_interactive() (reedline owns REPL history).
        //
        // Scripts that turn history expansion or aliases on must run through
        // the engine's GNU line-group reader (script_driver
        // run_script_with_history: per-group `!!`/`!str` expansion and
        // recording), the same routing as rubash's main.rs — tokenize+parse
        // +execute_ast would lose pre_process_line semantics entirely.
        let script = normalize_native_windows_path_literals(script);
        // unixwin/niubash#160: GNU parses every command string and script
        // through the read-parse-execute loop, and an unterminated quote /
        // backtick / `${` / `$(` / heredoc delimiter is a READ-TIME EOF
        // diagnostic (parse.y:5419-5437 read_token_word -> yyerror
        // "unexpected EOF while looking for matching X", exit status 2,
        // error.c:324) — `bash -c 'echo "x'` prints the diagnostic and
        // exits 2 without running anything. The tokenize+parse fast path
        // below folds an unclosed quote into the word and executed
        // `echo "x` as `echo x` with rc=0, silently. Fast-path admission
        // is inverted to a whitelist (AGENTS no-whack-a-mole move 2): only
        // provably-closed input keeps the local route; read-time EOF
        // shapes fall through to the engine's real driver. The gate below
        // is the engine's own run_source_impl gate, verbatim (script_
        // driver.rs:2017-2076): the heredoc-delimiter arm runs first and
        // unconditionally; the generic unclosed arm excludes `<<`-bearing
        // text (heredoc bodies are literal data, and a closed delimiter
        // after `<< "q` … is judged by arm 1 only). Both predicates are
        // owned by the engine, published through the contract's syntax
        // module (`rubash::api::syntax`, rubash#4249 Phase 1 — the
        // niubash#1121 seam row retired behind), so this adds no second
        // scanner — a false positive merely runs the engine's normal
        // driver. Interactive input keeps the REPL
        // continuation route — GNU interactive shells prompt PS2 instead
        // of failing the read (the engine gate mirrors this with
        // `!interactive`).
        let parse_posix = self
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_POSIX_MODE")
            .as_deref()
            == Some("1");
        if allow_grouped_readers
            && !self.interactive
            && (rubash::api::syntax::heredoc_delimiter_unclosed(&script)
                || (rubash::api::syntax::has_unclosed_input_syntax(&script, parse_posix)
                    && !script.contains("<<")))
        {
            // niubash#653: pass the batch's real line_offset through —
            // this arm used to hardcode 0, so a host stdin batch whose
            // unclosed quote sat on physical line 3 reported line 1
            // (the tracked history arm below passes it correctly).
            //
            // 1.5.0 migration, completed by GAP-2 (rubash#2800):
            // this arm now follows the tracked arm into Session::run;
            // the contract's line route is this same driver, so the
            // rendered diagnostics and the status are the driver's
            // own. The stop facts the earlier migration note was
            // protecting — the run's parse error and its raw exit
            // jump — no longer live only in the executor's pendings:
            // run() drains them into the outcome's classification,
            // and the run's parse diagnostics ride along as values
            // on `outcome.diagnostics` (the GAP-2 surface the note
            // was gated on). The two stop facts are folded into the
            // host jump record the batch feeder takes first, the
            // same fold the tracked arm makes with its unwind
            // verdict: on the line route every non-discard unwind
            // arms the raw pending (the errexit break included), so
            // `exit_jump_raw || parse_error` is this arm's whole
            // feeder stop set — a stream still stops after a
            // mid-stream syntax error, and an ordinary nonzero
            // status still reads past.
            let mut options = RunOptions::default();
            options.line_offset = line_offset;
            let outcome = self
                .session_mut()
                .run(&script, &options)
                .map_err(|error| anyhow::anyhow!("session run failed: {error:?}"))?;
            if outcome.classification.exit_jump_raw || outcome.classification.parse_error {
                self.script_exit_jump = true;
            }
            self.sync_process_cwd_from_executor_pwd();
            self.sync_process_path_from_executor_path();
            self.sync_alias_mirror_from_executor();
            return Ok(outcome.status);
        }
        if allow_grouped_readers
            && !self.interactive
            && (rubash::api::syntax::script_uses_history(&script)
                || rubash::api::syntax::script_uses_aliases(
                    &script,
                    // rubash#414: parse-time alias state established before
                    // the reader starts (CLI -O expand_aliases / posix mode)
                    // must route through the line-group driver; the session's
                    // own live flag, read through the options view, is the
                    // truth source (same argument rubash main.rs passes at
                    // its script site).
                    self.session_mut().options().get("expand_aliases") == Some(true),
                ))
        {
            // niubash#576: take the TRACKED grouped run and record an
            // unwind in `script_exit_jump`, like the ExitCode arm below
            // does for the tokenize+execute route. The untracked run
            // drops the classification (the grouped driver takes the
            // executor's exit-jump flag itself), so a batch feeder saw
            // only a plain nonzero status for e.g. an alias that expands
            // to `exit 3` and kept feeding the stream — GNU's
            // jump_to_top_level unwinds reader_loop for good. The
            // tracked entry is the engine's host-facing one (the REPL
            // reader route uses it for the same reason); it also keeps
            // a host-owned history provider authoritative instead of
            // installing a scratch session over it (niubash#508).
            //
            // 1.5.0 migration, completed by GAP-1 (rubash#2795):
            // this arm runs through the Session contract's run(),
            // whose tracked route is this same driver. The contract's
            // classification decomposes the run's stop into the
            // adjudicated unwind — a real exit (`RunUnwind::ExitJump`)
            // apart from the errexit break (`RunUnwind::ErrexitBreak`)
            // that the pre-GAP-1 Flow fold hid in `Flow::Completed` —
            // so the jump is recorded on the classification's verdict
            // alone: `unwind.is_some()`, either kind, with the run's
            // own status. The batch feeder's stop rule consumes that
            // record; it no longer re-derives the errexit stop from
            // status + SHELLOPTS host-side (see run_stdin_script in
            // main.rs). Admission above stays the host's (#414
            // live-flag form); the contract's internal alias liveness
            // additionally requires a non-empty alias table, so an
            // alias-shaped script with an empty table takes the
            // contract's line-offset route inside run() — the
            // classification populates the same unwind verdict on
            // that route, so the routes agree on the record.
            //
            // niubash#950: the fold also takes the classification's
            // parse-error bit. A syntax error produces no unwind
            // verdict, and run() has already drained the executor
            // pendings, so without this term nothing records the
            // stop and the batch feeder reads past a mid-stream
            // syntax error, exiting 0 where GNU stops with 2. The
            // unclosed/stray arms fold the same parse-error term
            // (theirs beside `exit_jump_raw`; this arm's verdict
            // vocabulary is the unwind pair, so the term joins it).
            let mut options = RunOptions::default();
            options.line_offset = line_offset;
            let outcome = self
                .session_mut()
                .run(&script, &options)
                .map_err(|error| anyhow::anyhow!("session run failed: {error:?}"))?;
            if outcome.classification.unwind.is_some() || outcome.classification.parse_error {
                self.script_exit_jump = true;
                self.note_session_exit_jump(outcome.status);
            }
            self.sync_process_cwd_from_executor_pwd();
            self.sync_process_path_from_executor_path();
            self.sync_alias_mirror_from_executor();
            return Ok(outcome.status);
        }
        let mut tokens = tokenize(&script);
        // niubash#513: tokenize's shopt simulation leaves the parse-time
        // extglob gate at the script's final state; restore the entry
        // state before parsing (and before the parse-error fallback
        // driver re-parses group by group). See resync_parse_extglob_gate.
        self.resync_parse_extglob_gate();
        if tokens.is_empty() {
            return Ok(0);
        }
        // rubash#365: the interactive leg (REPL multi-line paste, and any
        // interactive multi-command batch) needs GNU's read-time alias
        // semantics for the same reasons as the line route above; the
        // non-interactive legs above already use this driver for
        // alias/history-bearing scripts.
        if allow_grouped_readers {
            if let Some(code) = self.execute_interactive_reader_batch(&script, &tokens, line_offset)
            {
                return Ok(code);
            }
        }
        for token in &mut tokens {
            token.position += line_offset;
            token.column += line_offset;
            token.logical_line += line_offset;
        }
        rewrite_winuxcmd_command_shims(&mut tokens, interactive_terminal_colors);

        // unixwin/niubash#431: the engine's readers parse with the stray-close
        // guard armed (script_driver run_source_impl arms
        // ParseLoopOptions::stray_close_is_error — GNU parse.y rejects a `)'
        // or case terminator reaching command position with `syntax error near
        // unexpected token'); the default parse() keeps the pre-guard
        // leniency, silently dropping the stray token and running the rest of
        // the input. That leniency is how every host route that lands here
        // (`-c`, `--encoded-command`, script file, piped/redirected stdin —
        // anything but the engine's own stdin driver behind `-s`) executed
        // `niu -c '(printf a; printf b);)'` with rc 0 where GNU bash 5.3.0
        // exits 2 without running anything (WSL oracle, all four forms). Arm
        // the same guard for the non-interactive fast path, threading the
        // source text so the offending line echoes verbatim (GNU parse.y
        // y.error; token reconstruction cannot recover the original spacing —
        // the default path printed `` `echo a ;;' `` for input `echo a;;`).
        // Interactive keeps the default parse: its reader-batch route above
        // already hands semicolon/paren-bearing input to the engine, and its
        // diagnostics take the interactive shape. When the armed parse trips,
        // skip the host execution entirely and hand the input to the Session
        // contract's run — its routes reproduce GNU's read-parse-execute
        // split byte-for-byte (a `;`+newline-terminated list before the stray
        // token still runs, then the diagnostic aborts with status 2), which
        // a whole-string parse-then-execute cannot. Same admission shape as
        // the unclosed-quote fall-through above: a false positive merely runs
        // the engine's normal driver.
        let mut ast = if self.interactive {
            parse(&tokens)
        } else {
            let armed = rubash::parser::parse_with_options(
                &tokens,
                rubash::parser::ParseLoopOptions {
                    stray_close_is_error: true,
                    source_text: Some(script.clone().into()),
                    diagnostic_text: None,
                    source_line_offset: line_offset,
                },
            );
            if allow_grouped_readers
                && armed
                    .commands
                    .iter()
                    .any(Self::command_has_parse_error_marker)
            {
                // 1.5.1 migration, completed by the GAP remainder
                // (rubash#2860): this arm was the host's last direct
                // script_driver call — it now follows the arms above
                // into Session::run. The contract's line route is the
                // same driver this arm used to call; the grouped
                // route the contract picks for history/alias-bearing
                // input renders the same GNU line-unit behavior
                // (shape-by-shape against GNU 5.3.20 in the #2860
                // lane: earlier lines run, the offending line's own
                // commands never do, the echo is the verbatim line).
                // The stop fold is the unclosed arm's, for the same
                // reason: run() drains the executor pendings into
                // the outcome, so the batch feeder's stop facts no
                // longer surface through take_classification — the
                // raw exit jump and the parse error fold into the
                // host jump record here, and that pair is this arm's
                // whole feeder stop set. The migration's engine half
                // is rubash#2860's diagnostic-text fix: Session::run
                // hands the driver the input text, never the source
                // name, so the offending line echoes verbatim for
                // named sources too — this session's argv0 seed (the
                // script name) included.
                let mut options = RunOptions::default();
                options.line_offset = line_offset;
                let outcome = self
                    .session_mut()
                    .run(&script, &options)
                    .map_err(|error| anyhow::anyhow!("session run failed: {error:?}"))?;
                if outcome.classification.exit_jump_raw || outcome.classification.parse_error {
                    self.script_exit_jump = true;
                }
                self.sync_process_cwd_from_executor_pwd();
                self.sync_process_path_from_executor_path();
                self.sync_alias_mirror_from_executor();
                return Ok(outcome.status);
            }
            armed
        };
        normalize_bare_windows_drive_commands(&mut ast);
        normalize_cd_windows_drive_args(&mut ast);
        normalize_winuxcmd_slash_drive_args(&mut ast);
        let code = if let Some(exit) = self.easter_egg_exit(&ast.commands) {
            exit
        } else {
            // niubash#796: cd-bearing simple sequences used to bypass the
            // engine's list walker here (a per-command execute_command loop
            // that re-synced the host cwd/PATH after each command). That
            // bypass skipped the walker's per-command bookkeeping — most
            // visibly the $? overlay reset (rubash ast_exec.rs:541 clears
            // word_expansion_comsub_exit, the word-expansion-local comsub
            // status of rubash#485), so after a comsub-bearing command the
            // overlay leaked past its one-command scope and every later
            // `$?` read in the sequence returned the substitution's status
            // (`X=$(exit 5); cd /tmp; false; echo $?` printed 5). GNU has
            // no overlay: subst.c command_substitute writes the child's
            // wait status into last_command_exit_value and the NEXT
            // command's own completion overwrites it (execute_cmd.c:624
            // per-command commit). The host cwd/PATH syncs the loop made
            // per command are redundant with the tail syncs below (and
            // with execute_line_with_options'), which every arm already
            // runs — the engine stamps spawned children from its own cwd
            // field (rubash G-02), so nothing host-side observes the
            // process cwd mid-sequence. Route every sequence through the
            // engine's walker; no host-level command fast path remains.
            // The rewritten parse runs through the contract's AST face
            // (`Session::execute_ast`, rubash#4249 Phase 1), as on the
            // line route.
            match self.session_mut().execute_ast(&ast) {
                AstRunOutcome::Completed => self.session().last_status(),
                AstRunOutcome::ExitCode(code) => {
                    let classification = self.session_mut().take_classification();
                    if !classification.signal_discard {
                        // niubash#402: the script unwound with a top-level
                        // `exit` (GNU jump_to_top_level EXITPROG; the engine
                        // uses the same `ExitCode` classification for the
                        // errexit ERREXIT unwind — GNU terminates for both),
                        // so record it. The startup-file sourcer ends the
                        // invocation with this status instead of reading it
                        // as an ordinary command result.
                        self.script_exit_jump = true;
                        // niubash R1: an interactive multi-line submission
                        // that unwound the same way must end the REPL session
                        // too — `execute_interactive_script` feeds straight
                        // through here.
                        if !classification.parse_error {
                            self.session_exit_jump = Some(code);
                        }
                    }
                    code
                }
                AstRunOutcome::Cancelled => self.session().last_status(),
                AstRunOutcome::Return(code) => code,
                AstRunOutcome::ExpansionFailure(code) => code,
                AstRunOutcome::FatalFunctionError(code) => {
                    self.note_session_exit_jump(code);
                    code
                }
                AstRunOutcome::SigintUnwind => {
                    // rubash#1639 DISCARD verdict, same split as the line
                    // route (niubash#610): no diagnostic, no jump ledgers.
                    self.session_mut().set_last_status(130);
                    130
                }
                AstRunOutcome::CommandNotFound(cmd) => {
                    eprintln!("niubash: {}: command not found", cmd);
                    127
                }
                AstRunOutcome::Failed {
                    message,
                    broken_pipe,
                } => {
                    if !broken_pipe {
                        eprintln!("niubash: {}", message);
                    }
                    1
                }
                // The classification is #[non_exhaustive]: a future
                // contract variant the host does not route yet ends the
                // walk the way the engine's drivers leave it — the
                // status is the engine's own, nothing printed.
                _ => self.session().last_status(),
            }
        };

        self.sync_process_cwd_from_executor_pwd();
        self.sync_process_path_from_executor_path();
        self.sync_alias_mirror_from_executor();
        Ok(code)
    }

    /// Whether a parse-loop command node carries one of the parser's error
    /// markers (`__RUBASH_PARSE_ERROR*`). Top-level scan only: the stray-close
    /// guard and every hoisting path in rubash's parse loop push their error
    /// node at the list's top level, and that top-level delta is exactly what
    /// arming the guard adds over the default parse (compound bodies keep
    /// their own leniency — rubash's run_inline_section saves/restores the
    /// flag). Mirrors the marker set script_driver's
    /// command_tree_has_parse_error reads (rubash-internal there).
    fn command_has_parse_error_marker(command: &rubash::parser::CommandNode) -> bool {
        command
            .assignments
            .iter()
            .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
    }
}

/// The last-resort completion directory when both the engine PWD
/// and the process cwd are gone (niubash#843): the recorded
/// directory was deleted under the session, and keeping it would
/// complete against a ghost directory that no longer exists. Walk
/// to the recorded path's nearest living ancestor instead — the
/// filesystem root at worst — and say so once per process.
fn fallback_recorded_dir(recorded: &Path) -> PathBuf {
    if recorded.is_dir() {
        return recorded.to_path_buf();
    }
    let mut ancestor = recorded.parent().map(Path::to_path_buf);
    while let Some(dir) = &ancestor {
        if dir.is_dir() {
            break;
        }
        ancestor = dir.parent().map(Path::to_path_buf);
    }
    let fallback = ancestor.unwrap_or_else(|| PathBuf::from("/"));
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!(
            "niubash: recorded working directory {} no longer exists; \
             completion falls back to {}",
            recorded.display(),
            fallback.display()
        );
    }
    fallback
}

fn restore_executor_env(session: &mut Session, name: &str, value: Option<String>) {
    match value {
        Some(value) => session.variables().set(name, &value),
        // niubash#863 GAP-12: the removal arm rides the contract
        // face `Session::remove_env` (Q-C(i)) — the restore-grade
        // removal (invocation-carrier clearing, env journal,
        // typed cell left as-is). `VariablesView::unset` is the
        // unset *builtin's* leaf (readonly refusal, typed-cell
        // drop) and is NOT this arm: the side-by-side
        // differential is pinned in the GAP-12 engine consumer
        // pins.
        None => session.remove_env(name),
    }
}

fn same_shell_dir(left: &str, right: &str) -> bool {
    let left = normalize_shell_dir_for_compare(left);
    let right = normalize_shell_dir_for_compare(right);
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

fn normalize_cd_windows_drive_args(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_cd_windows_drive_command(command);
    }
}

fn normalize_cd_windows_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_cd_windows_drive_command(command);
        }
    }

    if !command
        .words
        .first()
        .is_some_and(|word| word.eq_ignore_ascii_case("cd"))
    {
        return;
    }

    for word in command.words.iter_mut().skip(1) {
        if let Some(normalized) = cd_tilde_path_to_slash_drive(word)
            .or_else(|| windows_drive_path_to_slash_drive(word))
            .or_else(|| slash_drive_path_to_windows_native(word))
        {
            *word = normalized;
        }
    }
}

fn normalize_bare_windows_drive_commands(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_bare_windows_drive_command(command);
    }
}

fn normalize_bare_windows_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_bare_windows_drive_command(command);
        }
    }

    if !is_bare_windows_drive_command_shape(command)
        || command_has_redirects(command)
        || !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return;
    }

    let Some(drive_root) = bare_windows_drive_command_root(command) else {
        return;
    };

    command.words = vec!["cd".to_string(), drive_root];
    command.word_kinds = vec![TokenKind::Word, TokenKind::Word];
    command.word_metadata = command
        .words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            rubash::parser::WordMetadata::literal(index, word.clone(), word.clone())
        })
        .collect();
}

fn is_bare_windows_drive_command_shape(command: &rubash::parser::CommandNode) -> bool {
    command.pipe.is_none()
        && !command.background
        && !command.inverted
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && !command.subshell
        && !command.subshell_end
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

fn bare_windows_drive_command_root(command: &rubash::parser::CommandNode) -> Option<String> {
    let [word] = command.words.as_slice() else {
        return None;
    };
    // The `word_quotes` half of this admission is gone: the
    // engine field was always empty (any word that would record
    // a quote is stored in its quoted form instead — the field's
    // own doc named this reader as its last consumer), so the
    // disjunct never fired. Dropping the read retires the field
    // engine-side (companion deletion in rubash).
    if command
        .word_metadata
        .first()
        .is_some_and(|metadata| metadata.raw.as_str() != word)
    {
        return None;
    }

    let bytes = word.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:/", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

fn cd_tilde_path_to_slash_drive(value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }

    let rest = if value == "~" {
        ""
    } else {
        value.strip_prefix("~/")?
    };

    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("USERPROFILE")
                .ok()
                .filter(|value| !value.is_empty())
        })?;
    let home = windows_drive_path_to_slash_drive(&home).unwrap_or_else(|| home.replace('\\', "/"));
    if rest.is_empty() {
        Some(home)
    } else {
        Some(format!("{}/{}", home.trim_end_matches('/'), rest))
    }
}

fn is_plain_simple_command(command: &rubash::parser::CommandNode) -> bool {
    command.pipe.is_none()
        && !command.background
        && command.and_or.is_none()
        && !command.inverted
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && !command.subshell
        && !command.subshell_end
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

fn command_has_redirects(command: &rubash::parser::CommandNode) -> bool {
    !command.redirects.is_empty()
        || command.redirect_in.is_some()
        || command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || command.heredoc.is_some()
        || command.heredoc_delimiter.is_some()
        || !command.heredoc_redirects.is_empty()
        || command.here_string.is_some()
}

#[cfg(test)]
fn niubash_builtin_words(command: &rubash::parser::CommandNode) -> Option<(&str, &[String])> {
    let _ = command;
    None
}

fn rewrite_winuxcmd_command_shims(tokens: &mut Vec<Token>, interactive_terminal_colors: bool) {
    if !cfg!(windows) {
        return;
    }

    let mut command_start = 0;
    while command_start < tokens.len() {
        let command_end = find_command_separator(tokens, command_start).unwrap_or(tokens.len());
        let separator = tokens.get(command_end).map(|token| &token.kind);
        let terminal_output = !matches!(separator, Some(TokenKind::Background));
        rewrite_winuxcmd_command_shims_in_command(
            tokens,
            command_start,
            command_end,
            interactive_terminal_colors && terminal_output,
        );
        if command_end == tokens.len() {
            break;
        }
        command_start = command_end + 1;
    }
}

fn find_command_separator(tokens: &[Token], start: usize) -> Option<usize> {
    tokens
        .iter()
        .enumerate()
        .skip(start)
        .find_map(|(index, token)| {
            matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Eof
            )
            .then_some(index)
        })
}

fn rewrite_winuxcmd_command_shims_in_command(
    tokens: &mut Vec<Token>,
    start: usize,
    end: usize,
    interactive_terminal_colors: bool,
) {
    let mut stage_start = start;
    while stage_start < end {
        let stage_end = find_pipeline_separator(tokens, stage_start, end).unwrap_or(end);
        let add_terminal_grep_color = interactive_terminal_colors
            && stage_end == end
            && stage_outputs_to_terminal(tokens, stage_start, stage_end);
        rewrite_winuxcmd_command_shims_in_stage(
            tokens,
            stage_start,
            stage_end,
            add_terminal_grep_color,
        );
        stage_start = stage_end + 1;
    }
}

fn find_pipeline_separator(tokens: &[Token], start: usize, end: usize) -> Option<usize> {
    tokens[start..end]
        .iter()
        .position(|token| matches!(token.kind, TokenKind::Pipe | TokenKind::PipeErr))
        .map(|offset| start + offset)
}

fn stage_outputs_to_terminal(tokens: &[Token], start: usize, end: usize) -> bool {
    !tokens[start..end]
        .iter()
        .any(|token| matches!(token.kind, TokenKind::RedirectOut | TokenKind::Append))
}

fn rewrite_winuxcmd_command_shims_in_stage(
    tokens: &mut Vec<Token>,
    start: usize,
    end: usize,
    add_terminal_grep_color: bool,
) {
    let Some(command_index) = simple_command_word_index(tokens, start, end) else {
        return;
    };

    match winuxcmd_command_shim(&tokens[command_index]) {
        Some(WinuxCmdShim::Exe { target }) => {
            tokens[command_index].value = target.to_string();
            tokens[command_index].raw = target.to_string();
        }
        None => return,
    }

    if add_terminal_grep_color
        && grep_command_name(&tokens[command_index])
        && !grep_stage_has_color_option(tokens, command_index + 1, end)
    {
        tokens.insert(
            command_index + 1,
            Token::new(
                TokenKind::Word,
                "--color=always",
                tokens[command_index].position,
            ),
        );
    }
}

/// Decode rubash transport words to user-visible text for host-side
/// consumers that read `ast.words`/`token.value` directly (native plugins,
/// process plugins, script dispatch). The executor decodes carriers at its
/// own argv boundary; host code must use the public decoder instead of
/// touching carrier bytes itself.
fn decoded_words(words: &[String]) -> Vec<String> {
    words
        .iter()
        .map(|word| decode_to_visible_text(word))
        .collect()
}

fn simple_command_word_index(tokens: &[Token], start: usize, end: usize) -> Option<usize> {
    let mut saw_command_prefix = false;
    for (offset, token) in tokens[start..end].iter().enumerate() {
        match token.kind {
            TokenKind::Assignment => continue,
            TokenKind::Word if token.value == "command" && !saw_command_prefix => {
                saw_command_prefix = true;
            }
            TokenKind::Word if token.value == "builtin" && !saw_command_prefix => return None,
            TokenKind::Word => return Some(start + offset),
            _ => {}
        }
    }
    None
}

/// True when a tokenized line runs `hash` or `wpm` at any command position
/// (niubash#574's probe-memo invalidation trigger).
fn line_touches_command_resolution(tokens: &[Token]) -> bool {
    let mut start = 0;
    while start < tokens.len() {
        let end = find_command_separator(tokens, start).unwrap_or(tokens.len());
        let mut stage_start = start;
        while stage_start < end {
            let stage_end = find_pipeline_separator(tokens, stage_start, end).unwrap_or(end);
            if let Some(index) = simple_command_word_index(tokens, stage_start, stage_end) {
                let name = decode_to_visible_text(&tokens[index].value);
                if command_resolution_mutator(&name) {
                    return true;
                }
            }
            stage_start = stage_end + 1;
        }
        if end == tokens.len() {
            break;
        }
        start = end + 1;
    }
    false
}

fn command_resolution_mutator(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".cmd"))
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name);
    matches!(stem, "hash" | "wpm")
}

enum WinuxCmdShim {
    Exe { target: &'static str },
}

fn winuxcmd_command_shim(token: &Token) -> Option<WinuxCmdShim> {
    if !matches!(token.kind, TokenKind::Word) {
        return None;
    }

    for (name, target) in WINUXCMD_EXE_SHIMS {
        if token.value.eq_ignore_ascii_case(name) && token.raw.eq_ignore_ascii_case(name) {
            return Some(WinuxCmdShim::Exe { target });
        }
    }

    if token.value.eq_ignore_ascii_case("grep.exe") && token.raw.eq_ignore_ascii_case("grep.exe") {
        return Some(WinuxCmdShim::Exe { target: "grep.exe" });
    }
    None
}

const WINUXCMD_EXE_SHIMS: &[(&str, &str)] = &[("grep", "grep.exe")];

fn grep_command_name(token: &Token) -> bool {
    token.value.eq_ignore_ascii_case("grep") || token.value.eq_ignore_ascii_case("grep.exe")
}

fn grep_stage_has_color_option(tokens: &[Token], start: usize, end: usize) -> bool {
    for token in &tokens[start..end] {
        if !matches!(
            token.kind,
            TokenKind::Word | TokenKind::Variable | TokenKind::Assignment | TokenKind::CommandSubst
        ) {
            continue;
        }
        let value = token.value.as_str();
        if value == "--" {
            break;
        }
        if value == "--color"
            || value == "--colour"
            || value.starts_with("--color=")
            || value.starts_with("--colour=")
        {
            return true;
        }
    }
    false
}

fn normalize_winuxcmd_slash_drive_args(ast: &mut Ast) {
    if !cfg!(windows) {
        return;
    }

    for command in &mut ast.commands {
        normalize_winuxcmd_slash_drive_command(command);
    }
}

fn normalize_winuxcmd_slash_drive_command(command: &mut rubash::parser::CommandNode) {
    if let Some(and_or_list) = &mut command.and_or_list {
        for command in &mut and_or_list.commands {
            normalize_winuxcmd_slash_drive_command(command);
        }
    }

    let Some(command_name) = command.words.first().cloned() else {
        return;
    };
    if !is_winuxcmd_path_command(&command_name) {
        return;
    }

    let translate = winuxcmd_path_translation_mask(&command_name, &command.words);
    for (index, word) in command.words.iter_mut().enumerate() {
        if index == 0 || !translate.get(index).copied().unwrap_or(true) {
            continue;
        }
        if let Some(normalized) = slash_drive_arg_to_windows_native(word) {
            *word = normalized;
        }
    }
}

fn is_winuxcmd_path_command(command: &str) -> bool {
    let command = command.to_ascii_lowercase();
    let command = command.strip_suffix(".exe").unwrap_or(&command);
    WINUXCMD_PATH_COMMANDS.contains(&command)
}

const WINUXCMD_PATH_COMMANDS: &[&str] = &[
    "awk",
    "b2sum",
    "base32",
    "base64",
    "basename",
    "basenc",
    "cat",
    "chcon",
    "chgrp",
    "chmod",
    "chown",
    "chroot",
    "cksum",
    "cmp",
    "col",
    "column",
    "comm",
    "cp",
    "cpio",
    "csplit",
    "cut",
    "cygpath",
    "d2u",
    "dd",
    "df",
    "diff",
    "diff3",
    "dir",
    "dirname",
    "dos2unix",
    "du",
    "expand",
    "fd",
    "file",
    "find",
    "fmt",
    "fold",
    "grep",
    "head",
    "hexdump",
    "hmac256",
    "install",
    "join",
    "jq",
    "less",
    "link",
    "ln",
    "lsof",
    "ls",
    "md5sum",
    "mkdir",
    "mkfifo",
    "mknod",
    "mktemp",
    "more",
    "mv",
    "nl",
    "od",
    "paste",
    "patch",
    "pathchk",
    "pr",
    "ptx",
    "readlink",
    "realpath",
    "rev",
    "rm",
    "rmdir",
    "sdiff",
    "sed",
    "sha1sum",
    "sha224sum",
    "sha256sum",
    "sha384sum",
    "sha512sum",
    "shred",
    "shuf",
    "sort",
    "split",
    "stat",
    "strings",
    "sum",
    "tac",
    "tail",
    "tar",
    "tee",
    "tic",
    "toe",
    "touch",
    "tree",
    "truncate",
    "tsort",
    "u2d",
    "unexpand",
    "uniq",
    "unix2dos",
    "unlink",
    "vdir",
    "wc",
    "xxd",
];

/// Per-argument mask controlling which WinuxCmd command arguments may be
/// slash-drive translated. Pattern, regex, or script operands of `grep`,
/// `sed`, `awk`, and `find` are left untouched so a `/x/`-shaped pattern is
/// not rewritten into a Windows drive path (unixwin/niubash#61).
fn winuxcmd_path_translation_mask(command_name: &str, words: &[String]) -> Vec<bool> {
    let mut mask = vec![true; words.len()];
    if let Some(first) = mask.first_mut() {
        *first = false;
    }

    let name = command_name.trim_end_matches(".exe").to_ascii_lowercase();
    match name.as_str() {
        "grep" => mask_first_positional_pattern(
            words,
            &mut mask,
            &["-e", "--regexp"],
            &["-f", "--file"],
            &[
                "-m",
                "--max-count",
                "-A",
                "--after-context",
                "-B",
                "--before-context",
                "-C",
                "--context",
                "-d",
                "--devices",
                "-D",
                "--directories",
            ],
        ),
        "sed" => mask_first_positional_pattern(
            words,
            &mut mask,
            &["-e", "--expression"],
            &["-f", "--file"],
            &[],
        ),
        "awk" => mask_first_positional_pattern(words, &mut mask, &[], &["-f", "--file"], &[]),
        "find" => mask_find_expression(words, &mut mask),
        // basename/dirname are filesystem-blind string transforms: GNU
        // dirname.c/basename.c never stat their operand, so a POSIX-shaped
        // NAME is display text, not a slash-drive path (niubash#346:
        // `dirname /a/b` must print `/a`, not the drive-form effect `A:`).
        // Mask every positional, mirroring rubash's argv_data_primary_positions.
        "basename" | "dirname" => mask_all_positionals(words, &mut mask),
        _ => {}
    }
    mask
}

/// Masks every non-switch word: for filesystem-blind string tools
/// (basename/dirname) each positional — NAME and SUFFIX alike — is data.
fn mask_all_positionals(words: &[String], mask: &mut [bool]) {
    for (index, arg) in words.iter().enumerate() {
        if index == 0 {
            continue;
        }
        if !(arg.len() > 1 && arg.starts_with('-')) {
            if let Some(slot) = mask.get_mut(index) {
                *slot = false;
            }
        }
    }
}

fn short_option_char(opts: &[&str]) -> Option<char> {
    opts.iter().find_map(|opt| {
        let bytes = opt.as_bytes();
        if bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphabetic() {
            Some(bytes[1] as char)
        } else {
            None
        }
    })
}

/// Marks the first positional operand of a pattern/script command as
/// non-translatable. `pattern_opts` consume a separate pattern value,
/// `file_opts` consume a separate file operand, and `value_opts` consume a
/// numeric or action value; any of the first two suppresses the positional
/// pattern. Attached `--opt=value` and `-oVALUE` clusters carry the value in
/// the same token and only gate the positional operand.
fn mask_first_positional_pattern(
    words: &[String],
    mask: &mut [bool],
    pattern_opts: &[&str],
    file_opts: &[&str],
    value_opts: &[&str],
) {
    let pattern_short = short_option_char(pattern_opts);
    let file_short = short_option_char(file_opts);

    let mut pattern_via_option = false;
    let mut after_dashdash = false;
    let mut first_positional: Option<usize> = None;
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if !after_dashdash && arg == "--" {
            after_dashdash = true;
            i += 1;
            continue;
        }
        let is_option = !after_dashdash && arg.starts_with('-') && arg.len() > 1;

        if is_option {
            if pattern_opts.contains(&arg) {
                pattern_via_option = true;
                if let Some(slot) = mask.get_mut(i + 1) {
                    *slot = false;
                }
                i += 2;
                continue;
            }
            if file_opts.contains(&arg) {
                pattern_via_option = true;
                i += 2;
                continue;
            }
            if value_opts.contains(&arg) {
                i += 2;
                continue;
            }
            if let Some(name) = arg
                .strip_prefix("--")
                .and_then(|rest| rest.split('=').next())
            {
                let long = format!("--{name}");
                if pattern_opts.contains(&long.as_str()) || file_opts.contains(&long.as_str()) {
                    pattern_via_option = true;
                }
            } else if let Some(cluster) = arg.strip_prefix('-') {
                if let Some(first) = cluster.chars().next() {
                    if Some(first) == pattern_short || Some(first) == file_short {
                        pattern_via_option = true;
                    }
                }
            }
        } else if first_positional.is_none() {
            first_positional = Some(i);
        }
        i += 1;
    }

    if !pattern_via_option {
        if let Some(idx) = first_positional {
            if let Some(slot) = mask.get_mut(idx) {
                *slot = false;
            }
        }
    }
}

/// Marks `find` pattern-primary values (`-name`, `-path`, `-regex`, ...) as
/// non-translatable. Leading non-option operands are starting paths and stay
/// translatable.
fn mask_find_expression(words: &[String], mask: &mut [bool]) {
    let pattern_primaries = [
        "-name",
        "-path",
        "-regex",
        "-iregex",
        "-ipath",
        "-lname",
        "-wholename",
        "-ilname",
        "-iwholename",
    ];
    let mut in_expression = false;
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if !in_expression && (arg.starts_with('-') || matches!(arg, "!" | "(" | ")")) {
            in_expression = true;
        }
        if in_expression && pattern_primaries.contains(&arg) {
            if let Some(slot) = mask.get_mut(i + 1) {
                *slot = false;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

fn slash_drive_arg_to_windows_native(value: &str) -> Option<String> {
    if let Some(path) = slash_drive_path_to_windows_native(value) {
        return Some(path);
    }

    let (prefix, path) = value.split_once('=')?;
    slash_drive_path_to_windows_native(path).map(|path| format!("{prefix}={path}"))
}

fn slash_drive_path_to_windows_native(value: &str) -> Option<String> {
    let normalized = value.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes.get(2) == Some(&b'/'))
    {
        Some(shell_path_to_host_path(&normalized).replace('\\', "/"))
    } else {
        None
    }
}

fn windows_drive_path_to_slash_drive(value: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }

    let normalized = value.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }

    let drive = (bytes[0] as char).to_ascii_lowercase();
    if bytes.len() == 2 {
        return Some(format!("/{drive}/"));
    }
    if bytes.get(2) == Some(&b'/') {
        return Some(format!("/{drive}{}", &normalized[2..]));
    }

    None
}

fn normalize_shell_dir_for_compare(value: &str) -> String {
    let normalized = normalize_shell_visible_path(value)
        .trim_end_matches(['/', '\\'])
        .replace('/', "\\");
    if normalized.is_empty() {
        value.to_string()
    } else {
        normalized
    }
}

fn normalize_native_windows_path_literals(input: &str) -> String {
    if !cfg!(windows) {
        return input.to_string();
    }

    let chars: Vec<char> = input.chars().collect();
    let mut output = String::with_capacity(input.len());
    let mut changed = false;
    let mut quote: Option<char> = None;
    let mut index = 0;

    while index < chars.len() {
        let ch = chars[index];

        if let Some(quote_char) = quote {
            output.push(ch);
            if ch == quote_char {
                quote = None;
            }
            index += 1;
            continue;
        }

        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            output.push(ch);
            index += 1;
            continue;
        }

        if is_native_windows_path_literal_start(&chars, index) {
            while index < chars.len() && !is_shell_word_boundary(chars[index]) {
                let path_ch = chars[index];
                if path_ch == '\\' {
                    // Double the separator so Rubash's lexer returns one literal
                    // backslash instead of treating it as a shell escape.
                    output.push('\\');
                    output.push('\\');
                    changed = true;
                } else {
                    output.push(path_ch);
                }
                index += 1;
            }
            continue;
        }

        output.push(ch);
        index += 1;
    }

    if changed {
        output
    } else {
        input.to_string()
    }
}

fn is_native_windows_path_literal_start(chars: &[char], index: usize) -> bool {
    index + 2 < chars.len()
        && chars[index].is_ascii_alphabetic()
        && chars[index + 1] == ':'
        && chars[index + 2] == '\\'
        && (index == 0 || is_windows_path_literal_boundary(chars[index - 1]))
}

fn is_windows_path_literal_boundary(ch: char) -> bool {
    ch.is_ascii_whitespace()
        || matches!(
            ch,
            '=' | '(' | '[' | '{' | ',' | ';' | '|' | '&' | '<' | '>'
        )
}

fn is_shell_word_boundary(ch: char) -> bool {
    ch.is_ascii_whitespace() || matches!(ch, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '\'' | '"')
}

fn first_command_word(line: &str) -> Option<String> {
    let line = normalize_native_windows_path_literals(line);
    let tokens = tokenize(&line);
    if tokens.is_empty() {
        return None;
    }
    let ast = parse(&tokens);
    if ast.commands.len() != 1 {
        return None;
    }
    ast.commands[0]
        .words
        .first()
        .map(|word| decode_to_visible_text(word))
}

fn single_command_word(ast: &Ast) -> Option<&str> {
    if ast.commands.len() != 1 {
        return None;
    }
    ast.commands[0].words.first().map(String::as_str)
}

/// Test-facing default-policy shape of the hint builder: production always
/// resolves the policy from `Shell::command_not_found_hint`.
#[cfg(test)]
fn native_command_not_found_hint_lines<F>(command: &str, command_exists: F) -> Vec<String>
where
    F: FnMut(&str) -> bool,
{
    native_command_not_found_hint_lines_with_policy(
        command,
        command_exists,
        crate::config::CommandNotFoundHint::default(),
    )
}

/// niubash#249: the unsolicited "package search hints" block is gone. The
/// recipe/wpm install hints stay (they fire only for exact, known tool
/// names — targeted advice, not a typo-triggered advertisement). The
/// search suggestion itself is opt-in (`NIU_COMMAND_NOT_FOUND_HINT=wpm`)
/// and names only niu's own wpm — never winget/scoop/choco.
#[cfg_attr(not(windows), allow(unused_mut))]
fn native_command_not_found_hint_lines_with_policy<F>(
    command: &str,
    mut command_exists: F,
    hint: crate::config::CommandNotFoundHint,
) -> Vec<String>
where
    F: FnMut(&str) -> bool,
{
    let mut lines = Vec::new();
    if !is_package_search_candidate(command) {
        return lines;
    }

    let search = shell_quote(command);

    // Application tools with a compiled-in plugin recipe: niu downloads
    // nothing (download retraction 2026-10-04), so the hint names the
    // platform's primary package-manager command directly — wpm first on
    // Windows (owner correction 2026-10-03), the native manager elsewhere.
    if let Some(recipe) = plugin_recipe_for_command(command) {
        if let Some(install) = crate::plugins::recipes::first_recommendation(recipe) {
            lines.push(format!("niubash: try '{install}' to add {command}"));
        }
    }

    // The wpm channel survives only for the bundled Unix command layer
    // (awk/jq/7z/…), and only on Windows — wpm does not exist elsewhere and
    // the string must not surface in non-Windows builds.
    #[cfg(windows)]
    if let Some(package) = wpm_package_for_command(command) {
        lines.push(format!(
            "niubash: try 'wpm install {}' to add {}",
            package, command
        ));
    }

    // niubash#249: the package search suggestion is opt-in, wpm-only, and
    // fires only for high-confidence near-misses (see
    // `is_high_confidence_package_near_miss`). Off by default — GNU bash
    // parity for the common typo.
    #[cfg(windows)]
    if hint == crate::config::CommandNotFoundHint::Wpm
        && is_high_confidence_package_near_miss(command, &mut command_exists)
    {
        lines.push("niubash: package search hints:".to_string());
        lines.push(format!("  wpm search --name {}", search));
    }
    #[cfg(not(windows))]
    // wpm does not exist on this platform, so the opt-in channel has
    // nothing to name: the policy parameter and the existence probe stay
    // intentionally unused here.
    let _ = (command_exists, hint, search);

    lines
}

/// niubash#249 trigger tightening (opt-in channel only): the typed word is
/// a high-confidence package near-miss only when dropping its final
/// character — edit distance ≤ 1 by truncation, the typo shape the issue
/// names — hits an installed command or a known package command name.
/// Arbitrary one-off typos ("win") stay hint-less even with the channel
/// enabled.
#[cfg(windows)]
fn is_high_confidence_package_near_miss<F>(command: &str, command_exists: &mut F) -> bool
where
    F: FnMut(&str) -> bool,
{
    let Some((last_char_index, _)) = command.char_indices().last() else {
        return false;
    };
    let prefix = &command[..last_char_index];
    if prefix.is_empty() {
        return false;
    }
    command_exists(prefix)
        || wpm_package_for_command(prefix).is_some()
        || plugin_recipe_for_command(prefix).is_some()
}

/// Application tools that own a compiled-in plugin executable-tool recipe:
/// their install hint names the recipe's package-manager recommendation
/// (cross-platform — wpm first on Windows, native managers elsewhere).
/// Keep in sync with `assets/plugins/recipes.json`: an entry here without a
/// recipe row would print a dead verb.
fn plugin_recipe_for_command(command: &str) -> Option<&'static str> {
    match command {
        "rg" => Some("ripgrep"),
        "fd" => Some("fd"),
        "fzf" => Some("fzf"),
        "bat" => Some("bat"),
        "eza" => Some("eza"),
        "zoxide" => Some("zoxide"),
        "dust" => Some("dust"),
        "duf" => Some("duf"),
        "erd" => Some("erdtree"),
        "direnv" => Some("direnv"),
        "starship" => Some("starship"),
        _ => None,
    }
}

/// Bundled Unix command-layer packages wpm still manages (owner ruling
/// 2026-10-03): the classic Unix toolbox that travels with the winuxcmd
/// tree — text/data filters, archive and transfer utilities. Application
/// tools are NOT here; they install through the plugin driver.
#[cfg(windows)]
fn wpm_package_for_command(command: &str) -> Option<&'static str> {
    match command {
        "awk" => Some("awk"),
        "gawk" => Some("gawk"),
        "jq" => Some("jq"),
        "yq" => Some("yq"),
        "ncat" => Some("ncat"),
        "7z" | "7zz" => Some("7zip"),
        "zstd" | "unzstd" | "zstdcat" => Some("zstd"),
        "wget" => Some("wget"),
        "aria2c" => Some("aria2"),
        "rclone" => Some("rclone"),
        "busybox" => Some("busybox"),
        _ => None,
    }
}

fn is_package_search_candidate(command: &str) -> bool {
    !command.is_empty()
        && !command.contains('/')
        && !command.contains('\\')
        && !command.contains(':')
}

/// The login name of the user running this process, for `~user`
/// env-file expansion (niubash#589): USER on Unix-likes, USERNAME on
/// Windows. `None` when neither is set — a named tilde then falls back
/// to the passwd lookup and, failing that, stays literal.
fn current_login_user() -> Option<String> {
    std::env::var("USER")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("USERNAME")
                .ok()
                .filter(|value| !value.is_empty())
        })
}

/// Home directory of a named user from the passwd database, for
/// `~user` env-file expansion (niubash#589). Platforms without a
/// passwd database (Windows) resolve only the current user, which the
/// caller handles before consulting this.
#[cfg(unix)]
fn passwd_home_dir(user: &str) -> Option<PathBuf> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let mut fields = line.split(':');
        if fields.next() == Some(user) {
            let home = fields.nth(4)?;
            if !home.is_empty() {
                return Some(PathBuf::from(home));
            }
        }
    }
    None
}

#[cfg(not(unix))]
fn passwd_home_dir(_user: &str) -> Option<PathBuf> {
    None
}

/// A plain shell variable name (`[A-Za-z_][A-Za-z0-9_]*`) — the only
/// braced form env-file expansion substitutes (niubash#589).
fn is_plain_env_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Single-pass `$VAR` / `${VAR}` substitution for env-file values
/// (niubash#589): `$` followed by anything that is not a plain name or
/// a plain braced name is copied through literally, so a value can
/// never be half-expanded into a different path than the user wrote.
fn expand_env_file_params(value: &str, lookup: impl Fn(&str) -> String) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' || i + 1 >= chars.len() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if chars[i + 1] == '{' {
            if let Some(close) = (i + 2..chars.len()).find(|&j| chars[j] == '}') {
                let name: String = chars[i + 2..close].iter().collect();
                if is_plain_env_var_name(&name) {
                    out.push_str(&lookup(&name));
                    i = close + 1;
                    continue;
                }
            }
            out.push('$');
            i += 1;
            continue;
        }
        let first = chars[i + 1];
        if first.is_ascii_alphabetic() || first == '_' {
            let mut end = i + 1;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let name: String = chars[i + 1..end].iter().collect();
            out.push_str(&lookup(&name));
            i = end;
            continue;
        }
        out.push('$');
        i += 1;
    }
    out
}

fn normalize_executor_home_env(session: &mut Session, home_dir: &Path) {
    let home = host_path_to_shell_path(&home_dir.to_string_lossy());
    let current = session
        .variables()
        .resolved_value("HOME")
        .unwrap_or_default();
    // GNU shell.c/variables.c: HOME comes from the caller's environment.
    // Normalize only when it is missing or Windows-shaped (backslashes,
    // slash-drive); an explicitly exported POSIX HOME is the caller's
    // choice and is honored verbatim (invocation.tests HOME=$TDIR).
    // niubash#546: a missing/empty HOME must not be fabricated from the
    // resolved home directory on a POSIX host — GNU leaves HOME unset
    // when the caller never provided one (`env -i niu` showed
    // HOME=/root; `cd` then silently landed there instead of failing
    // with "HOME not set"). Filling stays for Windows hosts (their
    // tools key off HOME) and when the caller did provide a home via
    // HOME/USERPROFILE in some form this normalization only reshapes.
    let caller_provided_home = ["HOME", "USERPROFILE"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    let should_update = (current.trim().is_empty() && (cfg!(windows) || caller_provided_home))
        || current.contains('\\')
        || (cfg!(windows) && is_slash_drive_path(&current));
    if should_update && !home.is_empty() {
        session.variables().set("HOME", &home);
    }
}

fn ensure_windows_profile_env(session: &mut Session, home_dir: &Path) {
    // niubash#993 §11: the COMSPEC mirror rides this seam because it is
    // the same class as the variables below — a Windows profile
    // variable the session must carry. It is deliberately NOT inside
    // the cfg!(windows) gate: on a case-sensitive unix env block a
    // `ComSpec` entry coexists with the seeded `COMSPEC`, and the
    // in-shell result is identical.
    mirror_comspec_canonical(session);
    if !cfg!(windows) {
        return;
    }

    let home = shell_path_to_host_path(&home_dir.to_string_lossy()).replace('/', "\\");
    if home.trim().is_empty() {
        return;
    }

    session.variables().set("USERPROFILE", &home);
    if let Some((drive, path)) = windows_drive_and_home_path(&home) {
        set_executor_env_if_missing_or_empty(session, "HOMEDRIVE", &drive);
        set_executor_env_if_missing_or_empty(session, "HOMEPATH", &path);
    }
    set_executor_env_if_missing_or_empty(
        session,
        "APPDATA",
        &format!("{}\\AppData\\Roaming", home.trim_end_matches('\\')),
    );
    set_executor_env_if_missing_or_empty(
        session,
        "LOCALAPPDATA",
        &format!("{}\\AppData\\Local", home.trim_end_matches('\\')),
    );
}

fn ensure_prompt_terminal_env(session: &mut Session) {
    // niubash#667: COLUMNS is a plain shell variable in GNU bash — the
    // shell maintains it for its own line discipline and prompt math,
    // and it reaches a child's environment only when the user exports
    // it. The width seed must therefore go through the non-exporting
    // write. (The shared helper below exports on purpose: its other
    // callers seed the Windows profile variables, which ARE environment
    // citizens.) Same-family check: LINES is never seeded by the host —
    // the engine's own winsize face owns it — so COLUMNS is the only
    // terminal-size variable on this path.
    if session
        .variables()
        .resolved_value("COLUMNS")
        .is_none_or(|current| current.trim().is_empty())
    {
        session.variables().set("COLUMNS", "80");
    }
}

/// niubash#1192: drop the inherited `PROMPT` variable before any
/// interactive startup file runs. `PROMPT` is cmd.exe's prompt
/// template (`$P$G` by default): cmd exports it to every child
/// process, but it has no meaning in bash — nothing in niu or rubash
/// reads it. It is nevertheless live ammunition for plugin sources:
/// upstream oh-my-bash (oh-my-bash.sh:152-153) treats a non-empty
/// `$PROMPT` as a pre-seeded prompt and runs
/// `export PS1='\['$PROMPT'\]'`, wrapping the whole value in
/// readline's non-printing markers `\[ ... \]`, so a cmd-launched
/// session whose startup sources oh-my-bash renders a completely
/// blank prompt (the literal text is declared zero-width).
/// PowerShell exports no `PROMPT`, which is why only cmd launches
/// hit it.
///
/// The shield is the variable itself, not one call site: the
/// generated loader is only the first reader — an rc file, a
/// hand-sourced plugin, or any other framework code in the session
/// reads the same inherited value (the reporter's verified repro
/// sources oh-my-bash.sh by hand under --norc, where the generated
/// loader never runs), so save/clear/restore around the loader's
/// own source would leave the class open. Dropping the value here,
/// in the interactive startup funnel beside the other
/// inherited-environment fixups, closes every reader at once.
///
/// Scope: this funnel runs only for interactive shells, and only
/// the inherited value is dropped — a `PROMPT` the user sets in
/// their rc or at the prompt is a deliberate in-session act and
/// stands, and non-interactive faces never pass through here (no
/// prompt exists there, and a script may legitimately pass the
/// variable through to its own children). Windows only: the
/// inherited value is a Windows-parent artifact (cmd.exe is the
/// exporter); on other hosts an exported `PROMPT` is a deliberate
/// act by the calling shell's user, not litter from a foreign
/// shell's prompt machinery.
fn drop_inherited_prompt_env(session: &mut Session) {
    if !cfg!(windows) {
        return;
    }
    session.variables().unset("PROMPT");
}

/// niubash#1061: When stdin is not a terminal (piped / redirected / headless
/// invocation), bundled `niu-git` (and Windows Git in general) has no
/// interactive terminal on stdin; without a credential helper or
/// `GIT_TERMINAL_PROMPT=0`, HTTPS auth falls back to reading `CONIN$` and
/// hangs indefinitely instead of failing fast.
///
/// Seed `GIT_TERMINAL_PROMPT=0` as an exported session variable only when:
/// 1. stdin is NOT a terminal (`!stdin_is_tty`),
/// 2. `GIT_TERMINAL_PROMPT` is not already set (so explicit `0` or `1` is honored), and
/// 3. `GIT_ASKPASS` is not already set and non-empty (so askpass helpers are not suppressed).
///
/// Configured `credential.helper`s (e.g. `~/.gitconfig`, `gh`, GCM) still run
/// first in git; `GIT_TERMINAL_PROMPT=0` only disables the interactive
/// terminal fallback when no helper supplies credentials.
fn ensure_git_terminal_prompt_env(session: &mut Session) {
    ensure_git_terminal_prompt_env_with_tty(session, crate::terminal::stdin_is_terminal());
}

fn ensure_git_terminal_prompt_env_with_tty(session: &mut Session, stdin_is_tty: bool) {
    if stdin_is_tty {
        return;
    }
    if session
        .variables()
        .resolved_value("GIT_TERMINAL_PROMPT")
        .is_some_and(|current| !current.trim().is_empty())
    {
        return;
    }
    if session
        .variables()
        .resolved_value("GIT_ASKPASS")
        .is_some_and(|current| !current.trim().is_empty())
    {
        return;
    }
    session.variables().set("GIT_TERMINAL_PROMPT", "0");
    session
        .variables()
        .set_exported("GIT_TERMINAL_PROMPT", true);
}

fn set_executor_env_if_missing_or_empty(session: &mut Session, name: &str, value: &str) {
    if session
        .variables()
        .resolved_value(name)
        .is_none_or(|current| current.trim().is_empty())
    {
        session.variables().set(name, value);
        session.variables().set_exported(name, true);
    }
}

fn windows_drive_and_home_path(path: &str) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

fn compatible_shell_path_from_env() -> Option<PathBuf> {
    let path = std::env::var_os(COMPATIBLE_SHELL_PATH_ENV)?;
    if path.is_empty() {
        return None;
    }
    Some(PathBuf::from(path))
}

/// The directories every shell root carries, relative to the root.
///
/// /tmp is intentionally absent: it is backed by the real Windows temp
/// directory (unixwin/niubash#94), never by the install tree. dev/shm is
/// provisioned with the tree (niubash#758): scripts use it as the POSIX
/// shared-memory scratch directory, and on the payload root it is simply a
/// real directory — the MSYS2/Cygwin arrangement, where /dev/shm is likewise
/// a plain directory in the install tree.
///
/// niubash#1144: an all-users install lives in an administrator-owned tree
/// that ordinary sessions cannot write, so the installer provisions this
/// exact list at install time (`installer/niubash.iss` `[Dirs]`, under
/// `{app}\winuxcmd`); `tests/installer_surface.rs` pins the two lists
/// together.
pub const SHELL_ROOT_SKELETON: [&str; 7] = [
    "bin",
    "usr/bin",
    "usr/local/bin",
    "etc",
    "var",
    "dev",
    "dev/shm",
];

/// The machine layer root (`<install_root>\winuxcmd`) when the selected
/// WinuxCmd tree belongs to a per-machine install; `None` otherwise
/// (niubash#1144 §2.2).
fn machine_layer_root(winuxcmd_path: Option<&Path>) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let wc_root = winuxcmd::installation_root(winuxcmd_path?);
    let app_root = wc_root.parent()?;
    if crate::install_scope::InstallScope::of(app_root)
        == crate::install_scope::InstallScope::AllUsers
    {
        Some(wc_root)
    } else {
        None
    }
}

fn prepare_shell_root(winuxcmd_path: Option<&Path>) -> anyhow::Result<Option<PathBuf>> {
    if !cfg!(windows) {
        return Ok(None);
    }

    // niubash#1144 §4.2: under a per-machine install with no explicit
    // NIU_ROOT, the shell root is the *user* layer — writable `var\` and
    // `dev\shm\` per user, closing the #1170 read-only-tree residual.
    // An explicit NIU_ROOT keeps its existing precedence in both modes.
    let explicit_root = std::env::var_os("NIU_ROOT")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(shell_path_to_host_path(&value.to_string_lossy())));
    if explicit_root.is_none() {
        if let Some(_machine) = machine_layer_root(winuxcmd_path) {
            if let Some(user_root) = crate::dual_layer::user_root() {
                crate::dual_layer::ensure_user_root(&user_root)?;
                return Ok(Some(user_root));
            }
        }
    }

    let root = explicit_root.or_else(|| winuxcmd_path.map(winuxcmd::installation_root));
    let Some(root) = root else {
        return Ok(None);
    };

    provision_shell_root_skeleton(&root)?;
    Ok(Some(root))
}

/// Create the [`SHELL_ROOT_SKELETON`] under `root`.
///
/// niubash#1144: an all-users install tree is administrator-owned, so an
/// unelevated session cannot create anything inside it. The installer
/// provisions the skeleton for exactly that reason; should a directory still
/// be missing there (a tree laid down by hand, or by an installer that
/// predates the provisioning), the session keeps the root and loses only that
/// directory's POSIX spelling — a refused write is never a reason to fail
/// every shell start. Any other failure (a file squatting on a skeleton name,
/// a vanished volume) still fails the start, as it always did.
fn provision_shell_root_skeleton(root: &Path) -> std::io::Result<()> {
    for relative in SHELL_ROOT_SKELETON {
        let dir = root.join(relative);
        // niubash#352: this runs on every shell start, and after the first
        // start the whole tree exists. `create_dir_all` answers an existing
        // directory only after a refused CreateDirectoryW plus a metadata
        // probe, so probe first and create just the missing ones: one cheap
        // probe per leaf per start.
        if !dir.is_dir() {
            tolerate_read_only_tree(&dir, std::fs::create_dir_all(&dir))?;
        }
    }
    Ok(())
}

/// The skeleton policy for one directory's creation `outcome`: a read-only
/// tree's refusal is logged and absorbed, every other error propagates.
fn tolerate_read_only_tree(dir: &Path, outcome: std::io::Result<()>) -> std::io::Result<()> {
    match outcome {
        Err(error) if is_read_only_tree_error(&error) => {
            log::debug!(
                "shell root directory {} is not writable here ({error}); \
                 continuing without it (niubash#1144)",
                dir.display()
            );
            Ok(())
        }
        other => other,
    }
}

/// The refusals a read-only install tree produces: an ACL that denies this
/// account (an administrator-owned all-users tree), or a write-protected
/// volume.
fn is_read_only_tree_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Publish the session's shell root to the process environment as
/// `NIU_ROOT`.
///
/// Bundled WinuxCmd applets own the shell-tree spellings (`/usr/bin`,
/// `/etc`, the bare `/`) and resolve them from their own process
/// environment (`WinuxCmd src/utils/native_path.cppm`, `shell_ns::root`,
/// which reads `__RUBASH_SHELL_ROOT`, then `NIU_ROOT`). The engine writes
/// the configured root only into the session's `__RUBASH_SHELL_ROOT`
/// variable (rubash 4a4e0ff9 demolished the exported `WINUXSH_ROOT`
/// bridge), so it never reaches a child; and the MSIX layout was the only
/// one that published `NIU_ROOT` (niubash#495). An installed layout
/// therefore derived the root for its own path handling, while children
/// fell back to WinuxCmd's native dialect — `ls.exe /usr/bin` resolved to
/// the drive root and failed — even though a foreign child such as `eza`
/// kept working because the engine translates its arguments. Host-side
/// readers (syntax highlighting, completion) read the same process
/// variable, so the export belongs here and not only in the session env.
fn publish_process_shell_root(root: Option<&Path>) {
    let Some(root) = root else {
        return;
    };
    if std::env::var_os("NIU_ROOT").is_some_and(|value| !value.is_empty()) {
        return;
    }
    std::env::set_var("NIU_ROOT", root);
}

/// niubash#993 §11: the value a `COMSPEC` mirror should carry.
///
/// Windows spells the command-processor variable `ComSpec` in the
/// process environment block, and the shell's variable table is
/// case-sensitive, so `$COMSPEC` — the spelling scripts and Makefiles
/// read (node-gyp, autotools `configure`, npm-era tooling) — came out
/// unset while `$ComSpec` worked. The mirror cannot go through
/// `std::env::set_var`: SetEnvironmentVariableW keys the block
/// case-insensitively and keeps the FIRST spelling, so writing
/// `COMSPEC` only updates the `ComSpec` entry's value and the
/// canonical spelling never exists (unixwin/niubash#998 audit). The
/// seed therefore bypasses the process env entirely and writes the
/// session variable directly (see `mirror_comspec_canonical`). A real
/// `COMSPEC` block entry (explicitly set by the user or a parent)
/// makes the mirror a no-op; an absent or empty `ComSpec` has nothing
/// to mirror. The check is spelling-exact over the enumerated block:
/// `std::env::var_os("COMSPEC")` is itself case-insensitive on Windows
/// and cannot distinguish the entries.
fn comspec_mirror_value() -> Option<String> {
    let mut comspec: Option<String> = None;
    let mut has_canonical = false;
    for (name, value) in std::env::vars_os() {
        let Ok(name) = name.into_string() else {
            continue;
        };
        if name == "COMSPEC" {
            has_canonical = true;
        } else if name == "ComSpec" {
            comspec = value.into_string().ok();
        }
    }
    if has_canonical {
        return None;
    }
    comspec.filter(|value| !value.is_empty())
}

/// niubash#993 §11: seed `$COMSPEC` under its canonical spelling.
///
/// The session — not the process env — carries the mirror: `$COMSPEC`
/// reads in-shell exported, the same face an env import would have
/// given it, while `$ComSpec` stays imported from the untouched block
/// under the same value. Children still receive `ComSpec` through the
/// engine's required-windows-child-environment pair. The
/// missing-or-empty gate inside `set_executor_env_if_missing_or_empty`
/// is what lets an explicit `COMSPEC` always win.
fn mirror_comspec_canonical(session: &mut Session) {
    if let Some(value) = comspec_mirror_value() {
        set_executor_env_if_missing_or_empty(session, "COMSPEC", &value);
    }
}

fn is_slash_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && (bytes.len() == 2 || bytes.get(2) == Some(&b'/'))
}

#[cfg(test)]
#[cfg(test)]
fn resolve_shell_path_argument(pwd: &str, arg: &str) -> PathBuf {
    resolve_shell_path_argument_with_env(pwd, arg, &HashMap::new())
}

#[cfg(test)]
fn resolve_shell_path_argument_with_env(
    pwd: &str,
    arg: &str,
    env: &HashMap<String, String>,
) -> PathBuf {
    if let Some(path) = resolve_current_user_tilde_path(arg) {
        return path;
    }

    let candidate = Session::resolve_shell_path_from_env(arg, env);
    let normalized = arg.replace('\\', "/");
    if candidate.is_absolute() || is_windows_drive_path(&normalized) {
        return candidate;
    }

    Session::resolve_shell_path_from_env(pwd, env).join(candidate)
}

#[cfg(test)]
fn resolve_current_user_tilde_path(arg: &str) -> Option<PathBuf> {
    let rest = if arg == "~" {
        ""
    } else {
        arg.strip_prefix("~/").or_else(|| arg.strip_prefix("~\\"))?
    };
    let home = shell_home_dir()?;
    let home = PathBuf::from(shell_path_to_host_path(home.to_string_lossy().as_ref()));
    if rest.is_empty() {
        Some(home)
    } else {
        Some(home.join(shell_path_to_host_path(rest)))
    }
}

#[cfg(test)]
fn is_windows_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn apply_alias(session: &mut Session, name: &str, value: &str) -> bool {
    if !is_alias_name(name) {
        return false;
    }

    let source = format!("alias {}={}", name, shell_quote(value));
    session
        .run(&source, &RunOptions::default())
        .is_ok_and(|outcome| outcome.status == 0)
}

fn is_alias_name(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(ch) if ch == '_' || ch.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch == '-' || ch == '!' || ch.is_ascii_alphanumeric())
}

fn resolve_native_command_path(command: &str) -> Option<PathBuf> {
    resolve_native_command_path_with_path(command, std::env::var_os("PATH")?)
}

fn resolve_native_command_path_with_path(
    command: &str,
    path: impl AsRef<std::ffi::OsStr>,
) -> Option<PathBuf> {
    let command_path = PathBuf::from(command);
    if command_path.is_file() {
        return Some(command_path);
    }

    let has_extension = PathBuf::from(command)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some();
    let extensions: &[&str] = if has_extension {
        &[""]
    } else if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };

    for dir in std::env::split_paths(path.as_ref()) {
        for ext in extensions {
            let candidate = dir.join(format!("{}{}", command, ext));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn sync_executor_path_from_process_path(session: &mut Session) {
    if let Ok(path) = std::env::var("PATH") {
        session.variables().set("PATH", &path);
    }
}

// Called for each stdin batch as well as interactive commands. PATH already
// has its resolved value. Reading the live session avoids copying, sorting
// and re-hashing every shell variable just to translate a few directories.
fn process_path_from_shell_path_list<'a>(
    value: &'a str,
    session: &Session,
) -> std::borrow::Cow<'a, str> {
    if !cfg!(windows) {
        return std::borrow::Cow::Borrowed(value);
    }

    // Rubash's shell_path_process_entries resolves exactly one physical
    // directory per entry via the same resolver as Session::resolve_shell_path.
    // Keep the host's drive-aware splitting and final native spelling.
    let entries = split_shell_path_list(value)
        .into_iter()
        .map(|entry| {
            session
                .resolve_shell_path(&entry)
                .to_string_lossy()
                .replace('/', "\\")
        })
        .collect::<Vec<_>>();
    std::borrow::Cow::Owned(entries.join(";"))
}

fn host_path_to_shell_path_with_root(value: &str, root: Option<&Path>) -> String {
    let normalized = value.replace('\\', "/");
    let Some(root) = root else {
        return host_path_to_shell_path(&normalized);
    };

    let root = root.to_string_lossy().replace('\\', "/");
    let root = root.trim_end_matches('/');
    if normalized.eq_ignore_ascii_case(root) {
        return "/".to_string();
    }
    if normalized.len() > root.len()
        && normalized.is_char_boundary(root.len())
        && normalized[..root.len()].eq_ignore_ascii_case(root)
        && normalized.as_bytes().get(root.len()) == Some(&b'/')
    {
        return format!("/{}", &normalized[root.len() + 1..]);
    }
    host_path_to_shell_path(&normalized)
}

fn host_path_to_shell_path(value: &str) -> String {
    if cfg!(windows) {
        let normalized = value.replace('\\', "/");
        let bytes = normalized.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return format!("{drive}:{}", &normalized[2..]);
        }
        return normalized;
    }
    value.to_string()
}

fn normalize_shell_visible_path(value: &str) -> String {
    if cfg!(windows) {
        shell_path_to_host_path(value).replace('\\', "/")
    } else {
        value.to_string()
    }
}

/// Process-standard stream targets for shell emission channels. PS0 is the
/// first user: it emits on [`ShellChannel::Stderr`] (GNU eval.c:164-176), so
/// redirected pipelines observe GNU's stream shape (unixwin/niubash#190).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellChannel {
    /// Reserved stdout-side half of the GNU stream-shape contract; every
    /// live shell emitter is stderr-only today (PS0, eval.c:164-176), so
    /// no constructor exists yet. The channel-capture tests assert that
    /// stderr-only shape against this two-variant enum.
    #[allow(dead_code)]
    Stdout,
    Stderr,
}

/// Payload recorded by the [`CHANNEL_CAPTURE`] test seam: `Some` while armed,
/// each entry a `(channel, bytes)` pair.
#[cfg(test)]
type ChannelCaptureBuffer = Option<Vec<(ShellChannel, Vec<u8>)>>;

#[cfg(test)]
thread_local! {
    /// Test seam for [`shell_channel_write`]: when armed with `Some`, channel
    /// writes are recorded here as (channel, payload) instead of reaching the
    /// real process handles, letting tests assert the stream separation.
    static CHANNEL_CAPTURE: std::cell::RefCell<ChannelCaptureBuffer> =
        const { std::cell::RefCell::new(None) };
}

/// Write bytes to the named process-standard stream. Under `cfg(test)` an
/// armed [`CHANNEL_CAPTURE`] records the write instead of touching the real
/// handles (the built-in test harness may own/echo those, and PS0's stream
/// choice — not the handle identity — is the behavior under regression).
fn shell_channel_write(channel: ShellChannel, bytes: &[u8]) {
    #[cfg(test)]
    if CHANNEL_CAPTURE.with(|slot| slot.borrow().is_some()) {
        CHANNEL_CAPTURE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .expect("capture armed")
                .push((channel, bytes.to_vec()));
        });
        return;
    }
    use std::io::Write as _;
    match channel {
        ShellChannel::Stdout => {
            let _ = std::io::stdout().write_all(bytes);
            let _ = std::io::stdout().flush();
        }
        ShellChannel::Stderr => {
            let _ = std::io::stderr().write_all(bytes);
            let _ = std::io::stderr().flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::PROCESS_STATE_LOCK;
    use ruline::Prompt;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    // niubash#843(b): the completion directory fallback never
    // keeps a deleted (ghost) recorded directory — it walks to the
    // nearest living ancestor; a living recorded dir is kept as-is.
    #[test]
    fn issue843_fallback_recorded_dir_walks_to_living_ancestor() {
        let temp = tempfile::tempdir().unwrap();
        let living = temp.path().join("living");
        std::fs::create_dir_all(&living).unwrap();
        assert_eq!(fallback_recorded_dir(&living), living);

        let ghost = living.join("deleted").join("deeper");
        assert_eq!(fallback_recorded_dir(&ghost), living);
    }

    #[test]
    fn host_history_provider_is_installed_only_on_interactive_entry() {
        // niubash#863 GAP-10: the install reaches the session through
        // the contract face (`Session::set_history_provider`), not
        // the tier-C seam — the history builtin below must read and
        // write the provider, and no second (engine) list may appear.
        use rubash::api::HistoryProvider;

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history");
        std::fs::write(&path, "interactive-entry\n").unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = path.clone();
        assert!(shell.history_provider.is_none());

        shell.enter_interactive();
        let provider = shell.history_provider.as_ref().unwrap().clone();
        assert_eq!(
            provider.borrow_mut().entries().unwrap(),
            ["interactive-entry"]
        );
        shell.execute_line("history -s gap10-face-probe").unwrap();
        assert!(
            provider
                .borrow_mut()
                .entries()
                .unwrap()
                .contains(&"gap10-face-probe".to_string()),
            "the session history builtin must write into the provider installed through the face"
        );
        assert!(
            shell.session_mut().history_entries().is_none(),
            "no second (engine) history list may be created while a provider is installed"
        );
        provider.borrow_mut().clear().unwrap();
        shell.enter_interactive();
        assert!(Rc::ptr_eq(
            &provider,
            shell.history_provider.as_ref().unwrap()
        ));
        assert!(provider.borrow_mut().entries().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "interactive-entry\n"
        );
    }

    #[test]
    fn interactive_histfile_defaults_to_the_host_history_backing_file() {
        // niubash#571: a GNU interactive shell always has a HISTFILE
        // default, and the bare `history -a/-w/-r/-n` forms resolve their
        // filename from it. The REPL used to unset HISTFILE, so every bare
        // form failed with `filename not specified` and bash-it-style
        // per-prompt hooks broke at the first leg.
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history");
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = path.clone();

        shell.enter_interactive();
        assert_eq!(
            shell.session_mut().variables().resolved_value("HISTFILE"),
            Some(path.to_string_lossy().into_owned()),
            "HISTFILE must name the provider's backing file, not be unset"
        );
    }

    #[test]
    fn issue888_exported_histfile_seeds_the_backing_file() {
        // niubash#888 (owner decision D6, 2026-11-04): an exported
        // HISTFILE is a legitimate startup seed. With no configured
        // path, the resolution the constructor runs names the exported
        // file as the session's backing file, the provider loads it at
        // interactive entry, and HISTFILE still names it afterwards
        // (enter_interactive's assignment is a value no-op).
        use rubash::api::HistoryProvider;

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let custom = temp.path().join("custom_hist");
        std::fs::write(&custom, "seeded-one\nseeded-two\n").unwrap();

        let seeded = resolve_history_path(
            None,
            Some(custom.to_string_lossy().into_owned()),
            temp.path(),
        );
        assert_eq!(seeded, custom);

        let mut shell = test_shell(HookConfig::default());
        shell.history_path = seeded;
        shell.enter_interactive();
        let provider = shell.history_provider.as_ref().unwrap().clone();
        assert_eq!(provider.borrow().backing_file(), Some(custom.clone()));
        assert_eq!(
            provider.borrow_mut().entries().unwrap(),
            ["seeded-one", "seeded-two"]
        );
        assert_eq!(
            shell.session_mut().variables().resolved_value("HISTFILE"),
            Some(custom.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn issue888_unset_or_empty_histfile_keeps_the_default() {
        // niubash#888: no exported value — or an empty one, which
        // names no file — leaves today's default untouched.
        let home = PathBuf::from("/home/tester");
        let default = home.join(".niubash_history");
        assert_eq!(resolve_history_path(None, None, &home), default);
        assert_eq!(
            resolve_history_path(None, Some(String::new()), &home),
            default
        );
    }

    #[test]
    fn issue888_configured_path_outranks_the_exported_histfile() {
        // niubash#888: the seed applies only when no path is
        // configured; a configured path remains the file of record.
        let home = PathBuf::from("/home/tester");
        let configured = home.join("configured_hist");
        assert_eq!(
            resolve_history_path(
                Some(configured.clone()),
                Some("/elsewhere/exported_hist".to_string()),
                &home,
            ),
            configured
        );
    }

    #[test]
    fn issue888_seeded_file_is_read_once_at_startup() {
        // niubash#888, on the standing GNU-semantics ruling
        // (niubash#773/#774): the backing file is read once at
        // startup, with session isolation afterwards. The seeded file
        // gets exactly that treatment — lines another process appends
        // mid-session do not leak into this session's list (explicit
        // `history -n`/`-r` aside).
        use rubash::api::HistoryProvider;

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let custom = temp.path().join("custom_hist");
        std::fs::write(&custom, "at-startup\n").unwrap();

        let mut shell = test_shell(HookConfig::default());
        shell.history_path = resolve_history_path(
            None,
            Some(custom.to_string_lossy().into_owned()),
            temp.path(),
        );
        shell.enter_interactive();
        let provider = shell.history_provider.as_ref().unwrap().clone();
        assert_eq!(provider.borrow_mut().entries().unwrap(), ["at-startup"]);

        // An external writer appends after startup; the session's
        // list must not change.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&custom)
            .unwrap();
        writeln!(file, "external-later").unwrap();
        drop(file);
        assert_eq!(provider.borrow_mut().entries().unwrap(), ["at-startup"]);
    }

    #[test]
    fn issue660_history_option_gates_editor_recording_live() {
        // niubash#660: GNU `set +o history` stops recording until
        // `set -o history` (bashhist.c remember_on_history; verified
        // against bash 5.3.20 — including that the `set +o history`
        // line itself is still recorded and the `set -o history` line
        // is not, because the line is saved before it executes and
        // the snapshot turns at the following prompt boundary; the
        // sequence below mirrors that order).
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history");
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = path.clone();
        shell.enter_interactive();

        // The editor twin over the shell's shared state, gated the
        // way build_line_editor gates the instance it hands reedline.
        use ruline::History as _;
        let mut editor = crate::history::LiveFileBackedHistory::with_shared_state(
            shell.history_max_size,
            shell.history_state().unwrap(),
            shell.history_ledger().unwrap(),
        );
        editor.set_history_option_gate();

        editor
            .save(ruline::HistoryItem::from_command_line("before-off"))
            .unwrap();
        shell.execute_line("set +o history").unwrap();
        shell.refresh_history_settings();
        editor
            .save(ruline::HistoryItem::from_command_line("secret-while-off"))
            .unwrap();
        shell.execute_line("set -o history").unwrap();
        shell.refresh_history_settings();
        editor
            .save(ruline::HistoryItem::from_command_line("after-on"))
            .unwrap();

        // niubash#773: recording is memory-only; the file is written
        // at the session-end flush.
        shell.flush_session_history();
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert!(persisted.contains("before-off"), "{persisted:?}");
        assert!(
            !persisted.contains("secret-while-off"),
            "line recorded despite `set +o history`: {persisted:?}"
        );
        assert!(persisted.contains("after-on"), "{persisted:?}");
    }

    #[test]
    fn issue661_in_session_histfile_assignment_redirects_the_stream() {
        // niubash#661: GNU reads HISTFILE at the moment of each
        // operation it governs; an in-session `export HISTFILE=<new>`
        // moves later saves and the session-end write to the new
        // file, and the old file gains nothing after the switch.
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("histA");
        let b = temp.path().join("histB");
        std::fs::write(&a, "seedA\n").unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = a.clone();
        shell.enter_interactive();
        assert!(!shell.take_history_redirect());

        let b_shell = b.to_string_lossy().replace('\\', "/");
        shell
            .execute_line(&format!("export HISTFILE='{b_shell}'"))
            .unwrap();
        shell.refresh_history_settings();
        assert!(
            shell.take_history_redirect(),
            "the redirect must signal the editor rebuild"
        );
        assert!(
            !shell.take_history_redirect(),
            "the signal is consumed once"
        );
        assert_eq!(shell.history_path, b);
        assert_eq!(
            std::fs::read_to_string(&b).unwrap(),
            "seedA\n",
            "the new file holds the session list at switch time"
        );
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");

        record_accepted_line(&shell, "after-redirect-marker");
        assert!(
            !std::fs::read_to_string(&b)
                .unwrap()
                .contains("after-redirect-marker"),
            "recording is memory-only (niubash#773): the save must not \
             land in the new file before a write face"
        );
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");

        shell.flush_session_history();
        assert!(std::fs::read_to_string(&b)
            .unwrap()
            .contains("after-redirect-marker"));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "seedA\n");
    }

    /// Simulate what reedline does with an accepted line in production:
    /// record it into the shared history (the provider's list) BEFORE the
    /// line executes. rubash#1248's expansion resolves against this list.
    fn record_accepted_line(shell: &Shell, line: &str) {
        use rubash::api::HistoryProvider;
        let provider = shell.history_provider.as_ref().unwrap().clone();
        provider.borrow_mut().append(line.to_string()).unwrap();
    }

    #[test]
    fn interactive_bang_bang_reexecutes_the_previous_line() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.path().join("history");
        shell.enter_interactive();

        // A non-idempotent first line makes re-execution observable.
        assert_eq!(
            shell
                .execute_interactive_line("T1248=${T1248}alpha")
                .unwrap(),
            0
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("T1248")
                .as_deref(),
            Some("alpha")
        );
        record_accepted_line(&shell, "T1248=${T1248}alpha");

        record_accepted_line(&shell, "!!");
        assert_eq!(shell.execute_interactive_line("!!").unwrap(), 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("T1248")
                .as_deref(),
            Some("alphaalpha")
        );

        // The recorded raw `!!` was rewritten to the expansion, GNU-style.
        use rubash::api::HistoryProvider;
        let provider = shell.history_provider.as_ref().unwrap().clone();
        assert_eq!(
            provider.borrow_mut().entries().unwrap(),
            ["T1248=${T1248}alpha", "T1248=${T1248}alpha"]
        );

        // Quick substitution (^a^b) re-runs the previous line edited.
        record_accepted_line(&shell, "^alpha^beta");
        assert_eq!(shell.execute_interactive_line("^alpha^beta").unwrap(), 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("T1248")
                .as_deref(),
            Some("alphaalphabeta")
        );
    }

    #[test]
    fn interactive_failed_expansion_keeps_the_previous_exit_code() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.path().join("history");
        shell.enter_interactive();

        // GNU: a failed history expansion executes nothing and leaves $?
        // exactly as it was (verified against bash 5.3.20).
        assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
        assert_eq!(
            shell
                .execute_interactive_line("!no_such_event_1248")
                .unwrap(),
            0
        );
        assert_eq!(shell.execute_interactive_line("false").unwrap(), 1);
        assert_eq!(
            shell
                .execute_interactive_line("!no_such_event_1248")
                .unwrap(),
            1
        );
    }

    #[test]
    fn interactive_set_plus_h_turns_expansion_off() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.path().join("history");
        shell.enter_interactive();

        assert_eq!(shell.execute_interactive_line("T1248=alpha").unwrap(), 0);
        record_accepted_line(&shell, "T1248=alpha");
        assert_eq!(shell.execute_interactive_line("set +H").unwrap(), 0);
        record_accepted_line(&shell, "!!");
        // With histexpand off, `!!` reaches the tokenizer literally and is
        // just an unknown command - the user's later `set +H` must win over
        // the default enter_interactive asserted.
        assert_eq!(shell.execute_interactive_line("!!").unwrap(), 127);
    }

    #[test]
    fn noninteractive_lines_never_expand_history() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell = test_shell(HookConfig::default());
        // No enter_interactive: script / -c lines keep the literal text.
        assert_eq!(shell.execute_line("!!").unwrap(), 127);
    }

    #[test]
    fn refresh_edit_mode_rc_vi_switches_at_startup() {
        // The standard bashrc line: `set -o vi` before the first prompt.
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
        assert_eq!(shell.editor_mode, EditorMode::Vi);
        // The normalization makes the flags exclusive, GNU-style: exactly
        // one of emacs/vi reads on.
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_SETOPT_vi")
                .as_deref(),
            Some("1")
        );
        assert_ne!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_SETOPT_emacs")
                .as_deref(),
            Some("1")
        );
    }

    #[test]
    fn refresh_edit_mode_defaults_keep_configured_mode_quiet() {
        let mut shell = test_shell(HookConfig::default());
        // No engine flags at all: the configured default (emacs) stands and
        // no editor rebuild is signaled.
        assert_eq!(shell.refresh_edit_mode(), None);
        assert_eq!(shell.editor_mode, EditorMode::Emacs);
        // An explicit `set -o emacs` is also not a change.
        shell.session_mut().options().set("emacs", true);
        assert_eq!(shell.refresh_edit_mode(), None);
    }

    #[test]
    fn refresh_edit_mode_live_flip_cycle_vi_emacs_vi() {
        // The mission journey: `set -o vi` mid-session, `set -o emacs`
        // returns, `set -o vi` again — the last writer must win every time
        // (GNU set.def:424 set_edit_mode rebinds editing-mode live through
        // readline bind.c:2092 sv_editmode).
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));

        shell.session_mut().options().set("emacs", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));

        // Without the exclusive write-back the vi flag would still read on
        // here and this flip would be invisible — the reason normalization
        // exists.
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
    }

    #[test]
    fn refresh_edit_mode_noop_flips_and_disables_keep_mode() {
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("vi", true);
        shell.refresh_edit_mode();
        // Re-asserting the active mode is not a change.
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), None);
        // `set +o emacs` while vi is active: GNU's set_edit_mode ignores a
        // disable of the inactive option (set.def:436-441) — no keymap
        // change.
        shell.session_mut().options().set("emacs", false);
        assert_eq!(shell.refresh_edit_mode(), None);
        // An explicit `set -o emacs` is a new writer and must win.
        shell.session_mut().options().set("emacs", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
        // `set +o <active>` is GNU's line-editing-off path (set.def:433-441,
        // not wired yet): flags drop to all-off, the mode stands.
        shell.session_mut().options().set("vi", false);
        assert_eq!(shell.refresh_edit_mode(), None);
        assert_eq!(shell.editor_mode, EditorMode::Vi);
        // ... and the next explicit writer still lands.
        shell.session_mut().options().set("emacs", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Emacs));
    }

    #[test]
    fn refresh_edit_mode_both_on_in_one_gap_resolves_vi() {
        // `set -o emacs; set -o vi` on one line between prompts: the order
        // is unrecoverable from the two flags; resolve toward the bashrc
        // idiom (documented tie-break).
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("emacs", true);
        shell.session_mut().options().set("vi", true);
        assert_eq!(shell.refresh_edit_mode(), Some(EditorMode::Vi));
        // The exclusive write-back re-lands the pair, so the next refresh
        // is a no-op.
        assert_eq!(shell.refresh_edit_mode(), None);
    }

    #[test]
    fn refresh_edit_mode_engine_listing_stays_exclusive() {
        // GNU reports emacs/vi as exclusive views of one state
        // (get_edit_mode, set.def:446-451); after the product normalization
        // the engine's `set -o` listing must agree.
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("vi", true);
        shell.refresh_edit_mode();
        shell.session_mut().options().set("emacs", true);
        shell.refresh_edit_mode();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_SETOPT_emacs")
                .as_deref(),
            Some("1")
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_SETOPT_vi")
                .as_deref(),
            Some("0")
        );
        // SHELLOPTS never carries emacs/vi (rubash mirrors GNU's exclusion,
        // shellopts_includes_option), so the write-back must not add them.
        let shelopts = shell
            .session_mut()
            .variables()
            .resolved_value("SHELLOPTS")
            .unwrap_or_default();
        assert!(!shelopts
            .split(':')
            .any(|name| name == "emacs" || name == "vi"));
    }

    #[test]
    fn compatible_shell_path_env_is_explicit_and_non_empty() {
        let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        {
            let _guard = EnvVarGuard::unset(COMPATIBLE_SHELL_PATH_ENV);
            assert_eq!(compatible_shell_path_from_env(), None);
        }

        {
            let _guard = EnvVarGuard::set_value(COMPATIBLE_SHELL_PATH_ENV, "");
            assert_eq!(compatible_shell_path_from_env(), None);
        }

        let shell_path = std::env::temp_dir().join("niubash-compatible-shell.exe");
        let _guard = EnvVarGuard::set(COMPATIBLE_SHELL_PATH_ENV, &shell_path);
        assert_eq!(compatible_shell_path_from_env(), Some(shell_path));
    }

    #[test]
    fn precmd_invokes_title_hooks_with_env_title() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig {
            title: std::rc::Rc::from(vec!["HOOK_TITLE=\"$NIU_TITLE\"".to_string()]),
            ..Default::default()
        });
        shell
            .session_mut()
            .variables()
            .set("NIU_TITLE", "custom-title");

        shell.run_precmd_hooks();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("HOOK_TITLE")
                .as_deref(),
            Some("custom-title"),
            "title hook should observe NIU_TITLE from the executor env"
        );
        assert!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_TITLE")
                .as_deref()
                .is_none(),
            "hook context env should be cleaned up after the hook runs"
        );
    }

    #[test]
    fn issue596_hook_context_cleanup_uses_direct_unset() {
        // niubash#596: hook context teardown used to run a full
        // `execute_script("unset ...")` lex/parse/execute roundtrip on
        // every prompt. The direct `unset_env` path must be observably
        // identical: the hook sees the context vars set, and all of them
        // are gone afterwards (no script roundtrip involved).
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        let hooks = ["HOOK_SAW_A=\"$CTX_A\"; HOOK_SAW_B=\"$CTX_B\"".to_string()];
        let context = [
            ("CTX_A", "alpha".to_string()),
            ("CTX_B", "beta".to_string()),
        ];
        shell.run_hook_scripts(&hooks, &context);

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("HOOK_SAW_A")
                .as_deref(),
            Some("alpha")
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("HOOK_SAW_B")
                .as_deref(),
            Some("beta")
        );
        assert!(
            shell
                .session_mut()
                .variables()
                .resolved_value("CTX_A")
                .as_deref()
                .is_none(),
            "context var CTX_A must be unset after the hook run"
        );
        assert!(
            shell
                .session_mut()
                .variables()
                .resolved_value("CTX_B")
                .as_deref()
                .is_none(),
            "context var CTX_B must be unset after the hook run"
        );
    }

    #[test]
    fn precmd_invokes_title_hooks_with_pwd_fallback() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-title-pwd-fallback");
        std::fs::create_dir_all(&temp).unwrap();

        let mut shell = test_shell(HookConfig {
            title: std::rc::Rc::from(vec!["HOOK_TITLE=\"$NIU_TITLE\"".to_string()]),
            ..Default::default()
        });
        let target = shell_quote(&shell_display_path(&temp));
        shell
            .execute_interactive_line(&format!("cd {}", target))
            .unwrap();
        shell.execute_interactive_line("unset NIU_TITLE").unwrap();

        shell.run_precmd_hooks();

        let observed = shell
            .session_mut()
            .variables()
            .resolved_value("HOOK_TITLE")
            .unwrap_or_default();
        assert!(
            observed.contains("niubash-title-pwd-fallback"),
            "title hook should observe PWD as fallback, got: {observed:?}"
        );

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn issue765_reread_init_file_bindings_reruns_only_bind_lines() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-reread-init-file");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            "export NIUBASH_REREAD_MARK=first\nbind '\"\\C-o\": operate-and-get-next'\n",
        )
        .unwrap();
        std::fs::write(home.join(".inputrc"), "\"\\C-t\": transpose-chars\n").unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home.clone();
        // The bind line lands in the registry…
        assert_eq!(shell.reread_init_file_bindings(), 1);
        let entries = shell.session().bind_view().entries;
        assert!(entries.iter().any(|e| e.keyseq == "\\C-o"));
        // GNU's inputrc leg is re-read too ($INPUTRC/~/.inputrc).
        assert!(
            entries.iter().any(|e| e.keyseq == "\\C-t"),
            "inputrc binding must be re-read: {entries:?}"
        );
        // …while the export line is startup state, not bind state,
        // and does not re-run.
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIUBASH_REREAD_MARK")
                .as_deref(),
            None
        );
        // Editing the rc and re-reading picks the new binding up.
        std::fs::write(home.join(NIU_RC_FILE), "bind '\"\\C-g\": abort'\n").unwrap();
        assert_eq!(shell.reread_init_file_bindings(), 1);
        let entries = shell.session().bind_view().entries;
        assert!(entries.iter().any(|e| e.keyseq == "\\C-g"));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn issue767_shell_expand_line_expands_history_alias_and_words() {
        let mut shell = test_shell(HookConfig::default());
        // test_shell builds a bare session; the interactive entry
        // asserts histexpand on (enter_interactive, mirroring
        // bashhist.c's HISTEXPAND_DEFAULT) — do the same here.
        shell.session_mut().options().set("histexpand", true);
        shell
            .execute_line("alias greet='echo hello'")
            .expect("alias registers");
        shell
            .execute_line("ISSUE767_NAME=world")
            .expect("variable registers");
        let history = vec!["echo first".to_string(), "greet again".to_string()];
        // History expansion runs first: !! is the newest entry,
        // whose alias then expands, in the same pass (bashline.c
        // shell_expand_line's order).
        assert_eq!(
            shell.shell_expand_line("!!", &history).as_deref(),
            Some("echo hello again")
        );
        // Alias + word expansion on a plain line.
        assert_eq!(
            shell
                .shell_expand_line("greet $ISSUE767_NAME", &history)
                .as_deref(),
            Some("echo hello world")
        );
        // GNU expand_word splits unquoted expansions on IFS and
        // rejoins with single spaces; a quoted expansion stays one
        // word; filename globbing is NOT part of the pipeline
        // (subst.c: "filename globbing is *NOT* done for word or
        // string expansion").
        shell
            .execute_line("ISSUE767_SPACED='a  b'")
            .expect("spaced variable registers");
        assert_eq!(
            shell
                .shell_expand_line("echo $ISSUE767_SPACED", &history)
                .as_deref(),
            Some("echo a b")
        );
        assert_eq!(
            shell
                .shell_expand_line("echo \"$ISSUE767_SPACED\"", &history)
                .as_deref(),
            Some("echo a  b")
        );
        assert_eq!(
            shell.shell_expand_line("echo *", &history).as_deref(),
            Some("echo *")
        );
        // A failed history expansion leaves the line unexpanded:
        // the caller keeps the buffer as it stood.
        assert_eq!(shell.shell_expand_line("!nosuch", &history), None);
        // With histexpand off (a user's `set +H`), the history
        // step is gated and `!!` stays literal.
        shell.session_mut().options().set("histexpand", false);
        assert_eq!(
            shell.shell_expand_line("!!", &history).as_deref(),
            Some("!!")
        );
    }

    #[test]
    fn burndown_history_expand_line_expands_only_history() {
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("histexpand", true);
        shell
            .execute_line("alias greet='echo hello'")
            .expect("alias registers");
        shell
            .execute_line("ISSUE_BURNDOWN_NAME=world")
            .expect("variable registers");
        let history = vec!["echo first".to_string(), "greet again".to_string()];

        // bashline.c:2902 history_expand_line -> pre_process_line:
        // the `!!` designator expands, but the alias in the resulting
        // line is NOT expanded (that is shell-expand-line's later
        // stage) and neither are words.
        assert_eq!(
            shell.history_expand_line("!!", &history).as_deref(),
            Some("greet again")
        );
        assert_eq!(
            shell
                .history_expand_line("greet $ISSUE_BURNDOWN_NAME", &history)
                .as_deref(),
            Some("greet $ISSUE_BURNDOWN_NAME")
        );
        // A failed designator leaves the line as it was (GNU's
        // cleanup_expansion_error path clears the message and keeps
        // the buffer).
        assert_eq!(shell.history_expand_line("!nosuch", &history), None);
        // `set +H` gates the stage, exactly as pre_process_line does.
        shell.session_mut().options().set("histexpand", false);
        assert_eq!(
            shell.history_expand_line("!!", &history).as_deref(),
            Some("!!")
        );
    }

    #[test]
    fn missing_primary_rc_ignores_other_rc_files_without_modifying_them() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-primary-only-defaults");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let original = "export NIU_IGNORED_RC_TEST=loaded\nalias ignored_rc_alias='echo loaded'\n";
        for name in [".zshrc", ".kshrc", ".bashrc"] {
            std::fs::write(home.join(name), original).unwrap();
        }
        for repl in [true, false] {
            let mut shell = test_shell(HookConfig::default());
            shell.home_dir = home.clone();
            let default_prompt = shell.session_mut().variables().resolved_value("PS1");
            assert_eq!(shell.startup_rc_path(), None);
            for _ in 0..2 {
                shell.run_startup_files(repl);
                assert_eq!(
                    shell
                        .session_mut()
                        .variables()
                        .resolved_value("NIU_IGNORED_RC_TEST")
                        .as_deref(),
                    None
                );
                assert!(!shell.aliases.contains_key("ignored_rc_alias"));
                assert_eq!(
                    shell
                        .session_mut()
                        .variables()
                        .resolved_value("PS1")
                        .as_deref(),
                    default_prompt.as_deref()
                );
                assert!(!home.join(NIU_RC_FILE).exists());
                for name in [".zshrc", ".kshrc", ".bashrc"] {
                    assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), original);
                }
            }
        }
        let _ = std::fs::remove_dir_all(temp);
    }
    #[test]
    fn standard_prompt_does_not_expose_private_use_markers() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = Shell::new().unwrap();
        shell.run_precmd_hooks();
        let rendered = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();

        assert!(
            !rendered
                .chars()
                .any(|ch| (0xE000..=0xE0FF).contains(&(ch as u32))),
            "prompt contains a raw-byte marker: {rendered:?}"
        );
    }

    #[test]
    fn niubashrc_runs_once_for_repl_startup_shell_customization() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-winshrc-startup");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            r#"
export NIU_RC_VALUE=from-rc
alias hello='echo from-alias'
"#,
        )
        .unwrap();

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        shell.run_startup_rc();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_RC_VALUE")
                .as_deref(),
            Some("from-rc")
        );
        assert_eq!(
            shell.aliases.get("hello").map(String::as_str),
            Some("echo from-alias")
        );
        assert_eq!(shell.execute_interactive_line("hello").unwrap(), 0);
        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("NIU_REPL_STARTUP")
            .as_deref()
            .is_none());

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn primary_rc_is_the_only_automatic_startup_file() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-primary-only-startup");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ignored = "export NIU_IGNORED_RC_TEST=loaded\n";
        for name in [".zshrc", ".kshrc", ".bashrc"] {
            std::fs::write(home.join(name), ignored).unwrap();
        }
        for (primary, expected) in [
            ("export NIU_PRIMARY_RC_TEST=primary\n", Some("primary")),
            ("", None),
            ("if then\n", None),
        ] {
            std::fs::write(home.join(NIU_RC_FILE), primary).unwrap();
            let mut shell = test_shell(HookConfig::default());
            shell.home_dir = home.clone();
            assert_eq!(shell.startup_rc_path(), Some(home.join(NIU_RC_FILE)));
            shell.run_startup_rc();
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("NIU_PRIMARY_RC_TEST")
                    .as_deref(),
                expected
            );
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("NIU_IGNORED_RC_TEST")
                    .as_deref(),
                None
            );
            assert_eq!(
                std::fs::read_to_string(home.join(NIU_RC_FILE)).unwrap(),
                primary
            );
            for name in [".zshrc", ".kshrc", ".bashrc"] {
                assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), ignored);
            }
        }
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn startup_rc_override_and_norc_leave_ignored_rc_files_untouched() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-rc-selection-read-only");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let original = "export NIU_LEGACY_SELECTION_TEST=legacy\n";
        for name in [".zshrc", ".kshrc", ".bashrc"] {
            std::fs::write(home.join(name), original).unwrap();
        }
        let custom = home.join("custom.rc");
        std::fs::write(&custom, "export NIU_CUSTOM_SELECTION_TEST=custom\n").unwrap();

        for no_rc in [true, false] {
            let mut shell = test_shell(HookConfig::default());
            shell.home_dir = home.clone();
            shell.no_rc = no_rc;
            shell.rc_file = Some(custom.clone());
            shell.run_interactive_startup_rc();
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("NIU_LEGACY_SELECTION_TEST")
                    .as_deref(),
                None
            );
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("NIU_CUSTOM_SELECTION_TEST")
                    .as_deref(),
                if no_rc { None } else { Some("custom") }
            );
            assert!(!home.join(NIU_RC_FILE).exists());
            for name in [".zshrc", ".kshrc", ".bashrc"] {
                assert_eq!(std::fs::read_to_string(home.join(name)).unwrap(), original);
            }
        }

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn non_interactive_env_is_noop_when_unset() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _niu_guard = EnvVarGuard::unset("NIU_ENV");
        let _bash_guard = EnvVarGuard::unset("BASH_ENV");

        let temp = unique_temp_dir("niubash-env-noop");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("agent.env"), "export NIU_AGENT_ENV=loaded\n").unwrap();

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home.clone();
        let _ = shell.source_non_interactive_env();

        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref()
            .is_none());

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn niu_env_sources_agent_init_file() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _bash_guard = EnvVarGuard::unset("BASH_ENV");

        let temp = unique_temp_dir("niubash-env-niu");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env_file = home.join("agent.env");
        std::fs::write(
            &env_file,
            "export NIU_AGENT_ENV=loaded\nalias ga='echo agent'\n",
        )
        .unwrap();

        let _niu_guard = EnvVarGuard::set("NIU_ENV", &env_file);

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_AGENT_ENV")
                .as_deref(),
            Some("loaded")
        );
        // Aliases defined in the env file work in subsequent commands.
        assert_eq!(shell.execute_script("ga").unwrap(), 0);

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn bash_env_sources_when_niu_env_unset() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _niu_guard = EnvVarGuard::unset("NIU_ENV");

        let temp = unique_temp_dir("niubash-env-bash");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env_file = home.join("agent.env");
        std::fs::write(&env_file, "export NIU_AGENT_ENV=bash-loaded\n").unwrap();

        let _bash_guard = EnvVarGuard::set("BASH_ENV", &env_file);

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_AGENT_ENV")
                .as_deref(),
            Some("bash-loaded")
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    /// niubash#512: `BASH_ENV=/dev/null` is the standard idiom for
    /// neutralizing startup files. GNU bash sources it silently (a
    /// readable character device is an empty file to maybe_execute_file);
    /// the loader must not refuse it as "Is a directory" — only a real
    /// directory gets that diagnostic. The refusal printed to stderr and
    /// returned before sourcing, so the observable contract here is that
    /// the env step completes and the shell runs its command normally.
    #[cfg(unix)]
    #[test]
    fn bash_env_dev_null_sources_silently() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _niu_guard = EnvVarGuard::unset("NIU_ENV");

        let temp = unique_temp_dir("niubash-env-devnull");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();

        let _bash_guard = EnvVarGuard::set_value("BASH_ENV", "/dev/null");

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let exit = shell.source_non_interactive_env();

        assert!(exit.is_none());
        assert_eq!(shell.execute_script("echo ok").unwrap(), 0);

        let _ = std::fs::remove_dir_all(temp);
    }

    /// niubash#513: a `shopt -s extglob` that lexically FOLLOWS a `case`
    /// must not open the parse gate for that case. GNU reads one line at
    /// a time (parse.y:5466 gates pattern chars on the gate in effect at
    /// read time), so the first case is a syntax error (rc 2) and nothing
    /// in it runs, even though the same input enables extglob later.
    #[test]
    fn extglob_flip_later_in_script_does_not_open_parse_gate_for_earlier_case() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        // The non-interactive entry points (#513's `-c`/script faces)
        // construct with expand_aliases off (Shell::new_with_script_name);
        // test_shell defaults it on for REPL-shaped tests, which would
        // route this script to the engine's grouped reader instead of the
        // host tokenize+parse route under test.
        shell.session_mut().options().set("expand_aliases", false);
        let code = shell
            .execute_script(
                "R=none; case abc in +([a-z])) R=m1;; *) R=no;; esac; \
                 shopt -s extglob; case abc in +([a-z])) R=m2;; *) R=no2;; esac",
            )
            .unwrap();

        assert_eq!(code, 2, "the gated-off case is a syntax error");
        // GNU parses a whole line before executing any of it, so the
        // assignment on the same line as the rejected case is discarded
        // with the line and neither case body runs.
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("R")
                .as_deref(),
            None,
            "no case body may run"
        );
    }

    /// Control for the #513 gate restore: a `shopt -s extglob` on its OWN
    /// line still opens the gate for the NEXT line's case (GNU's
    /// line-at-a-time cadence), and a later `shopt -u extglob` line
    /// closes it again for the line after that.
    #[test]
    fn extglob_flip_on_earlier_line_opens_gate_for_later_lines() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().options().set("expand_aliases", false);
        let code = shell
            .execute_script(
                "shopt -s extglob\n\
                 case abc in +([a-z])) R=m1;; *) R=no;; esac\n\
                 shopt -u extglob\n\
                 case abc in +([a-z])) R=m2;; *) R=no2;; esac",
            )
            .unwrap();

        assert_eq!(code, 2, "the case after `shopt -u extglob` errors");
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("R")
                .as_deref(),
            Some("m1"),
            "the case under the opened gate matched; the gated-off one did not run"
        );
    }

    #[test]
    fn niu_env_takes_precedence_over_bash_env() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let temp = unique_temp_dir("niubash-env-precedence");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let niu_file = home.join("niu.env");
        let bash_file = home.join("bash.env");
        std::fs::write(&niu_file, "export NIU_AGENT_ENV=from-niu\n").unwrap();
        std::fs::write(&bash_file, "export NIU_AGENT_ENV=from-bash\n").unwrap();

        let _niu_guard = EnvVarGuard::set("NIU_ENV", &niu_file);
        let _bash_guard = EnvVarGuard::set("BASH_ENV", &bash_file);

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_AGENT_ENV")
                .as_deref(),
            Some("from-niu")
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn non_interactive_env_expands_tilde_in_path() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _bash_guard = EnvVarGuard::unset("BASH_ENV");

        let temp = unique_temp_dir("niubash-env-tilde");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("agent.env"),
            "export NIU_AGENT_ENV=tilde-loaded\n",
        )
        .unwrap();

        let _niu_guard = EnvVarGuard::set_value("NIU_ENV", "~/agent.env");

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_AGENT_ENV")
                .as_deref(),
            Some("tilde-loaded")
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn non_interactive_env_ignores_empty_value() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _bash_guard = EnvVarGuard::unset("BASH_ENV");

        let temp = unique_temp_dir("niubash-env-empty");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("agent.env"),
            "export NIU_AGENT_ENV=should-not-load\n",
        )
        .unwrap();

        let _niu_guard = EnvVarGuard::set_value("NIU_ENV", "");

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("NIU_AGENT_ENV")
            .as_deref()
            .is_none());

        let _ = std::fs::remove_dir_all(temp);
    }
    #[test]
    fn user_bindkeys_load_from_rc_and_widgets_round_trip() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-user-widget-bindkeys");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            r#"
NIU_BINDKEYS="Ctrl+X:niu_fzf_file
Alt+G:niu_git_status"

niu_fzf_file() {
    NIU_WIDGET_RESULT="picked:${#NIU_WIDGET_BUFFER}"
}
"#,
        )
        .unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell.run_startup_rc();
        shell.load_user_widget_bindings();

        assert_eq!(shell.user_widget_bindings.len(), 2);
        assert_eq!(shell.user_widget_bindings[0].key.as_deref(), Some("Ctrl+X"));
        assert_eq!(shell.user_widget_bindings[0].widget, "niu_fzf_file");
        assert_eq!(shell.user_widget_bindings[1].key.as_deref(), Some("Alt+G"));

        assert!(shell.widget_function_available("niu_fzf_file"));

        let outcome = shell.run_widget_function("niu_fzf_file", "hello", 5);
        assert_eq!(outcome.buffer.as_deref(), Some("picked:5"));
        assert!(!outcome.accept);
        assert_eq!(outcome.cursor, None);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_WIDGET_RESULT")
                .as_deref(),
            None
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_WIDGET_BUFFER")
                .as_deref(),
            None
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn engine_bind_x_registered_via_rc_runs_with_readline_protocol() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-engine-bind-x");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            r#"
bind -x '"\C-r": __fzf_history_stub'
__fzf_history_stub() {
    if [ -n "$READLINE_LINE" ]; then
        READLINE_LINE="picked:$READLINE_LINE"
    else
        READLINE_LINE="picked-empty"
    fi
    READLINE_POINT=${#READLINE_LINE}
}
"#,
        )
        .unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell.run_startup_rc();
        shell.load_engine_bindings();

        // The bind -x registration survived rc sourcing into the
        // registry snapshot the editor mirrors.
        assert_eq!(shell.engine_bindings.len(), 1);
        assert_eq!(shell.engine_bindings[0].keyseq, r#"\C-r"#);
        assert!(matches!(
            &shell.engine_bindings[0].kind,
            BindKindView::Execute { command }
                if command == "__fzf_history_stub"
        ));

        // fzf CTRL-R shape: the command reads READLINE_LINE and writes
        // the selection back; the outcome replaces the edit buffer.
        let outcome = shell.run_bind_x_command(0, "typed", 5);
        assert_eq!(outcome.buffer.as_deref(), Some("picked:typed"));
        assert_eq!(outcome.cursor, Some("picked:typed".len()));
        assert!(!outcome.accept, "bind -x never submits the line");

        // Empty-buffer press, cursor clamped to the new line's end.
        let outcome = shell.run_bind_x_command(0, "", 0);
        assert_eq!(outcome.buffer.as_deref(), Some("picked-empty"));
        assert_eq!(outcome.cursor, Some("picked-empty".len()));

        // GNU unbinds the READLINE_* variables after the command
        // (bashline.c:4573 unbind_readline_variables).
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("READLINE_LINE")
                .as_deref(),
            None
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("READLINE_POINT")
                .as_deref(),
            None
        );

        // Registry generation moved by the rc `bind` call: the REPL uses
        // it to rebuild the mirrored keymaps before the next prompt.
        assert!(shell.engine_bind_generation > 0);

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn bind_x_point_update_without_line_change_and_unset_line_keep_buffer() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = Shell::new().unwrap();
        shell
            .execute_interactive_line(r#"bind -x '"\C-t": READLINE_POINT=2'"#)
            .unwrap();
        shell
            .execute_interactive_line(r#"bind -x '"\C-y": unset READLINE_LINE'"#)
            .unwrap();
        shell.load_engine_bindings();
        let outcome = shell.run_bind_x_command(0, "hello", 5);
        assert_eq!(outcome.buffer, None);
        assert_eq!(outcome.cursor, Some(2));
        let unset_outcome = shell.run_bind_x_command(1, "hello", 5);
        assert_eq!(unset_outcome.buffer, None);
    }

    /// GNU's readline order: the rc runs first, then `$INPUTRC` /
    /// `~/.inputrc` is read, so its variables and bindings are in the
    /// engine snapshot the editor mirrors and its `set editing-mode`
    /// seeds the startup mode.
    #[test]
    fn inputrc_variables_and_bindings_apply_after_the_rc() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-inputrc");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(NIU_RC_FILE), r#"bind '"\C-g": redisplay'"#).unwrap();
        std::fs::write(
            home.join(".inputrc"),
            "set editing-mode vi\nset keyseq-timeout 120\n\"\\C-t\": transpose-chars\n",
        )
        .unwrap();
        let _home_guard = EnvVarGuard::set("HOME", &home);
        let _inputrc_guard = EnvVarGuard::unset("INPUTRC");

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell.run_startup_rc();
        shell.load_engine_bindings();
        shell.refresh_edit_mode();

        assert_eq!(shell.editor_mode, EditorMode::Vi);
        assert_eq!(
            shell
                .session()
                .bind_view()
                .variables
                .iter()
                .find(|(name, _)| name == "keyseq-timeout")
                .map(|(_, value)| value.as_str()),
            Some("120")
        );
        assert!(
            shell
                .engine_bindings
                .iter()
                .any(|entry| entry.keyseq == r"\C-t"),
            "the inputrc binding must be in the mirrored snapshot: {:?}",
            shell.engine_bindings
        );
        assert!(
            shell
                .engine_bindings
                .iter()
                .any(|entry| entry.keyseq == r"\C-g"),
            "the rc binding must still be present: {:?}",
            shell.engine_bindings
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    /// niubash#849: a finished `niu setup` leaves the apply marker and
    /// a re-written rc carrying NIU_BINDKEYS / NIU_COMPDEFS lines. The
    /// re-apply must re-read those declarations (the four startup
    /// readers), not just re-source the rc: before the fix the new
    /// bindings/compdefs stayed inert until an unrelated engine-bind
    /// change triggered a rebuild.
    #[test]
    fn issue849_setup_reapply_rereads_bindkeys_and_compdefs() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-issue849-apply");
        let home = temp.join("home");
        std::fs::create_dir_all(home.join(".niubash")).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            "NIU_BINDKEYS=\"Ctrl+X:niu_fzf_file\"\nNIU_COMPDEFS=\"git:niu_git_comp\"\n",
        )
        .unwrap();
        std::fs::write(home.join(".niubash").join("setup-apply-pending"), "").unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        assert!(shell.user_widget_bindings.is_empty());
        assert!(shell.compdefs.is_empty());

        shell.apply_setup_config_if_pending();

        assert_eq!(
            shell.user_widget_bindings.len(),
            1,
            "the re-apply must re-read NIU_BINDKEYS from the re-sourced rc"
        );
        assert_eq!(shell.user_widget_bindings[0].widget, "niu_fzf_file");
        assert_eq!(
            shell.compdefs,
            vec![("git".to_string(), "niu_git_comp".to_string())],
            "the re-apply must re-read NIU_COMPDEFS from the re-sourced rc"
        );
        assert!(
            !shell.user_declarations_stale(),
            "after the re-apply readers run, the declarations are current"
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    /// niubash#849: NIU_BINDKEYS / NIU_COMPDEFS join the staleness
    /// check — a changed declaration alone (no engine-bind generation
    /// movement) must read as stale so the REPL rebuilds the editor.
    #[test]
    fn issue849_user_declarations_join_the_staleness_check() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-issue849-stale");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell
            .session_mut()
            .variables()
            .set("NIU_BINDKEYS", "Ctrl+X:niu_fzf_file");
        shell.load_user_widget_bindings();
        shell.load_user_compdefs();
        assert!(!shell.user_declarations_stale());

        shell
            .session_mut()
            .variables()
            .set("NIU_BINDKEYS", "Alt+G:niu_git_status");
        assert!(
            shell.user_declarations_stale(),
            "a NIU_BINDKEYS change alone must be stale"
        );
        shell.load_user_widget_bindings();
        assert!(!shell.user_declarations_stale());

        shell
            .session_mut()
            .variables()
            .set("NIU_COMPDEFS", "git:niu_git_comp");
        assert!(
            shell.user_declarations_stale(),
            "a NIU_COMPDEFS change alone must be stale"
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn user_compdefs_load_from_rc_and_run_in_engine() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-user-compdefs");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            r#"
NIU_COMPDEFS="git:niu_git_comp"

niu_git_comp() {
    NIU_COMP_RESULT="w:${NIU_COMP_WORDS}|c:${NIU_COMP_CWORD}"
}
"#,
        )
        .unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell.run_startup_rc();
        shell.load_user_compdefs();

        assert_eq!(shell.compdefs.len(), 1);
        assert_eq!(shell.compdefs[0].0, "git");
        assert_eq!(shell.compdefs[0].1, "niu_git_comp");

        // GAP-7 (niubash#863): the compdef call runs through one
        // completion attempt's function face (the retired
        // `Shell::run_compdef_function`'s guard form), and the
        // result channel is unset once the attempt has dropped —
        // the driver-side cleanup `Shell::drive_completion`
        // performs for the pipeline.
        let candidates = {
            let mut attempt = shell.session_mut().begin_completion_attempt();
            crate::completion::completer::run_compdef_through_attempt(
                &mut attempt,
                "niu_git_comp",
                &["git".to_string(), "co".to_string()],
                1,
            )
        };
        shell.session_mut().variables().unset("NIU_COMP_RESULT");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0, "w:git co|c:1");
        assert_eq!(candidates[0].1, None);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_COMP_RESULT")
                .as_deref(),
            None
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_COMP_WORDS")
                .as_deref(),
            None
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn niu_compdefs_directory_entries_load_completion_files() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-compdefs-dir");
        let home = temp.join("home");
        let defs = temp.join("compdefs");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&defs).unwrap();
        // Native TOML: same schema as the embedded applet definitions.
        std::fs::write(
            defs.join("mytool.toml"),
            r#"command = "mytool"
description = "fixture command"

[[flags]]
long = "--fixture-flag"
description = "declared in the completion dir"
"#,
        )
        .unwrap();
        // Standard bash completion script: statically parsed (opts= line plus
        // a case block), the file body is never executed.
        std::fs::write(
            defs.join("bashtool.bash"),
            r#"_bashtool() {
    local opts
    opts="-h -V --verbose --output"
    case "${prev}" in
        --output|-o)
            COMPREPLY=($(compgen -f "${cur}"))
            return 0
            ;;
        *)
            COMPREPLY=()
            ;;
    esac
}
complete -F _bashtool bashtool
"#,
        )
        .unwrap();

        let defs_forward = defs.to_string_lossy().replace('\\', "/");
        std::fs::write(
            home.join(NIU_RC_FILE),
            format!(
                r#"
NIU_COMPDEFS="{defs_forward}"

niu_fixture_comp() {{
    NIU_COMP_RESULT="alpha"
}}
NIU_COMPDEFS="$NIU_COMPDEFS
mytool2:niu_fixture_comp"
"#
            ),
        )
        .unwrap();

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        shell.run_startup_rc();
        shell.load_user_compdefs();

        // The `command:function` pair in the same variable still reaches the
        // function layer.
        assert_eq!(
            shell.compdefs,
            vec![("mytool2".to_string(), "niu_fixture_comp".to_string())]
        );
        // Both definition files from the declared directory serve flag
        // candidates through the same completion state the probe reads.
        assert!(
            shell
                .completion_probe("mytool -", 10)
                .contains(&"--fixture-flag".to_string()),
            "TOML definition from the NIU_COMPDEFS directory must serve flags"
        );
        assert!(
            shell
                .completion_probe("bashtool -", 10)
                .contains(&"--verbose".to_string()),
            "bash completion import from the NIU_COMPDEFS directory must serve flags"
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn niu_env_compspecs_reach_the_completion_surface() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _bash_guard = EnvVarGuard::unset("BASH_ENV");

        let temp = unique_temp_dir("niubash-env-compspec");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let env_file = home.join("agent.env");
        std::fs::write(
            &env_file,
            r#"
complete -W 'status switch merge rebase' envtool
_envtooldyn_hook() {
    COMPREPLY=()
}
complete -F _envtooldyn_hook envtooldyn
"#,
        )
        .unwrap();

        let _niu_guard = EnvVarGuard::set("NIU_ENV", &env_file);

        let mut shell = Shell::new().unwrap();
        shell.home_dir = home;
        let _ = shell.source_non_interactive_env();

        // Issue #307: `complete` registrations from NIU_ENV land in the
        // engine compspec registry — the state `--completion-probe` serves
        // candidates from. The `-F` registration itself is visible here;
        // turning the -F hook into Tab candidates is the rubash engine
        // follow-up, so candidate flow is covered by the -W compspec and the
        // binary probe tests.
        assert!(shell.session().has_compspec("envtool"));
        assert!(shell.session().has_compspec("envtooldyn"));

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn run_startup_rc_syncs_process_path_from_executor() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        // run_startup_rc writes the executor PATH into the process env by
        // design; capture and restore it so this test neither sees nor
        // leaves a caller PATH.
        let _path_guard = EnvVarGuard::capture("PATH");
        let temp = unique_temp_dir("niubash-rc-path-sync");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        // Simulate a user rc that appends a new directory to PATH.
        let extra_dir = temp.join("extra-bin");
        std::fs::create_dir_all(&extra_dir).unwrap();
        let forward = extra_dir.to_string_lossy().replace('\\', "/");
        std::fs::write(
            home.join(NIU_RC_FILE),
            format!("export PATH=\"$PATH:{}\"", forward),
        )
        .unwrap();

        let mut shell = test_shell(HookConfig::default());
        shell.home_dir = home;
        shell.run_startup_rc();

        // After rc, std::env must reflect the executor PATH (including the new dir).
        let process_path = std::env::var("PATH").unwrap_or_default();
        #[cfg(windows)]
        {
            let normalized_extra = forward.to_uppercase().replace('/', "\\");
            assert!(
                process_path.to_uppercase().contains(&normalized_extra),
                "std::env PATH should contain the new directory after run_startup_rc;              got: {}",
                process_path
            );
        }
        #[cfg(not(windows))]
        assert!(
            process_path.contains(&forward),
            "std::env PATH should contain the new directory after run_startup_rc; got: {}",
            process_path
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn native_command_not_found_lines_drop_package_search_hints_by_default() {
        // niubash#249: rg owns a compiled-in executable-tool recipe, so the
        // targeted install hint stays; the winget/scoop/choco search block
        // is gone under the default (off) policy — even when every
        // third-party manager is installed.
        let lines = native_command_not_found_hint_lines("rg", |command| {
            matches!(command, "winget" | "scoop" | "choco")
        });

        #[cfg(windows)]
        assert!(
            lines.contains(&"niubash: try 'wpm install ripgrep' to add rg".to_string()),
            "{lines:?}"
        );
        #[cfg(not(windows))]
        assert!(
            lines.iter().any(|line| line.contains("to add rg")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("wpm install awk")),
            "command-layer and application-tool channels must not cross: {lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("search hints")),
            "package search hints are opt-in (niubash#249): {lines:?}"
        );
        for manager in ["winget", "scoop", "choco"] {
            assert!(
                !lines.iter().any(|line| line.contains(manager)),
                "third-party managers are never recommended: {lines:?}"
            );
        }
    }

    #[test]
    fn typo_gets_no_package_hint_by_default_issue_249_repro() {
        // owner repro (niubash#249): `% win` printed the command-not-found
        // line and then a winget search advertisement. Under the default
        // policy the hint channel contributes zero lines — the executor's
        // GNU one-liner is the whole output.
        let lines = native_command_not_found_hint_lines("win", |command| {
            matches!(command, "winget" | "scoop" | "choco")
        });
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn command_not_found_hint_wpm_opt_in_suggests_only_wpm_for_near_misses() {
        // Opt-in channel (`NIU_COMMAND_NOT_FOUND_HINT=wpm`):
        // only wpm is ever named, and only when the word is a
        // high-confidence near-miss — dropping the last character hits a
        // known package command name (jq) or an installed command (rg).
        #[cfg(windows)]
        {
            let lines = native_command_not_found_hint_lines_with_policy(
                "jqq",
                |_| false,
                CommandNotFoundHint::Wpm,
            );
            assert_eq!(
                lines,
                vec![
                    "niubash: package search hints:".to_string(),
                    "  wpm search --name 'jqq'".to_string(),
                ]
            );

            let lines = native_command_not_found_hint_lines_with_policy(
                "rgt",
                |command| command == "rg",
                CommandNotFoundHint::Wpm,
            );
            assert_eq!(
                lines,
                vec![
                    "niubash: package search hints:".to_string(),
                    "  wpm search --name 'rgt'".to_string(),
                ]
            );
        }
        // wpm does not exist off Windows: the string must never surface
        // there, even with the switch set.
        #[cfg(not(windows))]
        {
            let lines = native_command_not_found_hint_lines_with_policy(
                "jqq",
                |_| true,
                CommandNotFoundHint::Wpm,
            );
            assert!(lines.is_empty(), "{lines:?}");
        }
    }

    #[test]
    fn command_not_found_hint_wpm_opt_in_stays_silent_for_arbitrary_typos() {
        // Trigger tightening (niubash#249): "win" minus its last character
        // ("wi") hits neither an installed command nor a known package
        // command name — a pure typo gets no hint even with the channel on.
        let lines = native_command_not_found_hint_lines_with_policy(
            "win",
            |command| matches!(command, "winget" | "scoop" | "choco"),
            CommandNotFoundHint::Wpm,
        );
        assert!(lines.is_empty(), "{lines:?}");
    }

    #[test]
    fn shell_field_gates_command_not_found_hint_emission() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Default (off): a miss contributes no hint lines at all.
        {
            let shell = test_shell(HookConfig::default());
            assert_eq!(shell.command_not_found_hint, CommandNotFoundHint::Off);
            CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            shell.print_command_not_found_hints("win");
            let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
            assert!(
                captured.unwrap_or_default().is_empty(),
                "default policy must stay silent (niubash#249)"
            );
        }
        // Opt-in (wpm): the near-miss suggestion lands on stderr, wpm only.
        #[cfg(windows)]
        {
            let mut shell = test_shell(HookConfig::default());
            shell.command_not_found_hint = CommandNotFoundHint::Wpm;
            CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            shell.print_command_not_found_hints("jqq");
            let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
            let captured = captured.expect("capture disarmed");
            assert!(
                captured
                    .iter()
                    .all(|(channel, _)| *channel == ShellChannel::Stderr),
                "hints are stderr-only: {captured:?}"
            );
            let text: String = captured
                .into_iter()
                .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
                .collect();
            assert_eq!(
                text,
                "niubash: package search hints:\n  wpm search --name 'jqq'\n"
            );
            assert!(!text.contains("winget"));
        }
    }

    #[test]
    fn native_command_not_found_hint_lines_include_wpm_without_search() {
        // awk is bundled Unix command layer: wpm keeps managing it, and the
        // hint stays wpm-only (Windows builds; the wpm channel compiles only
        // there).
        #[cfg(windows)]
        {
            let lines = native_command_not_found_hint_lines("awk", |_| false);

            assert_eq!(lines, vec!["niubash: try 'wpm install awk' to add awk"]);
        }
        // On other platforms the command layer has no wpm channel at all.
        #[cfg(not(windows))]
        {
            let lines = native_command_not_found_hint_lines("awk", |_| false);
            assert!(lines.is_empty(), "{lines:?}");
        }
    }

    #[test]
    fn plugin_recipe_hints_stay_cross_platform_and_recipe_backed() {
        // Every hint here must name a compiled-in recipe row (a dead verb
        // would be worse than no hint) — guarded by name against the seed
        // index so a renamed recipe fails loudly.
        for (command, recipe) in [
            ("rg", "ripgrep"),
            ("fd", "fd"),
            ("fzf", "fzf"),
            ("bat", "bat"),
            ("eza", "eza"),
            ("zoxide", "zoxide"),
            ("dust", "dust"),
            ("duf", "duf"),
            ("erd", "erdtree"),
            ("direnv", "direnv"),
            ("starship", "starship"),
        ] {
            assert_eq!(plugin_recipe_for_command(command), Some(recipe));
            assert!(
                crate::plugins::recipes::recipe(recipe).is_some_and(|row| {
                    matches!(
                        row.driver,
                        Some(crate::plugins::recipes::RecipeDriver::Download { .. })
                    )
                }),
                "hint recipe '{recipe}' for '{command}' has no executable-tool row in the seed index"
            );
            let lines = native_command_not_found_hint_lines(command, |_| false);
            // The platform's primary install command is named directly
            // (wpm on Windows, a native manager elsewhere).
            let first = crate::plugins::recipes::first_recommendation(recipe)
                .unwrap_or_else(|| panic!("{recipe}: no recommendation"));
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains(&format!("try '{first}'"))),
                "{command}: expected '{first}' in {lines:?}"
            );
        }
    }

    #[test]
    fn native_command_not_found_lines_skip_package_hints_for_paths() {
        let lines = native_command_not_found_hint_lines("./missing", |_| true);

        assert!(lines.is_empty(), "{lines:?}");
    }
    #[test]
    fn interactive_lineno_advances_across_fast_reader_and_multiline_inputs() {
        let _env_lock = PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-interactive-line-base");
        std::fs::create_dir_all(&temp).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.join("history");
        shell.enter_interactive();
        shell.execute_interactive_line("FIRST=$LINENO").unwrap();
        shell
            .execute_interactive_line("alias mark='SECOND=$LINENO'")
            .unwrap();
        shell.execute_interactive_line("mark").unwrap();
        shell
            .execute_interactive_script("\nFOURTH=$LINENO\nFIFTH=$LINENO\n")
            .unwrap();
        shell.execute_interactive_line("SIXTH=$LINENO").unwrap();
        for (name, expected) in [
            ("FIRST", "1"),
            ("SECOND", "3"),
            ("FOURTH", "5"),
            ("FIFTH", "6"),
            ("SIXTH", "7"),
        ] {
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value(name)
                    .as_deref(),
                Some(expected),
                "{name}"
            );
        }
        shell
            .execute_interactive_line("shopt -u expand_aliases")
            .unwrap();
        shell.execute_interactive_line("OFF_LINE=$LINENO").unwrap();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("OFF_LINE")
                .as_deref(),
            Some("9")
        );
        drop(shell);
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn interactive_alias_cli_disable_survives_repl_entry() {
        let _env_lock = PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-alias-cli-disable");
        std::fs::create_dir_all(&temp).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.join("history");
        let invocation = rubash::invocation::ShellInvocation::parse(&[
            "-i".into(),
            "+O".into(),
            "expand_aliases".into(),
        ])
        .unwrap();
        shell.apply_invocation_before_startup(&invocation).unwrap();
        shell.enter_interactive();
        assert!(shell.session_mut().options().get("expand_aliases") != Some(true));
        drop(shell);
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn interactive_same_line_alias_waits_for_next_submission() {
        let _env_lock = PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-alias-read-boundary");
        std::fs::create_dir_all(&temp).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.join("history");
        shell.enter_interactive();
        assert_eq!(
            shell
                .execute_interactive_line(
                    "alias nextprompt='NIU_ALIAS_BOUNDARY_RESULT=next'; nextprompt"
                )
                .unwrap(),
            127
        );
        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("NIU_ALIAS_BOUNDARY_RESULT")
            .is_none());
        assert_eq!(shell.execute_interactive_line("nextprompt").unwrap(), 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_ALIAS_BOUNDARY_RESULT")
                .as_deref(),
            Some("next")
        );
        drop(shell);
        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn live_alias_executes_after_separate_interactive_submissions() {
        let _env_lock = PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-live-alias");
        std::fs::create_dir_all(&temp).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = temp.join("history");
        shell.enter_interactive();
        assert_eq!(
            shell
                .execute_interactive_line("alias ll='NIU_LIVE_ALIAS_RESULT=expanded'")
                .unwrap(),
            0
        );
        assert!(shell.session_mut().options().get("expand_aliases") == Some(true));
        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_ALIAS_STREAMED")
            .is_none());
        assert_eq!(
            shell.aliases.get("ll").map(String::as_str),
            Some("NIU_LIVE_ALIAS_RESULT=expanded")
        );
        assert_eq!(shell.execute_interactive_line("alias ll").unwrap(), 0);
        assert_eq!(shell.execute_interactive_line("ll").unwrap(), 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_LIVE_ALIAS_RESULT")
                .as_deref(),
            Some("expanded")
        );
        drop(shell);
        let _ = std::fs::remove_dir_all(temp);
    }

    /// #863 slice 1 parity pin: the two production probes that used to
    /// read `Executor::alias_expansion_enabled` (the interactive
    /// reader-batch admission and the script driver's alias routing)
    /// now read `options().get("expand_aliases")` through the session
    /// contract. The executor predicate hand-parses the serialized
    /// shopt state while the view reads the same state through the
    /// shopt machinery; this pin holds the two reads equal across
    /// every flip shape the seams can take — plain shopt flips both
    /// ways and the POSIX-mode fold, where the engine folds
    /// posixly_correct into the shopt state itself.
    #[test]
    fn expand_aliases_options_view_matches_executor_predicate() {
        let _env_lock = PROCESS_STATE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        let assert_parity = |shell: &mut Shell, stage: &str| {
            let view_enabled = shell.session_mut().options().get("expand_aliases") == Some(true);
            let shopt_enabled = shell
                .session_mut()
                .run("shopt -q expand_aliases", &RunOptions::default())
                .expect("shopt probe runs")
                .status
                == 0;
            assert_eq!(
                view_enabled, shopt_enabled,
                "options view and shopt -q expand_aliases disagree at {stage}"
            );
        };

        assert_parity(&mut shell, "test_shell default");
        shell.session_mut().options().set("expand_aliases", false);
        assert_parity(&mut shell, "shopt off");
        shell.session_mut().options().set("expand_aliases", true);
        assert_parity(&mut shell, "shopt on");
        shell.session_mut().options().set("posix", true);
        assert_parity(&mut shell, "posix fold on");
        shell.session_mut().options().set("expand_aliases", false);
        assert_parity(&mut shell, "shopt off under posix");
        shell.session_mut().options().set("posix", false);
        assert_parity(&mut shell, "posix fold off");
    }

    #[test]
    fn alias_mirror_tracks_successful_interactive_alias_commands() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell
            .execute_interactive_line("alias gst='git status'")
            .unwrap();
        assert_eq!(
            shell.aliases.get("gst").map(String::as_str),
            Some("git status")
        );

        shell.execute_interactive_line("unalias gst").unwrap();
        assert!(!shell.aliases.contains_key("gst"));
    }

    #[test]
    fn completion_state_tracks_shell_local_variables_after_interactive_source() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell
            .execute_interactive_line("SOURCE_COMPLETION_VAR=from-source")
            .unwrap();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("SOURCE_COMPLETION_VAR")
                .as_deref(),
            Some("from-source")
        );
        assert!(shell
            .completion_probe("$SOURCE_COMPLETION", "$SOURCE_COMPLETION".len())
            .contains(&"$SOURCE_COMPLETION_VAR".to_string()));
    }

    /// GAP-4 (niubash#863): line-interleaved changes are visible to
    /// completion IMMEDIATELY — a variable and a function defined
    /// after the last refresh point are candidates on the very next
    /// probe with NO `update_completion_state` call in between,
    /// because the completer captures `Session::completion_view`
    /// live. This is the property the retired snapshot machine
    /// could only approximate (and the reason niubash#594's
    /// fingerprint-gate pin, which asserted the gate's skip-rebuild
    /// bookkeeping on the snapshot fields themselves, retired with
    /// it: the gate is gone, the observable contract — readers
    /// never see stale state — is asserted here and by the
    /// `issue594_completion_state_tracks_*` pins below).
    #[test]
    fn gap4_completion_reads_live_view_without_sync() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell.update_completion_state();
        // Define AFTER the refresh point, then probe without any
        // further update call: under the snapshot these candidates
        // could not exist until the next line's sync ran.
        shell
            .execute_script("GAP4_LIVE_VAR=now\ngap4livefn() { true; }\n")
            .unwrap();
        assert!(
            shell
                .completion_probe("$GAP4_LIVE_V", "$GAP4_LIVE_V".len())
                .contains(&"$GAP4_LIVE_VAR".to_string()),
            "a variable defined after the last sync must complete live"
        );
        assert!(
            shell
                .completion_probe("gap4livef", "gap4livef".len())
                .contains(&"gap4livefn".to_string()),
            "a function defined after the last sync must complete live"
        );

        // And the reverse direction is live too: unsetting removes
        // the candidate with no sync in between.
        shell
            .execute_script("unset GAP4_LIVE_VAR\nunset -f gap4livefn\n")
            .unwrap();
        assert!(!shell
            .completion_probe("$GAP4_LIVE_V", "$GAP4_LIVE_V".len())
            .contains(&"$GAP4_LIVE_VAR".to_string()));
        assert!(!shell
            .completion_probe("gap4livef", "gap4livef".len())
            .contains(&"gap4livefn".to_string()));
    }

    /// niubash#840: the completion behavior was write-once — seeded
    /// into the shared state at construction and never re-synced, so a
    /// behavior resolved mid-session (the setup re-apply path
    /// re-resolves it with the menu/autosuggest/highlighting settings)
    /// never reached the completer. `update_completion_state` now
    /// copies the shell's current behavior on every sync.
    #[test]
    fn issue840_completion_behavior_resyncs_on_every_update() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        assert_eq!(
            shell.completion_state.lock().unwrap().behavior,
            CompletionBehavior::default()
        );

        let changed = CompletionBehavior {
            case_sensitive: true,
            match_mode: crate::completion::CompletionMatchMode::Substring,
            max_command_results: Some(3),
        };
        shell.completion_behavior = changed;
        shell.update_completion_state();
        assert_eq!(shell.completion_state.lock().unwrap().behavior, changed);

        // Not write-once in either direction: resolving back to the
        // default reaches the state on the next sync too.
        shell.completion_behavior = CompletionBehavior::default();
        shell.update_completion_state();
        assert_eq!(
            shell.completion_state.lock().unwrap().behavior,
            CompletionBehavior::default()
        );

        // The completer observes the re-synced behavior: a
        // case-sensitive shell no longer completes a function name
        // from a differently-cased prefix.
        shell
            .execute_interactive_line("Issue840Fn() { true; }")
            .unwrap();
        assert!(shell
            .completion_probe("issue840f", "issue840f".len())
            .contains(&"Issue840Fn".to_string()));
        shell.completion_behavior = changed;
        assert!(!shell
            .completion_probe("issue840f", "issue840f".len())
            .contains(&"Issue840Fn".to_string()));
    }

    #[test]
    fn issue594_completion_state_tracks_function_define_and_unset() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell
            .execute_interactive_line("issue594fn() { true; }")
            .unwrap();
        assert!(shell
            .completion_probe("issue594f", "issue594f".len())
            .contains(&"issue594fn".to_string()));

        shell
            .execute_interactive_line("unset -f issue594fn")
            .unwrap();
        assert!(!shell
            .completion_probe("issue594f", "issue594f".len())
            .contains(&"issue594fn".to_string()));
    }

    #[test]
    fn issue833_poisoned_completion_state_lock_still_updates() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        // GAP-4 (niubash#863): the variable's presence is read from
        // the live view through the probe — the snapshot field this
        // pin used to assert on retired with the snapshot machine.
        shell
            .execute_interactive_line("ISSUE833_VAR=before")
            .unwrap();
        assert!(shell
            .completion_probe("$ISSUE833_VA", "$ISSUE833_VA".len())
            .contains(&"$ISSUE833_VAR".to_string()));

        // Poison the completion_state lock the way a panic in a
        // writer would: the guard drops during unwind.
        let state = shell.completion_state.clone();
        let handle = std::thread::spawn(move || {
            let _guard = state.lock().unwrap();
            panic!("issue833: deliberate completion_state poison");
        });
        assert!(handle.join().is_err());
        assert!(
            shell.completion_state.lock().is_err(),
            "the lock must actually be poisoned for this pin to mean anything"
        );

        // Before the fix, every later update_completion_state was
        // skipped silently and the host faces froze at their
        // pre-poison values. The refresh must still land (through
        // the recovered guard), and the completer — whose engine
        // faces no longer pass through this lock at all — must
        // still serve the new variable.
        shell
            .execute_interactive_line("ISSUE833_VAR=after")
            .unwrap();
        shell.update_completion_state();
        let state = shell
            .completion_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            state.tmp_base,
            shell.session().resolve_shell_path("/tmp"),
            "the host-carried refresh must land despite the poison"
        );
        drop(state);
        assert!(shell
            .completion_probe("$ISSUE833_VA", "$ISSUE833_VA".len())
            .contains(&"$ISSUE833_VAR".to_string()));
    }

    #[test]
    fn issue594_completion_state_tracks_alias_and_env_value_changes() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell
            .execute_interactive_line("alias i594ll='ls -la'")
            .unwrap();
        assert!(shell
            .completion_probe("i594l", "i594l".len())
            .contains(&"i594ll".to_string()));

        shell.execute_interactive_line("unalias i594ll").unwrap();
        assert!(!shell
            .completion_probe("i594l", "i594l".len())
            .contains(&"i594ll".to_string()));

        // GAP-4 (niubash#863): the env half reads the live view
        // through the probe — the snapshot field this pin used to
        // read directly retired with the snapshot machine. The
        // observable contract is unchanged: the completer tracks
        // the value's define (and, via the probe's candidate set,
        // its presence) as lines run.
        shell.execute_interactive_line("ISSUE594_V=alpha").unwrap();
        assert!(shell
            .completion_probe("$ISSUE594_", "$ISSUE594_".len())
            .contains(&"$ISSUE594_V".to_string()));
        shell.execute_interactive_line("ISSUE594_V=beta").unwrap();
        assert!(shell
            .completion_probe("$ISSUE594_", "$ISSUE594_".len())
            .contains(&"$ISSUE594_V".to_string()));
        // The captured view carries the CURRENT value, not the
        // first one the old snapshot would have gated on.
        let view = shell.session().completion_view();
        assert_eq!(
            view.env
                .iter()
                .find(|(name, _)| name == "ISSUE594_V")
                .map(|(_, value)| value.as_str()),
            Some("beta")
        );
    }

    // GAP-4 (niubash#863): the niubash#594 host fingerprint pin
    // (`issue594_completion_env_fingerprint_is_stable_and_change_sensitive`)
    // retired with the helper it pinned — the host no longer derives
    // an env fingerprint for its snapshot gate, because there is no
    // snapshot and no gate. The fingerprint contract itself (same
    // state ⇒ same fingerprint, any change ⇒ different) moved to the
    // engine's `CompletionView::env_fingerprint`, pinned engine-side
    // in rubash's GAP-4 consumer tests; the highlighter's memo
    // retirement on env change is pinned by the niubash#574 tests.

    #[test]
    fn execute_interactive_script_runs_multiline_compound_blocks() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        shell.execute_interactive_line("HTTP_CODE=200").unwrap();
        let code = shell
            .execute_interactive_script("if [ $HTTP_CODE -eq 200 ]; then\n  RESULT=OK\nfi")
            .unwrap();

        assert_eq!(code, 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("RESULT")
                .as_deref(),
            Some("OK")
        );
    }

    #[test]
    fn shell_path_to_host_path_converts_drive_style_paths() {
        if cfg!(windows) {
            assert_eq!(
                shell_path_to_host_path("/c/Users/me/project"),
                "C:/Users/me/project"
            );
            assert_eq!(shell_path_to_host_path("/d"), "D:/");
        } else {
            assert_eq!(
                shell_path_to_host_path("/c/Users/me/project"),
                "/c/Users/me/project"
            );
        }
    }

    #[test]
    fn host_path_to_shell_path_uses_windows_native_drive_paths() {
        if cfg!(windows) {
            assert_eq!(
                host_path_to_shell_path(r"C:\Users\me\project"),
                "C:/Users/me/project"
            );
            assert_eq!(
                host_path_to_shell_path("C:/Users/me/project"),
                "C:/Users/me/project"
            );
        } else {
            assert_eq!(
                host_path_to_shell_path("/home/me/project"),
                "/home/me/project"
            );
        }
    }

    #[test]
    fn resolve_shell_path_argument_expands_current_user_tilde() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("niubash-tilde-path");
        let home = temp.join("home");
        let _home_guard = EnvVarGuard::set("HOME", &home);
        let _userprofile_guard = EnvVarGuard::set("USERPROFILE", &home);

        assert_eq!(
            host_display_path(&resolve_shell_path_argument("C:/work", "~")),
            host_display_path(&home)
        );
        assert_eq!(
            host_display_path(&resolve_shell_path_argument("C:/work", "~/dir/file.txt")),
            host_display_path(&home.join("dir").join("file.txt"))
        );
        assert_eq!(
            host_display_path(&resolve_shell_path_argument("C:/work", r"~\dir\file.txt")),
            host_display_path(&home.join("dir").join("file.txt"))
        );
        assert_eq!(
            host_display_path(&resolve_shell_path_argument("C:/work", "~other/file.txt")),
            host_display_path(&PathBuf::from("C:/work").join("~other").join("file.txt"))
        );
    }

    #[test]
    fn shell_home_dir_accepts_shell_style_userprofile() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _home_guard = EnvVarGuard::set_value("HOME", "");
        let _userprofile_guard = EnvVarGuard::set_value("USERPROFILE", "/c/Users/example");

        let home = shell_home_dir().unwrap();
        if cfg!(windows) {
            assert_eq!(host_display_path(&home), "C:/Users/example");
        } else {
            assert_eq!(host_display_path(&home), "/c/Users/example");
        }
    }

    /// niubash#302: the shared resolver honors `HOME` isolation on every
    /// platform — an explicit `HOME` override wins over `USERPROFILE`
    /// (the pre-#302 Windows order preferred the system profile, which
    /// leaked HOME-only sandboxes back into the real home).
    #[test]
    fn shell_home_dir_prefers_home_env_over_userprofile() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("niubash-userprofile-home-precedence");
        let home = temp.join("home");
        let userprofile = temp.join("userprofile");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&userprofile).unwrap();
        let _home_guard = EnvVarGuard::set("HOME", &home);
        let _userprofile_guard = EnvVarGuard::set("USERPROFILE", &userprofile);

        assert_eq!(
            crate::path_utils::normalize_existing_host_path(shell_home_dir().unwrap()),
            crate::path_utils::normalize_existing_host_path(home.clone())
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn startup_rc_uses_shell_style_userprofile_when_home_is_empty() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = unique_temp_dir("niubash-shell-style-home-startup");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(NIU_RC_FILE), "export NIU_RC_SOURCE=primary\n").unwrap();
        let host_home = host_display_path(&home);
        let shell_style_home =
            if cfg!(windows) && host_home.len() >= 2 && host_home.as_bytes()[1] == b':' {
                let drive = (host_home.as_bytes()[0] as char).to_ascii_lowercase();
                format!("/{drive}{}", &host_home[2..])
            } else {
                host_home
            };
        let _home_guard = EnvVarGuard::set_value("HOME", "");
        let _userprofile_guard = EnvVarGuard::set_value("USERPROFILE", &shell_style_home);

        let mut shell = Shell::new().unwrap();
        shell.run_startup_rc();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_RC_SOURCE")
                .as_deref(),
            Some("primary")
        );
        if cfg!(windows) {
            assert!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("HOME")
                    .is_some_and(|value| is_windows_drive_path(&value)),
                "HOME should be Windows-native for external tools, got {:?}",
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("HOME")
                    .as_deref()
            );
        }
    }

    #[test]
    fn windows_drive_only_paths_normalize_to_drive_root() {
        if cfg!(windows) {
            assert_eq!(windows_drive_path_to_slash_drive("C:"), Some("/c/".into()));
            assert_eq!(
                windows_drive_path_to_slash_drive("C:/Users/me"),
                Some("/c/Users/me".into())
            );
        } else {
            assert_eq!(windows_drive_path_to_slash_drive("C:"), None);
        }
    }

    #[test]
    fn bare_windows_drive_commands_rewrite_to_cd_drive_root() {
        let tokens = tokenize("c:; echo keep");
        let mut ast = parse(&tokens);
        normalize_bare_windows_drive_commands(&mut ast);

        if cfg!(windows) {
            assert_eq!(ast.commands[0].words, vec!["cd", "C:/"]);
            assert_eq!(
                ast.commands[0].word_kinds,
                vec![TokenKind::Word, TokenKind::Word]
            );
            assert_eq!(ast.commands[0].word_metadata.len(), 2);
            assert_eq!(ast.commands[1].words, vec!["echo", "keep"]);
        } else {
            assert_eq!(ast.commands[0].words, vec!["c:"]);
        }
    }

    #[test]
    fn windows_drive_normalization_descends_into_and_or_lists() {
        let tokens = tokenize("cd c: && c:");
        let mut ast = parse(&tokens);
        normalize_bare_windows_drive_commands(&mut ast);
        normalize_cd_windows_drive_args(&mut ast);

        if cfg!(windows) {
            let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words, vec!["cd", "/c/"]);
            assert_eq!(and_or_list.commands[1].words, vec!["cd", "/c/"]);
        } else {
            let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words, vec!["cd", "c:"]);
            assert_eq!(and_or_list.commands[1].words, vec!["c:"]);
        }
    }

    #[test]
    fn cd_slash_drive_args_normalize_to_windows_roots() {
        let tokens = tokenize("cd /d && cd /e/projects");
        let mut ast = parse(&tokens);
        normalize_cd_windows_drive_args(&mut ast);

        if cfg!(windows) {
            let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words, vec!["cd", "D:/"]);
            assert_eq!(and_or_list.commands[1].words, vec!["cd", "E:/projects"]);
        } else {
            let and_or_list = ast.commands[0].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words, vec!["cd", "/d"]);
            assert_eq!(and_or_list.commands[1].words, vec!["cd", "/e/projects"]);
        }
    }

    #[test]
    fn process_path_from_shell_path_list_converts_msys_drive_entries() {
        let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let session = Session::builder().build().expect("test session builds");
        if cfg!(windows) {
            assert_eq!(
                process_path_from_shell_path_list("/c/Users/me/bin;C:/Windows/System32", &session),
                r"C:\Users\me\bin;C:\Windows\System32"
            );
        } else {
            let path = ":/home/me/bin::/usr/bin:";
            let actual = process_path_from_shell_path_list(path, &session);
            assert!(matches!(actual, std::borrow::Cow::Borrowed(_)));
            assert_eq!(actual, path);
        }
    }

    #[test]
    fn path_sync_matches_snapshot_resolver_after_session_changes() {
        let _lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut session = Session::builder().build().expect("test session builds");
        for temp in ["D:/one", "D:/two words"] {
            session.variables().set("TMPDIR", temp);
            let snapshot: HashMap<_, _> = session.environment_full().into_iter().collect();
            for entry in [
                "/tmp",
                "/usr/bin",
                "/c/a b",
                "/mnt/d/tools",
                "C:/bin",
                "rel",
            ] {
                assert_eq!(
                    vec![session.resolve_shell_path(entry)],
                    Session::resolve_shell_path_process_entries_from_env(entry, &snapshot),
                    "{entry} with TMPDIR={temp}"
                );
            }
            let path = ":/tmp::/usr/bin;C:/bin:/c/a b:";
            let expected = if cfg!(windows) {
                split_shell_path_list(path)
                    .iter()
                    .flat_map(|s| {
                        Session::resolve_shell_path_process_entries_from_env(s, &snapshot)
                    })
                    .map(|p| p.to_string_lossy().replace('/', "\\"))
                    .collect::<Vec<_>>()
                    .join(";")
            } else {
                path.to_owned()
            };
            assert_eq!(process_path_from_shell_path_list(path, &session), expected);
        }
    }

    /// Windows-only: `is_windows_drive_colon` is gated on cfg!(windows), so
    /// off Windows every ':' is a separator and `D:/repo/bin` is two entries.
    /// The drive-prefix preservation is a Win32 PATH parsing contract.
    #[cfg(windows)]
    #[test]
    fn split_shell_path_list_preserves_windows_drive_colons() {
        assert_eq!(
            split_shell_path_list("D:/repo/bin:D:/sdk/tools:/usr/bin"),
            vec![
                "D:/repo/bin".to_string(),
                "D:/sdk/tools".to_string(),
                "/usr/bin".to_string(),
            ]
        );
        assert_eq!(
            split_shell_path_list("C:/Windows;D:\\Tools:/c/bin"),
            vec![
                "C:/Windows".to_string(),
                "D:\\Tools".to_string(),
                "/c/bin".to_string(),
            ]
        );
        if cfg!(windows) {
            assert_eq!(
                split_shell_path_list("D:/repo/bin"),
                vec!["D:/repo/bin".to_string()]
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn installed_winuxcmd_root_maps_host_path_helpers() {
        // Mutates the process env (NIU_ROOT): serialize with every other
        // env-touching test (Windows env races — wt61).
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _root_guard = EnvVarGuard::set_value("NIU_ROOT", "");
        let root = unique_temp_dir("niubash-installed-root");
        let configured = root.join("root");
        let winuxcmd = configured.join("usr/bin/winuxcmd.exe");
        std::fs::create_dir_all(winuxcmd.parent().unwrap()).unwrap();
        std::fs::write(&winuxcmd, b"test").unwrap();
        let shell_root = prepare_shell_root(Some(&winuxcmd)).unwrap();
        assert_eq!(shell_root, Some(configured.clone()));
        // niubash#758: the payload root carries the /dev/shm scratch
        // directory from first provisioning.
        assert!(configured.join("dev").join("shm").is_dir());
        // niubash#352: the probe-first provisioning still lays down the
        // whole tree, a re-run over an existing tree is a no-op, and a
        // leaf removed between starts comes back on the next one.
        let provisioned = ["bin", "usr/bin", "usr/local/bin", "etc", "var", "dev/shm"];
        for relative in provisioned {
            assert!(configured.join(relative).is_dir(), "{relative} missing");
        }
        std::fs::remove_dir(configured.join("etc")).unwrap();
        std::fs::remove_dir(configured.join("dev").join("shm")).unwrap();
        assert_eq!(
            prepare_shell_root(Some(&winuxcmd)).unwrap(),
            Some(configured.clone())
        );
        for relative in provisioned {
            assert!(
                configured.join(relative).is_dir(),
                "{relative} not restored"
            );
        }

        let mut env = HashMap::new();
        env.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            configured.to_string_lossy().to_string(),
        );
        let mut session = Session::builder().build().expect("test session builds");
        session
            .variables()
            .set("__RUBASH_SHELL_ROOT", &configured.to_string_lossy());
        assert_eq!(
            process_path_from_shell_path_list("/usr/bin:/bin", &session),
            format!(
                r"{}\usr\bin;{}\bin",
                configured.display(),
                configured.display()
            )
        );
        assert_eq!(
            Session::resolve_shell_path_from_env("/etc", &env),
            configured.join("etc")
        );
        assert_eq!(
            host_path_to_shell_path_with_root(
                &configured.join("etc").to_string_lossy(),
                Some(&configured),
            ),
            "/etc"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn installed_shell_root_is_published_to_the_child_environment() {
        // Mutates the process env (NIU_ROOT): serialize with every other
        // env-touching test (Windows env races — wt61).
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _root_guard = EnvVarGuard::set_value("NIU_ROOT", "");
        let root = unique_temp_dir("niubash-published-root");

        // An absent root leaves the environment alone.
        publish_process_shell_root(None);
        assert!(std::env::var_os("NIU_ROOT").is_none_or(|value| value.is_empty()));

        // A derived root becomes a real process variable, which is what a
        // bundled WinuxCmd applet reads through native_path.cppm::
        // shell_ns::root before it resolves `/usr/bin` in the shell tree.
        publish_process_shell_root(Some(&root));
        assert_eq!(
            std::env::var_os("NIU_ROOT").map(PathBuf::from),
            Some(root.clone())
        );

        // A root the process already carries (MSIX, or a parent session)
        // is never overwritten.
        let other = unique_temp_dir("niubash-other-root");
        publish_process_shell_root(Some(&other));
        assert_eq!(std::env::var_os("NIU_ROOT").map(PathBuf::from), Some(root));

        let _ = std::fs::remove_dir_all(other);
    }

    /// niubash#1144: an all-users install tree refuses unelevated writes.
    /// That refusal may cost one directory's POSIX spelling, never the
    /// session; every other creation failure still fails the start.
    #[test]
    fn shell_root_skeleton_absorbs_only_read_only_tree_refusals() {
        let dir = Path::new(r"C:\Program Files\Niubash\winuxcmd\etc");
        assert!(tolerate_read_only_tree(dir, Ok(())).is_ok());
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::ReadOnlyFilesystem,
        ] {
            assert!(
                tolerate_read_only_tree(dir, Err(std::io::Error::from(kind))).is_ok(),
                "{kind:?} is a read-only tree's refusal and must be absorbed"
            );
        }
        for kind in [
            std::io::ErrorKind::AlreadyExists,
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::Other,
        ] {
            let error = tolerate_read_only_tree(dir, Err(std::io::Error::from(kind))).unwrap_err();
            assert_eq!(error.kind(), kind, "{kind:?} must still fail the start");
        }
    }

    /// A writable root receives every directory of the skeleton the
    /// installer also provisions, and re-provisioning is a no-op.
    #[test]
    fn shell_root_skeleton_provisions_every_listed_directory() {
        let root = unique_temp_dir("niubash-skeleton-root");
        provision_shell_root_skeleton(&root).unwrap();
        for relative in SHELL_ROOT_SKELETON {
            assert!(root.join(relative).is_dir(), "{relative} was not created");
        }
        provision_shell_root_skeleton(&root).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn comspec_is_published_under_its_canonical_spelling() {
        // Mutates the process env (COMSPEC/ComSpec): serialize with every
        // other env-touching test (Windows env races — wt61).
        // Declaration order matters on Windows: the block holds one
        // case-insensitive entry, so the mixed-case guard must drop last to
        // restore the original `ComSpec` spelling (guards drop in reverse
        // declaration order).
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _mixed_guard = EnvVarGuard::unset("ComSpec");
        let _canonical_guard = EnvVarGuard::unset("COMSPEC");

        // No ComSpec at all: nothing is mirrored.
        assert_eq!(comspec_mirror_value(), None);

        // An explicit canonical COMSPEC always wins. It must be written
        // while no entry exists: on Windows the env block keeps the
        // FIRST spelling for a name, so a `set_var("COMSPEC")` issued
        // after a `ComSpec` entry only updates that entry's value and
        // the canonical spelling never materializes — the very trap the
        // retired env-rename design fell into.
        {
            let _explicit = EnvVarGuard::set_value("COMSPEC", r"C:\explicit-993\cmd.exe");
            assert_eq!(comspec_mirror_value(), None);
            let mut session = Session::builder().build().expect("test session builds");
            mirror_comspec_canonical(&mut session);
            assert_eq!(
                session.variables().resolved_value("COMSPEC").as_deref(),
                Some(r"C:\explicit-993\cmd.exe")
            );
        }

        // A mixed-case ComSpec supplies the mirror's value. The process
        // env is never mutated — SetEnvironmentVariableW keeps the first
        // spelling, so the session carries the mirror instead.
        let _comspec_guard = EnvVarGuard::set_value("ComSpec", r"C:\fake-993\cmd.exe");
        assert_eq!(
            comspec_mirror_value().as_deref(),
            Some(r"C:\fake-993\cmd.exe")
        );

        // The session seed gives `$COMSPEC` the import face — exported —
        // while `$ComSpec` stays imported under the same value.
        let mut session = Session::builder().build().expect("test session builds");
        mirror_comspec_canonical(&mut session);
        assert_eq!(
            session.variables().resolved_value("COMSPEC").as_deref(),
            Some(r"C:\fake-993\cmd.exe")
        );
        assert_eq!(
            session.variables().resolved_value("ComSpec").as_deref(),
            Some(r"C:\fake-993\cmd.exe")
        );
        assert!(
            session
                .environment()
                .iter()
                .any(|(name, value)| name == "COMSPEC" && value == r"C:\fake-993\cmd.exe"),
            "the mirrored COMSPEC must be exported, the face an env import carries"
        );
    }

    #[test]
    fn parameter_pattern_removal_wins_before_equals_in_pattern() {
        // The `=` and `\"` inside the pattern body are pattern text, not
        // assignment syntax — rubash parses them natively now.
        let script = r##"line='<rect x="0" fill="#fe0000"/>'; rest=${line#*fill=\"}; printf '%s\n' "${rest%%\"*}""##;
        let script = normalize_native_windows_path_literals(script);

        let mut shell = test_shell(HookConfig::default());
        assert_eq!(shell.execute_script(&script).unwrap(), 0);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("rest")
                .as_deref(),
            Some("#fe0000\"/>")
        );
    }

    #[test]
    fn native_windows_path_literals_are_normalized_before_tokenize() {
        if cfg!(windows) {
            assert_eq!(
                normalize_native_windows_path_literals(r"ls C:\Users\me"),
                r"ls C:\\Users\\me"
            );
            assert_eq!(
                normalize_native_windows_path_literals(r"ls --root=C:\Users\me"),
                r"ls --root=C:\\Users\\me"
            );
            assert_eq!(
                normalize_native_windows_path_literals(r"echo foo\ bar C:\Users\me"),
                r"echo foo\ bar C:\\Users\\me"
            );
            assert_eq!(
                normalize_native_windows_path_literals(r"echo 'C:\Users\me'"),
                r"echo 'C:\Users\me'"
            );
            assert_eq!(
                normalize_native_windows_path_literals(r"echo http:\example"),
                r"echo http:\example"
            );
        } else {
            assert_eq!(
                normalize_native_windows_path_literals(r"ls C:\Users\me"),
                r"ls C:\Users\me"
            );
        }
    }

    #[test]
    fn native_windows_path_literals_survive_rubash_tokenize() {
        if !cfg!(windows) {
            return;
        }

        let line = normalize_native_windows_path_literals(r"ls C:\Users\me; echo C:\Users\me");
        let tokens = tokenize(&line);
        let mut ast = parse(&tokens);
        normalize_cd_windows_drive_args(&mut ast);
        normalize_winuxcmd_slash_drive_args(&mut ast);

        assert_eq!(ast.commands[0].words[1], "C:\x14Users\x14me");
        assert_eq!(ast.commands[1].words[1], "C:\x14Users\x14me");
    }

    #[test]
    fn winuxcmd_slash_drive_args_are_translated_for_path_commands() {
        let tokens = tokenize(
            "ls /c/Users; mktemp /c/Users/test.XXXXXX.tmp; echo /c/Users; RealPath.Exe /c/Users; sha256sum /c/Users/file; ln /c/Users/a /c/Users/b; printf /c/Users; mkdir -p /c/Users/tmp && mktemp /c/Users/tmp/test.XXXXXX.tmp",
        );
        let mut ast = parse(&tokens);
        normalize_winuxcmd_slash_drive_args(&mut ast);

        if cfg!(windows) {
            assert_eq!(ast.commands[0].words[1], "C:/Users");
            assert_eq!(ast.commands[1].words[1], "C:/Users/test.XXXXXX.tmp");
            assert_eq!(ast.commands[2].words[1], "/c/Users");
            assert_eq!(ast.commands[3].words[1], "C:/Users");
            assert_eq!(ast.commands[4].words[1], "C:/Users/file");
            assert_eq!(ast.commands[5].words[1], "C:/Users/a");
            assert_eq!(ast.commands[5].words[2], "C:/Users/b");
            assert_eq!(ast.commands[6].words[1], "/c/Users");
            let and_or_list = ast.commands[7].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words[2], "C:/Users/tmp");
            assert_eq!(
                and_or_list.commands[1].words[1],
                "C:/Users/tmp/test.XXXXXX.tmp"
            );
        } else {
            assert_eq!(ast.commands[0].words[1], "/c/Users");
            assert_eq!(ast.commands[1].words[1], "/c/Users/test.XXXXXX.tmp");
            assert_eq!(ast.commands[2].words[1], "/c/Users");
            assert_eq!(ast.commands[3].words[1], "/c/Users");
            assert_eq!(ast.commands[4].words[1], "/c/Users/file");
            assert_eq!(ast.commands[5].words[1], "/c/Users/a");
            assert_eq!(ast.commands[5].words[2], "/c/Users/b");
            assert_eq!(ast.commands[6].words[1], "/c/Users");
            let and_or_list = ast.commands[7].and_or_list.as_ref().unwrap();
            assert_eq!(and_or_list.commands[0].words[2], "/c/Users/tmp");
            assert_eq!(
                and_or_list.commands[1].words[1],
                "/c/Users/tmp/test.XXXXXX.tmp"
            );
        }
    }

    #[test]
    fn winuxcmd_pattern_operands_are_not_slash_drive_translated() {
        let tokens = tokenize(
            "grep -F \"/h/\" /c/Users/file; grep /h/ /c/Users/file; grep -e /h/ /c/Users/file; grep -f /c/patfile /c/Users/file; grep -A 2 /h/ /c/Users/file; sed /h/d /c/Users/file; awk /h/ /c/Users/file; find /c/Users -name /h/ -print; find /e/ -maxdepth 1",
        );
        let mut ast = parse(&tokens);
        normalize_winuxcmd_slash_drive_args(&mut ast);

        if cfg!(windows) {
            assert_eq!(ast.commands[0].words[2], "/h/");
            assert_eq!(ast.commands[0].words[3], "C:/Users/file");
            assert_eq!(ast.commands[1].words[1], "/h/");
            assert_eq!(ast.commands[1].words[2], "C:/Users/file");
            assert_eq!(ast.commands[2].words[2], "/h/");
            assert_eq!(ast.commands[2].words[3], "C:/Users/file");
            assert_eq!(ast.commands[3].words[2], "C:/patfile");
            assert_eq!(ast.commands[3].words[3], "C:/Users/file");
            assert_eq!(ast.commands[4].words[1], "-A");
            assert_eq!(ast.commands[4].words[2], "2");
            assert_eq!(ast.commands[4].words[3], "/h/");
            assert_eq!(ast.commands[4].words[4], "C:/Users/file");
            assert_eq!(ast.commands[5].words[1], "/h/d");
            assert_eq!(ast.commands[5].words[2], "C:/Users/file");
            assert_eq!(ast.commands[6].words[1], "/h/");
            assert_eq!(ast.commands[6].words[2], "C:/Users/file");
            assert_eq!(ast.commands[7].words[1], "C:/Users");
            assert_eq!(ast.commands[7].words[3], "/h/");
            assert_eq!(ast.commands[8].words[1], "E:/");
        } else {
            assert_eq!(ast.commands[0].words[2], "/h/");
            assert_eq!(ast.commands[0].words[3], "/c/Users/file");
            assert_eq!(ast.commands[3].words[2], "/c/patfile");
            assert_eq!(ast.commands[4].words[3], "/h/");
            assert_eq!(ast.commands[5].words[1], "/h/d");
            assert_eq!(ast.commands[6].words[1], "/h/");
            assert_eq!(ast.commands[7].words[1], "/c/Users");
            assert_eq!(ast.commands[7].words[3], "/h/");
            assert_eq!(ast.commands[8].words[1], "/e/");
        }
    }

    #[test]
    fn filesystem_blind_string_tools_keep_slash_drive_operands_verbatim() {
        // niubash#346(c): dirname/basename never stat their operand, so a
        // POSIX-shaped NAME such as /a/b is display text, not a drive form.
        // The host must not fold it to A:/b before rubash's own mask runs
        // (rubash argv_data_primary_positions exempts the same two tools).
        let tokens = tokenize(
            "dirname /a/b; basename /a/b/c.txt; dirname -z /a/b /usr/bin/seq; dirname a/b",
        );
        let mut ast = parse(&tokens);
        normalize_winuxcmd_slash_drive_args(&mut ast);

        assert_eq!(ast.commands[0].words[1], "/a/b");
        assert_eq!(ast.commands[1].words[1], "/a/b/c.txt");
        assert_eq!(ast.commands[2].words[1], "-z");
        assert_eq!(ast.commands[2].words[2], "/a/b");
        assert_eq!(ast.commands[2].words[3], "/usr/bin/seq");
        assert_eq!(ast.commands[3].words[1], "a/b");
    }

    #[test]
    fn shim_rewrite_preserves_quoted_glob_carriers() {
        // Phase 0 (host-semantic-layer-elimination): the host must not strip
        // rubash's \x11 quoted-glob carrier from token values — the executor
        // decodes it at the argv boundary, and stripping it here made
        // `echo a\*b` glob-expand. Host consumers decode via
        // rubash::decode_to_visible_text instead.
        let mut tokens = tokenize(r"grep a\*b file; echo c\?d");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);
        assert!(ast.commands[0].words[1].contains('\x11'));
        assert!(ast.commands[1].words[1].contains('\x11'));
        assert_eq!(decode_to_visible_text(&ast.commands[0].words[1]), "a*b");
        assert_eq!(decode_to_visible_text(&ast.commands[1].words[1]), "c?d");
    }

    #[test]
    fn interactive_terminal_grep_colors_force_pipeline_final_stage() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("ls -la | grep map");
        rewrite_winuxcmd_command_shims(&mut tokens, true);
        let ast = parse(&tokens);
        let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

        assert_eq!(
            pipeline.stages[1].words,
            vec!["grep.exe", "--color=always", "map"]
        );
    }

    #[test]
    fn interactive_terminal_grep_colors_preserve_explicit_color_choice() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("ls -la | grep --color=never map");
        rewrite_winuxcmd_command_shims(&mut tokens, true);
        let ast = parse(&tokens);
        let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

        assert_eq!(
            pipeline.stages[1].words,
            vec!["grep.exe", "--color=never", "map"]
        );
    }

    #[test]
    fn interactive_terminal_grep_colors_force_grep_exe_pipeline_stage() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("ls -la | grep.exe map");
        rewrite_winuxcmd_command_shims(&mut tokens, true);
        let ast = parse(&tokens);
        let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

        assert_eq!(
            pipeline.stages[1].words,
            vec!["grep.exe", "--color=always", "map"]
        );
    }

    #[test]
    fn interactive_terminal_grep_colors_skip_redirected_stdout() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("ls -la | grep map > out.txt");
        rewrite_winuxcmd_command_shims(&mut tokens, true);
        let ast = parse(&tokens);
        let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

        assert_eq!(pipeline.stages[1].words, vec!["grep.exe", "map"]);
    }

    #[test]
    fn interactive_terminal_grep_colors_force_simple_terminal_grep() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("grep map README.md");
        rewrite_winuxcmd_command_shims(&mut tokens, true);
        let ast = parse(&tokens);

        assert_eq!(
            ast.commands[0].words,
            vec!["grep.exe", "--color=always", "map", "README.md"]
        );
    }

    #[test]
    fn script_grep_rewrite_forces_external_grep_without_color() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("printf \"abc\\n\" | grep -E \"a.+c\"");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);
        let pipeline = ast.commands[0].pipeline_command.as_ref().unwrap();

        // The `+` stays behind rubash's \x11 data carrier until the executor
        // decodes it at the argv boundary; the host sees the transport form.
        assert_eq!(
            pipeline.stages[1].words,
            vec!["grep.exe", "-E", "a.\u{11}+c"]
        );
        assert_eq!(decode_to_visible_text(&pipeline.stages[1].words[2]), "a.+c");
    }

    #[test]
    fn file_commands_are_not_rewritten_or_claimed_as_niubash_builtins() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("rm -rf -- '-p'; cat file; cp src dst");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);

        assert_eq!(ast.commands[0].words, vec!["rm", "-rf", "--", "-p"]);
        assert!(niubash_builtin_words(&ast.commands[0]).is_none());
        assert!(niubash_builtin_words(&ast.commands[1]).is_none());
        assert!(niubash_builtin_words(&ast.commands[2]).is_none());
    }

    #[test]
    fn source_and_file_commands_are_not_claimed_as_niubash_builtins() {
        let mut tokens = tokenize(
            "cat file; chmod +w file; cp src dst; kill -l; mkdir -p dir; mkfifo pipe; pwd; rm -rf dir; rmdir dir; self-update --check; source file; touch file",
        );
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);

        let names: Vec<_> = ast
            .commands
            .iter()
            .map(|command| niubash_builtin_words(command).map(|(name, _)| name))
            .collect();
        assert_eq!(
            names,
            vec![None, None, None, None, None, None, None, None, None, None, None, None,]
        );
    }

    #[test]
    fn self_update_repl_commands_are_not_shell_builtins() {
        let ast = parse(&tokenize("self-update --check; update-niubash --dry-run"));

        let names: Vec<_> = ast
            .commands
            .iter()
            .map(|command| niubash_builtin_words(command).map(|(name, _)| name))
            .collect();
        assert_eq!(names, vec![None, None]);
    }

    /// niubash#574: the probe-memo invalidation trigger sees `hash`/`wpm`
    /// at any command position and ignores them elsewhere.
    #[test]
    fn probe_memo_invalidation_tracks_hash_and_wpm_words() {
        for line in [
            "hash -r",
            "hash",
            "hash -d ls",
            "hash -p /x y",
            "wpm install eza",
            "wpm.exe remove eza",
            "WPM update",
            "ls; hash -d foo | cat",
            "ls && wpm list",
            "PATH=/tmp wpm index update",
        ] {
            assert!(
                line_touches_command_resolution(&tokenize(line)),
                "expected {line:?} to invalidate the probe memo"
            );
        }
        for line in [
            "echo hash",
            "echo wpm install eza",
            "hashish -r",
            "pwpm install eza",
            "ls -la",
            "type hash",
        ] {
            assert!(
                !line_touches_command_resolution(&tokenize(line)),
                "expected {line:?} not to invalidate the probe memo"
            );
        }
    }

    #[test]
    fn file_helpers_stay_on_path_resolution_surface() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("cat file; chmod +x script; cp -R src dst; mkdir -p dir; mkfifo pipe; rm -rf dir; rmdir dir; touch -t 202001010000 file");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);

        assert_eq!(ast.commands[0].words[0], "cat");
        assert_eq!(ast.commands[1].words[0], "chmod");
        assert_eq!(ast.commands[2].words[0], "cp");
        assert_eq!(ast.commands[3].words[0], "mkdir");
        assert_eq!(ast.commands[4].words[0], "mkfifo");
        assert_eq!(ast.commands[5].words[0], "rm");
        assert_eq!(ast.commands[6].words[0], "rmdir");
        assert_eq!(ast.commands[7].words[0], "touch");
        for command in &ast.commands {
            assert!(niubash_builtin_words(command).is_none());
        }
    }

    #[test]
    fn builtin_prefix_does_not_fabricate_file_builtins() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("builtin rm -- '-p'");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);

        assert_eq!(ast.commands[0].words, vec!["builtin", "rm", "--", "-p"]);
        assert!(niubash_builtin_words(&ast.commands[0]).is_none());
    }

    #[test]
    fn setopt_delegates_to_rubash_builtin_surface() {
        let ast = parse(&tokenize(
            "setopt hist_ignore_space; builtin setopt prompt_subst; command unsetopt prompt_subst",
        ));

        assert!(niubash_builtin_words(&ast.commands[0]).is_none());
        assert!(niubash_builtin_words(&ast.commands[1]).is_none());
        assert!(niubash_builtin_words(&ast.commands[2]).is_none());
    }
    #[test]
    fn pwd_delegates_to_rubash_without_winuxcmd_path_dependency() {
        if !cfg!(windows) {
            return;
        }

        let mut tokens = tokenize("pwd; builtin pwd; command pwd");
        rewrite_winuxcmd_command_shims(&mut tokens, false);
        let ast = parse(&tokens);

        assert_eq!(ast.commands[0].words, vec!["pwd"]);
        assert_eq!(ast.commands[1].words, vec!["builtin", "pwd"]);
        assert_eq!(ast.commands[2].words, vec!["command", "pwd"]);
        assert!(niubash_builtin_words(&ast.commands[0]).is_none());
        assert!(niubash_builtin_words(&ast.commands[1]).is_none());
        assert!(niubash_builtin_words(&ast.commands[2]).is_none());
    }

    #[test]
    fn redirected_pwd_uses_rubash_redirection_path() {
        if !cfg!(windows) {
            return;
        }

        let ast = parse(&tokenize("pwd > out.txt"));

        assert!(niubash_builtin_words(&ast.commands[0]).is_none());
    }

    #[test]
    fn interactive_cd_syncs_process_cwd_and_normalizes_pwd() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-cwd-sync");
        let target = temp.join("target");
        std::fs::create_dir_all(&target).unwrap();

        let mut shell = test_shell(HookConfig::default());
        let target_shell_path = shell_display_path(&target);
        let code = shell
            .execute_interactive_line(&format!("cd {}", shell_quote(&target_shell_path)))
            .unwrap();
        assert_eq!(
            code,
            0,
            "cd failed, PWD={:?}, target={target_shell_path}",
            shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .as_deref()
        );

        let completion_cwd = shell
            .completion_state
            .lock()
            .unwrap()
            .current_dir
            .canonicalize()
            .unwrap();
        assert_eq!(
            completion_cwd,
            target.canonicalize().unwrap(),
            "completion cwd did not sync, PWD={:?}",
            shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .as_deref()
        );
        if cfg!(windows) {
            // rubash#556 (P0 #537): $PWD/`pwd` render the POSIX persona form
            // unconditionally — the native-style hatch is retired, and the
            // form must not depend on which route executed the cd.
            let pwd = shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .unwrap_or_default();
            let expected_persona = format!(
                "/{}{}",
                (target_shell_path.as_bytes()[0] as char).to_ascii_lowercase(),
                &target_shell_path[2..]
            );
            assert_eq!(
                pwd, expected_persona,
                "PWD must render the POSIX persona form (rubash#556/#537), got {pwd:?}"
            );
        } else {
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("PWD")
                    .as_deref(),
                Some(target_shell_path.as_str())
            );
        }

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn execute_line_syncs_cd_before_following_windows_child_command() {
        if !cfg!(windows) {
            return;
        }

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-cwd-sequence");
        let start = temp.join("start");
        let target = start.join("target");
        let bin = temp.join("bin");
        let log = temp.join("cwdprobe.txt");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        write_fake_cwd_probe(&bin, &host_display_path(&log));

        // RAII env guards: a panicking assert must not leak this
        // test's PATH/PATHEXT into the shared test process.
        let mut paths = vec![bin.clone()];
        if let Some(old_path) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&old_path));
        }
        let new_path = std::env::join_paths(paths).unwrap();
        let _path_guard = EnvVarGuard::set("PATH", std::path::Path::new(&new_path));
        let _pathext_guard = EnvVarGuard::set_value("PATHEXT", ".COM;.EXE;.BAT;.CMD");
        std::env::set_current_dir(&start).unwrap();

        let mut shell = test_shell(HookConfig::default());
        let code = shell.execute_line("cd target; cwdprobe").unwrap();

        assert_eq!(code, 0);
        let observed = std::fs::read_to_string(&log).unwrap();
        let observed = host_path_to_shell_path(observed.trim());
        let expected = shell_display_path(&target);
        // temp_dir() may spell the fixture root with its 8.3 alias
        // (RUNNER~1) while the child's %CD% reports the long form, so
        // compare the canonicalized directories (the completion-cwd
        // assert above does the same) instead of the spellings.
        let observed_dir = std::path::PathBuf::from(shell_path_to_host_path(&observed));
        assert_eq!(
            observed_dir.canonicalize().unwrap(),
            target.canonicalize().unwrap(),
            "native child cwd mismatch: observed={observed:?}, expected={expected:?}"
        );
        assert!(
            same_shell_dir(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("PWD")
                    .as_deref()
                    .unwrap_or_default(),
                &expected
            ),
            "executor PWD mismatch: {:?}, expected={expected:?}",
            shell
                .session_mut()
                .variables()
                .resolved_value("PWD")
                .as_deref()
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    #[test]
    fn bash_prompt_command_updates_ps1_before_prompt_render() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _columns_guard = EnvVarGuard::set_value("COLUMNS", "80");
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().variables().set(
            "PROMPT_COMMAND",
            "PS1=\"status:$? cols:${COLUMNS:-missing}> \"",
        );
        shell.session_mut().set_last_status(7);

        shell.run_precmd_hooks();

        match &shell.prompt {
            PromptBackend::Bash(prompt) => {
                assert_eq!(prompt.render_prompt_left(), "status:7 cols:80> ");
            }
            _ => panic!("expected Bash prompt backend"),
        }
        assert_eq!(shell.session().last_status(), 7);
    }

    #[test]
    fn one_shot_shell_uses_a_terminal_free_prompt_backend() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let shell = Shell::new_one_shot().expect("one-shot shell should initialize");

        assert!(shell.one_shot);
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));
    }

    #[test]
    fn command_shell_keeps_normal_startup_without_editor_plugins() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let command = Shell::new_for_command().expect("command shell");
        assert!(!command.one_shot);
        assert!(command.completion_state.lock().unwrap().plugins.is_empty());
        drop(command);

        for constructor in [Shell::new, Shell::new_for_stdin_script] {
            let editor = constructor().expect("editor shell");
            assert!(!editor.completion_state.lock().unwrap().plugins.is_empty());
        }
    }

    #[test]
    fn issue562_stdin_fast_shell_skips_repl_only_init() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell =
            Shell::new_for_stdin_script_fast().expect("stdin fast shell should initialize");

        // The #562 fast path carries the same REPL-free construction as a
        // one-shot shell: placeholder prompt backend, no completion scan.
        assert!(shell.one_shot);
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));
        // …but the stdin naming contract is the stdin one, not the -c one:
        // no script name is pre-bound, so the caller binds argv[0] itself
        // (see run_stdin_script's __RUBASH_SCRIPT_NAME binding).
        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SCRIPT_NAME")
            .is_none());
    }

    #[test]
    fn issue562_stdin_full_shell_keeps_repl_capable_init() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell = Shell::new_for_stdin_script().expect("stdin shell should initialize");

        // The full stdin constructor stays promotable to the REPL (-i or a
        // terminal stdio set), so it must NOT take the fast path.
        assert!(!shell.one_shot);
        assert!(shell
            .session_mut()
            .variables()
            .resolved_value("__RUBASH_SCRIPT_NAME")
            .is_none());
    }

    #[test]
    fn bash_ps1_prompt_escapes_render_from_executor_state() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .session_mut()
            .variables()
            .set("PS1", "user:\\u host:\\h dir:\\w \\\\$ ");
        shell.session_mut().variables().set("PS2", "more> ");

        shell.run_precmd_hooks();

        match &shell.prompt {
            PromptBackend::Bash(prompt) => {
                let left = prompt.render_prompt_left();
                assert!(left.contains("user:"), "{left}");
                assert!(left.contains("host:"), "{left}");
                assert!(left.contains("dir:"), "{left}");
                assert!(!left.contains("\\u"), "{left}");
                assert_eq!(prompt.render_prompt_multiline_indicator(), "more> ");
            }
            _ => panic!("expected Bash prompt backend"),
        }
    }

    #[test]
    fn enter_interactive_discards_foreign_inherited_ps1() {
        // unixwin/niubash#117 (reopened): the Git Bash session PS1 exported
        // into child processes must not be adopted by an interactive shell.
        // enter_interactive runs before the startup rc, so discarding there
        // leaves a PS1 set by the user's own rc fully in charge.
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let history_dir = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = history_dir.path().join("first-history");
        shell
            .session_mut()
            .variables()
            .set("PS1", r"\[\033]0;x\007\]`__git_ps1` $ ");

        shell.enter_interactive();

        // The foreign value is gone from the environment, so no prompt path
        // (REPL sync or engine interactive stdin) can expand `__git_ps1`.
        // Entry then seeds the GNU compiled-in default (niubash#672),
        // read back through the same variables face the seed wrote.
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("PS1")
                .as_deref(),
            Some(GNU_DEFAULT_PS1)
        );
        // The shell's own theme backend is untouched by the discard.
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));

        // A PS1 without Git Bash session machinery is user content and must
        // survive into prompt adoption exactly as before.
        let mut plain = test_shell(HookConfig::default());
        plain.history_path = history_dir.path().join("plain-history");
        plain.session_mut().variables().set("PS1", r"\u@\h:\w\$ ");
        plain.enter_interactive();
        assert_eq!(
            plain
                .session_mut()
                .variables()
                .resolved_value("PS1")
                .as_deref(),
            Some(r"\u@\h:\w\$ ")
        );
        plain.sync_bash_prompt_from_env();
        assert!(matches!(plain.prompt, PromptBackend::Bash(_)));
    }

    /// niubash#672: with no PS1 anywhere, interactive entry seeds the
    /// GNU compiled-in default as a plain variable — visible to probes
    /// (`${PS1:+...}`, `declare -p PS1`) — while the product floor
    /// keeps rendering: the seed is not a §14.5 prompt claim. A user
    /// write afterwards claims the slot through the ordinary path.
    #[test]
    fn enter_interactive_seeds_gnu_default_ps1_without_claiming_the_floor() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let history_dir = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = history_dir.path().join("history");
        shell.session_mut().variables().unset("PS1");

        shell.enter_interactive();

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("PS1")
                .as_deref(),
            Some(GNU_DEFAULT_PS1)
        );
        assert!(!shell.prompt_slot_claimed());
        shell.run_precmd_hooks();
        assert!(
            matches!(shell.prompt, PromptBackend::Template(_)),
            "the floor keeps rendering under the seeded default"
        );

        shell.session_mut().variables().set("PS1", "mine> ");
        assert!(shell.prompt_slot_claimed());
        shell.run_precmd_hooks();
        assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
    }

    /// The left prompt the REPL's next editor read renders (one
    /// `prompt_for_display` pass).
    fn issue1125_display_left(shell: &mut Shell) -> String {
        ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
    }

    /// niubash#1125: only a PS1 that still carries the seeded skeleton
    /// once, as a real escape run, splits into floor-decoration halves.
    #[test]
    fn issue1125_split_seeded_ps1_accepts_one_intact_skeleton() {
        assert_eq!(split_seeded_ps1(GNU_DEFAULT_PS1), Some(("", "")));
        assert_eq!(split_seeded_ps1(r"(src9) \s-\v\$ "), Some(("(src9) ", "")));
        // VS Code's wrapper, with the literal ESC/BEL bytes its
        // `$(__vsc_prompt_start)` substitution leaves in the value.
        assert_eq!(
            split_seeded_ps1("\\[\x1b]633;A\x07\\]\\s-\\v\\$ \\[\x1b]633;B\x07\\]"),
            Some(("\\[\x1b]633;A\x07\\]", "\\[\x1b]633;B\x07\\]"))
        );
        // An odd backslash run before the match: `\\` then literal `s-...`.
        assert_eq!(split_seeded_ps1(r"x\\s-\v\$ "), None);
        // An even run is a literal backslash, then the real skeleton.
        assert_eq!(split_seeded_ps1(r"x\\\s-\v\$ "), Some((r"x\\", "")));
        // Two copies compose; they do not wrap.
        assert_eq!(split_seeded_ps1(r"\s-\v\$ \s-\v\$ "), None);
        // No skeleton: an ordinary claim, whatever its prefix looks like.
        assert_eq!(split_seeded_ps1(r"(env) \u@\h:\w\$ "), None);
        assert_eq!(split_seeded_ps1(""), None);
    }

    /// niubash#1125: an additive wrapper around the seeded default — a
    /// Python venv `activate`, then VS Code shell integration's OSC 633
    /// marks around that — keeps the slot unclaimed, and the floor renders
    /// inside the wrapper on both surfaces: the editor's per-pass display
    /// prompt and `self.prompt`, which the no-editing reader prints
    /// directly. Restoring the bare seed (`deactivate`) drops the
    /// decoration; a wrapper-shaped PS1 without the skeleton still claims.
    #[test]
    fn issue1125_venv_and_vscode_wrappers_decorate_floor_prompt() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let history_dir = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = history_dir.path().join("history");
        shell.session_mut().variables().unset("PS1");

        shell.enter_interactive();
        assert!(!shell.prompt_slot_claimed());
        shell.run_precmd_hooks();
        let bare = issue1125_display_left(&mut shell);

        // 1. Python venv activation wraps the seeded PS1.
        shell
            .execute_interactive_line(r#"PS1="(src9) ${PS1:-}""#)
            .unwrap();
        assert!(
            !shell.prompt_slot_claimed(),
            "a venv prefix around the seeded default must keep the floor"
        );
        shell.run_precmd_hooks();
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));
        let rendered = issue1125_display_left(&mut shell);
        assert_eq!(rendered, format!("(src9) {bare}"));
        let direct = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();
        assert_eq!(direct, rendered, "the no-editing reader's surface");

        // 2. VS Code shell integration wraps the prefixed PS1 in OSC 633 A/B.
        shell
            .execute_interactive_line(r#"PS1='\[\e]633;A\a\]'"$PS1"'\[\e]633;B\a\]'"#)
            .unwrap();
        assert!(
            !shell.prompt_slot_claimed(),
            "OSC 633 marks around the venv-wrapped default must keep the floor"
        );
        shell.run_precmd_hooks();
        let rendered = issue1125_display_left(&mut shell);
        assert_eq!(
            rendered,
            format!("\x1b]633;A\x07(src9) {bare}\x1b]633;B\x07"),
            "the marks wrap the floor, readline ignore markers stripped"
        );

        // 3. `deactivate` restores the bare seed: the decoration is gone.
        shell.session_mut().variables().set("PS1", GNU_DEFAULT_PS1);
        assert!(!shell.prompt_slot_claimed());
        shell.run_precmd_hooks();
        assert_eq!(issue1125_display_left(&mut shell), bare);
        let direct = ruline::Prompt::render_prompt_left(&shell.prompt).into_owned();
        assert_eq!(direct, bare);

        // 4. A prefix on a PS1 that dropped the skeleton is a claim.
        shell.session_mut().variables().set("PS1", "(src9) mine> ");
        assert!(shell.prompt_slot_claimed());
        shell.run_precmd_hooks();
        assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
        assert_eq!(issue1125_display_left(&mut shell), "(src9) mine> ");
    }

    /// niubash#1125: the wrapper text is expanded once per prompt pass,
    /// as GNU decodes the whole PS1 once per prompt — a wrapper's
    /// `$((...))`/`$(...)` side effects must not run again when the REPL
    /// takes the pass's display prompt.
    #[test]
    fn issue1125_floor_decoration_expands_once_per_prompt_pass() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let history_dir = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = history_dir.path().join("history");
        shell.session_mut().variables().unset("PS1");
        shell.enter_interactive();

        shell
            .execute_interactive_line(r#"n=0; PS1='[$((n+=1))] '"$PS1""#)
            .unwrap();
        assert!(!shell.prompt_slot_claimed());
        for pass in 1..=2 {
            shell.run_precmd_hooks();
            let rendered = issue1125_display_left(&mut shell);
            assert!(
                rendered.starts_with(&format!("[{pass}] ")),
                "pass {pass}: {rendered:?}"
            );
            assert_eq!(
                shell.session().variable_value("n"),
                Some(pass.to_string()),
                "pass {pass}: the wrapper must expand exactly once"
            );
        }
    }

    /// niubash#1125 on the Windows factory face: `prompt_for_display`
    /// rebuilds the gitbash floor every pass, and the rebuild must carry
    /// the decoration the pass's pre-prompt sync expanded.
    #[cfg(windows)]
    #[test]
    fn issue1125_gitbash_rebuild_carries_the_floor_decoration() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Outside any worktree: the factory face renders without a branch
        // segment and starts no background segment refresh. The guard is
        // declared after the directory so the cwd is restored before the
        // directory is removed.
        let work = tempfile::tempdir().unwrap();
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(work.path()).unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = work.path().join("history");
        let factory = PromptBackend::Bash(BashPrompt::new(String::new(), String::new()));
        shell.floor_prompt = factory.clone();
        shell.prompt = factory;
        shell.gitbash_prompt_active = true;
        shell.session_mut().variables().unset("PS1");
        shell.enter_interactive();
        shell.run_precmd_hooks();
        let bare = issue1125_display_left(&mut shell);
        assert!(
            bare.ends_with("$ ") && !bare.starts_with("(src9)"),
            "the undecorated factory face renders: {bare:?}"
        );

        shell
            .execute_interactive_line(r#"PS1="(src9) ${PS1:-}""#)
            .unwrap();
        shell.run_precmd_hooks();
        let display = shell.prompt_for_display();
        assert!(matches!(display, PromptBackend::Bash(_)));
        let rendered = ruline::Prompt::render_prompt_left(&display).into_owned();
        assert!(
            rendered.starts_with("(src9) ") && rendered.ends_with("$ "),
            "the rebuilt factory face renders inside the wrapper: {rendered:?}"
        );

        shell.session_mut().variables().set("PS1", GNU_DEFAULT_PS1);
        shell.run_precmd_hooks();
        let rendered = issue1125_display_left(&mut shell);
        assert!(!rendered.starts_with("(src9)"), "{rendered:?}");
    }

    /// Defaults-as-floor (design §14.5): a PS1 written *after* interactive
    /// entry — the provenance an enabled framework has when its guarded
    /// loader block runs inside the startup rc — is never eligible for the
    /// #117 foreign-inheritance discard, even when its text happens to
    /// carry Git Bash session markers. The discard is provenance-gated
    /// (inherited env only, once, before any rc); framework recognition
    /// must never grow another content-detector.
    #[test]
    fn framework_ps1_set_after_interactive_entry_is_never_discarded() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let history_dir = tempfile::tempdir().unwrap();
        let mut shell = test_shell(HookConfig::default());
        shell.history_path = history_dir.path().join("history");
        shell.enter_interactive();
        // Simulate a framework theme block sourced from the rc. The value
        // deliberately reuses #117's marker shapes to prove ordering, not
        // content, is the guard.
        shell
            .session_mut()
            .variables()
            .set("PS1", r"\u@\h $MSYSTEM \w `__git_ps1` $ ");
        shell.run_precmd_hooks();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("PS1")
                .as_deref(),
            Some(r"\u@\h $MSYSTEM \w `__git_ps1` $ "),
            "a framework-set PS1 must keep full effect"
        );
        assert!(
            matches!(shell.prompt, PromptBackend::Bash(_)),
            "the claim renders through the bash-compatible channel"
        );
    }

    /// Defaults-as-floor (§14.5): releasing the claim (unset/empty PS1 —
    /// `niu plugin disable`, theme off, plain `unset PS1`) restores the
    /// product floor instead of freezing the last claimed face.
    #[test]
    fn prompt_claim_release_restores_the_floor() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().variables().set("PS1", "claimed-face> ");
        shell.run_precmd_hooks();
        match &shell.prompt {
            PromptBackend::Bash(prompt) => {
                assert_eq!(prompt.render_prompt_left(), "claimed-face> ");
            }
            _ => panic!("expected the claim to render"),
        }

        shell.session_mut().variables().unset("PS1");
        shell.run_precmd_hooks();
        match &shell.prompt {
            PromptBackend::Template(floor) => {
                let left = ruline::Prompt::render_prompt_left(floor).into_owned();
                assert!(!left.contains("claimed-face"), "{left}");
            }
            _ => panic!("expected the product floor after release"),
        }

        // Re-claim after release still wins (claim/release/claim cycle).
        shell.session_mut().variables().set("PS1", "reclaimed> ");
        shell.run_precmd_hooks();
        match &shell.prompt {
            PromptBackend::Bash(prompt) => {
                assert_eq!(prompt.render_prompt_left(), "reclaimed> ");
            }
            _ => panic!("expected re-claim to render"),
        }
    }

    /// Defaults-as-floor (§14.5): PROMPT_COMMAND is a hook, not a claim.
    /// Hook-only frameworks (oh-my-bash's `history` plugin registers
    /// `history -a` without any theme) must not displace the product floor
    /// with a placeholder PS1; the hook still runs every prompt.
    #[test]
    fn hook_only_prompt_command_keeps_the_floor() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .session_mut()
            .variables()
            .set("PROMPT_COMMAND", "NIU_HOOK_RAN=1");

        shell.run_precmd_hooks();

        assert!(
            matches!(shell.prompt, PromptBackend::Template(_)),
            "a hook without PS1 must not claim the prompt slot"
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_HOOK_RAN")
                .as_deref(),
            Some("1"),
            "the hook still ran before the prompt"
        );
    }

    // ---- niubash#592 (S2): per-pass Vcs computation gates ----
    //
    // The acceptance probe of the S2 design (its §6): integer spawn
    // counts only, read off the `read_status` call counter — the
    // prompt's single git spawn point, one call per spawn. Every probe
    // eprintln!s its integers so the numbers land in the test log
    // verbatim. The fixtures drive real git; under the cluster's Wine
    // shim (a `git.exe` answering --version with a marker and serving
    // `status` from a state file) the same tests run with the state
    // file standing in for repository state.

    /// Run `git` in `dir` (fixture plumbing, mirroring git_prompt's
    /// test helper); `false` means git is unusable here and the
    /// fixture must abort quietly.
    #[cfg(windows)]
    fn git_ok(dir: &std::path::Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    /// A one-commit repository whose branch is `branch`.
    #[cfg(windows)]
    fn repo_on_branch(dir: &std::path::Path, branch: &str) -> bool {
        let init = format!("--initial-branch={branch}");
        git_ok(dir, &["init", "--quiet", &init, "."])
            && git_ok(dir, &["commit", "--quiet", "--allow-empty", "-m", "init"])
    }

    /// True when PATH's git is the niubash#592 Wine shim: it answers
    /// --version with a marker and serves `status` from the state file
    /// named by `NIU592_GIT_STATE`.
    #[cfg(windows)]
    fn shim_git_in_use() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).contains("niu592-shim"))
            .unwrap_or(false)
    }

    /// Point the Wine shim's canned `status` at `branch` (clean tree).
    /// A no-op outside shim runs (real git needs no state file).
    #[cfg(windows)]
    fn write_shim_state(branch: &str) {
        if let Ok(state) = std::env::var("NIU592_GIT_STATE") {
            let _ = std::fs::write(
                state,
                format!(
                    "# branch.oid 1111111111111111111111111111111111111111\n\
                     # branch.head {branch}\n"
                ),
            );
        }
    }

    #[cfg(windows)]
    fn segments_shell_with_vcs() -> Shell {
        let mut shell = test_shell(HookConfig::default());
        shell.prompt = PromptBackend::Segments(SegmentPromptAdapter::new(SegmentPrompt::new(
            SegmentPromptConfig {
                left_elements: vec![SegmentId::Vcs],
                right_elements: Vec::new(),
                separator: " ".to_string(),
                prompt_symbol: "$".to_string(),
                preset: None,
            },
        )));
        shell
    }

    #[cfg(windows)]
    fn render_left_of(prompt: &PromptBackend) -> String {
        ruline::Prompt::render_prompt_left(prompt).into_owned()
    }

    /// rubash#2859 host adoption chain: a Shell whose prompt draws
    /// the BackgroundJobs segment renders the count the Session
    /// reports, through the production per-pass path
    /// (`execute_interactive_line` mutates the job table,
    /// `prompt_for_display` stamps the pass's clone from
    /// `Session::background_job_count()`, the prompt renders the
    /// stamp). A background job shows; killed + waited (reaped) it
    /// disappears; a stopped job counts (the state the foreground
    /// ^Z stop lands in — the flip itself is engine behavior, pinned
    /// by the r70 slice-4 PTY pins); a disowned job leaves.
    #[test]
    fn issue2859_background_jobs_segment_follows_session_jobs() {
        let mut shell = test_shell(HookConfig::default());
        shell.prompt = PromptBackend::Segments(SegmentPromptAdapter::new(SegmentPrompt::new(
            SegmentPromptConfig {
                left_elements: vec![SegmentId::BackgroundJobs, SegmentId::PromptChar],
                right_elements: Vec::new(),
                separator: " ".to_string(),
                prompt_symbol: "$".to_string(),
                preset: None,
            },
        )));
        let render = |shell: &mut Shell| {
            ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
        };
        // No jobs: no segment.
        assert!(
            !render(&mut shell).contains("1&"),
            "no jobs → no BackgroundJobs segment"
        );
        // A real background job shows on the next pass.
        shell
            .execute_interactive_line("sleep 30 &")
            .expect("bg line");
        assert!(
            render(&mut shell).contains("1&"),
            "one running background job → segment shows 1&"
        );
        // Kill + wait (the reap): the segment leaves with the job.
        shell
            .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
            .expect("cleanup line");
        assert!(
            !render(&mut shell).contains("1&"),
            "killed + reaped job → no segment"
        );
        // A stopped background job counts (Q-B (a): Stopped is in
        // the counted set, the same set a ^Z-stopped foreground job
        // lands in once the stop flips it to background).
        shell
            .execute_interactive_line("sleep 5 &")
            .expect("bg line");
        shell
            .execute_interactive_line("kill -STOP %1")
            .expect("stop line");
        // The intervening builtin is the observation event that
        // applies the deferred Stopped mark (rubash#1494).
        shell.execute_interactive_line(":").expect("observe line");
        assert!(
            render(&mut shell).contains("1&"),
            "stopped background job → segment shows 1&"
        );
        // Resume + disown: the job leaves the table and the segment.
        // (The disowned `sleep 5` is running again and exits on its
        // own within seconds; nothing is left stopped or tracked.)
        shell
            .execute_interactive_line("kill -CONT %1")
            .expect("cont line");
        shell
            .execute_interactive_line("disown")
            .expect("disown line");
        assert!(
            !render(&mut shell).contains("1&"),
            "disowned job → no segment"
        );
    }

    /// niubash#842: on every platform (this pin is deliberately NOT
    /// windows-gated — the bug was a windows-only body), a worktree-only
    /// edit is invisible to the fingerprint, and ONE interactive line
    /// must land the command-cycle mark that refreshes the segment.
    /// Before the un-gating, the Unix half of this sequence served
    /// "main" forever: no mark, no refresh, no dirty star.
    #[test]
    fn issue842_interactive_line_invalidates_git_prompt_segment() {
        fn git(dir: &std::path::Path, args: &[&str]) -> bool {
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        }
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("tracked.txt"), b"v1").unwrap();
        if !git(
            tmp.path(),
            &["init", "--quiet", "--initial-branch=main", "."],
        ) || !git(tmp.path(), &["add", "tracked.txt"])
            || !git(tmp.path(), &["commit", "--quiet", "-m", "add"])
        {
            return; // git unusable on this machine: abort quietly
        }
        std::env::set_current_dir(tmp.path()).unwrap();
        let key = crate::git_prompt_cache::worktree_key_for(tmp.path()).unwrap();
        // Settle the cold entry: one spawn, clean segment.
        let _ = crate::git_prompt_cache::branch_segment(tmp.path());
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        assert_eq!(
            crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
            Some("main")
        );
        assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
        // A worktree-only edit moves neither HEAD nor the index: the
        // fingerprint cannot see it, and without a cycle mark nothing
        // refreshes.
        std::fs::write(tmp.path().join("tracked.txt"), b"v2").unwrap();
        assert_eq!(
            crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
            Some("main")
        );
        assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
        // One interactive line lands the mark on this platform too:
        // exactly one background refresh, and the star appears.
        let mut shell = test_shell(HookConfig::default());
        shell.execute_interactive_line("true").unwrap();
        let _ = crate::git_prompt_cache::branch_segment(tmp.path());
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        assert_eq!(
            crate::git_prompt_cache::read_status_call_count(&key),
            2,
            "the command cycle costs exactly one refresh after the un-gating"
        );
        assert_eq!(
            crate::git_prompt_cache::branch_segment(tmp.path()).as_deref(),
            Some("main*")
        );
    }

    /// niubash#947: the segments backend is reachable from the shipped
    /// product surface. A `~/.niubashrc` that exports the NIU_PROMPT_*
    /// knobs selects the segment floor through the real startup path
    /// (`Shell::new` → `run_startup_rc` → env sync), and the segment it
    /// configures renders its producer (BackgroundJobs ← the Session's
    /// `background_job_count`, rubash#2859) on the production
    /// `prompt_for_display` pass.
    #[test]
    fn issue947_rc_export_selects_the_segments_floor_prompt() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut names = vec!["PS1"];
        names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
        for name in &names {
            std::env::remove_var(name);
        }
        let temp = unique_temp_dir("niubash-issue947-rc");
        let home = temp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(NIU_RC_FILE),
            "export NIU_PROMPT_STYLE=segments\n\
             export NIU_PROMPT_SEGMENT_PRESET=lean\n\
             export NIU_PROMPT_LEFT_ELEMENTS='backgroundjobs promptchar'\n",
        )
        .unwrap();

        let mut shell = Shell::new().unwrap();
        assert!(
            !matches!(shell.prompt, PromptBackend::Segments(_)),
            "no selection before the rc runs"
        );
        shell.home_dir = home;
        shell.run_startup_rc();
        assert!(
            matches!(shell.prompt, PromptBackend::Segments(_)),
            "the rc's NIU_PROMPT_STYLE=segments must select the segment prompt"
        );
        assert!(matches!(shell.floor_prompt, PromptBackend::Segments(_)));
        assert!(!shell.gitbash_prompt_active);

        let render = |shell: &mut Shell| {
            ruline::Prompt::render_prompt_left(&shell.prompt_for_display()).into_owned()
        };
        assert!(!render(&mut shell).contains("1&"), "no jobs → no segment");
        shell
            .execute_interactive_line("sleep 30 &")
            .expect("bg line");
        assert!(
            render(&mut shell).contains("1&"),
            "the configured BackgroundJobs segment renders in the selected backend"
        );
        shell
            .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
            .expect("cleanup line");
        let _ = std::fs::remove_dir_all(temp);
    }

    /// niubash#947: an interactive export switches the floor from the
    /// next prompt; a PS1 claim still owns the slot (design §14.5) and
    /// releasing it restores the newly selected floor; `unset` returns
    /// to the factory floor.
    #[test]
    fn issue947_interactive_selection_respects_ps1_claims_and_unset() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = vec!["PS1"];
        names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
        for name in &names {
            std::env::remove_var(name);
        }
        let mut shell = test_shell(HookConfig::default());
        shell.execute_interactive_line("unset PS1").unwrap();

        shell
            .execute_interactive_line("export NIU_PROMPT_STYLE=segments")
            .unwrap();
        assert!(matches!(shell.prompt, PromptBackend::Segments(_)));
        assert_eq!(std::env::var("NIU_PROMPT_STYLE").as_deref(), Ok("segments"));

        // A claim displaces the floor; a style change under the claim
        // only rebuilds the floor.
        shell.execute_interactive_line("PS1='claimed> '").unwrap();
        shell.sync_bash_prompt_from_env();
        assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
        shell
            .execute_interactive_line("NIU_PROMPT_STYLE=template")
            .unwrap();
        assert!(matches!(shell.prompt, PromptBackend::Bash(_)));
        assert!(matches!(shell.floor_prompt, PromptBackend::Template(_)));
        shell
            .execute_interactive_line("NIU_PROMPT_STYLE=segments")
            .unwrap();
        assert!(matches!(shell.floor_prompt, PromptBackend::Segments(_)));
        shell.execute_interactive_line("unset PS1").unwrap();
        shell.sync_bash_prompt_from_env();
        assert!(
            matches!(shell.prompt, PromptBackend::Segments(_)),
            "releasing the claim restores the selected floor"
        );

        // Unset: the factory floor returns (gitbash on Windows, the
        // template elsewhere) and the process env is reconciled.
        shell
            .execute_interactive_line("unset NIU_PROMPT_STYLE")
            .unwrap();
        assert!(std::env::var_os("NIU_PROMPT_STYLE").is_none());
        assert!(!matches!(shell.prompt, PromptBackend::Segments(_)));
        assert_eq!(shell.gitbash_prompt_active, cfg!(windows));
    }

    /// niubash#947: one-shot shells never consult the prompt selection
    /// (no prompt, no diagnostics in a `niu -c` run).
    #[test]
    fn issue947_one_shot_shell_ignores_prompt_selection() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&["NIU_PROMPT_STYLE"]);
        std::env::set_var("NIU_PROMPT_STYLE", "segments");
        let mut shell = Shell::new_one_shot().expect("one-shot shell");
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));
        shell.sync_niu_environment_from_engine();
        assert!(matches!(shell.prompt, PromptBackend::Template(_)));
    }

    /// niubash#846: an interactive `export` lands in the session env
    /// only — the per-line re-sync must mirror it into the process
    /// env channels the prompt readers consult, in the SAME session:
    /// a sync-list knob (`NIU_COMPLETION_STYLE`) and an open-family
    /// Custom segment value (`NIU_SEGMENT_*`). Unsetting the segment
    /// value in the session must also un-feed the segment.
    #[test]
    fn issue846_interactive_export_resyncs_prompt_channels() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&[
            "NIU_COMPLETION_STYLE",
            "NIU_SEGMENT_T846",
        ]);
        std::env::remove_var("NIU_COMPLETION_STYLE");
        std::env::remove_var("NIU_SEGMENT_T846");
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_interactive_line("export NIU_COMPLETION_STYLE=gnu NIU_SEGMENT_T846=segval")
            .unwrap();
        assert_eq!(
            std::env::var("NIU_COMPLETION_STYLE").as_deref(),
            Ok("gnu"),
            "the sync-list knob must reach the process env after one interactive line"
        );
        assert_eq!(
            std::env::var("NIU_SEGMENT_T846").as_deref(),
            Ok("segval"),
            "the NIU_SEGMENT_* family must be mirrored after one interactive line"
        );
        shell
            .execute_interactive_line("unset NIU_SEGMENT_T846")
            .unwrap();
        assert!(
            std::env::var("NIU_SEGMENT_T846").is_err(),
            "a session unset must un-feed the Custom segment (reconciled mirror)"
        );
    }

    /// niubash#846: the prompt's duration channels have a real
    /// producer — after a line executes, the precmd pass publishes
    /// the host-measured duration under both historical spellings,
    /// next to the already-produced last-exit-code channel.
    #[test]
    fn issue846_precmd_publishes_measured_command_duration() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&[
            "NIU_CMD_EXEC_TIME_MS",
            "NIU_LAST_COMMAND_DURATION",
            "NIU_LAST_EXIT_CODE",
        ]);
        std::env::remove_var("NIU_CMD_EXEC_TIME_MS");
        std::env::remove_var("NIU_LAST_COMMAND_DURATION");
        let mut shell = test_shell(HookConfig::default());
        assert_eq!(shell.last_command_duration_ms, None, "nothing executed yet");
        shell.execute_interactive_line("false").unwrap();
        assert!(
            shell.last_command_duration_ms.is_some(),
            "executing a line records its measured duration"
        );
        shell.run_precmd_hooks();
        let segment_ms: u64 = std::env::var("NIU_CMD_EXEC_TIME_MS")
            .expect("the segment channel must be published by the precmd pass")
            .parse()
            .expect("the published duration is a plain millisecond count");
        let template_ms: u64 = std::env::var("NIU_LAST_COMMAND_DURATION")
            .expect("the template channel must be published by the precmd pass")
            .parse()
            .expect("the published duration is a plain millisecond count");
        assert_eq!(
            segment_ms, template_ms,
            "both spellings carry the one measurement"
        );
        assert_eq!(
            std::env::var("NIU_LAST_EXIT_CODE").as_deref(),
            Ok("1"),
            "the exit-code channel keeps publishing the real last status"
        );
    }

    /// Probe cells 1+2 (§6) and the §5 rows they cover (first frame,
    /// ordinary pass, repaint storm, completion/resize repaints — all
    /// repaints of the handed-out prompt), under the niubash#685
    /// revision of the S2 contract: a pass never computes and never
    /// waits — the first pass launches ONE background refresh and
    /// renders without the segment, repaints re-read the stamp, and
    /// later passes are cache hits that add zero spawns while the
    /// fingerprint is unchanged and no command cycle intervenes.
    #[cfg(windows)]
    #[test]
    fn issue592_probe_repaint_storm_and_pass_budget() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_on_branch(tmp.path(), "main") {
            return;
        }
        write_shim_state("main");
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(tmp.path()).unwrap();
        let mut shell = segments_shell_with_vcs();
        // Keyed by the worktree as resolved from the process cwd —
        // the same derivation `prompt_for_display` feeds the cache.
        let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

        // Cell 1 / first frame: the cold pass renders without the
        // segment (it does not wait for git), a repaint storm re-reads
        // the stamp, and exactly one background spawn lands the value.
        let prompt = shell.prompt_for_display();
        assert!(
            !render_left_of(&prompt).contains("main"),
            "the cold pass must not wait for the segment"
        );
        for _ in 0..10 {
            let _ = render_left_of(&prompt);
            let _ = ruline::Prompt::render_prompt_right(&prompt);
        }
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let after_storm = crate::git_prompt_cache::read_status_call_count(&key);
        eprintln!("issue592 probe cell1 (#685): after_10_repaints_spawns={after_storm}");
        assert_eq!(after_storm, 1, "one background spawn; repaints never spawn");

        // Cell 2: K further passes, each with its own repaint storm,
        // are cache hits — the total stays at one spawn.
        for k in 2..=4usize {
            let p = shell.prompt_for_display();
            for _ in 0..5 {
                let _ = render_left_of(&p);
            }
            assert!(render_left_of(&p).contains("main"));
            let total = crate::git_prompt_cache::read_status_call_count(&key);
            eprintln!("issue592 probe cell2 (#685): passes={k} total_spawns={total}");
            assert_eq!(total, 1, "pass {k} must be a cache hit");
        }
    }

    /// Probe cell 5 (§6, the §3.4 ordering invariant), as revised by
    /// niubash#685: the S2 shape reflected a hook's repository change
    /// in the SAME pass by computing synchronously after the hooks —
    /// that computation is exactly the per-pass wait #685 removes.
    /// The revised invariant: hooks still run before the pass, the
    /// pass detects the change (the fingerprint under real git, the
    /// command-cycle mark for the hook itself under any git) and
    /// launches ONE background refresh while rendering the cached
    /// value, and the hook's branch is visible from the NEXT pass.
    #[cfg(windows)]
    #[test]
    fn issue592_probe_hook_change_visible_next_pass() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_on_branch(tmp.path(), "main") {
            return;
        }
        write_shim_state("main");
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(tmp.path()).unwrap();
        let mut shell = segments_shell_with_vcs();
        shell.sync_executor_pwd_from_process_cwd();
        let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

        // Settle the cache on the pre-hook value.
        let _ = shell.prompt_for_display();
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let before = shell.prompt_for_display();
        assert!(render_left_of(&before).contains("main"));
        assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);

        // REPL order: hooks first, prompt second. Under the Wine shim
        // the "repository change" is the canned status flipping to the
        // new branch (rewritten by the hook itself, via a builtin so
        // the hook needs no external command); with real git the hook
        // switches branch for real.
        let hook = if shim_git_in_use() {
            let state = std::env::var("NIU592_GIT_STATE").unwrap();
            format!(
                "printf '# branch.oid 1111111111111111111111111111111111111111\\n\
                 # branch.head hooked\\n' > \"{state}\""
            )
        } else {
            "git checkout --quiet -b hooked".to_string()
        };
        shell.session_mut().variables().set("PROMPT_COMMAND", &hook);
        shell.run_precmd_hooks();

        // The pass after the hook renders the cached (pre-hook) value
        // — it never waits — and exactly one background spawn lands
        // the hook's branch for the next pass.
        let prompt = shell.prompt_for_display();
        let left = render_left_of(&prompt);
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let spawns = crate::git_prompt_cache::read_status_call_count(&key);
        eprintln!("issue592 probe cell5 (#685): total_spawns={spawns} pass_after_hook={left:?}");
        assert_eq!(
            spawns, 2,
            "the hook cycle costs exactly one background spawn"
        );
        assert!(
            left.contains("main") && !left.contains("hooked"),
            "the pass after the hook serves the cached value: {left:?}"
        );
        let next = shell.prompt_for_display();
        assert!(
            render_left_of(&next).contains("hooked"),
            "the hook's branch is visible from the next pass"
        );
        assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 2);
    }

    /// §5 rows "empty Enter" / "prompt Ctrl+C": both return to the
    /// loop top and take a fresh prompt with no command cycle in
    /// between (repl.rs: the empty-line `continue`, the CtrlC branch's
    /// `continue` — neither reaches `execute_interactive_line`), so
    /// consecutive passes with nothing between them are their exact
    /// shape. Under niubash#685 they are all cache hits: the first
    /// pass's one background spawn is the only one. (The S2-era
    /// expectation — each such pass computes once — is superseded; a
    /// command that DID run, even one interrupted mid-flight, goes
    /// through the command-cycle mark instead and costs one
    /// background refresh, pinned in git_prompt's own tests.)
    #[cfg(windows)]
    #[test]
    fn issue592_consecutive_passes_hit_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_on_branch(tmp.path(), "main") {
            return;
        }
        write_shim_state("main");
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(tmp.path()).unwrap();
        let mut shell = segments_shell_with_vcs();
        let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
        for m in 1..=3usize {
            let p = shell.prompt_for_display();
            let _ = render_left_of(&p);
            assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
                std::time::Duration::from_secs(30)
            ));
            let total = crate::git_prompt_cache::read_status_call_count(&key);
            eprintln!("issue592 probe empty-enter shape (#685): passes={m} total_spawns={total}");
            assert_eq!(total, 1, "pass {m} must be served by the one landing");
        }
        let p = shell.prompt_for_display();
        assert!(render_left_of(&p).contains("main"));
    }

    /// Probe cell 3 (§6) / §5 "outside a repository" row: no pass and
    /// no repaint ever spawns, and the segment stays empty. (Under
    /// #685 the count is keyed by resolved worktree; outside a
    /// repository there is none — `find_worktree` short-circuits
    /// before the cache or the spawn point can be reached, which the
    /// `None` key pins structurally.)
    #[cfg(windows)]
    #[test]
    fn issue592_outside_repository_never_spawns() {
        let tmp = tempfile::tempdir().unwrap();
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(tmp.path()).unwrap();
        let mut shell = segments_shell_with_vcs();
        assert!(crate::git_prompt_cache::worktree_key_for(tmp.path()).is_none());
        for _ in 0..3 {
            let p = shell.prompt_for_display();
            for _ in 0..4 {
                let _ = render_left_of(&p);
            }
            assert_eq!(render_left_of(&p), "");
        }
        let total = crate::git_prompt::read_status_call_count(tmp.path());
        eprintln!("issue592 probe cell3: outside_repo_total_spawns={total}");
        assert_eq!(total, 0, "outside a repository nothing may spawn");
    }

    /// Probe cell 4 (§6) and the §5 "cd" row, under niubash#685: the
    /// root and a subdirectory of one repository share the root's
    /// cache entry (the key is the resolved worktree), so the
    /// subdirectory pass is a hit at no extra spawn; moving to
    /// another repository is cold there — the first pass renders
    /// without the segment, one background spawn lands it, and the
    /// next pass shows it.
    #[cfg(windows)]
    #[test]
    fn issue592_subdir_matches_root_and_cd_recomputes_next_pass() {
        let repo_a = tempfile::tempdir().unwrap();
        if !repo_on_branch(repo_a.path(), "main") {
            return;
        }
        let repo_b = tempfile::tempdir().unwrap();
        if !repo_on_branch(repo_b.path(), "other") {
            return;
        }
        let sub = repo_a.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        write_shim_state("main");
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = segments_shell_with_vcs();

        std::env::set_current_dir(repo_a.path()).unwrap();
        let key_a = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
        let _ = shell.prompt_for_display();
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let at_root = render_left_of(&shell.prompt_for_display());
        let after_root = crate::git_prompt::read_status_call_count(&key_a);
        std::env::set_current_dir(&sub).unwrap();
        let at_sub = render_left_of(&shell.prompt_for_display());
        let after_sub = crate::git_prompt::read_status_call_count(&key_a);
        eprintln!(
            "issue592 probe cell4 (#685): root_spawns={after_root} subdir_spawns={after_sub} \
             identical={}",
            at_root == at_sub
        );
        assert_eq!(after_root, 1);
        assert_eq!(after_sub, 1, "the subdirectory pass is a cache hit");
        assert_eq!(at_root, at_sub, "same repository, same segment");
        assert!(at_root.contains("main"));

        write_shim_state("other");
        std::env::set_current_dir(repo_b.path()).unwrap();
        let key_b = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();
        let cold_b = render_left_of(&shell.prompt_for_display());
        assert!(
            !cold_b.contains("other"),
            "the first pass in a new repository does not wait: {cold_b:?}"
        );
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        let at_b = render_left_of(&shell.prompt_for_display());
        let total_b = crate::git_prompt::read_status_call_count(&key_b);
        eprintln!("issue592 probe cd row (#685): repo_b_spawns={total_b} segment_b={at_b:?}");
        assert_eq!(total_b, 1, "the cd costs exactly one background spawn");
        assert!(at_b.contains("other"), "{at_b:?}");
        assert_eq!(crate::git_prompt::read_status_call_count(&key_a), 1);
    }

    /// niubash#352: the factory floor face no longer reads the git
    /// segment while the shell is constructed. A full-constructor shell
    /// that never renders a prompt — `niu script.sh`, the `bash script`
    /// face git hooks reach, the stdin route — spawns no `git status`
    /// (in a console-less session that probe also took a console of its
    /// own), and the REPL's interactive entry still warms the cache
    /// exactly once, so the first prompt shows the branch.
    #[cfg(windows)]
    #[test]
    fn issue352_constructor_spawns_no_git_probe_until_interactive_entry() {
        let tmp = tempfile::tempdir().unwrap();
        if !repo_on_branch(tmp.path(), "main") {
            return;
        }
        write_shim_state("main");
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = vec!["PS1"];
        names.extend_from_slice(crate::config::PROMPT_SELECTION_ENVS);
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&names);
        for name in &names {
            std::env::remove_var(name);
        }
        let _cwd_guard = CwdGuard::capture();
        std::env::set_current_dir(tmp.path()).unwrap();
        let key = crate::git_prompt::worktree_key_for(&std::env::current_dir().unwrap()).unwrap();

        let mut shell = Shell::new().unwrap();
        assert!(shell.gitbash_prompt_active, "the factory floor face");
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        assert_eq!(
            crate::git_prompt_cache::read_status_call_count(&key),
            0,
            "constructing the shell must not probe git"
        );

        shell.enter_interactive();
        assert!(crate::git_prompt_cache::wait_for_segment_cache_idle(
            std::time::Duration::from_secs(30)
        ));
        assert_eq!(
            crate::git_prompt_cache::read_status_call_count(&key),
            1,
            "interactive entry warms the cache exactly once"
        );
        let first = render_left_of(&shell.prompt_for_display());
        assert!(
            first.contains("main"),
            "the first prompt finds the warmed segment: {first:?}"
        );
        assert_eq!(crate::git_prompt_cache::read_status_call_count(&key), 1);
    }

    /// starship's claim shape (src/init/starship.bash): PROMPT_COMMAND names
    /// a precmd function that assigns PS1 itself. Because the hook runs
    /// before the backend sync, the PS1 claim is visible in the same render
    /// cycle — the floor steps aside on the very first starship prompt.
    #[test]
    fn starship_style_precmd_hook_claims_via_ps1_same_cycle() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_line("starship_precmd() { PS1='starship-face> '; }")
            .unwrap();
        shell
            .execute_line("PROMPT_COMMAND=starship_precmd")
            .unwrap();

        shell.run_precmd_hooks();

        match &shell.prompt {
            PromptBackend::Bash(prompt) => {
                assert_eq!(prompt.render_prompt_left(), "starship-face> ");
            }
            _ => panic!("expected starship's PS1 claim to render"),
        }
    }

    #[test]
    fn bash_ps0_runs_before_interactive_command() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        // GNU subst.c:9050 parameter_brace_substring returns NULL before
        // verify_substring_values evaluates the offset when the parameter
        // is unset, so the offset's arithmetic assignment never runs for
        // an unset STARSHIP_START_TIME (rubash#3024 carries the same
        // short-circuit: an unset variable's offsets are never expanded).
        // The parameter must be set — even to a sentinel — for the offset
        // to be evaluated at all; without this preset the PS0 expansion
        // leaves the variable unset and the assertion below reads None.
        shell
            .session_mut()
            .variables()
            .set("STARSHIP_START_TIME", "0");
        shell.session_mut().variables().set(
            "PS0",
            "${STARSHIP_START_TIME:$((STARSHIP_START_TIME=12345,0)):0}",
        );

        assert_eq!(shell.execute_interactive_line(":").unwrap(), 0);

        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("STARSHIP_START_TIME")
                .as_deref(),
            Some("12345")
        );
    }

    /// unixwin/niubash#190: PS0's decoded output must go to the stderr
    /// channel (GNU eval.c:176 writes stderr), with stdout left untouched —
    /// `cmd 2>/dev/null` drops the PS0 bytes while `cmd > file` stays clean.
    #[test]
    fn bash_ps0_expansion_targets_stderr_and_stdout_stays_clean() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().variables().set("PS0", "PS0-EXPANDED ");

        // Arm the capture, run one interactive line, then disarm — on panic
        // too, so the thread-local never leaks into a later test.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            CHANNEL_CAPTURE.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
            shell.execute_interactive_line(":").unwrap();
        }));
        let captured = CHANNEL_CAPTURE.with(|slot| slot.borrow_mut().take());
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
        let captured = captured.expect("capture disarmed");

        assert!(
            captured
                .iter()
                .all(|(channel, _)| *channel == ShellChannel::Stderr),
            "PS0 expansion must never write the stdout channel: {captured:?}"
        );
        assert_eq!(
            captured,
            vec![(ShellChannel::Stderr, b"PS0-EXPANDED ".to_vec())],
            "decoded PS0 bytes land on stderr exactly once"
        );
    }

    #[test]
    fn restricted_startup_finishes_before_greeting_and_precmd_hooks() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let temp = unique_temp_dir("niubash-restricted-hooks");
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join(NIU_RC_FILE), "cd .\nSTARTUP_CD=$?\n").unwrap();
        let mut shell = test_shell(HookConfig {
            greeting: std::rc::Rc::from(vec!["cd .; GREETING_CD=$?".into()]),
            precmd: std::rc::Rc::from(vec!["cd .; PRECMD_CD=$?".into()]),
            ..HookConfig::default()
        });
        shell.home_dir = temp.clone();
        let invocation = rubash::invocation::ShellInvocation::parse(&["-r".into()]).unwrap();
        shell.apply_invocation_before_startup(&invocation).unwrap();
        shell.run_startup_rc();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("STARTUP_CD")
                .as_deref(),
            Some("0")
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("GREETING_CD")
                .as_deref(),
            Some("1")
        );
        shell.run_precmd_hooks();
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("PRECMD_CD")
                .as_deref(),
            Some("1")
        );
        // niubash#863 GAP-12: finish_startup now runs the Session
        // face, which retains the invocation (no host take
        // anymore); the observable is that restrictions are live
        // after the startup chain, and a second finish is a no-op
        // (the face is idempotent).
        assert_eq!(
            shell.session_mut().options().get("restricted"),
            Some(true),
            "restrictions are live after the startup chain"
        );
        shell.finish_startup();
        assert_eq!(
            shell.session_mut().options().get("restricted"),
            Some(true),
            "a second finish is a no-op (GAP-12 idempotence)"
        );
        std::fs::remove_dir_all(temp).unwrap();
    }

    /// niubash#863 GAP-12: the apply face writes the LIVE shape —
    /// `applied_invocation_shape()` is the applied invocation,
    /// while the declared `invocation_shape()` is still the
    /// construction-time declaration (a test shell declares
    /// nothing). The host classification follows the applied
    /// login half, and the carrier projection is written.
    #[test]
    fn issue863_gap12_apply_live_read_pairing() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        // Declared shape before any apply: the construction-time
        // declaration (nothing declared).
        let declared = shell.session_mut().invocation_shape();
        assert!(!declared.interactive);
        assert!(!declared.login);

        let invocation =
            rubash::invocation::ShellInvocation::parse(&["-i".into(), "-l".into()]).unwrap();
        shell.apply_invocation_before_startup(&invocation).unwrap();

        // Live shape is the applied invocation, not the declaration.
        let live = shell.session_mut().applied_invocation_shape();
        assert!(live.interactive, "applied shape is interactive");
        assert!(live.login, "applied shape is login");
        // Declared shape is untouched by the apply.
        let declared_after = shell.session_mut().invocation_shape();
        assert_eq!(
            declared_after, declared,
            "apply does not rewrite the declaration"
        );
        // Host classification follows the applied login half.
        assert!(shell.login_shell_active());
        // Carrier projection written by the apply.
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_LOGIN_SHELL")
                .as_deref(),
            Some("1")
        );
    }

    /// niubash#863 GAP-12: the restore arm rides
    /// `Session::remove_env` — a marked login carrier is removed
    /// (env entry + typed login flag both clear) and a recorded
    /// value is restored through the set arm.
    #[test]
    fn issue863_gap12_restore_arm_removes_carrier() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        shell.session_mut().mark_login_shell();
        assert!(
            shell.session_mut().applied_invocation_shape().login,
            "mark arms the typed login flag"
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_LOGIN_SHELL")
                .as_deref(),
            Some("1")
        );

        restore_executor_env(shell.session_mut(), "__RUBASH_LOGIN_SHELL", None);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_LOGIN_SHELL")
                .as_deref(),
            None,
            "restore arm removes the carrier"
        );
        assert!(
            !shell.session_mut().applied_invocation_shape().login,
            "restore arm clears the typed login flag"
        );

        restore_executor_env(
            shell.session_mut(),
            "__RUBASH_LOGIN_SHELL",
            Some("1".to_string()),
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("__RUBASH_LOGIN_SHELL")
                .as_deref(),
            Some("1"),
            "restore arm reinstates a recorded value"
        );
    }

    /// niubash#863 GAP-12: the construction scrub rides
    /// `Session::remove_env` — a parent session's exported shape
    /// carriers never survive construction: the env entries are
    /// gone and the typed flags stay clear. Process env is
    /// restored on every path (panic included).
    #[test]
    fn issue863_gap12_construction_scrub_removes_inherited_carriers() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let old_login = std::env::var("__RUBASH_LOGIN_SHELL").ok();
        let old_interactive = std::env::var("__RUBASH_INTERACTIVE").ok();
        std::env::set_var("__RUBASH_LOGIN_SHELL", "1");
        std::env::set_var("__RUBASH_INTERACTIVE", "1");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut shell = Shell::new().unwrap();
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("__RUBASH_LOGIN_SHELL")
                    .as_deref(),
                None,
                "inherited login carrier is scrubbed at construction"
            );
            assert_eq!(
                shell
                    .session_mut()
                    .variables()
                    .resolved_value("__RUBASH_INTERACTIVE")
                    .as_deref(),
                None,
                "inherited interactive carrier is scrubbed at construction"
            );
            let live = shell.session_mut().applied_invocation_shape();
            assert!(!live.login, "scrubbed session is not login");
            assert!(!live.interactive, "scrubbed session is not interactive");
        }));
        match old_login {
            Some(value) => std::env::set_var("__RUBASH_LOGIN_SHELL", value),
            None => std::env::remove_var("__RUBASH_LOGIN_SHELL"),
        }
        match old_interactive {
            Some(value) => std::env::set_var("__RUBASH_INTERACTIVE", value),
            None => std::env::remove_var("__RUBASH_INTERACTIVE"),
        }
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    /// niubash#863 GAP-13: `Shell::register_macro_binding` rides
    /// `Session::register_binding` — the macro lands in the same
    /// registry the `bind` builtin writes, so a `bind_view` taken
    /// afterwards shows the entry (keymap resolved, kind
    /// round-trips) and the generation moved by exactly one.
    /// Re-registering the same sequence replaces in place and bumps
    /// the generation again; an empty keyseq is refused with no
    /// generation move.
    #[test]
    fn issue863_gap13_register_macro_binding_reads_back_through_bind_view() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let mut shell = test_shell(HookConfig::default());
        let before = shell.session().bind_view().generation;
        assert!(shell.register_macro_binding("\\C-t", "PLUGIN-TEXT", "emacs-standard"));
        let view = shell.session().bind_view();
        assert_eq!(
            view.generation,
            before + 1,
            "one registration bumps the generation once"
        );
        let entry = view
            .entries
            .iter()
            .find(|e| e.keyseq == "\\C-t")
            .expect("registered macro reads back through bind_view");
        assert_eq!(entry.keymap, "emacs-standard");
        assert_eq!(
            entry.kind,
            BindKindView::Macro {
                text: "PLUGIN-TEXT".to_string()
            },
            "macro kind round-trips through the face"
        );

        // Re-register: replace in place, generation +1 again.
        assert!(shell.register_macro_binding("\\C-t", "PLUGIN-TEXT-2", "emacs-standard"));
        let view = shell.session().bind_view();
        assert_eq!(view.generation, before + 2);
        let found: Vec<_> = view
            .entries
            .iter()
            .filter(|e| e.keyseq == "\\C-t")
            .collect();
        assert_eq!(
            found.len(),
            1,
            "re-register replaces in place, no duplicate"
        );
        assert_eq!(
            found[0].kind,
            BindKindView::Macro {
                text: "PLUGIN-TEXT-2".to_string()
            }
        );

        // Empty keyseq refused, generation untouched.
        assert!(!shell.register_macro_binding("", "NOPE", "emacs-standard"));
        assert_eq!(shell.session().bind_view().generation, before + 2);
    }

    /// niubash#863 GAP-13: `Session::initialize_readline` reads the
    /// inputrc once — a second call after the file changed is a
    /// no-op (re-reading is the separate `bind -f` route). Pinned
    /// through the host's `load_engine_bindings` call site, which is
    /// the production caller: the first load installs the file's
    /// macro, the second load (after an edit) leaves the registry
    /// exactly as it was.
    #[test]
    fn issue863_gap13_initialize_readline_second_call_is_noop() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();

        let temp = tempfile::tempdir().unwrap();
        let inputrc = temp.path().join("inputrc");
        std::fs::write(&inputrc, "\"\\C-t\": \"INPUTRC-V1\"\n").unwrap();
        let _inputrc_guard = EnvVarGuard::set("INPUTRC", &inputrc);

        let mut shell = test_shell(HookConfig::default());
        shell.load_engine_bindings();
        let view = shell.session().bind_view();
        assert_eq!(
            view.entries
                .iter()
                .find(|e| e.keyseq == "\\C-t")
                .map(|e| &e.kind),
            Some(&BindKindView::Macro {
                text: "INPUTRC-V1".to_string()
            }),
            "first load installs the inputrc macro"
        );
        let generation = view.generation;
        // Rewrite the file, then load again: the second initialize
        // is a no-op, the registry must not move.
        std::fs::write(&inputrc, "\"\\C-t\": \"INPUTRC-V2\"\n").unwrap();
        shell.load_engine_bindings();
        let view = shell.session().bind_view();
        assert_eq!(
            view.generation, generation,
            "second load must not re-read the file"
        );
        assert_eq!(
            view.entries
                .iter()
                .find(|e| e.keyseq == "\\C-t")
                .map(|e| &e.kind),
            Some(&BindKindView::Macro {
                text: "INPUTRC-V1".to_string()
            }),
            "the first file's macro survives the second load"
        );
    }

    /// niubash#863 GAP-13: `Session::is_known_keymap` is the plain
    /// membership test the `[keymap]` parser consults — all eight GNU
    /// names pass, and lookalikes (case, affixes, the normalized
    /// `vi-movement`, empty) fail. No alias folding happens here:
    /// folding belongs to the register path inside the engine.
    #[test]
    fn issue863_gap13_is_known_keymap_true_and_false_sets() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let shell = test_shell(HookConfig::default());
        for name in [
            "emacs",
            "emacs-standard",
            "emacs-meta",
            "emacs-ctlx",
            "vi",
            "vi-move",
            "vi-command",
            "vi-insert",
        ] {
            assert!(
                shell.session().is_known_keymap(name),
                "{name} is a known keymap"
            );
        }
        for name in [
            "",
            "VI",
            "Vi-Insert",
            "emacs-standard ",
            " emacs",
            "bogus",
            "vi-movement",
        ] {
            assert!(
                !shell.session().is_known_keymap(name),
                "{name} must not be a known keymap"
            );
        }
    }

    /// niubash#422: on the login posix face (`sh -l -i`), an `exit` in the
    /// `$ENV` file ends the startup BEFORE the login tail — greeting hooks
    /// (and the completion sync) must not run after the file already ended
    /// the invocation. GNU 5.3.0 oracle (WSL `sh -l -i`, $ENV = "echo
    /// ENV-RAN; exit 7"): the marker prints, the shell exits 7, the first
    /// prompt never renders (the no-exit control does render it). The same
    /// early return the profile and rc exit paths take.
    #[test]
    fn login_posix_env_exit_skips_the_greeting_startup_tail() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let env_file = temp.path().join("env422.src");
        std::fs::write(&env_file, "export ENV_RAN=$((2+3))\nexit 7\n").unwrap();
        let mut shell = test_shell(HookConfig {
            greeting: std::rc::Rc::from(vec!["export GREETING_RAN=$((6*7))".into()]),
            ..HookConfig::default()
        });
        shell.home_dir = temp.path().to_path_buf();
        // The `sh -l -i` shape: posix mode (invoked as sh) plus the
        // host login classification, REPL dispatch (the greeting tail
        // only runs with repl). rubash#2129: the classification is
        // host state (`own_login_shell`), not the env carrier this
        // test used to plant.
        shell
            .session_mut()
            .variables()
            .set("__RUBASH_POSIX_MODE", "1");
        shell.own_login_shell = true;
        shell
            .session_mut()
            .variables()
            .set("ENV", &env_file.to_string_lossy());
        let exit = shell.run_startup_files(true);
        assert_eq!(
            exit,
            Some(7),
            "the ENV file's exit status is the startup status"
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("ENV_RAN")
                .as_deref(),
            Some("5"),
            "the ENV file itself ran"
        );
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("GREETING_RAN")
                .as_deref(),
            None,
            "no greeting hook may run after the ENV exit jump"
        );
        assert_ne!(
            shell
                .session_mut()
                .variables()
                .resolved_value("NIU_REPL_STARTUP")
                .as_deref(),
            Some("1"),
            "the REPL startup marker must not leak past the jump"
        );
    }

    /// Control for the jump above: the same face WITHOUT the ENV exit still
    /// runs the greeting tail (the guard is the exit jump, not the face).
    #[test]
    fn login_posix_env_without_exit_still_runs_the_greeting_tail() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let env_file = temp.path().join("env422ctl.src");
        std::fs::write(&env_file, "export ENV_RAN=$((2+3))\n").unwrap();
        let mut shell = test_shell(HookConfig {
            greeting: std::rc::Rc::from(vec!["export GREETING_RAN=$((6*7))".into()]),
            ..HookConfig::default()
        });
        shell.home_dir = temp.path().to_path_buf();
        shell
            .session_mut()
            .variables()
            .set("__RUBASH_POSIX_MODE", "1");
        // rubash#2129: host login classification, not the env carrier.
        shell.own_login_shell = true;
        shell
            .session_mut()
            .variables()
            .set("ENV", &env_file.to_string_lossy());
        let exit = shell.run_startup_files(true);
        assert_eq!(exit, None);
        assert_eq!(
            shell
                .session_mut()
                .variables()
                .resolved_value("GREETING_RAN")
                .as_deref(),
            Some("42")
        );
    }

    #[test]
    fn interactive_list_and_alias_exits_record_session_jump() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // `;`-bearing submissions take the engine's grouped reader route:
        // the grouped driver reports the top-level unwind (niubash R1).
        assert_eq!(shell.execute_interactive_line("true; exit 3").unwrap(), 3);
        assert_eq!(shell.take_session_exit_jump(), Some(3));

        // An alias expanding to `exit` reaches the same reader route.
        shell.execute_interactive_line("alias bye=exit").unwrap();
        assert_eq!(shell.take_session_exit_jump(), None);
        assert_eq!(shell.execute_interactive_line("bye 3").unwrap(), 3);
        assert_eq!(shell.take_session_exit_jump(), Some(3));

        // A plain successful line leaves no jump behind.
        assert_eq!(shell.execute_interactive_line("echo alive").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn interactive_function_exit_jumps_but_subshell_and_echo_do_not() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // Two-line form: the definition carries no jump, the bare call runs
        // through execute_ast and the body's `exit` unwinds to the top.
        shell.execute_interactive_line("f(){ exit 4; }").unwrap();
        assert_eq!(shell.take_session_exit_jump(), None);
        assert_eq!(shell.execute_interactive_line("f").unwrap(), 4);
        assert_eq!(shell.take_session_exit_jump(), Some(4));

        // GNU's subshell boundary contains the jump (verified bash:
        // `(exit 3)` leaves the interactive session running).
        assert_eq!(shell.execute_interactive_line("(exit 5)").unwrap(), 5);
        assert_eq!(shell.take_session_exit_jump(), None);

        // `echo exit` is just a command whose argument happens to be the
        // word `exit`.
        assert_eq!(shell.execute_interactive_line("echo exit").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn interactive_diagnosed_and_parse_error_shapes_keep_the_session() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // bash 5.3: `exit abc` reports `numeric argument required` and the
        // command fails with 2 while the shell continues (rubash pins the
        // 5.3 probe D semantics) — no unwind, no session end.
        assert_eq!(shell.execute_interactive_line("exit abc").unwrap(), 2);
        assert_eq!(shell.take_session_exit_jump(), None);

        // GNU CHECK_HELPOPT: `exit --help` prints the help and reports the
        // usage status from the builtin itself, without jumping.
        let code = shell.execute_interactive_line("exit --help").unwrap();
        assert_eq!(code, 2);
        assert_eq!(shell.take_session_exit_jump(), None);

        // An interactive syntax error discards its group only and the
        // session keeps running (eval.c:202-205) — the parse-abort
        // ExitCode(2) must not read as an exit jump.
        let code = shell.execute_interactive_line("echo )bad").unwrap();
        assert_eq!(code, 2);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    /// niubash#863 (slice 2): the reader batch's stop semantics, pinned
    /// per outcome class. Since GAP-1 (rubash#2795) the mapping under
    /// test is the classification-based one: `execute_interactive_reader_batch`
    /// consumes the grouped driver's published classification and stops
    /// iff `stop.is_some()` (see the migration note on that fn). These
    /// pins lock the values that mapping produces per outcome class,
    /// and they fail if the submissions below stop taking the grouped
    /// route or the route's classification drifts. The parse-error
    /// pins double as the route proof: the host's plain parse route
    /// drops the stray `)` and would run the line with status 0
    /// instead of discarding the group at status 2.
    #[test]
    fn issue863_reader_batch_parse_error_discards_group_and_keeps_session() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // Errexit off: a syntax error in a `;` batch discards the
        // failing group and ends the submission at 2; the session
        // keeps running (the driver's parse-abort arm: the
        // classification's stop stays None).
        let code = shell
            .execute_interactive_line("echo ok; echo )bad")
            .unwrap();
        assert_eq!(code, 2);
        assert_eq!(shell.take_session_exit_jump(), None);
        assert_eq!(shell.execute_interactive_line("echo alive").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn issue863_reader_batch_errexit_break_ends_the_session() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // Control: the same batch with errexit off runs to completion.
        assert_eq!(
            shell.execute_interactive_line("false; echo ran").unwrap(),
            0
        );
        assert_eq!(shell.take_session_exit_jump(), None);

        assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
        // The failing first command now breaks the batch (ERREXIT):
        // the grouped driver's classification adjudicates the stop
        // as ErrexitBreak and the REPL must end the session with the
        // failing status instead of prompting again.
        assert_eq!(
            shell
                .execute_interactive_line("false; echo unreachable")
                .unwrap(),
            1
        );
        assert_eq!(shell.take_session_exit_jump(), Some(1));
    }

    #[test]
    fn issue863_reader_batch_exit_under_errexit_keeps_jump_and_status() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
        // A real `exit` with a nonzero status under armed errexit
        // classifies as ExitJump — the jump outranks the errexit
        // verdict in the driver's decomposition (GAP-1) — and the
        // session ends, with the exit's own status (rubash#2535: the
        // jump payload, not the crossed traps' restored `$?`).
        assert_eq!(shell.execute_interactive_line("true; exit 3").unwrap(), 3);
        assert_eq!(shell.take_session_exit_jump(), Some(3));
    }

    #[test]
    fn issue863_reader_batch_inverted_last_command_is_errexit_exempt() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
        // GNU execute_cmd.c:652-656: `! CMD` gains CMD_IGNORE_RETURN
        // under errexit — the batch ends with the inverted status 1
        // and the session lives. The exemption is applied inside the
        // engine's shared errexit verdict (the classification carries
        // `last_inverted` as a reported fact); a host-side
        // reconstruction of the stop bool from status + errexit alone
        // would end the session here — which is why the host consumes
        // the classification instead.
        let code = shell.execute_interactive_line("echo ok; ! true").unwrap();
        assert_eq!(code, 1);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn issue863_reader_batch_parse_error_under_errexit_ends_the_session() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        assert_eq!(shell.execute_interactive_line("set -e").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
        // The parse error's own arm is a discard, but its status
        // trips the errexit break, which propagates (the grouped
        // driver's documented split, verified against GNU's
        // PROMPT_COMMAND behavior): the session ends at 2.
        let code = shell
            .execute_interactive_line("echo ok; echo )bad")
            .unwrap();
        assert_eq!(code, 2);
        assert_eq!(shell.take_session_exit_jump(), Some(2));
    }

    #[test]
    fn interactive_submission_drops_a_stale_session_jump() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        // A non-REPL script run (startup re-source shape, niubash#180) may
        // record a jump; the next interactive submission must not inherit it.
        assert_eq!(shell.execute_script("exit 9").unwrap(), 9);
        assert_eq!(shell.session_exit_jump, Some(9));
        assert_eq!(shell.execute_interactive_line("echo hi").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    /// niubash#698 setup: make `sleep` resolvable for the pins below.
    /// The engine's sleep fast path is an emulated external
    /// (rubash#1545): it stands in for the PATH binary and inherits
    /// its resolvability, so in an environment with no `sleep`
    /// command the name is a 127, exactly as GNU's PATH search
    /// adjudicates it — and nothing blocks for the delivery to
    /// interrupt. The installed product always resolves it (the
    /// winuxcmd command links are niubash's PATH floor), so the pins
    /// install the same condition hermetically: a `sleep.exe`
    /// placeholder in a temp dir prepended to the session PATH.
    /// When the fast path answers, the placeholder is never spawned;
    /// the in-process emulation is the product's answer for a
    /// resolvable `sleep`. Returns the dir to keep it alive.
    #[cfg(windows)]
    fn issue698_make_sleep_resolvable(shell: &mut Shell) -> PathBuf {
        let dir = unique_temp_dir("niu-issue698-sleep-link");
        std::fs::create_dir_all(&dir).expect("create sleep link dir");
        std::fs::write(dir.join("sleep.exe"), b"placeholder").expect("write sleep placeholder");
        let old_path = shell
            .session_mut()
            .variables()
            .resolved_value("PATH")
            .unwrap_or_default();
        shell
            .session_mut()
            .variables()
            .set("PATH", &format!("{};{}", dir.display(), old_path));
        dir
    }

    /// niubash#698: an untrapped Ctrl+C delivered while a foreground
    /// command runs in an interactive session ends the command with
    /// $?=130 and returns to the prompt (GNU jobs.c:3064 wait_for:
    /// the interrupt settles the foreground job, the session lives).
    /// The defect was the whole shell exiting rc=130: the mid-wait
    /// mailbox drain classified the delivery as an exit jump because
    /// the DISCARD classification (rubash#1662, completed for the
    /// mid-wait drain by rubash#2145) never reached this boundary.
    /// The delivery here is the genuine Windows face both real
    /// senders use — the console handler and the ForegroundWatch
    /// both end at `script_driver::inject_console_ctrl_c`, the
    /// engine mailbox note this test injects from a side thread.
    /// Windows-only: the note is the Windows transport; on unix the
    /// kernel delivers SIGINT and the engine's guards route it.
    #[cfg(windows)]
    #[test]
    fn issue698_untrapped_ctrl_c_during_foreground_command_keeps_the_session() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().console_interrupt();
        });
        let started = Instant::now();
        let code = shell.execute_interactive_line("sleep 10").unwrap();
        injector.join().unwrap();
        assert_eq!(code, 130, "the interrupted command settles at 128+SIGINT");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the foreground sleep must abort on the delivery, not run to completion"
        );
        assert_eq!(
            shell.take_session_exit_jump(),
            None,
            "an untrapped interactive Ctrl+C is a discard, not a session exit"
        );
        // The session survives: the next submission runs normally.
        assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
    }

    /// niubash#698 control arm: the trapped path was never broken —
    /// with `trap '' INT` the same delivery during a foreground
    /// command is ignored and the command runs to completion; the
    /// shell survives with the command's own status.
    #[cfg(windows)]
    #[test]
    fn issue698_ignored_ctrl_c_during_foreground_command_completes_it() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
        assert_eq!(shell.execute_interactive_line("trap '' INT").unwrap(), 0);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().console_interrupt();
        });
        let started = Instant::now();
        let code = shell.execute_interactive_line("sleep 2").unwrap();
        injector.join().unwrap();
        assert_eq!(code, 0);
        assert!(
            started.elapsed() >= Duration::from_millis(1800),
            "an ignored INT must not cut the command short"
        );
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    /// niubash#698 boundary arm: the SAME delivery on the
    /// non-interactive surface keeps the exit classification — a
    /// script/`-c` shell dies at 128+SIGINT. Only the interactive
    /// session converts the unwind into a discard; this is the
    /// distinction the delivery/executor boundary must keep.
    #[cfg(windows)]
    #[test]
    fn issue698_untrapped_ctrl_c_in_a_script_keeps_the_exit_classification() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        // No enter_interactive: `__RUBASH_INTERACTIVE` stays unset.
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().console_interrupt();
        });
        let started = Instant::now();
        let code = shell.execute_script("sleep 10").unwrap();
        injector.join().unwrap();
        assert_eq!(code, 130);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the delivery must still abort the blocked wait promptly"
        );
        assert!(
            shell.take_script_exit_jump(),
            "a non-interactive untrapped INT unwinds as a shell exit"
        );
    }

    /// niubash#1215: a console Ctrl-\ (the terminal's SIGQUIT) offered
    /// through the host seam while a foreground command runs in an
    /// interactive session kills that job with SIGQUIT — `$? = 131` and
    /// the synchronous `Quit` notice — while the shell survives and
    /// takes the next line (GNU jobs.c:3064 wait_for's shape, where the
    /// terminal delivers SIGQUIT to the foreground process group and
    /// the interactive shell's own SIGQUIT stays SIG_IGN, sig.c:333).
    /// The delivery here is the genuine Windows face the ForegroundWatch
    /// dispatches — `ConsoleSignalHandle::offer_console_quit`, the engine
    /// face of rubash#4607 — injected from a side thread exactly like
    /// the issue698 Ctrl+C pins above. The `exec 2>` capture is the
    /// rubash issue4607 regression's own mechanism: the notice is the
    /// engine's stderr write. Windows-only: the seam is the Windows
    /// transport (on unix the kernel delivers SIGQUIT itself).
    #[cfg(windows)]
    #[test]
    fn issue1215_console_ctrl_quit_during_foreground_command_kills_job_with_131() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
        let err_dir = unique_temp_dir("niu-issue1215-quit-err");
        std::fs::create_dir_all(&err_dir).expect("create quit stderr dir");
        let err_file = err_dir.join("err.txt");
        // The Quit notice is the engine's stderr write; point the
        // session's stderr at a file to capture it (the rubash issue4607
        // regression's own capture; the forward-slash rewrite keeps the
        // redirect word off the Windows backslash escapes).
        let err_target = err_file.display().to_string().replace('\\', "/");
        assert_eq!(
            shell
                .execute_interactive_line(&format!("exec 2>{err_target}"))
                .unwrap(),
            0
        );

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().offer_console_quit()
        });
        let started = Instant::now();
        let code = shell.execute_interactive_line("sleep 10").unwrap();
        let accepted = injector.join().unwrap();
        assert!(
            accepted,
            "the foreground wait's quit window must take the request"
        );
        assert_eq!(
            code, 131,
            "the foreground sleep dies by SIGQUIT (128+SIGQUIT)"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the foreground sleep must die on the quit request, not run to completion"
        );
        assert_eq!(
            shell.take_session_exit_jump(),
            None,
            "an interactive Ctrl-\\ is the foreground job's death, not a session exit"
        );
        // The session survives: the next submission runs normally.
        assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
        assert!(
            std::fs::read_to_string(&err_file)
                .unwrap_or_default()
                .contains("Quit"),
            "expected the Quit signal notice on the session stderr"
        );
        let _ = std::fs::remove_dir_all(&err_dir);
    }

    /// niubash#1215 refusal arm: with no foreground wait holding a quit
    /// window (the shell owns the terminal — prompt idle, or between
    /// commands of the same line) the engine refuses the request and the
    /// press is a no-op, GNU's interactive SIG_IGN (sig.c:333): no
    /// delivery, no self-signal, no notice, and the shell answers the
    /// next line as usual.
    #[cfg(windows)]
    #[test]
    fn issue1215_console_ctrl_quit_with_no_foreground_wait_is_a_no_op() {
        use std::time::Duration;
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

        assert!(
            !rubash::api::ConsoleSignalHandle::new().offer_console_quit(),
            "no quit window: the shell's SIG_IGN drops the Ctrl-\\"
        );
        // After a foreground command settled, its window is closed too:
        // a late press is refused the same way.
        assert_eq!(shell.execute_interactive_line("sleep 2").unwrap(), 0);
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !rubash::api::ConsoleSignalHandle::new().offer_console_quit(),
            "a closed window must not leak acceptance to the next offer"
        );
        assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    /// niubash#1215 ignored-SIGQUIT arm (the rubash issue4607 regression's
    /// host-face twin): with `trap '' QUIT` the foreground child inherits
    /// SIG_IGN across exec, so no quit window arms, the engine refuses
    /// mid-wait and the command runs to completion — the press is the
    /// no-op the ignore asked for. `trap - QUIT` restores the window.
    #[cfg(windows)]
    #[test]
    fn issue1215_trap_ignore_makes_console_ctrl_quit_a_no_op_and_trap_minus_restores_it() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);
        assert_eq!(shell.execute_interactive_line("trap '' QUIT").unwrap(), 0);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().offer_console_quit()
        });
        let started = Instant::now();
        let code = shell.execute_interactive_line("sleep 2").unwrap();
        let accepted = injector.join().unwrap();
        assert!(
            !accepted,
            "trap '' QUIT must suppress the foreground quit window"
        );
        assert_eq!(code, 0);
        assert!(
            started.elapsed() >= Duration::from_millis(1800),
            "an ignored SIGQUIT must not cut the command short"
        );
        assert_eq!(shell.execute_interactive_line("trap - QUIT").unwrap(), 0);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().offer_console_quit()
        });
        let started = Instant::now();
        let code = shell.execute_interactive_line("sleep 10").unwrap();
        let accepted = injector.join().unwrap();
        assert!(
            accepted,
            "trap - QUIT must restore the foreground quit window"
        );
        assert_eq!(code, 131);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the restored quit window must kill the foreground sleep"
        );
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    /// niubash#863 (slice 2): the reader-batch route's signal-discard
    /// arm. An untrapped Ctrl+C during a foreground command inside a
    /// `;` batch is a DISCARD (rubash#1662): the batch's group
    /// machinery consumes the classification without arming the exit
    /// jump, so the session prompts again — the stop-semantics class
    /// the classification-based mapping keeps jump-free (the
    /// classification's signal_discard stands, its stop stays None). The
    /// returned code is deliberately not asserted: whether the
    /// gatherer hands the reader one group or two decides if the
    /// trailing `echo` still runs after the discard (an engine-side
    /// grouping nuance, recorded in the slice-2 report), while the
    /// session-end signal this pin locks is the same either way.
    /// Windows-only, like the issue698 pins: the delivery is the
    /// console-handler mailbox note.
    #[cfg(windows)]
    #[test]
    fn issue863_reader_batch_ctrl_c_during_foreground_command_keeps_the_session() {
        use std::time::{Duration, Instant};
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();
        let _sleep_link = issue698_make_sleep_resolvable(&mut shell);

        let injector = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            rubash::api::ConsoleSignalHandle::new().console_interrupt();
        });
        let started = Instant::now();
        let _code = shell
            .execute_interactive_line("sleep 10; echo after")
            .unwrap();
        injector.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the foreground sleep must abort on the delivery, not run to completion"
        );
        assert_eq!(
            shell.take_session_exit_jump(),
            None,
            "an untrapped interactive Ctrl+C is a discard, not a session exit"
        );
        // The session survives: the next submission runs normally.
        assert_eq!(shell.execute_interactive_line("true").unwrap(), 0);
    }

    pub(super) fn test_shell(hooks: HookConfig) -> Shell {
        let mut session = Session::builder().build().expect("test session builds");
        session.options().set("expand_aliases", true);
        let mut shell = Shell {
            session: Some(session),
            completion_state: Arc::new(Mutex::new(CompletionState::new(PathBuf::from(".")))),
            completion_behavior: CompletionBehavior::default(),
            prompt: PromptBackend::Template(NiubashPrompt::new(None, None)),
            gitbash_prompt_active: false,
            prompt_selection: crate::config::PromptSelection::default(),
            vcs_pass_seq: 0,
            ps1_seeded_default: false,
            last_terminal_size: None,
            floor_prompt: PromptBackend::Template(NiubashPrompt::new(None, None)),
            home_dir: PathBuf::from("."),
            shell_root: None,
            machine_shell_root: None,
            history_path: PathBuf::from(".niubash_history"),
            history_max_size: 10000,
            history_ignore_space_prefixed: false,
            history_provider: None,
            history_redirect_armed: false,
            history_redirect_pending_editor_rebuild: false,
            menu_config: MenuConfig::default(),
            editor_mode: EditorMode::Emacs,
            command_not_found_hint: CommandNotFoundHint::Off,
            edit_flags_seen: None,
            autosuggest: AutosuggestConfig::default(),
            syntax_highlighting: SyntaxHighlightConfig::default(),
            native_widgets: NativeWidgetConfig::default(),
            native_widget_bindings: Vec::new(),
            user_widget_bindings: Vec::new(),
            engine_bindings: Vec::new(),
            engine_bind_generation: 0,
            user_bindkeys_seen: None,
            user_compdefs_seen: None,
            edit_mode_rebuild_pending: false,
            compdefs: Vec::new(),
            config_completion_dirs: Vec::new(),
            hooks,
            aliases: HashMap::new(),
            last_interactive_command: None,
            last_interactive_exit_code: None,
            last_command_duration_ms: None,
            line_editor: None,
            bash_prompt_command_running: false,
            interactive_lines_read: 0,
            interactive: false,
            no_rc: false,
            no_profile: false,
            rc_file: None,
            no_editing: false,
            own_login_shell: false,
            respawned_child: false,
            invoked_as_rbash: false,
            script_exit_jump: false,
            session_exit_jump: None,
            ignoreeof_eof_count: 0,
            exit_stopped_jobs_warned: false,
            one_shot: false,
        };
        shell.sync_executor_pwd_from_process_cwd();
        shell
    }

    pub(super) fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{}-{}-{}", prefix, std::process::id(), nanos))
    }

    fn shell_display_path(path: &std::path::Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    fn host_display_path(path: &std::path::Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        /// Record the current value without changing it; Drop restores it.
        /// For code under test that mutates the process environment itself
        /// (e.g. run_startup_rc syncing PATH) and must not leak into the
        /// caller's environment.
        fn capture(key: &'static str) -> Self {
            Self {
                key,
                previous: std::env::var_os(key),
            }
        }

        fn set(key: &'static str, value: &std::path::Path) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }

        fn set_value(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }

        fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    pub(super) struct CwdGuard {
        previous: PathBuf,
    }

    impl CwdGuard {
        pub(super) fn capture() -> Self {
            Self {
                previous: std::env::current_dir().unwrap(),
            }
        }
    }

    impl Drop for CwdGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.previous);
        }
    }

    fn write_fake_cwd_probe(bin: &std::path::Path, log_path: &str) {
        let script = format!("@echo off\r\n>\"{}\" echo %CD%\r\nexit /b 0\r\n", log_path);
        std::fs::write(bin.join("cwdprobe.cmd"), script).unwrap();
    }
}

#[cfg(test)]
mod invocation_name_tests {
    #[cfg(windows)]
    use super::tests::unique_temp_dir;
    use super::tests::{test_shell, CwdGuard};
    use super::{default_script_name_from, HookConfig, InteractiveExitSource};
    use crate::test_support::PROCESS_STATE_LOCK;

    #[test]
    fn sh_shim_forward_yields_sh_as_dollar_zero() {
        // The sh.exe shim forwards its argv[0] stem verbatim.
        assert_eq!(default_script_name_from(Some("sh".to_string())), "sh");
        assert_eq!(
            default_script_name_from(Some("C:/x/winuxcmd/bin/sh.exe".to_string())),
            "sh"
        );
        assert_eq!(
            default_script_name_from(Some("\\usr\\bin\\ASH.EXE".to_string())),
            "ash"
        );
    }

    #[test]
    fn login_marker_survives_into_dollar_zero() {
        // GNU shell.c set_shell_name keeps the leading `-': a login `sh'
        // shows $0 = -sh.
        assert_eq!(default_script_name_from(Some("-sh".to_string())), "-sh");
        assert_eq!(default_script_name_from(Some("-SH.exe".to_string())), "-sh");
    }

    #[test]
    fn bash_and_rbash_faces_report_the_invocation_name() {
        // rubash#598 companion (niubash#321): the shim forwards the
        // bash/rbash stems too, and GNU set_shell_name binds $0 to argv[0]
        // for every face — `bash -c 'echo $0'` must read `bash`, not niu.
        assert_eq!(default_script_name_from(Some("bash".to_string())), "bash");
        assert_eq!(
            default_script_name_from(Some("C:/x/winuxcmd/bin/bash.exe".to_string())),
            "bash"
        );
        assert_eq!(default_script_name_from(Some("rbash".to_string())), "rbash");
        assert_eq!(
            default_script_name_from(Some("-BASH.EXE".to_string())),
            "-bash"
        );
    }

    #[test]
    fn plain_niu_defaults_and_unknown_stems_bind_verbatim() {
        // A missing name keeps the historical `niu` default; `niu` itself
        // reports `niu` — the `.exe` suffix is a platform artifact, not
        // part of the name. Every other non-face argv[0] binds its
        // basename verbatim (niubash#3605 / rubash exec5.sub), keeping
        // the leading '-' login mark in $0 exactly as GNU's
        // dollar_vars[0] keeps argv[0] untouched.
        assert_eq!(default_script_name_from(None), "niu");
        assert_eq!(default_script_name_from(Some("niu".to_string())), "niu");
        assert_eq!(default_script_name_from(Some("niu.exe".to_string())), "niu");
        assert_eq!(default_script_name_from(Some("mysh".to_string())), "mysh");
        assert_eq!(
            default_script_name_from(Some("ohio-state".to_string())),
            "ohio-state"
        );
        assert_eq!(
            default_script_name_from(Some("-custom".to_string())),
            "-custom"
        );
        assert_eq!(
            default_script_name_from(Some("C:/x/bin/niubash.exe".to_string())),
            "niubash"
        );
    }

    #[test]
    fn invoked_as_is_consumed_from_the_process_environment() {
        // The variable describes how THIS process was invoked, nothing a
        // child should inherit: reading it removes it, so a `niu` or `bash`
        // spawned later under `sh -c` starts clean and keeps its own
        // argv[0]-keyed GNU contract.
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os("NIU_INVOKED_AS");
        std::env::set_var("NIU_INVOKED_AS", "sh");
        assert_eq!(super::invoked_as_from_env(), Some("sh".to_string()));
        assert_eq!(std::env::var_os("NIU_INVOKED_AS"), None);
        // A consumed variable stays consumed; reading again yields None
        // without touching the environment a second time.
        assert_eq!(super::invoked_as_from_env(), None);
        match previous {
            Some(value) => std::env::set_var("NIU_INVOKED_AS", value),
            None => std::env::remove_var("NIU_INVOKED_AS"),
        }
    }

    /// niubash#627 end-to-end (Windows, where the namespaces are
    /// simulated): the completion probe — the same state the REPL's
    /// Tab reads — serves the registry's /dev names, the registry's
    /// /proc enumeration, and the live fd table under /dev/fd/.
    #[cfg(windows)]
    #[test]
    fn issue627_completion_probe_serves_simulated_namespaces() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        // Static tier: /dev/ lists the registry's simulated names.
        let dev = shell.completion_probe("cat /dev/", "cat /dev/".len());
        for expected in ["/dev/null", "/dev/stdin", "/dev/fd/", "/dev/tcp/"] {
            assert!(
                dev.contains(&expected.to_string()),
                "{dev:?} missing {expected}"
            );
        }

        // /proc/ enumerates through the registry's proc face.
        let proc_list = shell.completion_probe("cat /proc/", "cat /proc/".len());
        assert!(
            proc_list.contains(&"/proc/meminfo".to_string()),
            "{proc_list:?}"
        );
        assert!(
            proc_list.contains(&"/proc/self/".to_string()),
            "{proc_list:?}"
        );

        // Dynamic tier: the fd table decides — fd 3 appears once
        // opened and disappears once closed.
        let before = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
        assert!(!before.contains(&"/dev/fd/3".to_string()), "{before:?}");
        shell.execute_interactive_line("exec 3>/dev/null").unwrap();
        let opened = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
        assert!(opened.contains(&"/dev/fd/3".to_string()), "{opened:?}");
        shell.execute_interactive_line("exec 3>&-").unwrap();
        let closed = shell.completion_probe("cat /dev/fd/", "cat /dev/fd/".len());
        assert!(!closed.contains(&"/dev/fd/3".to_string()), "{closed:?}");

        // Net dirs complete nothing past the guide form.
        let net = shell.completion_probe("cat /dev/tcp/", "cat /dev/tcp/".len());
        assert!(net.is_empty(), "{net:?}");
    }

    /// niubash#831: the library probe surface and the REPL completer
    /// surface agree over a compspec matrix — same attempt drivers,
    /// same compdefs, same state. The `-F` leg is the #828 shape: the
    /// hook yields an empty COMPREPLY, so both surfaces must return
    /// zero candidates even though a matching file sits in the cwd
    /// (the pre-fix probe had no engine source, `has_compspec`
    /// collapsed to false, and the path fallback served the file the
    /// REPL suppressed). GAP-7 (niubash#863): the REPL surface is a
    /// completer carrying the shell handle; the probe drives its own
    /// attempt from `&mut Shell` — two drivers, one guard contract.
    #[test]
    fn issue831_completion_probe_matches_repl_completer() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use super::NiubashCompleter;

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp = std::env::temp_dir().join(format!(
            "niubash-issue831-parity-{}-{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(temp.join("alpine.txt"), "x").unwrap();

        let mut shell = test_shell(HookConfig::default());
        let cd = format!("cd {}", temp.to_string_lossy().replace('\\', "/"));
        shell.execute_interactive_line(&cd).unwrap();
        shell
            .execute_script(
                r#"
complete -W 'alpha beta gamma' t831word
t831dyn() { COMPREPLY=(); }
complete -F t831dyn t831dyn
t831fn() { NIU_COMP_RESULT="compdef-one"; }
NIU_COMPDEFS="t831def:t831fn"
T831_PROBE_VAR=hello
"#,
            )
            .unwrap();
        // The REPL loads the rc-declared compdefs before the editor
        // runs; mirror that for the REPL surface. The probe surface
        // must load them itself (that is the #831 fix), so the probe
        // calls below deliberately do NOT repeat this call first —
        // they run after the shell is taken back out of the Rc, with
        // `compdefs` reset to prove the probe reloads them.
        shell.load_user_compdefs();

        let shell = Rc::new(RefCell::new(shell));
        shell.borrow().update_completion_state();
        let repl: Vec<Vec<String>> = {
            let repl_values = |input: &str| -> Vec<String> {
                let mut completer = NiubashCompleter::with_shell(
                    shell.borrow().completion_state.clone(),
                    shell.clone(),
                );
                completer
                    .complete(input, input.len())
                    .into_iter()
                    .map(|suggestion| suggestion.value)
                    .collect()
            };
            let matrix = [
                "t831word a",
                "t831dyn al",
                "t831def ",
                "echo $T831_PROBE_V",
                "t831wo",
            ];
            matrix.iter().map(|input| repl_values(input)).collect()
        };
        let matrix = [
            "t831word a",
            "t831dyn al",
            "t831def ",
            "echo $T831_PROBE_V",
            "t831wo",
        ];
        let mut shell = Rc::try_unwrap(shell)
            .unwrap_or_else(|_| panic!("completers dropped; shell Rc must be unique"))
            .into_inner();
        // Prove the probe (re)loads compdefs itself: without the fix
        // this reset leaves the compdef leg with no function to run.
        shell.compdefs = Vec::new();

        for (input, expected) in matrix.iter().zip(repl.iter()) {
            let probed = shell.completion_probe(input, input.len());
            assert_eq!(
                &probed, expected,
                "probe and REPL completer diverge for {input:?}"
            );
        }
        // The #828 shape, asserted directly: empty hook, matching file
        // in cwd — zero candidates, no path fallback.
        assert!(
            shell
                .completion_probe("t831dyn al", "t831dyn al".len())
                .is_empty(),
            "an empty -F compspec must suppress the path fallback in the probe too"
        );
        assert!(repl[1].is_empty(), "REPL surface agrees: {repl:?}");
        // And the compdef leg really served through the probe's own
        // compdef load.
        assert!(
            shell
                .completion_probe("t831def ", "t831def ".len())
                .contains(&"compdef-one".to_string()),
            "probe must serve compdef candidates without a manual load_user_compdefs"
        );

        let _ = std::fs::remove_dir_all(temp);
    }

    /// GAP-7 (niubash#863): the host's completion reads route
    /// through the attempt guard, on every driver surface. The
    /// values below are steered purely by session state defined
    /// AFTER the last state sync (and, for the control, never
    /// synced at all): a variable, a function, a `-W` compspec and
    /// a compdef must all serve through (a) the editor flavor
    /// (completer carrying the shell handle), (b) the probe
    /// surface, and (c) an explicitly opened attempt — while a
    /// shell-less completer over the same shared state serves
    /// none of them, proving the candidates come from the guard
    /// and not from a shadow source.
    #[test]
    fn gap7_host_reads_route_through_the_attempt_guard() {
        use super::NiubashCompleter;
        use std::cell::RefCell;
        use std::rc::Rc;

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_script(
                r#"
GAP7_ROUTE_VAR=present
gap7routefn() { true; }
complete -W 'gap7wordone gap7wordtwo' gap7cmd
gap7comp() { NIU_COMP_RESULT="gap7defone"; }
NIU_COMPDEFS="gap7def:gap7comp"
"#,
            )
            .unwrap();
        shell.load_user_compdefs();
        // Deliberately NO update_completion_state after the
        // definitions: whatever serves these candidates read the
        // live session, not the shared state's snapshot fields.
        let state = shell.completion_state.clone();

        let var_line = "echo $GAP7_ROUTE_VA";
        let fn_line = "gap7routef";
        let spec_line = "gap7cmd gap7wordo";
        let def_line = "gap7def ";

        // (a) The editor flavor.
        let shell = Rc::new(RefCell::new(shell));
        let mut editor_completer = NiubashCompleter::with_shell(state.clone(), shell.clone());
        let editor_var = editor_completer.complete(var_line, var_line.len());
        assert!(
            editor_var.iter().any(|s| s.value == "$GAP7_ROUTE_VAR"),
            "editor flavor must serve the session variable through the guard: {editor_var:?}"
        );
        let editor_fn = editor_completer.complete(fn_line, fn_line.len());
        assert!(
            editor_fn.iter().any(|s| s.value == "gap7routefn"),
            "editor flavor must serve the session function through the guard: {editor_fn:?}"
        );
        let editor_spec = editor_completer.complete(spec_line, spec_line.len());
        assert!(
            editor_spec.iter().any(|s| s.value == "gap7wordone"),
            "editor flavor must serve the compspec through the guard: {editor_spec:?}"
        );
        let editor_def = editor_completer.complete(def_line, def_line.len());
        assert!(
            editor_def.iter().any(|s| s.value == "gap7defone"),
            "editor flavor must serve the compdef through the guard: {editor_def:?}"
        );
        drop(editor_completer);
        let mut shell = Rc::try_unwrap(shell)
            .unwrap_or_else(|_| panic!("editor completer dropped; shell Rc must be unique"))
            .into_inner();

        // (b) The probe surface.
        assert!(
            shell
                .completion_probe(var_line, var_line.len())
                .contains(&"$GAP7_ROUTE_VAR".to_string()),
            "probe must serve the session variable through the guard"
        );
        assert!(
            shell
                .completion_probe(spec_line, spec_line.len())
                .contains(&"gap7wordone".to_string()),
            "probe must serve the compspec through the guard"
        );
        assert!(
            shell
                .completion_probe(def_line, def_line.len())
                .contains(&"gap7defone".to_string()),
            "probe must serve the compdef through the guard"
        );

        // (c) An explicitly opened attempt.
        let faces = shell.completion_host_faces();
        let mut attempt = shell.session_mut().begin_completion_attempt();
        let mut driven = NiubashCompleter::new(state.clone());
        let attempt_fn = driven.complete_with_attempt(&mut attempt, &faces, fn_line, fn_line.len());
        assert!(
            attempt_fn.iter().any(|s| s.value == "gap7routefn"),
            "explicit attempt must serve the session function: {attempt_fn:?}"
        );
        let _ = attempt;

        // Control: no shell, no candidates.
        let mut bare = NiubashCompleter::new(state);
        assert!(
            !bare
                .complete(var_line, var_line.len())
                .iter()
                .any(|s| s.value == "$GAP7_ROUTE_VAR"),
            "a shell-less completer must not invent the session variable"
        );
        assert!(
            !bare
                .complete(fn_line, fn_line.len())
                .iter()
                .any(|s| s.value == "gap7routefn"),
            "a shell-less completer must not invent the session function"
        );
    }

    /// GAP-7 (niubash#863): a completer invoked INSIDE an open
    /// attempt — nested in a compspec function's execution — reads
    /// LIVE state at every depth. This is the exact inverse of the
    /// retired GAP-4 pin (`gap4_reentry_nested_completer_has_no_
    /// engine_source`): under the scoped bridge the nested
    /// completer's engine faces were refused (the ACTIVE flag) and
    /// both hits were false; through the guard, a nested completer
    /// driven on the SAME attempt observes the side effects the
    /// outer attempt's compspec function just landed — a function
    /// it defined and a variable it set.
    #[test]
    fn gap7_nested_completion_inside_compspec_attempt_reads_live() {
        use super::NiubashCompleter;
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_script(
                r#"
gap7_outer() {
    gap7_inner_fn() { true; }
    GAP7_NESTED_VAR=present
    COMPREPLY=(seed)
}
complete -F gap7_outer gap7cmd
"#,
            )
            .unwrap();
        let state = shell.completion_state.clone();
        let faces = shell.completion_host_faces();
        let mut attempt = shell.session_mut().begin_completion_attempt();

        // The outer leg: the compspec function executes through
        // the guard and lands its side effects in the session.
        let outcome = attempt.complete_detailed("gap7cmd ", "gap7cmd ".len());
        assert!(
            outcome.candidates.iter().any(|c| c.text == "seed"),
            "the compspec function must run through the guard: {:?}",
            outcome
                .candidates
                .iter()
                .map(|c| &c.text)
                .collect::<Vec<_>>()
        );

        // The nested leg: a completer driven on the SAME attempt
        // sees the just-defined function and variable — live, at
        // depth, where the GAP-4 shape observed nothing.
        let mut nested = NiubashCompleter::new(state);
        let fn_hit = nested
            .complete_with_attempt(&mut attempt, &faces, "gap7_inner_f", "gap7_inner_f".len())
            .iter()
            .any(|s| s.value == "gap7_inner_fn");
        assert!(
            fn_hit,
            "nested completer must serve the function the compspec just defined"
        );
        let var_hit = nested
            .complete_with_attempt(
                &mut attempt,
                &faces,
                "$GAP7_NESTED_VA",
                "$GAP7_NESTED_VA".len(),
            )
            .iter()
            .any(|s| s.value == "$GAP7_NESTED_VAR");
        assert!(
            var_hit,
            "nested completer must serve the variable the compspec just set"
        );
    }

    /// GAP-7 (niubash#863): the widget-callback nesting — a
    /// function invoked through the open attempt's function face
    /// under the widget env contract (the guard form of
    /// `Shell::run_widget_function`'s call) lands state that a
    /// completer nested in the same attempt reads live.
    #[test]
    fn gap7_nested_completion_inside_widget_callback_reads_live() {
        use super::NiubashCompleter;
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_script(
                r#"
gap7_widget() {
    gap7_widget_fn() { true; }
    GAP7_WIDGET_VAR=present
    NIU_WIDGET_RESULT=""
}
"#,
            )
            .unwrap();
        let state = shell.completion_state.clone();
        let faces = shell.completion_host_faces();
        let mut attempt = shell.session_mut().begin_completion_attempt();

        // The widget callback executes through the guard, under
        // the same temporary env the host's widget driver passes.
        attempt
            .call_function_with_env(
                "gap7_widget",
                std::iter::empty::<String>(),
                [("NIU_WIDGET_BUFFER", "gap7"), ("NIU_WIDGET_CURSOR", "4")],
            )
            .expect("the widget callback must run through the guard");

        let mut nested = NiubashCompleter::new(state);
        let fn_hit = nested
            .complete_with_attempt(&mut attempt, &faces, "gap7_widget_f", "gap7_widget_f".len())
            .iter()
            .any(|s| s.value == "gap7_widget_fn");
        assert!(
            fn_hit,
            "nested completer must serve the function the widget callback defined"
        );
        let var_hit = nested
            .complete_with_attempt(
                &mut attempt,
                &faces,
                "$GAP7_WIDGET_VA",
                "$GAP7_WIDGET_VA".len(),
            )
            .iter()
            .any(|s| s.value == "$GAP7_WIDGET_VAR");
        assert!(
            var_hit,
            "nested completer must serve the variable the widget callback set"
        );
    }

    /// GAP-7 (niubash#863): the highlighter consulted under an
    /// open attempt — the third nesting the GAP-4 adjudication
    /// recorded dark (its bridge read was refused re-entrantly, so
    /// the probe fell back to the process env and a session
    /// function rendered unknown). Driven on the attempt's live
    /// view, a function defined inside the attempt resolves as a
    /// known command; the view captured before the definition
    /// does not contain it.
    #[test]
    fn gap7_highlighter_under_an_open_attempt_reads_live() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_script("gap7hl_setup() { gap7_highlighted_fn() { true; }; }")
            .unwrap();
        let state = shell.completion_state.clone();
        let highlighter =
            crate::syntax_highlighting::NiubashSyntaxHighlighter::new_with_commands_and_state(
                &crate::config::SyntaxHighlightConfig::default(),
                std::iter::empty::<String>(),
                state.clone(),
            );

        let mut attempt = shell.session_mut().begin_completion_attempt();
        let view_before = attempt.session().completion_view();
        assert!(
            !highlighter.known_command_name_with_view("gap7_highlighted_fn", &view_before, &state),
            "the pre-definition view must not contain the function"
        );
        attempt
            .call_function_with_env(
                "gap7hl_setup",
                std::iter::empty::<String>(),
                std::iter::empty::<(&str, &str)>(),
            )
            .expect("the defining function must run through the guard");
        let view_live = attempt.session().completion_view();
        assert!(
            highlighter.known_command_name_with_view("gap7_highlighted_fn", &view_live, &state),
            "the highlighter must resolve a function defined inside the attempt, live"
        );
    }

    /// niubash#831: on a one-shot shell the probe forces the host
    /// refresh past the `one_shot` early return — variable and
    /// function candidates exist on the probe surface even though
    /// no REPL will ever read the state. (GAP-7, niubash#863: the
    /// candidates themselves now come from the live completion
    /// view the probe's attempt serves; the forced refresh still
    /// carries the host faces.)
    #[test]
    fn issue831_one_shot_probe_snapshots_state() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = crate::Shell::new_one_shot().unwrap();
        assert!(shell.one_shot);
        shell
            .execute_script("T831_OS_VAR=hello\nt831osfn() { true; }\n")
            .unwrap();
        assert!(
            shell
                .completion_probe("echo $T831_OS_V", "echo $T831_OS_V".len())
                .contains(&"$T831_OS_VAR".to_string()),
            "one-shot probe must snapshot env vars"
        );
        assert!(
            shell
                .completion_probe("t831osf", "t831osf".len())
                .contains(&"t831osfn".to_string()),
            "one-shot probe must snapshot functions"
        );
    }

    /// niubash#627 G2 end-to-end (Windows, where /tmp is the enclave
    /// namespace): a session `TMPDIR` assignment moves /tmp
    /// completion to the new backing directory on the very next
    /// probe — the readers follow the session value the engine
    /// resolves, not the process environment they used to read. A
    /// subshell assignment does not leak back, and unsetting TMPDIR
    /// returns completion to the process temp fallback.
    #[cfg(windows)]
    #[test]
    fn issue627_g2_completion_follows_session_tmpdir() {
        struct EnvGuard {
            name: &'static str,
            previous: Option<std::ffi::OsString>,
        }
        impl EnvGuard {
            fn set(name: &'static str, value: &std::path::Path) -> Self {
                let previous = std::env::var_os(name);
                std::env::set_var(name, value);
                Self { name, previous }
            }
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.previous {
                    Some(value) => std::env::set_var(self.name, value),
                    None => std::env::remove_var(self.name),
                }
            }
        }

        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let mut shell = test_shell(HookConfig::default());

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch =
            std::env::temp_dir().join(format!("niubash-g2-shell-{}-{}", std::process::id(), nanos));
        let dir_a = scratch.join("a");
        let dir_b = scratch.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        // The enclave resolver only answers with a shell root
        // configured (a real niu process always exports its own);
        // point it at a stub root for the test.
        let stub_root = scratch.join("root");
        std::fs::create_dir_all(&stub_root).unwrap();
        let _root_guard = EnvGuard::set("NIU_ROOT", &stub_root);
        std::fs::write(dir_a.join("g2alpha.txt"), "x").unwrap();
        std::fs::write(dir_b.join("g2beta.txt"), "x").unwrap();
        let slash = |dir: &std::path::Path| dir.to_string_lossy().replace('\\', "/");

        shell
            .execute_interactive_line(&format!("TMPDIR={}", slash(&dir_a)))
            .unwrap();
        let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
        assert!(got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");
        assert!(!got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");

        // Repointing the session value moves completion immediately.
        shell
            .execute_interactive_line(&format!("TMPDIR={}", slash(&dir_b)))
            .unwrap();
        let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
        assert!(got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");
        assert!(!got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");

        // A subshell assignment is scoped to the subshell (GNU
        // inheritance shape): the session value — and completion —
        // stay where the parent session put them.
        shell
            .execute_interactive_line(&format!("( TMPDIR={} )", slash(&dir_a)))
            .unwrap();
        let got = shell.completion_probe("cat /tmp/g2", "cat /tmp/g2".len());
        assert!(got.contains(&"/tmp/g2beta.txt".to_string()), "{got:?}");
        assert!(!got.contains(&"/tmp/g2alpha.txt".to_string()), "{got:?}");

        // Unsetting TMPDIR falls back to the process temp dir.
        shell.execute_interactive_line("unset TMPDIR").unwrap();
        let fallback_name = format!("g2fallback-{}.txt", std::process::id());
        let fallback_file = std::env::temp_dir().join(&fallback_name);
        std::fs::write(&fallback_file, "x").unwrap();
        let input = format!("cat /tmp/{}", &fallback_name[..fallback_name.len() - 4]);
        let got = shell.completion_probe(&input, input.len());
        assert!(got.contains(&format!("/tmp/{fallback_name}")), "{got:?}");
        let _ = std::fs::remove_file(fallback_file);
        let _ = std::fs::remove_dir_all(scratch);
    }

    /// niubash#627 G2 (non-Windows): the synced tmp base is whatever
    /// the ENGINE resolves — off Windows there is no enclave, so a
    /// session TMPDIR does not move it. The host takes the engine's
    /// answer through the Session seam instead of inventing its own
    /// TMPDIR read (the pre-G2 copies diverged exactly that way).
    #[cfg(not(windows))]
    #[test]
    fn issue627_g2_tmp_base_is_the_engine_answer_off_windows() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_interactive_line("TMPDIR=/definitely/not/the/base")
            .unwrap();
        shell.update_completion_state();
        let state = shell.completion_state.lock().unwrap();
        assert_eq!(state.tmp_base, std::path::PathBuf::from("/tmp"));
    }

    /// niubash#863 GAP-5: the host's path reads route through the
    /// Session faces — the completer's `/tmp` answer (the GAP-4
    /// capture and the completion-state sync) and the absolute
    /// script/profile shapes are the session's own resolution of
    /// its live state, not a tier-C executor read and not a
    /// process-global. The values below are steered purely by
    /// session assignments the process environment never carried:
    /// on Windows a session TMPDIR moves both `/tmp` reads and a
    /// session shell root moves the profile path; off Windows a
    /// session TMPDIR must not bend the engine's answer (the host
    /// invents no resolution of its own either way).
    #[test]
    fn gap5_host_path_reads_route_through_the_session_face() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell = test_shell(HookConfig::default());
        #[cfg(windows)]
        let slash = |dir: &std::path::Path| dir.to_string_lossy().replace('\\', "/");

        #[cfg(windows)]
        {
            let root = unique_temp_dir("gap5-session-root");
            let session_tmp = root.join("session-temp");
            std::fs::create_dir_all(&session_tmp).unwrap();
            shell
                .execute_interactive_line(&format!("__RUBASH_SHELL_ROOT={}", slash(&root)))
                .unwrap();
            // The script/profile shape follows the session root.
            assert_eq!(
                shell.session().resolve_shell_path("/etc/profile"),
                root.join("etc").join("profile")
            );
            shell
                .execute_interactive_line(&format!("TMPDIR={}", slash(&session_tmp)))
                .unwrap();
            // Both `/tmp` host reads follow the session TMPDIR
            // through the Session face.
            assert_eq!(shell.session().resolve_shell_path("/tmp"), session_tmp);
            assert_eq!(shell.completion_host_faces().tmp_base, session_tmp);
            shell.update_completion_state();
            let state = shell.completion_state.lock().unwrap();
            assert_eq!(state.tmp_base, session_tmp);
            drop(state);
            let _ = std::fs::remove_dir_all(&root);
        }

        #[cfg(not(windows))]
        {
            shell
                .execute_interactive_line("TMPDIR=/definitely/not/the/base")
                .unwrap();
            assert_eq!(
                shell.session().resolve_shell_path("/tmp"),
                std::path::PathBuf::from("/tmp")
            );
            assert_eq!(
                shell.completion_host_faces().tmp_base,
                std::path::PathBuf::from("/tmp")
            );
            shell.update_completion_state();
            let state = shell.completion_state.lock().unwrap();
            assert_eq!(state.tmp_base, std::path::PathBuf::from("/tmp"));
        }
    }

    /// GAP-6: the `&self` host probes and the full-table reads route
    /// through the Session faces (`variable_value` /
    /// `environment_full`), not through the tier-C executor seam.
    /// Every value below is steered purely by session assignments
    /// the process environment never carried: the probes must see
    /// them while `std::env` does not.
    #[test]
    fn gap6_host_reads_route_through_the_session_faces() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut shell = test_shell(HookConfig::default());
        shell
            .execute_interactive_line("unset __RUBASH_POSIX_MODE")
            .unwrap();
        assert!(!shell.posix_mode_active());
        shell
            .execute_interactive_line("__RUBASH_POSIX_MODE=1")
            .unwrap();
        assert!(shell.posix_mode_active());
        shell
            .execute_interactive_line("PS1='GAP6-PROBE> '")
            .unwrap();
        assert!(shell.prompt_slot_claimed());
        shell.execute_interactive_line("PS1=''").unwrap();
        assert!(!shell.prompt_slot_claimed());
        shell
            .execute_interactive_line("NIU_TITLE=GAP6-TITLE")
            .unwrap();
        assert_eq!(shell.resolve_title_value(), "GAP6-TITLE");
        shell
            .execute_interactive_line("NIU_GAP6_PROBE_VAR=gap6-probe")
            .unwrap();
        assert_eq!(
            shell.session().variable_value("NIU_GAP6_PROBE_VAR"),
            Some("gap6-probe".to_string())
        );
        assert!(shell
            .session()
            .environment_full()
            .iter()
            .any(|(name, value)| name == "NIU_GAP6_PROBE_VAR" && value == "gap6-probe"));
        assert_eq!(
            shell.session().variable_value("NIU_GAP6_DEFINITELY_UNSET"),
            None
        );
        // The process environment never carried the novel probe var:
        // the probes read live session state, not the process env.
        // (`__RUBASH_POSIX_MODE` is deliberately NOT asserted here:
        // it is a builder-seeded exported var, and exported session
        // vars mirror into the process env by design.)
        assert!(std::env::var("NIU_GAP6_PROBE_VAR").is_err());
    }

    #[test]
    #[cfg(windows)]
    fn issue1192_inherited_prompt_dropped_on_windows() {
        let mut session = rubash::api::Session::builder()
            .build()
            .expect("test session builds");
        session.variables().set("PROMPT", "$P$G");
        session.variables().set("NIU_1192_NEIGHBOR", "kept");
        super::drop_inherited_prompt_env(&mut session);
        // The cmd.exe litter is gone, so no startup reader (the
        // generated loader, an rc file, a hand-sourced plugin) can
        // claim PS1 from it the way oh-my-bash.sh:152-153 does.
        assert_eq!(session.variables().resolved_value("PROMPT"), None);
        // Neighbouring variables are not the fixup's business.
        assert_eq!(
            session.variables().resolved_value("NIU_1192_NEIGHBOR"),
            Some("kept".to_string())
        );
        // Idempotent: a second pass with no PROMPT present is a no-op.
        super::drop_inherited_prompt_env(&mut session);
        assert_eq!(session.variables().resolved_value("PROMPT"), None);
    }

    #[test]
    #[cfg(not(windows))]
    fn issue1192_inherited_prompt_kept_off_windows() {
        // The drop is Windows-scoped: off Windows an exported PROMPT
        // is the calling user's deliberate act, not cmd.exe litter.
        let mut session = rubash::api::Session::builder()
            .build()
            .expect("test session builds");
        session.variables().set("PROMPT", "$P$G");
        super::drop_inherited_prompt_env(&mut session);
        assert_eq!(
            session.variables().resolved_value("PROMPT"),
            Some("$P$G".to_string())
        );
    }

    #[test]
    fn issue1061_git_terminal_prompt_seeded_only_when_non_tty_and_unset() {
        let mut session = rubash::api::Session::builder()
            .build()
            .expect("test session builds");
        session.remove_env("GIT_TERMINAL_PROMPT");
        session.remove_env("GIT_ASKPASS");

        // When stdin is a terminal, never force GIT_TERMINAL_PROMPT=0.
        super::ensure_git_terminal_prompt_env_with_tty(&mut session, true);
        assert_eq!(
            session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
            None
        );

        // When stdin is not a terminal and neither GIT_TERMINAL_PROMPT nor
        // GIT_ASKPASS is set, seed GIT_TERMINAL_PROMPT=0 as exported.
        super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
        assert_eq!(
            session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
            Some("0".to_string())
        );
        assert!(session
            .environment_full()
            .iter()
            .any(|(name, value)| name == "GIT_TERMINAL_PROMPT" && value == "0"));

        // Explicit GIT_TERMINAL_PROMPT=1 must not be overwritten.
        session.variables().set("GIT_TERMINAL_PROMPT", "1");
        super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
        assert_eq!(
            session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
            Some("1".to_string())
        );

        // When GIT_ASKPASS is set, leave GIT_TERMINAL_PROMPT untouched.
        session.remove_env("GIT_TERMINAL_PROMPT");
        session.variables().set("GIT_ASKPASS", "custom-askpass");
        super::ensure_git_terminal_prompt_env_with_tty(&mut session, false);
        assert_eq!(
            session.variables().resolved_value("GIT_TERMINAL_PROMPT"),
            None
        );
    }

    #[test]
    fn issue1131_ignoreeof_defers_ctrl_d_until_limit_and_resets_on_command() {
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

        shell.execute_interactive_line("IGNOREEOF=2").unwrap();
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

        shell.execute_interactive_line("IGNOREEOF=0").unwrap();
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

        shell.execute_interactive_line("unset IGNOREEOF").unwrap();
        shell.execute_interactive_line("ignoreeof=1").unwrap();
        shell.execute_interactive_line("set -o ignoreeof").unwrap();
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        shell.execute_interactive_line(":").unwrap();

        shell.execute_interactive_line("IGNOREEOF=1").unwrap();
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        shell.execute_interactive_line(":").unwrap();
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));
    }

    #[test]
    fn issue1131_stopped_jobs_defer_exit_and_honor_jobs_listing_latch() {
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        shell.execute_interactive_line("sleep 5 &").unwrap();
        shell.execute_interactive_line("kill -STOP %1").unwrap();

        shell.session_mut().set_last_status(42);
        assert!(shell.has_stopped_background_jobs());
        assert_eq!(shell.session().last_status(), 42);

        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::Eof));

        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        assert_eq!(shell.session().last_status(), 1);
        assert_eq!(shell.last_exit_code(), 1);
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        assert_eq!(shell.last_exit_code(), 1);

        shell.execute_interactive_line("jobs").unwrap();
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        shell.execute_interactive_line("jobs").unwrap();
        shell.execute_interactive_line(":").unwrap();
        assert!(shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        assert_eq!(shell.last_exit_code(), 1);

        shell.execute_interactive_line(":").unwrap();
        assert_eq!(shell.execute_interactive_line("true; exit").unwrap(), 1);
        assert_eq!(shell.take_session_exit_jump(), None);
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        assert_eq!(shell.last_exit_code(), 1);

        shell.execute_interactive_line("f() { exit; }").unwrap();
        assert_eq!(shell.execute_interactive_line("f").unwrap(), 1);
        assert_eq!(shell.take_session_exit_jump(), None);
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
        assert_eq!(shell.last_exit_code(), 1);

        shell.execute_interactive_line("kill -CONT %1").unwrap();
        shell
            .execute_interactive_line("kill %1 2>/dev/null; wait 2>/dev/null")
            .unwrap();
        assert!(!shell.should_defer_interactive_exit(InteractiveExitSource::ExitBuiltin));
    }

    #[test]
    fn issue1215_winch_trap_fires_on_terminal_resize_and_respects_disposition() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        shell
            .execute_interactive_line(
                "WINCH_COUNT=0; trap 'WINCH_COUNT=$((WINCH_COUNT + 1))' WINCH",
            )
            .unwrap();

        // First observation establishes the baseline without firing WINCH.
        shell.apply_terminal_size_observation(100, 30, true);
        assert_eq!(
            shell.session().variable_value("WINCH_COUNT").as_deref(),
            Some("0")
        );
        assert_eq!(
            shell.session().variable_value("COLUMNS").as_deref(),
            Some("100")
        );
        assert_eq!(
            shell.session().variable_value("LINES").as_deref(),
            Some("30")
        );

        // Unchanged dimensions do not fire WINCH.
        shell.apply_terminal_size_observation(100, 30, true);
        assert_eq!(
            shell.session().variable_value("WINCH_COUNT").as_deref(),
            Some("0")
        );

        // Resizing from 100x30 to 120x40 fires the WINCH trap and updates vars.
        shell.apply_terminal_size_observation(120, 40, true);
        assert_eq!(
            shell.session().variable_value("WINCH_COUNT").as_deref(),
            Some("1")
        );
        assert_eq!(
            shell.session().variable_value("COLUMNS").as_deref(),
            Some("120")
        );
        assert_eq!(
            shell.session().variable_value("LINES").as_deref(),
            Some("40")
        );

        // With checkwinsize off, WINCH trap still fires while COLUMNS/LINES stay unchanged.
        shell
            .execute_interactive_line("shopt -u checkwinsize")
            .unwrap();
        shell.apply_terminal_size_observation(132, 45, true);
        assert_eq!(
            shell.session().variable_value("WINCH_COUNT").as_deref(),
            Some("2")
        );
        assert_eq!(
            shell.session().variable_value("COLUMNS").as_deref(),
            Some("120")
        );
        assert_eq!(
            shell.session().variable_value("LINES").as_deref(),
            Some("40")
        );

        // Ignored WINCH (`trap '' WINCH`) and reset WINCH (`trap - WINCH`) must
        // be no-ops and never disturb `$?` or arm a session exit jump.
        shell.execute_interactive_line("trap '' WINCH").unwrap();
        shell.session_mut().set_last_status(0);
        shell.apply_terminal_size_observation(140, 50, true);
        assert_eq!(
            shell.session().variable_value("WINCH_COUNT").as_deref(),
            Some("2")
        );
        assert_eq!(shell.session().last_status(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);

        shell.execute_interactive_line("trap - WINCH").unwrap();
        shell.session_mut().set_last_status(0);
        shell.apply_terminal_size_observation(150, 55, true);
        assert_eq!(shell.session().last_status(), 0);
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn issue1215_winch_trap_exit_arms_session_exit_jump() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        shell
            .execute_interactive_line("trap 'exit 7' WINCH")
            .unwrap();
        assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);

        assert_eq!(
            shell.apply_terminal_size_observation(120, 40, true),
            Some(7)
        );
        assert_eq!(shell.take_session_exit_jump(), None);
    }

    #[test]
    fn issue1215_winch_observation_isolates_prior_session_exit_jump() {
        let _env_lock = PROCESS_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd_guard = CwdGuard::capture();
        let _env_restore = crate::test_support::ProcessEnvRestore::new(&["PATH"]);
        let mut shell = test_shell(HookConfig::default());
        shell.enter_interactive();

        shell
            .execute_interactive_line("WINCH_SEEN=0; trap 'WINCH_SEEN=1' WINCH")
            .unwrap();
        assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);

        // A stale jump from outside the resize poll must never be reported as a
        // resize exit, whether or not a resize occurs.
        shell.session_exit_jump = Some(9);
        assert_eq!(shell.apply_terminal_size_observation(100, 30, true), None);
        assert_eq!(shell.apply_terminal_size_observation(120, 40, true), None);
        assert_eq!(
            shell.session().variable_value("WINCH_SEEN").as_deref(),
            Some("1")
        );
        assert_eq!(shell.take_session_exit_jump(), Some(9));
    }
}

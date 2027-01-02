# `completion/` Module Ownership Table (`niubash#894` / `niubash#863`)

This ledger closes the overdue `#894` acceptance item paired with `#863`:
every non-test source file under `crates/niubash-runtime/src/completion/`
has an explicit owner, role, and engine-vs-host boundary ruling.

Per `#894` Rule 1 (Single-Mechanism Law), `rubash` owns GNU completion
semantics (`complete` / `compgen` / compspec evaluation). Host code in
`crates/niubash-runtime/src/completion/` is restricted to:

1. **呈现，非生产 (Presentation, non-production)**: line-editor menu rendering,
   navigation state machines, stop rules, and `LS_COLORS` styling. None of
   these modules synthesize shell candidates.
2. **宿主编排 / 桥接 (Host coordinator / bridge)**: reedline `Completer`
   adaptation, context parsing, and delegating authoritative lookup to
   `rubash::api::Session::complete_detailed` first.
3. **宿主专属产品面 (Host-only product surface)**: embedded WinuxCmd TOML
   tables, external TOML definitions, and readline-specific UX helpers that
   only activate when no GNU compspec owns the command.
4. **宿主交互回退生产面 (Host interactive fallback producer)**: fast cached
   directory/command/variable/host/user lookups for interactive TAB UX and
   dedicated GNU readline widgets (`M-~`, `M-@`).

## Per-File Ownership Ledger (27 source files)

| File | Role | Owner | Candidate Production | Boundary & Disposition |
| --- | --- | --- | --- | --- |
| `bash_import.rs` | 宿主专属产品面 (Host-only product surface) | niubash | No (offline/static parser) | Parses external bash-completion files into host `CommandDef` structs; does not execute shell compspecs. |
| `brace.rs` | 宿主专属产品面 (Host-only product surface) | niubash | No (post-processor) | Pure port of GNU readline `bracecomp.c` (`complete-into-braces`, `M-{`); compresses an existing candidate slice. |
| `column_menu.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Multi-column grid menu wrapper over reedline `ColumnarMenu` with two-step stop rule and `menu_open` flag. |
| `command.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | Yes (command-position fallback) | Collects PATH/builtin command names and cache invalidation for interactive command-position TAB & `CommandProbe`; yields to engine compspecs. |
| `completer.rs` | 宿主编排 / 桥接 (Host coordinator / bridge) | niubash | Delegates to `rubash` (with `$VAR` early path) | Top-level reedline `Completer`: for `$VAR` words `complete_input` may return early via `VariableCompleter::complete` before checking `has_compspec`; otherwise queries `rubash` (`NIU_COMPDEFS` -> GNU compspec) authoritatively and falls back to host tables/paths only when no compspec owns the command. |
| `completer_command_pos.rs` | 宿主编排 / 桥接 (Host coordinator / bridge) | niubash | Yes (command-position cwd/alias/function fallback) | Command-position cwd-path, alias, and function suggestion builders plus `format_completions_for` extracted from `completer.rs` (Refs #894); strictly subordinate to engine compspecs. |
| `completer_helpers.rs` | 宿主编排 / 桥接 (Host coordinator / bridge) | niubash | No | Compdef parsing, quoting, and path escaping helpers extracted from `completer.rs`; does not synthesize candidates. |
| `completer_state.rs` | 宿主编排 / 桥接 (Host coordinator / bridge) | niubash | No | `CompletionState` loads plugins and tracks shared completion state. `CommandProbe` caches command lookups and the PATH index. |
| `cycle_menu.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | `select` (zsh menu-select) and `cycle` menu interaction state machine, frozen snapshot, and menu rendering. |
| `cycle_menu_grid.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Pure 2D grid geometry and zsh `domenuselect` cursor movement math extracted from `cycle_menu.rs`; never produces candidates. |
| `cycle_menu_render.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Menu rendering helpers (`render_vertical_cells`) and `impl Menu for CycleMenu` extracted from `cycle_menu.rs`; never produces candidates. |
| `cycle_menu_session.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Tracks the active menu session, line edits, rollback and viewport scrolling for existing candidates. |
| `external.rs` | 宿主专属产品面 (Host-only product surface) | niubash | Yes (host TOML tables only) | Loads bundle/user TOML completion definitions (`CommandCompletionPlugin`); strictly subordinate to GNU `complete` compspecs. |
| `external_cache.rs` | 宿主专属产品面 (Host-only product surface) | niubash | No | Disk/memory cache key, TTL/mtime freshness, and parsed-cache path helpers extracted from `external.rs`; never produces candidates. |
| `external_dynamic.rs` | 宿主专属产品面 (Host-only product surface) | niubash | Yes (host dynamic command values) | Dynamic command execution, cache reads, command merging, and executable lookup helpers extracted from `external.rs`; strictly subordinate to GNU `complete` compspecs. |
| `file_colors.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Parses `LS_COLORS` and applies ANSI styling to already-produced filesystem candidates. |
| `gnu_menu.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Opt-in literal GNU readline transcript-list menu (`NIU_COMPLETION_STYLE=gnu`): columnar layout and repaint only. |
| `insert_menu.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | First-TAB longest-common-prefix stop wrapper for `NIU_COMPLETION_INTERACTION=insert`. |
| `menu_open.rs` | 呈现，非生产 (Presentation, non-production) | niubash | No | Shared `AtomicBool` menu-open adapter so ghost-text autosuggest stands down while any menu is open. |
| `mod.rs` | 宿主编排 / 桥接 (Host coordinator / bridge) | niubash | No | Shared module wiring, `CompletionMatchMode`, `CompletionBehavior`, `CompletionContext`, and `ShellWord` helpers. |
| `path.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | Yes (cached path fallback) | Session-keyed `DirListing` cache and interactive filesystem completion (drive letters, menu labels) used when no compspec owns the argument. |
| `path_cache.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | No | Session-keyed `DirListing` cache, `ExecFingerprint` revalidation, and `entry_is_executable` helpers extracted from `path.rs`; never produces candidates. |
| `path_glob.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | No | Pure glob/extglob pattern matching helpers (`*`, `?`, `[...]`, `@/?/*/+/!()`) extracted from `path.rs` for interactive filename filtering. |
| `path_simulated.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | No | Simulated `/dev` and `/proc` namespace completion helpers extracted from `path.rs` (Refs #627 / #894); delegates to the engine's special-path registry. |
| `sources.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | Yes (readline widgets `M-~`/`M-@`) | Host-owned sources for GNU readline's explicit `complete-username` (`M-~`) and `complete-hostname` (`M-@`) widgets. |
| `variables.rs` | 宿主交互回退生产面 (Host interactive fallback) | niubash | Yes (variable completion) | Interactive `$VAR` completion called from `complete_input` (`completer.rs:781-787`) before `has_compspec` / `complete_detailed`; matching variables return early even when the command has an engine compspec (documented current exception). |
| `winuxcmd_assets.rs` | 宿主专属产品面 (Host-only product surface) | niubash | Yes (embedded applet tables) | Compiled `include_str!` fallback definitions for bundled WinuxCmd applets; never overrides GNU `complete`. |

## Ratchet

`crates/niubash-runtime/tests/completion_ownership_ratchet.rs` verifies on
every CI run that:

1. Every non-test `.rs` file in `crates/niubash-runtime/src/completion/` is
   listed in the ledger table above.
2. No stale/deleted filename remains in the ledger table.
3. The menu/presentation modules (`column_menu.rs`, `cycle_menu.rs`,
   `gnu_menu.rs`, `insert_menu.rs`, `menu_open.rs`, `file_colors.rs`) remain
   explicitly classified as `呈现，非生产`.

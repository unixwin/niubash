//! Explicit setup wizard.
//!
//! Phase 1 of niubash#359 removes automatic startup configuration writes.
//! Explicit setup still writes configuration; the later full write prohibition
//! remains outstanding. This module is not an automatic startup entry point.
//!
//! Minimal external-first flow (niubash#145 owner decision 2026-09-28): the
//! built-in theme/plugin stack is retired, so the wizard writes a clean rc
//! and, when external plugin-manager sources are installed, offers
//! their themes (oh-my-bash) through the bash-compatible PS1 channel. Every
//! question defaults to "no change", nothing is installed without an
//! explicit pick. Presets stay available non-interactively via
//! `niu setup --preset <name>` as alias-comfort levels.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::interactive_menu::{self, pad_display, Selection};
use crate::path_utils::shell_home_dir;

const PRIMARY_RC_FILE: &str = ".niubashrc";
const SETUP_DONE_FILE: &str = ".setup-done";

/// One-shot handoff marker (niubash#180): every rc rewrite leaves
/// `~/.niubash/setup-apply-pending` behind, and a live interactive session
/// consumes it at its next prompt to re-source the new rc in-process —
/// writing the configuration and applying it to the running session are no
/// longer two different verbs. The consumer lives in `shell.rs`
/// ([`crate::shell`] `apply_setup_config_if_pending`); a session that
/// sources the rc at startup consumes stale markers as its baseline, so
/// only a setup that ran while the session was live triggers the re-apply.
const APPLY_PENDING_FILE: &str = "setup-apply-pending";

/// Schema marker for the wizard answers file (`~/.niubash/wizard-answers.json`).
const WIZARD_ANSWERS_SCHEMA: &str = "niubash:wizard-answers@0.1.0";

/// Schema marker for the setup journal (`~/.niubash/setup-journal.json`).
const SETUP_JOURNAL_SCHEMA: &str = "niubash:setup-journal@0.1.0";

/// What one applied setup run changed — the durable side of the undo
/// contract (§0 iron law 3: every wizard write is reversible). The finish
/// screen prints one undo command per entry; `niu plugin rollback` /
/// `niu plugin source rollback` cover the bundle/source channels.
#[derive(Debug, Default)]
struct SetupJournal {
    /// Proposal sample written because `~/.niubashrc` already existed
    /// (niubash#359 create-only: there is no rc backup anymore — an
    /// existing rc is never touched, so there is nothing to restore).
    rc_sample: Option<PathBuf>,
    /// `true` when this run *created* the rc (fresh install: no previous
    /// rc existed). The undo receipt must then cover the write itself —
    /// remove the generated rc and the setup-done marker (niubash#179
    /// L02-1).
    rc_created: bool,
    /// Theme picked from an external source: (name, source id).
    theme: Option<(String, String)>,
    /// Preset name when `niu setup --preset` produced this rc.
    preset: Option<String>,
    /// Lasting niu-git answer ("never" / "installed").
    niu_git: Option<String>,
    /// Global `credential.helper` configured during this run, if opted in.
    git_credential_helper: Option<String>,
    /// Plugin collection applied by this run: name + the source ids that
    /// landed, so the undo lines can name each one.
    collection: Option<CollectionJournal>,
}

/// The journalable part of a wizard collection apply.
#[derive(Debug, Default)]
struct CollectionJournal {
    name: String,
    /// Source ids that actually landed (undo targets).
    sources: Vec<String>,
    /// Entries that failed to install (recipe ids), plus a
    /// `"apply failed: <error>"` row when the whole apply errored — the
    /// journal tells the truth about partial and total failure alike
    /// (journey run-13 observation: a failed apply was journaled as a
    /// bare success line and the finish screen said nothing).
    failed: Vec<String>,
}

fn setup_journal_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join("setup-journal.json")
}

/// The on-disk form of [`SetupJournal`]: the applied-run receipt. The
/// field names are the ones the pre-1.5.0 TOML journal used — only the
/// syntax changed (the 1.5.0 product-TOML deletion). Nothing parses
/// this file back: it is the durable copy of the undo receipt the
/// finish screen prints, overwritten whole by the next setup run, so
/// a pre-1.5.0 TOML receipt is simply replaced on the next run and is
/// never converted.
#[derive(Serialize)]
struct SetupJournalRecord<'a> {
    schema: &'a str,
    applied_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rc_sample: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    rc_created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    theme: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    theme_source: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    niu_git: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git_credential_helper: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    collection: Option<&'a str>,
    #[serde(skip_serializing_if = "string_list_is_empty")]
    collection_sources: &'a [String],
    // Honesty (journey run-13): a collection whose entries failed — or
    // whose whole apply errored — must never read back as a success.
    #[serde(skip_serializing_if = "string_list_is_empty")]
    collection_failed: &'a [String],
}

/// `skip_serializing_if` predicate for the journal record's list fields
/// (serde hands it a reference to the field, hence the double borrow).
fn string_list_is_empty(list: &&[String]) -> bool {
    list.is_empty()
}

/// Write the journal for the run that was just applied. Failures are
/// reported but never fail the wizard (the rc write already succeeded).
fn write_setup_journal(home: &std::path::Path, journal: &SetupJournal) {
    let path = setup_journal_path(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let empty: &[String] = &[];
    let record = SetupJournalRecord {
        schema: SETUP_JOURNAL_SCHEMA,
        applied_at: timestamp_id(),
        rc_sample: journal
            .rc_sample
            .as_ref()
            .map(|sample| sample.to_string_lossy().into_owned()),
        rc_created: journal.rc_created,
        theme: journal.theme.as_ref().map(|(theme, _)| theme.as_str()),
        theme_source: journal.theme.as_ref().map(|(_, source)| source.as_str()),
        preset: journal.preset.as_deref(),
        niu_git: journal.niu_git.as_deref(),
        git_credential_helper: journal.git_credential_helper.as_deref(),
        collection: journal.collection.as_ref().map(|c| c.name.as_str()),
        collection_sources: journal
            .collection
            .as_ref()
            .map(|c| c.sources.as_slice())
            .unwrap_or(empty),
        collection_failed: journal
            .collection
            .as_ref()
            .map(|c| c.failed.as_slice())
            .unwrap_or(empty),
    };
    let body = match serde_json::to_string_pretty(&record) {
        Ok(mut body) => {
            body.push('\n');
            body
        }
        Err(err) => {
            println!(
                "  \u{26a0}\u{fe0f}  {} {err}",
                Lang::detect().tr("could not write the setup journal")
            );
            return;
        }
    };
    if let Err(err) = std::fs::write(&path, body) {
        println!(
            "  \u{26a0}\u{fe0f}  {} {err}",
            Lang::detect().tr("could not write the setup journal")
        );
    }
}

/// One undo command per journal entry (§6.3). A fresh install (niubash#179
/// L02-1) has no previous rc to restore, so its receipt covers the write
/// itself: remove the generated rc (guard block included) and the setup
/// marker. An rc that already existed was never touched (niubash#359
/// create-only), so its undo line only removes the parked proposal sample.
/// Source ids are deduplicated (L02-2): when the theme and the collection
/// name the same source, the removal line prints once.
fn setup_undo_lines(home: &std::path::Path, journal: &SetupJournal) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(sample) = &journal.rc_sample {
        lines.push(format!(
            "rm {}                  # remove the unused proposal sample (the rc was never touched)",
            sample.display()
        ));
    }
    if journal.rc_created {
        lines.push(format!(
            "rm {}                  # fresh install: remove the generated rc",
            home.join(PRIMARY_RC_FILE).display()
        ));
        lines.push(format!(
            "rm {}                  # and the setup-done marker",
            home.join(".niubash").join(SETUP_DONE_FILE).display()
        ));
    }
    let mut named_sources: BTreeSet<&str> = BTreeSet::new();
    if let Some((theme, source)) = &journal.theme {
        lines.push(format!(
            "niu plugin disable {theme}          # drop the theme pick"
        ));
        if named_sources.insert(source.as_str()) {
            lines.push(format!(
                "niu plugin source remove {source:<12}  # optional: also delete the tree"
            ));
        }
    }
    if let Some(collection) = &journal.collection {
        for id in &collection.sources {
            // Deduplicated (niubash#179 L02-2): the theme and the collection
            // may name the same source; the removal receipt prints once.
            if named_sources.insert(id.as_str()) {
                lines.push(format!(
                    "niu plugin source remove {id:<12}  # collection '{}': drop the source",
                    collection.name
                ));
            }
        }
    }
    if journal.git_credential_helper.is_some() {
        lines.push(
            "git config --global --unset credential.helper   # remove the configured global credential.helper"
                .to_string(),
        );
    }
    lines
}

/// One retry command per failed collection entry: the exact verb the apply
/// itself named mid-run (`niu plugin distro apply <name>` — verified verb,
/// wired in `run_plugin_distro_command`). Only the failed entries are
/// called out; a healthy apply prints nothing here.
fn setup_retry_lines(journal: &SetupJournal) -> Vec<String> {
    let Some(collection) = &journal.collection else {
        return Vec::new();
    };
    if collection.failed.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "niu plugin distro apply {}     # collection '{}': {} entr{} failed",
        collection.name,
        collection.name,
        collection.failed.len(),
        if collection.failed.len() == 1 {
            "y"
        } else {
            "ies"
        }
    )]
}

/// niu-git recipe id in the compiled-in plugin recipe index. The wizard
/// only ever names this recipe; its install pick prints the recipe's
/// package-manager recommendation (wpm first — niu-git ships in the wpm
/// index — plus the upstream releases page). niu itself installs nothing
/// (download retraction, owner ruling 2026-10-04). Windows-only because
/// niu-git is Windows-native git (the topic and the question never appear
/// on other platforms).
#[cfg(windows)]
const NIUGIT_RECIPE_ID: &str = "niugit";
/// The primary install command the wizard's Install pick recommends
/// (shown in the menu and the summary row). Windows-only, same gate as
/// the question.
#[cfg(windows)]
const NIUGIT_WPM_COMMAND: &str = "wpm install niugit";

/// Tools probed on PATH during preflight; drives the environment summary.
/// These are application tools (plus git/docker/npm style runtimes) —
/// probes only: installing them is the system package manager's job (wpm
/// first on Windows, owner correction 2026-10-03; native managers
/// elsewhere). niu never downloads executables.
const PROBED_TOOLS: &[&str] = &[
    "git", "fzf", "eza", "bat", "starship", "zoxide", "fd", "rg", "dust", "duf", "erd", "direnv",
    "kubectl", "docker", "npm", "thefuck",
];

/// Windows-only probe additions: wpm exists only on Windows — the name must
/// never surface (probe lists included) on other platforms.
#[cfg(windows)]
const PLATFORM_PROBED_TOOLS: &[&str] = &["wpm"];
#[cfg(not(windows))]
const PLATFORM_PROBED_TOOLS: &[&str] = &[];

/// How a bundled component's `<root>\usr\bin` entries relate to its payload.
/// Only `Shim` entries are winuxcmd.exe link names — those are the names
/// `wpm links rebuild` cannot reach on a state-free bundled install, so the
/// installer/startup reconcile heals them itself (niubash#468).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BundledLayout {
    /// `usr\bin\<name>.exe` is a winuxcmd.exe link that forwards into
    /// `opt\<opt_dir>\` by argv[0] (the wpm `layout: shim` shape).
    Shim,
    /// `usr\bin\<name>.exe` IS the payload binary (the wpm `layout: flat`
    /// shape) — the installer payload delivers its bytes, and relinking it
    /// to winuxcmd.exe would be a downgrade, never a repair.
    Flat,
}

/// One release-bundle component (niubash#230 preinstall manifest,
/// `scripts/release/preinstall.json`): the release CI installs it into the
/// staged WinuxCmd root as `<root>\opt\<opt_dir>\<exe>` plus a winuxcmd.exe
/// hardlink shim in `<root>\usr\bin`. Detection treats an existing payload or
/// shim as "already present" so the wizard never reports a bundled component
/// as missing and never re-recommends installing it.
pub(crate) struct BundledComponent {
    /// The wpm package name (as in the manifest) — used for labeling.
    pub package: &'static str,
    /// Subdirectory under `<root>\opt` carrying the payload.
    pub opt_dir: &'static str,
    /// Executable file names inside the opt payload directory.
    pub exes: &'static [&'static str],
    /// Shim names (hardlinks) under `<root>\usr\bin`.
    pub shims: &'static [&'static str],
    /// `PROBED_TOOLS` names this component satisfies when present.
    tools: &'static [&'static str],
    /// Whether `shims` are winuxcmd.exe link names or the payload itself.
    pub layout: BundledLayout,
}

/// The components the release bundle ships (#230). Keep in sync with
/// `scripts/release/preinstall.json`; detection is fail-open — a component
/// the release leg skipped (arm64: niugit/gawk) simply stays undetected.
const BUNDLED_COMPONENTS: &[BundledComponent] = &[
    BundledComponent {
        package: "gawk",
        opt_dir: "gawk",
        exes: &["gawk.exe", "awk.exe"],
        shims: &["gawk.exe", "awk.exe"],
        tools: &["gawk", "awk"],
        layout: BundledLayout::Shim,
    },
    BundledComponent {
        package: "niugit",
        opt_dir: "niugit",
        exes: &["git.exe"],
        shims: &["git.exe"],
        tools: &["git"],
        layout: BundledLayout::Flat,
    },
    BundledComponent {
        package: "ripgrep",
        opt_dir: "ripgrep",
        exes: &["rg.exe"],
        shims: &["rg.exe"],
        tools: &["rg"],
        layout: BundledLayout::Flat,
    },
    BundledComponent {
        package: "fd",
        opt_dir: "fd",
        exes: &["fd.exe"],
        shims: &["fd.exe"],
        tools: &["fd"],
        layout: BundledLayout::Flat,
    },
];

/// Which bundled components are present under a WinuxCmd installation root:
/// a component counts as present when its opt payload *or* any usr\bin shim
/// exists (the shim alone already forwards into the payload through the
/// winuxcmd dispatcher). Pure over its inputs so tests can stage a fake
/// root; `None` root (no winuxcmd found) means nothing is bundled.
fn bundled_components_at(root: Option<&std::path::Path>) -> Vec<&'static str> {
    let Some(root) = root else {
        return Vec::new();
    };
    let usr_bin = root.join("usr").join("bin");
    BUNDLED_COMPONENTS
        .iter()
        .filter(|c| {
            let opt = root.join("opt").join(c.opt_dir);
            c.exes.iter().any(|exe| opt.join(exe).is_file())
                || c.shims.iter().any(|shim| usr_bin.join(shim).is_file())
        })
        .map(|c| c.package)
        .collect()
}

/// The bundled components of the *running* installation: the opt/ tree of
/// the discovered winuxcmd root. Shared with `niu doctor` so both surfaces
/// report the same truth.
pub(crate) fn bundled_components() -> Vec<&'static str> {
    bundled_components_at(
        crate::winuxcmd::find_winuxcmd()
            .as_deref()
            .map(crate::winuxcmd::installation_root)
            .as_deref(),
    )
}

/// The bundled components whose `usr\bin` entries must be the winuxcmd.exe
/// image (`layout: shim` in wpm terms — gawk today). Their names sit outside
/// `wpm links rebuild`'s reconcile set on a bundled install because the
/// product ships no `.wpm` state, which is exactly how 1.4.1 left 1.4.0-era
/// `awk.exe`/`gawk.exe` copies behind on upgrade (niubash#468). The winuxcmd
/// module owns the reconcile; this just names the set.
pub(crate) fn bundled_link_shim_components() -> impl Iterator<Item = &'static BundledComponent> {
    BUNDLED_COMPONENTS
        .iter()
        .filter(|component| component.layout == BundledLayout::Shim)
}

// ── Wizard language ─────────────────────────────────────────────────────────
//
// The wizard is the one niubash surface every new user reads, so it carries a
// built-in Chinese string table alongside English — no external catalogs, no
// framework. Detection order: an explicit `NIU_LANG` override wins, then
// POSIX-style `LC_ALL`/`LANG`, then the Windows UI language. Any string
// without a translation falls back to English, and the generated rc file
// itself always stays English (it is bash code plus comments).

/// UI language for the setup wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Lang {
    #[default]
    En,
    Zh,
}

impl Lang {
    fn detect() -> Lang {
        if let Some(value) = std::env::var_os("NIU_LANG") {
            let value = value.to_string_lossy().to_lowercase();
            if value.starts_with("zh") {
                return Lang::Zh;
            }
            if !value.is_empty() {
                return Lang::En;
            }
        }
        for name in ["LC_ALL", "LANG"] {
            if let Some(value) = std::env::var_os(name) {
                let value = value.to_string_lossy().to_lowercase();
                if value.starts_with("zh") {
                    return Lang::Zh;
                }
                if !value.is_empty() {
                    return Lang::En;
                }
            }
        }
        if ui_language_is_chinese() {
            return Lang::Zh;
        }
        Lang::En
    }

    /// Translate a wizard string (English literal as the key). Untranslated
    /// keys fall back to the English text, so partial translations stay safe.
    fn tr<'a>(&self, en: &'a str) -> &'a str {
        match self {
            Lang::En => en,
            Lang::Zh => zh(en).unwrap_or(en),
        }
    }
}

/// True when the wizard language resolves to Chinese. Shared with the
/// interactive menu hint so the one line it owns matches the wizard around
/// it; the i18n itself stays embedded in this module.
pub(crate) fn wizard_lang_is_chinese() -> bool {
    Lang::detect() == Lang::Zh
}

/// True when the Windows user UI language is Chinese (any sublanguage).
#[cfg(windows)]
fn ui_language_is_chinese() -> bool {
    // LANG_CHINESE is the primary-language id 0x04; the low 10 bits of a
    // LANGID carry the primary language.
    const LANG_CHINESE: u32 = 0x04;
    let langid = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } as u32;
    (langid & 0x3FF) == LANG_CHINESE
}

#[cfg(not(windows))]
fn ui_language_is_chinese() -> bool {
    false
}

/// How the `{git}` prompt segment is produced — or whether starship owns the
/// whole prompt outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitBackend {
    /// Host-provided git snapshot rendered by the niubash prompt.
    #[default]
    Native,
    /// `starship module git_branch/git_status` renders just the `{git}`
    /// segment; the niubash prompt template and theme still apply.
    StarshipSegment,
    /// The bundle `starship` plugin runs `starship init bash`, which owns
    /// PS1/PROMPT_COMMAND — niubash prompt template and internal git status
    /// are disabled.
    StarshipFull,
}

/// Everything the wizard can write into `~/.niubashrc`. The built-in
/// theme/plugin stack is retired (niubash#145), so this is down to the
/// external-source theme pick plus display preferences and aliases.
///
/// Empty-string fields mean "no override": the generated rc omits the line
/// entirely, so wizard "skip" paths stay side-effect free.
#[derive(Debug, Clone, Default)]
pub struct WizardConfig {
    /// External-source theme name (oh-my-bash); empty means no theme block.
    pub theme: String,
    /// Source id (e.g. "oh-my-bash") when `theme` is an external-source
    /// theme; the rc activates it through the guarded source loader and the
    /// bash-compatible PS1 channel.
    pub theme_source_id: Option<String>,
    pub cwd_style: String,
    pub completion_style: String,
    /// The Q2.7 pick (niubash#631): the `NIU_COMPLETION_INTERACTION`
    /// value; empty means no override, like `completion_style`.
    pub completion_interaction: String,
    /// Extra `alias name='cmd'` lines appended to the generated rc.
    pub aliases: Vec<(String, String)>,
    /// Opt-in (default off): append the standard carapace-bin integration
    /// snippet to the generated rc. The shell core carries no completion
    /// provider — external providers integrate as rc data through the
    /// standard bash completion protocol; the snippet is guarded and stays a
    /// no-op until the user installs carapace-bin themselves.
    pub external_completion_snippet: bool,
}

/// The theme question's outcome. `Keep` writes no theme lines, mirroring
/// whatever is already active (product defaults on a fresh install).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ThemePick {
    Keep,
    External { name: String, source_id: String },
}

/// One theme in the wizard gallery.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ThemeGalleryEntry {
    pub name: String,
    pub source_id: String,
    pub adapter: String,
}

/// The theme gallery: themes from installed external plugin-manager
/// sources (oh-my-bash), sorted by name. The built-in/user TOML theme
/// layers are retired with the plugin stack (niubash#145).
#[derive(Debug, Clone)]
struct ThemeGallery {
    entries: Vec<ThemeGalleryEntry>,
}

fn theme_gallery() -> ThemeGallery {
    let mut external: Vec<ThemeGalleryEntry> = crate::plugins::sources::source_theme_entries()
        .into_iter()
        .map(|entry| ThemeGalleryEntry {
            name: entry.name,
            source_id: entry.source_id,
            adapter: entry.adapter_display,
        })
        .collect();
    // Sort by (name, source priority, source id), then keep the FIRST entry
    // per name. The priority tier is the fix for the journey's J5 gap
    // (run-13, 2026-10-04): with several frameworks installed, both may ship
    // a same-named theme (powerline-multiline exists in oh-my-bash AND
    // bash-it) and the old plain-name sort kept whichever the registry
    // happened to list first — silently routing the pick through the other
    // framework's adapter. Resolution now follows the product's framework
    // order: oh-my-bash is niu's primary external framework (the base of
    // every built-in collection, the rc template's default theme channel),
    // so a shared name activates through ITS native loader; every other
    // source follows alphabetical tie-break so the gallery stays
    // deterministic regardless of registry order.
    external.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| {
                crate::plugins::sources::primary_theme_source_rank(&a.source_id).cmp(
                    &crate::plugins::sources::primary_theme_source_rank(&b.source_id),
                )
            })
            .then_with(|| a.source_id.cmp(&b.source_id))
    });
    let mut seen = BTreeSet::new();
    external.retain(|entry| seen.insert(entry.name.to_ascii_lowercase()));
    ThemeGallery { entries: external }
}

/// The theme question itself: option 0 is Skip — described by whatever
/// `current` is — then one row per gallery entry with a live preview. Q1
/// and the post-install pick (owner ruling 2026-10-03) share this exact
/// presentation, so both land in the rc through the same ThemePick path.
/// `None` = Ctrl-C.
///
/// The live preview (niubash#170) renders the highlighted theme's real PS1
/// in the pane below the menu: a child `niu` sources the theme's managed
/// block in a sandboxed environment and the ready bytes are painted here —
/// the same [`crate::plugins::theme_preview::GalleryPreviews`] cache the
/// `niu plugin ui` theme section uses. The callback stays synchronous: the
/// Measure pass answers from constants (no renders), a Draw pass starts the
/// theme's render lazily and reads the cache (or the bounded placeholder).
fn ask_theme_question(
    io: &mut WizardIo,
    t: &Lang,
    gallery: &ThemeGallery,
    current: &ThemePick,
) -> Option<ThemePick> {
    use crate::interactive_menu::PreviewPhase;
    use crate::plugins::theme_preview::{GalleryPreviews, PreviewState, RENDERING_PLACEHOLDER};

    let mut options = vec![match current {
        ThemePick::Keep => t.tr("Skip - keep my current theme").to_string(),
        pick @ ThemePick::External { .. } => format!(
            "{} ({})",
            t.tr("Skip - keep my current theme"),
            describe_theme_pick(pick, *t)
        ),
    }];
    for entry in &gallery.entries {
        options.push(entry.name.clone());
    }
    let theme_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let previews = GalleryPreviews::new();
    let preview = move |phase: PreviewPhase, i: usize| -> Vec<String> {
        match phase {
            // Layout sweep: constants only — never start a render per option.
            PreviewPhase::Measure => GalleryPreviews::measure_placeholder(),
            PreviewPhase::Draw if i == 0 => match current {
                ThemePick::Keep => vec![t.tr("current look unchanged").to_string()],
                pick => vec![format!(
                    "{} {}",
                    t.tr("keep"),
                    describe_theme_pick(pick, *t)
                )],
            },
            PreviewPhase::Draw => {
                let entry = &gallery.entries[i - 1];
                // Queue the next neighbor so arrow-key browsing finds its
                // preview already rendered (never waits, niubash#170).
                if let Some(next) = gallery.entries.get(i) {
                    previews.prefetch(&next.source_id, &next.name);
                }
                let mut lines = vec![format!("{} · {}", entry.name, entry.adapter)];
                // Zero grace: the callback must be instant — a fast arrow
                // walk pays this per key. The menu's async pane pickup
                // repaints when the render lands.
                lines.extend(
                    match previews.state_for(
                        &entry.source_id,
                        &entry.name,
                        std::time::Duration::ZERO,
                    ) {
                        PreviewState::Ready(prompt_lines) => prompt_lines,
                        PreviewState::Rendering => vec![t.tr(RENDERING_PLACEHOLDER).to_string()],
                        PreviewState::Unavailable(reason) => {
                            vec![format!("{}{reason})", t.tr("(preview unavailable: "))]
                        }
                    }
                    .into_iter()
                    .take(crate::plugins::theme_preview::MAX_PREVIEW_LINES),
                );
                lines
            }
        }
    };
    let hint =
        t.tr("  │  external themes from your installed plugin sources; Skip changes nothing");
    let idx = io.choice_preview(
        t.tr("  \u{1f3a8}  Pick a theme"),
        0,
        &theme_refs,
        hint,
        &preview,
    )?;
    if idx > 0 {
        let entry = &gallery.entries[idx - 1];
        return Some(ThemePick::External {
            name: entry.name.clone(),
            source_id: entry.source_id.clone(),
        });
    }
    Some(ThemePick::Keep)
}

/// A curated setup preset: an alias-comfort level for `niu setup --preset`.
/// The plugin/theme parts of presets retired with the built-in stack
/// (niubash#145); what remains is aliases plus display preferences.
#[derive(Debug, Clone)]
pub struct Preset {
    pub name: String,
    pub summary: String,
    pub cwd_style: String,
    pub completion_style: String,
    /// Aliases always written into the rc.
    pub aliases: BTreeMap<String, String>,
    /// Binary -> aliases written only when the binary is on PATH.
    pub conditional_aliases: BTreeMap<String, BTreeMap<String, String>>,
}

impl Preset {
    /// Look up a built-in preset by name; panics only on a programmer error.
    fn builtin(name: &str) -> Preset {
        builtin_presets()
            .into_iter()
            .find(|p| p.name == name)
            .expect("built-in preset exists")
    }

    /// Expand this preset into a `WizardConfig` for the probed environment.
    /// Human-readable notes about skipped aliases go to `notes`.
    fn to_config(&self, probe: &EnvProbe, notes: &mut Vec<String>, lang: Lang) -> WizardConfig {
        let mut aliases: Vec<(String, String)> = self
            .aliases
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (bin, map) in &self.conditional_aliases {
            if probe.on_path(bin) {
                aliases.extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
            } else {
                notes.push(fill(
                    lang.tr("aliases for '{}' skipped (not found on PATH)"),
                    &[bin],
                ));
            }
        }

        WizardConfig {
            cwd_style: self.cwd_style.clone(),
            completion_style: self.completion_style.clone(),
            aliases,
            ..WizardConfig::default()
        }
    }
}

/// The presets compiled into niubash, kept as alias-comfort levels.
fn builtin_presets() -> Vec<Preset> {
    let recommended_aliases: BTreeMap<String, String> = [
        ("ll", "ls -la"),
        ("la", "ls -a"),
        ("l", "ls -F"),
        ("..", "cd .."),
        ("...", "cd ../.."),
        ("cls", "clear"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    let mut recommended_cond_aliases: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let eza: BTreeMap<String, String> = [
        ("ls", "eza --icons --git --group-directories-first"),
        ("ll", "eza -lh --icons --git --group-directories-first"),
        ("la", "eza -la --icons --git --group-directories-first"),
        ("lt", "eza --tree --level=2 --icons"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    recommended_cond_aliases.insert("eza".to_string(), eza);
    for (bin, alias, cmd) in [
        ("bat", "cat", "bat -pp"),
        ("dust", "du", "dust"),
        ("duf", "df", "duf"),
        ("fd", "files", "fd"),
        ("erd", "tree", "erd --icons"),
    ] {
        recommended_cond_aliases.insert(
            bin.to_string(),
            [(alias.to_string(), cmd.to_string())].into_iter().collect(),
        );
    }
    // Command-layer entry alias (kept per the 2026-10-03 wpm retraction
    // ruling): `apt` opens the bundled Unix command layer for users who
    // actually have wpm — it is an entry point, never a tool-install
    // recommendation (application tools install through the plugin driver).
    // Conditional on the probe, and Windows-only at compile time: the `wpm`
    // string must never surface in non-Windows builds.
    #[cfg(windows)]
    recommended_cond_aliases.insert(
        "wpm".to_string(),
        [("apt".to_string(), "wpm".to_string())]
            .into_iter()
            .collect(),
    );

    vec![
        Preset {
            name: "recommended".into(),
            summary: "curated daily driver: smart aliases".into(),
            cwd_style: "home".into(),
            completion_style: "column".into(),
            aliases: recommended_aliases,
            conditional_aliases: recommended_cond_aliases,
        },
        Preset {
            name: "poweruser".into(),
            summary: "same aliases plus every tool-conditioned extra".into(),
            cwd_style: "home".into(),
            completion_style: "list".into(),
            aliases: BTreeMap::new(),
            conditional_aliases: BTreeMap::new(),
        },
        Preset {
            name: "minimal".into(),
            summary: "safe everywhere: no extra aliases".into(),
            cwd_style: "home".into(),
            // The non-interactive fallback preset: it follows the product
            // default (column, owner ruling 2026-10-14).
            completion_style: "column".into(),
            aliases: BTreeMap::new(),
            conditional_aliases: BTreeMap::new(),
        },
    ]
}

fn load_presets() -> Vec<Preset> {
    builtin_presets()
}

/// Environment facts collected once, before any question is asked.
struct EnvProbe {
    windows_terminal: bool,
    mintty_hint: bool,
    nerd_font: bool,
    command_links: bool,
    /// Names from `PROBED_TOOLS` that resolved on PATH.
    tools: BTreeSet<String>,
    /// Release-bundle components found under the winuxcmd opt/ tree (#230):
    /// `BUNDLED_COMPONENTS` package names. Their tool names count as present
    /// even when nothing resolves on PATH yet, so the wizard neither
    /// recommends re-installing them nor skips aliases conditioned on them.
    bundled: Vec<&'static str>,
}

impl EnvProbe {
    /// Probed for the running installation; testable form below.
    fn collect() -> Self {
        Self::from_parts(Self::probe_tools(), bundled_components())
    }

    /// The tools that resolve on PATH right now.
    fn probe_tools() -> BTreeSet<String> {
        let tools: BTreeSet<String> = PROBED_TOOLS
            .iter()
            .chain(PLATFORM_PROBED_TOOLS.iter())
            .filter(|tool| on_path(tool))
            .map(|tool| tool.to_string())
            .collect();
        // Windows-only: wpm is also usable through `winuxcmd.exe wpm`
        // without a command link. The name must never surface elsewhere.
        #[cfg(windows)]
        let mut tools = tools;
        #[cfg(windows)]
        if wpm_available() {
            tools.insert("wpm".to_string());
        }
        tools
    }

    /// Test seam: build a probe from explicit facts instead of probing the
    /// live machine.
    fn from_parts(tools: BTreeSet<String>, bundled: Vec<&'static str>) -> Self {
        EnvProbe {
            windows_terminal: std::env::var_os("WT_SESSION").is_some(),
            mintty_hint: std::env::var_os("MSYSTEM").is_some()
                || std::env::var("TERM_PROGRAM")
                    .map(|v| v.eq_ignore_ascii_case("mintty"))
                    .unwrap_or(false),
            nerd_font: crate::fonts::nerd_font_installed(),
            command_links: crate::winuxcmd::command_links_ready(),
            tools,
            bundled,
        }
    }

    fn on_path(&self, tool: &str) -> bool {
        self.tools.contains(tool)
            || self.bundled.iter().any(|pkg| {
                BUNDLED_COMPONENTS
                    .iter()
                    .find(|c| c.package == *pkg)
                    .is_some_and(|c| c.tools.contains(&tool))
            })
    }

    fn print_summary(&self, lang: Lang) {
        let terminal = if self.windows_terminal {
            "Windows Terminal"
        } else {
            lang.tr("classic console")
        };
        // Source annotation: a tool satisfied by the release bundle is
        // labeled "bundled" so the summary never passes a shipped component
        // off as a system install (#230 follow-up). A name that also
        // resolves on PATH prints unannotated — PATH is what actually runs.
        let bundled_names = self.bundled_tool_names();
        let tools = if self.tools.is_empty() && bundled_names.is_empty() {
            lang.tr("none detected").to_string()
        } else {
            let mut names: Vec<String> = self
                .tools
                .union(&bundled_names)
                .map(|tool| {
                    if bundled_names.contains(tool) {
                        format!("{tool} (bundled)")
                    } else {
                        tool.clone()
                    }
                })
                .collect();
            names.sort();
            names.join(" ")
        };
        let bundle = if self.bundled.is_empty() {
            lang.tr("none").to_string()
        } else {
            format!(
                "{} ({})",
                self.bundled.join(" "),
                lang.tr("shipped with the release")
            )
        };
        let label = |en: &str| pad_display(lang.tr(en), 14);
        println!();
        println!("  \u{1f50d}  {}", lang.tr("Environment"));
        println!("  \u{2502}  {} {}", label("terminal"), terminal);
        println!(
            "  \u{2502}  {} {}",
            label("nerd font"),
            if self.nerd_font {
                lang.tr("detected")
            } else {
                lang.tr("not found")
            }
        );
        println!(
            "  \u{2502}  {} {}",
            label("command links"),
            if self.command_links {
                lang.tr("ready")
            } else {
                lang.tr("missing")
            }
        );
        println!("  \u{2502}  {} {}", label("tools"), tools);
        println!("  \u{2502}  {} {}", label("bundle"), bundle);
    }

    /// The `PROBED_TOOLS` names covered by the detected bundle, excluding the
    /// ones already resolved on PATH (those print unannotated as system).
    fn bundled_tool_names(&self) -> BTreeSet<String> {
        self.bundled
            .iter()
            .filter_map(|pkg| BUNDLED_COMPONENTS.iter().find(|c| c.package == *pkg))
            .flat_map(|c| c.tools.iter())
            .filter(|tool| !self.tools.contains(**tool))
            .map(|tool| tool.to_string())
            .collect()
    }
}

/// Interactive question driver with fast-forward and abort handling.
///
/// Esc on any question fast-forwards: every remaining question silently takes
/// its default and the flow lands on the summary. Ctrl-C aborts the wizard.
struct WizardIo {
    interactive: bool,
    fast_forward: bool,
    /// Tests only: queued answers consumed by [`WizardIo::choice_inner`]
    /// before any console interaction — the wizard's test IO seam, so unit
    /// tests drive question flows (including the post-install theme pick)
    /// without a terminal.
    #[cfg(test)]
    script: std::collections::VecDeque<usize>,
}

impl WizardIo {
    fn new(interactive: bool) -> Self {
        WizardIo {
            interactive,
            fast_forward: false,
            #[cfg(test)]
            script: std::collections::VecDeque::new(),
        }
    }

    /// Tests only: an "interactive" io whose answers come from `answers`
    /// (one per question, in order).
    #[cfg(test)]
    fn scripted(answers: &[usize]) -> Self {
        WizardIo {
            interactive: true,
            fast_forward: false,
            script: answers.iter().copied().collect(),
        }
    }

    fn choice(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
    ) -> Option<usize> {
        self.choice_inner(label, default_idx, options, help, None)
    }

    fn choice_preview(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
        preview: &dyn Fn(crate::interactive_menu::PreviewPhase, usize) -> Vec<String>,
    ) -> Option<usize> {
        self.choice_inner(label, default_idx, options, help, Some(preview))
    }

    fn choice_inner(
        &mut self,
        label: &str,
        default_idx: usize,
        options: &[&str],
        help: &str,
        preview: Option<&dyn Fn(crate::interactive_menu::PreviewPhase, usize) -> Vec<String>>,
    ) -> Option<usize> {
        // Test seam: a queued answer wins before any console interaction.
        // `usize::MAX` scripts a Ctrl-C (None).
        #[cfg(test)]
        if let Some(idx) = self.script.pop_front() {
            return if idx == usize::MAX {
                None
            } else {
                Some(idx.min(options.len().saturating_sub(1)))
            };
        }
        if !self.interactive || self.fast_forward || options.is_empty() {
            return Some(default_idx.min(options.len().saturating_sub(1)));
        }
        let selection = match preview {
            Some(pv) => {
                interactive_menu::interactive_choice_ex(label, options, default_idx, help, Some(pv))
            }
            None => interactive_menu::interactive_choice(label, options, default_idx, help),
        };
        match selection {
            Selection::Confirmed(idx) => Some(idx),
            Selection::UseDefault => {
                self.fast_forward = true;
                println!(
                    "  \x1b[2m{} → {}\x1b[0m",
                    label.trim(),
                    options[default_idx]
                );
                Some(default_idx.min(options.len().saturating_sub(1)))
            }
            Selection::Abort => None,
        }
    }

    /// The final Apply/Cancel gate. Unlike ordinary questions this never
    /// honours fast-forward: Esc fast-forward still stops here for an
    /// explicit answer, and Esc *on* this prompt means Cancel.
    fn confirm(&mut self, label: &str, options: &[&str]) -> Option<usize> {
        if !self.interactive || options.is_empty() {
            return Some(0);
        }
        match interactive_menu::interactive_choice(label, options, 0, "") {
            Selection::Confirmed(idx) => Some(idx),
            Selection::UseDefault => Some(options.len() - 1),
            Selection::Abort => None,
        }
    }
}

/// Localized Ctrl-C abort note for the wizard. A free function (not a
/// method) because the `ask!` macro's hygiene rules hide caller locals.
fn print_cancelled_note() {
    println!();
    println!(
        "  \u{1f6d1}  {}",
        Lang::detect().tr("Setup cancelled \u{2014} nothing was written.")
    );
}

/// `format!` for translated templates: substitutes `{}` placeholders left to
/// right. `format!` requires a literal format string, so dynamic translated
/// templates go through this helper instead.
fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_string();
    for arg in args {
        match out.find("{}") {
            Some(pos) => out.replace_range(pos..pos + 2, &arg.to_string()),
            None => break,
        }
    }
    out
}

/// Unwrap an `Option` answer; `None` means Ctrl-C — stop the wizard cleanly.
macro_rules! ask {
    ($call:expr) => {
        match $call {
            Some(value) => value,
            None => {
                print_cancelled_note();
                return Ok(());
            }
        }
    };
}

/// Returns `true` if the user has never run the setup wizard before
/// (i.e. no primary rc file and no setup marker). Other rc files are ignored.
pub fn is_first_run() -> bool {
    let home = setup_home_dir();
    if home.join(PRIMARY_RC_FILE).is_file() {
        return false;
    }
    !home.join(".niubash").join(SETUP_DONE_FILE).is_file()
}

/// Run the interactive setup wizard.
///
/// Prints a welcome banner, asks the user a few questions with defaults,
/// writes `~/.niubashrc`, and creates the `.setup-done` marker. This remains
/// an explicit write path in phase 1 of niubash#359, not the final write-free
/// design; shell startup must not call it.
pub fn run_wizard() -> anyhow::Result<()> {
    run_wizard_inner(false)
}

/// Re-run the setup wizard even if the user already has a startup rc.
pub fn rerun_wizard() -> anyhow::Result<()> {
    run_wizard_inner(true)
}

/// Render the logo to lines and print it alongside welcome text.
fn display_welcome_side_by_side(reconfigure: bool, lang: Lang) {
    let width = crate::interactive_menu::term_width();
    let logo_cols = if width >= 100 { 48 } else { 32 };
    // niubash#195: when stdout is not a terminal (pipe, redirect, CI) the
    // ANSI pixel-art logo degrades to plain text — same content, no escapes.
    let plain = !crate::terminal::stdout_is_terminal();
    let logo_lines: Vec<String> = if plain {
        Vec::new()
    } else {
        crate::logo::render_logo_to_string(logo_cols)
            .lines()
            .map(String::from)
            .collect()
    };

    let mut content = Vec::new();
    content.push(String::new());
    content.push(format!(
        " {}  {} v{}!",
        "\u{1f389}",
        lang.tr("Welcome to Niubash"),
        env!("CARGO_PKG_VERSION")
    ));
    content.push(format!(
        " {}  {}",
        "\u{2728}",
        lang.tr("A native Rust implementation of bash for Windows \u{2014} \
             no WSL, no MSYS2, no emulation layer.")
    ));
    content.push(String::new());
    if reconfigure {
        content.push(
            // niubash#359 create-only: a rerun never touches an existing rc.
            lang.tr(
                "Reconfigure your interactive prompt/plugins. Your existing rc stays untouched.",
            )
            .to_string(),
        );
    } else {
        content.push(lang.tr("Let\u{2019}s get you set up.").to_string());
    }
    content.push(String::new());

    crate::interactive_menu::print_side_by_side(&logo_lines, &content, 100);
}

fn run_wizard_inner(reconfigure: bool) -> anyhow::Result<()> {
    let home = setup_home_dir();
    let lang = Lang::detect();
    let t = lang;

    display_welcome_side_by_side(reconfigure, lang);

    let probe = EnvProbe::collect();
    let mut io = WizardIo::new(crate::terminal::stdio_is_interactive());

    if io.interactive {
        probe.print_summary(lang);
    } else if probe.mintty_hint {
        println!();
        println!(
            "  \u{2139}\u{fe0f}  {}",
            t.tr("This terminal can't host interactive menus (Git Bash/MinTTY).")
        );
        println!(
            "  \u{2502}  {}",
            t.tr("Applying the 'minimal' preset. Re-run `niu setup` inside")
        );
        println!(
            "  \u{2502}  {}",
            t.tr("Windows Terminal, cmd, or PowerShell for the full wizard.")
        );
    }

    // Windows-only at compile time: the recovery hint names the wpm
    // command-layer verb, and `wpm` must never surface in non-Windows
    // builds (the command links themselves are a Windows-only concept).
    #[cfg(windows)]
    if io.interactive && !probe.command_links {
        println!();
        println!(
            "  \u{26a0}\u{fe0f}  {}",
            t.tr("WinuxCmd command links look missing (ls/cat/grep/ln).")
        );
        println!(
            "  \u{2502}  {}",
            t.tr("They are created automatically on startup; if Unix commands still")
        );
        println!(
            "  \u{2502}  {}",
            t.tr("fail after setup, restart niu or run `wpm links rebuild`.")
        );
    }

    // Non-interactive runs stay deterministic: apply the 'minimal' preset.
    if !io.interactive {
        let preset = Preset::builtin("minimal");
        let cfg = preset.to_config(&probe, &mut Vec::new(), lang);
        let outcome = write_rc_and_mark_done(&home, &cfg, lang)?;
        write_setup_journal(
            &home,
            &SetupJournal {
                rc_sample: match &outcome {
                    RcWrite::ExistingKept(sample) => Some(sample.clone()),
                    RcWrite::Created => None,
                },
                rc_created: matches!(outcome, RcWrite::Created),
                preset: Some(preset.name.clone()),
                ..SetupJournal::default()
            },
        );
        return Ok(());
    }

    // --- Q1: theme gallery (external sources only) ---
    let gallery = theme_gallery();
    let current = current_theme_pick(&home);
    let mut theme_pick = ThemePick::Keep;
    if gallery.entries.is_empty() {
        println!();
        println!(
            "  {}",
            t.tr("No external themes installed yet - keeping the default look.")
        );
        println!(
            "  {}",
            t.tr("Browse the ecosystem any time with `niu plugin discover` (read-only).")
        );
    } else {
        theme_pick = ask!(ask_theme_question(&mut io, &t, &gallery, &current));
    }

    // --- Q2.5: plugin collection (only when the ecosystem is empty) ---
    // LazyVim-style progressive disclosure (study §10.2): first run offers
    // one bundled starting point; everything else stays behind `niu plugin
    // recipe list` / `niu plugin ui`. Applying only installs;
    // activation stays an explicit user verb.
    let collection_pick = ask_plugin_collection(&mut io, &t);

    // --- Q2.6: TAB completion shape (2026-10-12 discovery surface) ---
    // The style was invisible config before 1.4.1: no wizard step, no doc,
    // and `NIU_COMPLETION_STYLE` was tribal knowledge — while the default
    // moved to the GNU readline shape. The step runs on first install AND
    // on every `niu setup` re-run (existing users get navigated here too),
    // with the user's current effective style pre-highlighted, so a re-run
    // that changes nothing stays a no-op (the pick is only written when it
    // differs — never forced over an existing configuration).
    let current_completion_style = crate::config::resolve_completion_style().0;
    let completion_style_pick = ask!(ask_completion_style(&mut io, &t, current_completion_style));

    // --- Q2.7: TAB completion interaction (niubash#631) ---
    // The interaction axis joined the style axis in 1.5.0 with a new
    // default (select since niubash#742), so it gets the same discovery discipline as
    // Q2.6: asked on first install AND on every `niu setup` re-run,
    // the current effective value pre-highlighted, written only when
    // the pick differs. The question names the axis in one line apart
    // from Q2.6's shape question, per the ruling.
    let current_completion_interaction = crate::config::resolve_completion_interaction().0;
    let completion_interaction_pick = ask!(ask_completion_interaction(
        &mut io,
        &t,
        current_completion_interaction
    ));

    // --- Q3: niu-git, offered once (never auto-installed, never nagged) ---
    // Windows-only question: niu-git is Windows-native git, and Linux/macOS
    // users already have native git. niu installs nothing itself (download
    // retraction 2026-10-04): the Install pick prints the recommendation —
    // wpm first (niu-git ships in the wpm index; owner correction
    // 2026-10-03), then the upstream releases page.
    let niu_git = match ask_niu_git(&mut io, &t, &home, &probe) {
        Some(choice) => choice,
        // niubash#179 L02-3: Ctrl-C here must print the same cancelled
        // note every other question prints — silent exit is a dead end.
        None => {
            print_cancelled_note();
            return Ok(());
        }
    };

    // --- Q3.5: standalone niu-git global credential.helper (Scheme A) ---
    // Windows-only, opt-in (default Skip), and never offered when an
    // unscoped global credential.helper is already configured.
    let niugit_credential = match ask_niugit_credential_helper(&mut io, &t) {
        Some(choice) => choice,
        None => {
            print_cancelled_note();
            return Ok(());
        }
    };

    // --- Q4: external completion providers (opt-in, default off) ---
    // The provider lives in the rc data layer, never in the shell core.
    let external_completions = match ask_external_completion_provider(&mut io, &t) {
        Some(choice) => choice,
        // niubash#179 L02-3: Ctrl-C here must print the same cancelled
        // note every other question prints — silent exit is a dead end.
        None => {
            print_cancelled_note();
            return Ok(());
        }
    };

    // --- Summary + explicit Apply gate ---
    let mut cfg = build_config(&theme_pick);
    // Only a pick that differs from what is already effective writes an rc
    // line; keeping the default (or the persisted value) leaves the file
    // untouched so the runtime default can keep evolving.
    if completion_style_pick != current_completion_style.as_str() {
        cfg.completion_style = completion_style_pick;
    }
    if completion_interaction_pick != current_completion_interaction.as_str() {
        cfg.completion_interaction = completion_interaction_pick;
    }
    cfg.external_completion_snippet = external_completions;
    print_config_summary(
        &cfg,
        &theme_pick,
        niu_git,
        &niugit_credential,
        collection_pick.as_ref().and_then(|pick| pick.as_deref()),
        lang,
    );
    let confirm_options = [t.tr("Apply"), t.tr("Cancel")];
    let confirm = ask!(io.confirm(
        t.tr("  \u{2705}  Apply this configuration?"),
        &confirm_options,
    ));
    if confirm == 1 {
        println!("  {}", t.tr("Nothing was written."));
        return Ok(());
    }

    let outcome = write_rc_and_mark_done(&home, &cfg, lang)?;
    // The pick is recorded in the spec too (niubash#168): the rc block and
    // the spec entry must not disagree about theme ownership, or every
    // later sync re-materializes the old claim over this choice.
    record_theme_pick_in_spec(&theme_pick);

    // The niu-git question is Windows-only (niu-git is Windows-native git):
    // the Install branch — and the recommendation print — compiles only
    // there. Non-Windows wizard paths never reach NiuGitChoice::Install
    // (ask_niu_git returns Skip), so only the answer memory remains.
    #[cfg(windows)]
    if niu_git == NiuGitChoice::Install {
        recommend_niu_git(&home, lang);
    } else if niu_git == NiuGitChoice::NeverShow {
        write_niu_git_answer(&home, "never");
    }
    #[cfg(not(windows))]
    if niu_git == NiuGitChoice::NeverShow {
        write_niu_git_answer(&home, "never");
    }

    #[cfg(windows)]
    let configured_git_credential_helper = match &niugit_credential {
        NiugitCredentialChoice::Configure(resolved) => {
            match apply_resolved_niugit_credential_helper(resolved, lang) {
                Ok(written) => written,
                Err(err) => {
                    println!(
                        "  \u{26a0}\u{fe0f}  {} {err:#}",
                        lang.tr("Could not configure global git credential.helper:")
                    );
                    None
                }
            }
        }
        _ => None,
    };
    #[cfg(not(windows))]
    let configured_git_credential_helper: Option<String> = None;

    // The collection apply lands after the rc write: it installs sources
    // and prints executable-tool recommendations, collecting
    // per-entry failures the way lazy.nvim collects spec errors (study
    // §10.1) — a failed entry never fails the wizard run.
    let collection_journal = collection_pick
        .flatten()
        .and_then(|name| apply_plugin_collection(&name, lang));

    // --- Post-install theme pick (owner ruling 2026-10-03) ---
    // Sits between the collection apply and the journal write, so the run
    // still produces ONE journal + ONE finish screen whose undo lines
    // cover everything (collection sources + the theme pick through the
    // shared journal.theme entry). Asked only when the apply installed a
    // theme-bearing source; minimal/Skip collections ask nothing.
    let fresh_themes = post_install_theme_candidates(collection_journal.as_ref());
    let mut parked_sample: Option<PathBuf> = None;
    if !fresh_themes.is_empty() {
        if let Some((name, source_id, sample)) =
            run_post_install_theme_pick(&mut io, lang, &home, &fresh_themes, &mut cfg)
        {
            theme_pick = ThemePick::External { name, source_id };
            parked_sample = sample;
        }
    }

    // --- Spec adoption: the run ends spec-managed (1.3.1) ---
    // The collection apply installs through the recipe drivers; in 1.3.0
    // that left the spec unwritten, so every later startup nagged
    // "installed but not declared" with no working migration verb.
    // Skipped when the apply landed nothing (total failure): adopting an
    // empty set would only materialize an empty spec file.
    if collection_journal
        .as_ref()
        .is_some_and(|journal| !journal.sources.is_empty())
    {
        adopt_installed_sources_into_spec(lang);
    }

    // Setup journal + per-entry undo (iron law 3: 失败可回滚). A theme
    // picked either at Q1 or post-install lands in the same field. The
    // rc_sample likewise covers BOTH writes of the run: the Apply
    // write's parked sample when the slot was already occupied, else
    // the post-install pick's parked sample (niubash#1077 — the pick's
    // write runs against the slot the Apply write just created, so its
    // proposal parks too, and the receipt must name it).
    let journal = SetupJournal {
        rc_sample: match &outcome {
            RcWrite::ExistingKept(sample) => Some(sample.clone()),
            RcWrite::Created => parked_sample,
        },
        // Created (no previous rc): the receipt must cover the write itself
        // (niubash#179 L02-1). An existing rc was never touched
        // (niubash#359 create-only), so only the sample is undoable.
        rc_created: matches!(outcome, RcWrite::Created),
        theme: match &theme_pick {
            ThemePick::External { name, source_id } => Some((name.clone(), source_id.clone())),
            ThemePick::Keep => None,
        },
        preset: None,
        // Whatever lasting answer the run recorded ("never"/"recommended");
        // a plain Skip stays transient and journaled as none.
        niu_git: read_niu_git_answer(&home),
        git_credential_helper: configured_git_credential_helper,
        collection: collection_journal,
    };
    write_setup_journal(&home, &journal);

    print_finish_screen(
        &setup_undo_lines(&home, &journal),
        &setup_retry_lines(&journal),
        lang,
    );

    Ok(())
}

/// Apply the picked collection after the Apply gate (study §8/§10.2).
/// Failures are collected per entry (lazy.nvim Spec:log pattern): each one
/// is printed with its repair verb and the run continues — the function
/// itself never fails.
fn apply_plugin_collection(name: &str, lang: Lang) -> Option<CollectionJournal> {
    println!();
    match crate::plugins::distros::apply(name) {
        Ok(outcome) => {
            for report in &outcome.reports {
                println!("    - {}", report.summary);
            }
            for (recipe, error) in &outcome.failures {
                println!("    {} {}: {}", lang.tr("failed"), recipe, error);
            }
            if outcome.failures.is_empty() {
                println!(
                    "  {}  {}",
                    lang.tr("plugin collection"),
                    lang.tr("installed — themes and assets are listed by `niu plugin list`")
                );
            } else {
                println!(
                    "  {}  {} {} {}",
                    lang.tr("plugin collection"),
                    outcome.failures.len(),
                    lang.tr("entries failed — retry with"),
                    format!("`niu plugin distro apply {name}`")
                );
            }
            // The journal records what ACTUALLY landed plus every failed
            // entry — never a bare success line over a partial failure.
            Some(CollectionJournal {
                name: outcome.name,
                sources: outcome.installed_sources,
                failed: outcome
                    .failures
                    .iter()
                    .map(|(recipe, _)| recipe.clone())
                    .collect(),
            })
        }
        Err(err) => {
            println!(
                "  \u{26a0}\u{fe0f}  {} '{name}': {err:#}",
                lang.tr("plugin collection")
            );
            // A totally failed apply is journaled too (zero sources, the
            // error recorded) — the run's history must not silently forget
            // that a collection was picked and failed.
            Some(CollectionJournal {
                name: name.to_string(),
                sources: Vec::new(),
                failed: vec![format!("apply failed: {err:#}")],
            })
        }
    }
}

/// The end-of-run spec adoption (1.3.1): after a collection apply — and
/// the post-install theme pick, so the chosen theme is part of the
/// snapshot — declare every installed source into
/// `~/.niubash/plugins.json` by snapshotting the live selection
/// (`plugins::sync::adopt_installed_sources`, a defensive merge that never
/// clobbers pre-existing entries), then reconcile once so the run ends in
/// the exact state a plain `niu plugin sync` keeps. 1.3.0 left the spec
/// unwritten here and every later startup nagged "installed but not
/// declared" with no working migration verb; the wizard now ends
/// spec-managed (the spec is the single source of truth).
fn adopt_installed_sources_into_spec(lang: Lang) {
    match crate::plugins::sync::adopt_installed_sources() {
        Ok(adopted) if !adopted.is_empty() => {
            // Rows are informational here — the install reports were
            // printed above; this pass settles the registry's
            // spec_enabled/spec_theme so the next sync is a no-op.
            let _ = crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default());
            println!();
            println!(
                "  \u{1f4dd}  {}",
                fill(
                    lang.tr("plugin spec written — {} source(s) declared; \
                         `niu plugin sync` keeps them in sync",),
                    &[&adopted.len().to_string()]
                )
            );
        }
        Ok(_) => {}
        Err(err) => println!(
            "  \u{26a0}\u{fe0f}  {}: {err:#}",
            lang.tr("could not write the plugin spec")
        ),
    }
}

// ── Post-install theme pick (owner ruling 2026-10-03: 装完即选主题) ──────────
//
// After the wizard applies a collection that installs theme-bearing
// sources, the SAME run offers the theme gallery built from the fresh
// source — one run, out-of-the-box. The pick then goes through the same
// ThemePick → build_config → rc path as a Q1 pick, so the journal/undo
// contract covers it identically (niubash#647: there is no trust step
// anywhere in this flow — installed sources list their themes directly).

/// The freshly installed sources that can bear themes: tree present, and
/// their adapter lists at least one theme asset (`asset_kinds` carries
/// `SourceAssetKind::as_str()` values — "theme"). Only these trigger the
/// post-install gallery offer; bash-completion and friends stay out of it.
fn theme_bearing_installed_sources(installed: &[String]) -> Vec<String> {
    crate::plugins::sources::list_sources()
        .into_iter()
        .filter(|status| installed.contains(&status.record.id))
        .filter(|status| !status.missing)
        .filter(|status| status.asset_kinds.iter().any(|kind| kind == "theme"))
        .map(|status| status.record.id)
        .collect()
}

/// Whether the post-install theme question applies to a collection apply
/// (`None` = no collection, Skip, or an apply that failed — ask nothing).
fn post_install_theme_candidates(collection: Option<&CollectionJournal>) -> Vec<String> {
    let Some(collection) = collection else {
        return Vec::new();
    };
    theme_bearing_installed_sources(&collection.sources)
}

/// Run the post-install flow: the theme gallery built from the freshly
/// installed sources. On a pick the rc is rewritten through the same
/// [`write_rc_and_mark_done`] path as a Q1 pick — under create-only the
/// slot is occupied by then (the Apply write just created the rc, or it
/// pre-existed), so the theme-ful proposal parks as the candidates
/// sample, and the caller folds the returned `(name, source_id, parked
/// sample)` into the journal so the undo receipt covers that sample
/// too (niubash#1077).
///
/// Returns `None` when nothing changed (skipped, no gallery). Ctrl-C
/// after Apply does NOT cancel the wizard: state was already written, so
/// the run still lands on the finish screen with its undo receipts — the
/// flow prints a skip note instead.
fn run_post_install_theme_pick(
    io: &mut WizardIo,
    lang: Lang,
    home: &std::path::Path,
    fresh_ids: &[String],
    cfg: &mut WizardConfig,
) -> Option<(String, String, Option<PathBuf>)> {
    let t = lang;
    let gallery = theme_gallery();
    if gallery.entries.is_empty() {
        println!();
        println!(
            "  {}",
            fill(
                t.tr("no themes appeared from {} — pick later with `niu plugin enable <theme>`"),
                &[&fresh_ids.join(", ")]
            )
        );
        return None;
    }

    // The rc the wizard wrote at Apply time has no theme block, so the
    // "current" the Skip option describes is the default look.
    match ask_theme_question(io, &t, &gallery, &ThemePick::Keep) {
        Some(ThemePick::External { name, source_id }) => {
            cfg.theme = name.clone();
            cfg.theme_source_id = Some(source_id.clone());
            // Same write path as a Q1 pick: the guarded activation block
            // lands through generate_rc/write_rc_and_mark_done, so undo
            // (`niu plugin disable <theme>`) and rollback cover it. The
            // write's outcome is NOT discarded (niubash#1077): against
            // the now-occupied slot it parks the theme-ful proposal as
            // the candidates sample, and that sample is part of this
            // run's writes — the caller folds it into the journal.
            let parked_sample = match write_rc_and_mark_done(home, cfg, lang) {
                Ok(RcWrite::ExistingKept(sample)) => Some(sample),
                _ => None,
            };
            // And the spec claim moves with it (niubash#168) — same reason
            // as the Q1 path: rc and spec must not disagree about who owns
            // the theme.
            record_theme_pick_in_spec(&ThemePick::External {
                name: name.clone(),
                source_id: source_id.clone(),
            });
            Some((name, source_id, parked_sample))
        }
        Some(ThemePick::Keep) => None,
        None => {
            println!();
            println!(
                "  \u{23ed}\u{fe0f}  {}",
                t.tr("Theme pick skipped — this run's summary follows")
            );
            None
        }
    }
}

/// Short human description of a theme pick ("classic", "robbyrussell ·
/// oh-my-bash").
fn describe_theme_pick(pick: &ThemePick, t: Lang) -> String {
    match pick {
        ThemePick::Keep => t.tr("default").to_string(),
        ThemePick::External { name, source_id } => format!("{name} · {source_id}"),
    }
}

/// The theme that is active right now: the assignment in the generated
/// plugin loader (the #359 activation plane — the wizard-managed pick
/// lives in `~/.niubash/generated/plugins.niu` since the rc stopped
/// carrying activation content) overridden by a hand-set theme line in
/// the existing rc (`OSH_THEME` marks an oh-my-bash pick, `BASH_IT_THEME`
/// a bash-it pick). The LAST assignment in load order wins, and the host
/// sources the loader BEFORE the user rc, so the scan runs loader-first
/// and an rc line lands last: a hand-set rc theme keeps naming the pick
/// the same way it wins at source time. Used so "Skip — keep my current
/// theme" is honest and side-effect free.
fn current_theme_pick(home: &std::path::Path) -> ThemePick {
    let loader_text =
        std::fs::read_to_string(crate::plugins::loader::generated_root().join("plugins.niu")).ok();
    let rc_text = std::fs::read_to_string(home.join(PRIMARY_RC_FILE)).ok();
    // The native NIU_THEME channel is retired (niubash#145); only the
    // external theme variables identify an active pick — each through its
    // own framework's section (loader) or hand-set line (rc).
    let mut active: Option<(String, String)> = None;
    for text in [loader_text, rc_text] {
        let Some(text) = text else { continue };
        for raw in text.lines() {
            let line = raw.trim().strip_prefix("export ").unwrap_or(raw).trim();
            for (var, source_id) in [("OSH_THEME", "oh-my-bash"), ("BASH_IT_THEME", "bash-it")] {
                if let Some(rest) = line.strip_prefix(var).and_then(|r| r.strip_prefix('=')) {
                    let value = rest.trim().trim_matches('\'').trim_matches('"');
                    if !value.is_empty() {
                        active = Some((value.to_string(), source_id.to_string()));
                    }
                }
            }
        }
    }
    match active {
        Some((name, source_id)) => ThemePick::External { name, source_id },
        None => ThemePick::Keep,
    }
}

/// Build the rc configuration from the wizard answers. Skip paths mirror the
/// previous rc verbatim (theme lines omitted, plugin selection re-emitted),
/// and opting into completions only ever *adds* packs.
/// Build the rc configuration from the wizard answers. Skip keeps every
/// field at its default so the generated rc changes nothing.
fn build_config(theme_pick: &ThemePick) -> WizardConfig {
    let mut cfg = WizardConfig::default();
    if let ThemePick::External { name, source_id } = theme_pick {
        cfg.theme = name.clone();
        cfg.theme_source_id = Some(source_id.clone());
    }
    cfg
}

/// The user's answer to the niu-git question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NiuGitChoice {
    Skip,
    #[cfg(windows)]
    Install,
    NeverShow,
}

// --- niu-git ask: Windows-only at compile time (niu-git is Windows-native
// git; on other platforms native git already exists). niu installs nothing
// itself (download retraction 2026-10-04): the Install pick prints the
// package-manager recommendation — wpm first on Windows (owner correction
// 2026-10-03: wpm is the first-class command-layer tool installer; niu-git
// ships in its index), plus the upstream releases page. Red lines
// unchanged: offered at most once per lasting answer, never
// auto-installed, cfg(windows) only.
#[cfg(windows)]
fn ask_niu_git(
    io: &mut WizardIo,
    t: &Lang,
    home: &std::path::Path,
    probe: &EnvProbe,
) -> Option<NiuGitChoice> {
    let mut niu_git = NiuGitChoice::Skip;
    if read_niu_git_answer(home).is_none() {
        // niubash#230 follow-up: the release bundle may already carry
        // niu-git (opt\niugit). Never re-offer installing what is already
        // there — record the fact so the question stays silent on re-runs.
        if probe.bundled.contains(&"niugit") {
            write_niu_git_answer(home, "installed");
            return Some(NiuGitChoice::Skip);
        }
        let options = [
            format!(
                "{}  {}",
                pad_display(t.tr("Skip"), 14),
                t.tr("default — nothing is installed")
            ),
            format!(
                "{}  {}",
                pad_display(t.tr("Install"), 14),
                NIUGIT_WPM_COMMAND
            ),
            format!(
                "{}  {}",
                pad_display(t.tr("Don't ask again"), 14),
                t.tr("remember this and stop offering")
            ),
        ];
        let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
        let note = if probe.on_path("git") {
            t.tr("  │  a separate GPLv2 project; your current git keeps working either way")
        } else {
            t.tr("  │  a separate GPLv2 project — native Windows git without MSYS")
        };
        let idx = io.choice(
            t.tr("  🧩  niu-git — Windows-native git experience?"),
            0,
            &option_refs,
            note,
        )?;
        niu_git = match idx {
            1 => NiuGitChoice::Install,
            2 => NiuGitChoice::NeverShow,
            _ => NiuGitChoice::Skip,
        };
    }
    Some(niu_git)
}

#[cfg(not(windows))]
fn ask_niu_git(
    _io: &mut WizardIo,
    _t: &Lang,
    _home: &std::path::Path,
    _probe: &EnvProbe,
) -> Option<NiuGitChoice> {
    Some(NiuGitChoice::Skip)
}

/// The user's opt-in answer for standalone `niu-git` global `credential.helper`
/// (Scheme A). Never overwrites an existing unscoped global `credential.helper`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NiugitCredentialChoice {
    NotApplicable,
    #[cfg_attr(not(windows), allow(dead_code))]
    AlreadyConfigured,
    #[cfg_attr(not(windows), allow(dead_code))]
    Skip,
    #[cfg_attr(not(windows), allow(dead_code))]
    Configure(crate::winuxcmd::ResolvedNiugitCredentialHelper),
}

#[cfg(any(windows, test))]
fn ask_niugit_credential_helper_with(
    io: &mut WizardIo,
    t: &Lang,
    bundled_niugit: bool,
    already_configured: bool,
    global_disabled: bool,
    resolved: Option<crate::winuxcmd::ResolvedNiugitCredentialHelper>,
) -> Option<NiugitCredentialChoice> {
    if !bundled_niugit {
        return Some(NiugitCredentialChoice::NotApplicable);
    }
    if already_configured {
        return Some(NiugitCredentialChoice::AlreadyConfigured);
    }
    if global_disabled {
        return Some(NiugitCredentialChoice::NotApplicable);
    }
    let Some(resolved) = resolved else {
        return Some(NiugitCredentialChoice::NotApplicable);
    };
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — leave ~/.gitconfig untouched")
        ),
        format!(
            "{}  git config --global credential.helper {}",
            pad_display(t.tr("Configure"), 14),
            resolved.config_value()
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f510}  Configure global git credential.helper for standalone niu-git?"),
        0,
        &option_refs,
        t.tr("  \u{2502}  in-session niu auto-seeds credentials; standalone winuxcmd\\bin\\git.exe calls from PowerShell/cmd/IDE need a global helper"),
    )?;
    if idx == 1 {
        Some(NiugitCredentialChoice::Configure(resolved))
    } else {
        Some(NiugitCredentialChoice::Skip)
    }
}

#[cfg(windows)]
fn ask_niugit_credential_helper(io: &mut WizardIo, t: &Lang) -> Option<NiugitCredentialChoice> {
    let Some(root) = crate::winuxcmd::find_winuxcmd_root() else {
        return Some(NiugitCredentialChoice::NotApplicable);
    };
    let bundled = crate::winuxcmd::has_bundled_niugit(&root);
    let already_configured = crate::winuxcmd::user_gitconfig_has_credential_helper();
    let global_disabled = crate::winuxcmd::git_config_global_disabled();
    let resolved = if bundled && !already_configured && !global_disabled {
        crate::winuxcmd::resolve_niugit_credential_helper_detail(&root)
    } else {
        None
    };
    ask_niugit_credential_helper_with(
        io,
        t,
        bundled,
        already_configured,
        global_disabled,
        resolved,
    )
}

#[cfg(not(windows))]
fn ask_niugit_credential_helper(_io: &mut WizardIo, _t: &Lang) -> Option<NiugitCredentialChoice> {
    Some(NiugitCredentialChoice::NotApplicable)
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum GitCredentialWriteOutcome {
    Configured(String),
    SkippedExisting,
    // Only the Windows writer (`write_global_git_credential_helper`) can
    // answer this; the platform-neutral gitconfig unit tests never do, so
    // an unconditional variant is dead code in every non-Windows test
    // build — which `-D warnings` turned into a compile failure that kept
    // the whole unix lib suite from running in CI (niubash#955).
    #[cfg(windows)]
    SkippedDisabledGlobalConfig,
}

#[cfg(windows)]
fn primary_user_gitconfig_path() -> PathBuf {
    if let Ok(global) = std::env::var("GIT_CONFIG_GLOBAL") {
        let trimmed = global.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    setup_home_dir().join(".gitconfig")
}

#[cfg(any(windows, test))]
fn append_credential_helper_to_gitconfig_path(
    path: &std::path::Path,
    helper: &str,
) -> anyhow::Result<GitCredentialWriteOutcome> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.into()),
    };
    if crate::winuxcmd::gitconfig_has_unscoped_credential_helper(&existing) {
        return Ok(GitCredentialWriteOutcome::SkippedExisting);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("[credential]\n\thelper = {helper}\n"));
    std::fs::write(path, updated)?;
    Ok(GitCredentialWriteOutcome::Configured(helper.to_string()))
}

#[cfg(windows)]
fn run_git_config_global_credential_helper(
    git_exe: &std::path::Path,
    helper: &str,
) -> std::io::Result<std::process::Output> {
    crate::console_guard::suppressed_command(git_exe)
        .args(["config", "--global", "credential.helper", helper])
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .output()
}

#[cfg(windows)]
fn write_global_git_credential_helper(
    root: &std::path::Path,
    helper: &str,
) -> anyhow::Result<GitCredentialWriteOutcome> {
    if crate::winuxcmd::user_gitconfig_has_credential_helper() {
        return Ok(GitCredentialWriteOutcome::SkippedExisting);
    }
    if crate::winuxcmd::git_config_global_disabled() {
        return Ok(GitCredentialWriteOutcome::SkippedDisabledGlobalConfig);
    }

    let mut candidates = Vec::new();
    if let Some(bundled) = crate::winuxcmd::bundled_niugit_exe(root) {
        candidates.push(bundled);
    }
    if let Some(on_path) = crate::winuxcmd::find_file_in_path_dirs("git.exe") {
        if !candidates.contains(&on_path) {
            candidates.push(on_path);
        }
    }

    for git_exe in candidates {
        match run_git_config_global_credential_helper(&git_exe, helper) {
            Ok(output) if output.status.success() => {
                return Ok(GitCredentialWriteOutcome::Configured(helper.to_string()));
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let msg = stderr.trim();
                anyhow::bail!(
                    "git config --global credential.helper failed (status {}){}",
                    output.status,
                    if msg.is_empty() {
                        String::new()
                    } else {
                        format!(": {msg}")
                    }
                );
            }
            Err(_) => {
                // Non-executable stub or unlaunchable candidate; try next candidate or fallback.
                continue;
            }
        }
    }

    let target = primary_user_gitconfig_path();
    append_credential_helper_to_gitconfig_path(&target, helper)
}

#[cfg(windows)]
fn apply_resolved_niugit_credential_helper(
    resolved: &crate::winuxcmd::ResolvedNiugitCredentialHelper,
    lang: Lang,
) -> anyhow::Result<Option<String>> {
    let Some(root) = crate::winuxcmd::find_winuxcmd_root() else {
        println!(
            "  \u{2139}\u{fe0f}  {}",
            lang.tr("Skipped global git credential.helper — bundled niu-git was not found.")
        );
        return Ok(None);
    };
    match write_global_git_credential_helper(&root, resolved.config_value())? {
        GitCredentialWriteOutcome::Configured(value) => {
            println!(
                "  \u{2705}  {}",
                fill(
                    lang.tr("Configured global git credential.helper = {}"),
                    &[&value]
                )
            );
            Ok(Some(value))
        }
        GitCredentialWriteOutcome::SkippedExisting => {
            println!(
                "  \u{2705}  {}",
                lang.tr(
                    "Skipped global git credential.helper — already configured (kept untouched)."
                )
            );
            Ok(None)
        }
        GitCredentialWriteOutcome::SkippedDisabledGlobalConfig => {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig.")
            );
            Ok(None)
        }
    }
}

/// Opt-in non-interactive global `credential.helper` wiring for standalone
/// `niu-git` (`niu setup --git-credential-helper`, Scheme A).
/// Never overwrites an existing unscoped global `credential.helper`.
pub fn apply_git_credential_helper() -> anyhow::Result<()> {
    let lang = Lang::detect();
    #[cfg(windows)]
    {
        let Some(root) = crate::winuxcmd::find_winuxcmd_root()
            .filter(|root| crate::winuxcmd::has_bundled_niugit(root))
        else {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — bundled niu-git was not found.")
            );
            return Ok(());
        };
        if crate::winuxcmd::user_gitconfig_has_credential_helper() {
            println!(
                "  \u{2705}  {}",
                lang.tr(
                    "Skipped global git credential.helper — already configured (kept untouched)."
                )
            );
            return Ok(());
        }
        if crate::winuxcmd::git_config_global_disabled() {
            println!(
                "  \u{2139}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig.")
            );
            return Ok(());
        }
        let Some(resolved) = crate::winuxcmd::resolve_niugit_credential_helper_detail(&root) else {
            println!(
                "  \u{26a0}\u{fe0f}  {}",
                lang.tr("Skipped global git credential.helper — neither host Git Credential Manager nor bundled wincred was found.")
            );
            return Ok(());
        };
        let _ = apply_resolved_niugit_credential_helper(&resolved, lang)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        println!(
            "  \u{2139}\u{fe0f}  {}",
            lang.tr("Skipped global git credential.helper — Windows-only niu-git setting.")
        );
        Ok(())
    }
}

/// Q4 — external completion providers (opt-in, default off). The shell core
/// carries no completion provider (the #243 embedded carapace source was
/// removed before release): providers integrate as rc data through the
/// standard bash completion protocol. Accepting appends the standard
/// carapace-bin rc snippet — the same block a bash user writes by hand —
/// with the install requirement in a comment; niu installs nothing
/// (download retraction 2026-10-04) and the guarded snippet stays a no-op
/// until carapace-bin is on PATH. `None` = cancelled the wizard.
fn ask_external_completion_provider(io: &mut WizardIo, t: &Lang) -> Option<bool> {
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — add a provider later by editing the rc")
        ),
        format!(
            "{}  {}",
            pad_display(t.tr("carapace"), 14),
            t.tr("append the standard carapace-bin snippet (requires carapace-bin)")
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f50c}  External completion providers (carapace-bin)?"),
        0,
        &option_refs,
        t.tr("  \u{2502}  writes an rc snippet only — any tool speaking the bash completion protocol integrates the same way"),
    )?;
    Some(idx == 1)
}

fn wizard_answers_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join("wizard-answers.json")
}

/// The pre-1.5.0 home of the wizard answers. Read only by the one-shot
/// load-path conversion ([`migrate_legacy_wizard_answers`]); the runtime
/// itself never reads the TOML form.
fn legacy_wizard_answers_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join("wizard-answers.toml")
}

/// Q2.5 — one bundled starting point for a fresh install (study §10.2:
/// progressive disclosure). Offered only when no plugin sources are
/// installed yet; Skip is the default and the ecosystem stays one command
/// away. `None` = cancelled the wizard; `Some(None)` = skip; `Some(name)`
/// = picked a collection to apply after the Apply gate.
fn ask_plugin_collection(io: &mut WizardIo, t: &Lang) -> Option<Option<String>> {
    if !crate::plugins::sources::read_source_registry().is_empty() {
        return Some(None);
    }
    let options = [
        format!(
            "{}  {}",
            pad_display(t.tr("Skip"), 14),
            t.tr("default — browse later with `niu plugin recipe list`")
        ),
        format!(
            "{}  {}",
            pad_display("minimal", 14),
            t.tr("bash-completion only, no frameworks")
        ),
        format!(
            "{}  {}",
            pad_display("recommended", 14),
            t.tr("oh-my-bash + its default theme + completions")
        ),
        format!(
            "{}  {}",
            pad_display("full", 14),
            t.tr(
                "both frameworks + hooks + curated bash plugins; fzf/starship \
                 are suggested installs (niu downloads nothing)"
            )
        ),
    ];
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{1f9f0}  Plugin collection?"),
        0,
        &option_refs,
        t.tr("  |  installs only — activation stays an explicit verb; Skip changes nothing"),
    )?; // cancelled
    let name = match idx {
        1 => Some("minimal"),
        2 => Some("recommended"),
        3 => Some("full"),
        _ => None,
    };
    Some(name.map(str::to_string))
}

/// The TAB completion shape question (2026-10-12 discovery surface). The
/// user's current effective style is pre-highlighted — on a re-run that
/// means "press Enter, change nothing". The four alternatives are each
/// described by their upstream shell identity, so the choice is legible
/// even to someone who never knew `NIU_COMPLETION_STYLE` existed. `None` =
/// Ctrl-C.
fn ask_completion_style(
    io: &mut WizardIo,
    t: &Lang,
    current: crate::config::CompletionStyle,
) -> Option<String> {
    use crate::config::CompletionStyle;
    let entries = [
        (
            CompletionStyle::Gnu,
            "gnu",
            t.tr("literal GNU readline: TAB completes the prefix; TAB again lists"),
        ),
        (
            CompletionStyle::Ide,
            "ide",
            t.tr("VS Code-style popup with descriptions"),
        ),
        (
            CompletionStyle::Column,
            "column",
            t.tr("default — the candidates at once, several per row (GNU listing look)"),
        ),
        (
            CompletionStyle::List,
            "list",
            t.tr("fish-style vertical list with descriptions"),
        ),
        (
            CompletionStyle::Inline,
            "inline",
            t.tr("bash menu-complete: TAB inserts and cycles candidates"),
        ),
    ];
    let default_idx = entries
        .iter()
        .position(|(style, _, _)| *style == current)
        .unwrap_or(0);
    let options: Vec<String> = entries
        .iter()
        .map(|(_, name, description)| format!("{}  {}", pad_display(name, 10), description))
        .collect();
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{2328}\u{fe0f}  TAB completion style?"),
        default_idx,
        &option_refs,
        t.tr("  |  change any time with `export NIU_COMPLETION_STYLE=<name>` (environment or ~/.niubashrc)"),
    )?; // cancelled
    Some(entries[idx].1.to_string())
}

/// The TAB completion interaction question (niubash#631, Q2.7 — asked
/// immediately after Q2.6). Where Q2.6 asks how the candidates *look*,
/// this asks what TAB *does* with the line; each entry is described by
/// the observable TAB/Enter/Esc behavior so the axis is legible in one
/// line, distinct from the style question. The user's current
/// effective interaction is pre-highlighted, exactly like Q2.6.
/// `None` = Ctrl-C.
fn ask_completion_interaction(
    io: &mut WizardIo,
    t: &Lang,
    current: crate::config::CompletionInteraction,
) -> Option<String> {
    use crate::config::CompletionInteraction;
    let entries = [
        (
            CompletionInteraction::Select,
            "select",
            t.tr("default — TAB opens the grid unselected, the next TAB picks and cycles, Esc rolls back"),
        ),
        (
            CompletionInteraction::Cycle,
            "cycle",
            t.tr("TAB cycles candidates into the line, Enter accepts the pick, Esc rolls back"),
        ),
        (
            CompletionInteraction::Insert,
            "insert",
            t.tr("TAB completes the prefix and opens the menu, Enter confirms the pick, Esc keeps the text"),
        ),
    ];
    let default_idx = entries
        .iter()
        .position(|(interaction, _, _)| *interaction == current)
        .unwrap_or(0);
    let options: Vec<String> = entries
        .iter()
        .map(|(_, name, description)| format!("{}  {}", pad_display(name, 10), description))
        .collect();
    let option_refs: Vec<&str> = options.iter().map(String::as_str).collect();
    let idx = io.choice(
        t.tr("  \u{2328}\u{fe0f}  TAB completion interaction?"),
        default_idx,
        &option_refs,
        t.tr("  |  change any time with `export NIU_COMPLETION_INTERACTION=<name>` (environment or ~/.niubashrc)"),
    )?; // cancelled
    Some(entries[idx].1.to_string())
}

/// The on-disk form of the wizard's lasting answers
/// (`~/.niubash/wizard-answers.json`). The field names are the ones the
/// pre-1.5.0 TOML file used — only the syntax changed (the 1.5.0
/// product-TOML deletion). Today the one lasting answer is the niu-git
/// one; the struct is the whole file, so a future lasting answer is a
/// new field, not a new format.
#[derive(Debug, Default, Serialize, Deserialize)]
struct WizardAnswers {
    #[serde(default = "default_wizard_answers_schema")]
    schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    niu_git: Option<String>,
}

fn default_wizard_answers_schema() -> String {
    WIZARD_ANSWERS_SCHEMA.to_string()
}

/// The recorded niu-git answer, when the user gave a lasting one ("never",
/// "recommended" after a pick, or "installed" when the release bundle
/// already ships niu-git). While `None` the wizard may
/// offer the choice again on the next explicit `niu setup` run — a wizard
/// re-run is user-initiated, never a nag.
fn read_niu_git_answer(home: &std::path::Path) -> Option<String> {
    // One-shot bridge: a pre-1.5.0 TOML answers file still on disk is
    // converted by this first load after the upgrade (see
    // migrate_legacy_wizard_answers). The runtime proper reads JSON only.
    migrate_legacy_wizard_answers(home);
    let text = std::fs::read_to_string(wizard_answers_path(home)).ok()?;
    let answers: WizardAnswers = serde_json::from_str(&text).ok()?;
    // The pre-JSON line scanner skipped an empty value; keep that
    // reading so an empty answer never counts as a lasting one.
    answers.niu_git.filter(|value| !value.is_empty())
}

fn write_niu_git_answer(home: &std::path::Path, value: &str) {
    let path = wizard_answers_path(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let answers = WizardAnswers {
        schema: WIZARD_ANSWERS_SCHEMA.to_string(),
        niu_git: Some(value.to_string()),
    };
    let body = match serde_json::to_string_pretty(&answers) {
        Ok(mut body) => {
            body.push('\n');
            body
        }
        Err(err) => {
            println!(
                "  \u{26a0}\u{fe0f}  {} {err}",
                Lang::detect().tr("could not write")
            );
            return;
        }
    };
    if let Err(err) = std::fs::write(&path, body) {
        println!(
            "  \u{26a0}\u{fe0f}  {} {err}",
            Lang::detect().tr("could not write")
        );
    }
}

/// One-shot conversion of the pre-1.5.0 `wizard-answers.toml`, run on
/// the wizard's load path (the answers belong to the wizard subsystem,
/// not the plugin faces, so this bridge lives here rather than in
/// `niu plugin migrate`). The first load that still finds the TOML
/// file converts it: the answers are written to `wizard-answers.json`
/// and the legacy file is renamed to
/// `wizard-answers.toml.migrated-<UTC timestamp>`, never deleted; a
/// later load finds no TOML and does nothing. A legacy file that does
/// not parse is left exactly where it is — the answers then read as
/// not given, and `niu doctor` names the file (see
/// [`wizard_answers_problem`]). Best-effort throughout: a conversion
/// hiccup must never fail the wizard run that triggered the load.
fn migrate_legacy_wizard_answers(home: &std::path::Path) {
    let legacy_path = legacy_wizard_answers_path(home);
    let Ok(text) = std::fs::read_to_string(&legacy_path) else {
        return;
    };
    // Typed parse of the legacy form (the same struct shape — the
    // record did not change, only its syntax). Anything else is a bad
    // legacy file: leave it untouched for the doctor to name.
    let Ok(legacy) = toml::from_str::<WizardAnswers>(&text) else {
        return;
    };
    let json_path = wizard_answers_path(home);
    if json_path.is_file() {
        // An answers JSON already there wins whole (the mirrors
        // discipline). The legacy file is set aside only once that
        // JSON is known readable, so a corrupt JSON never strands the
        // last good copy of the answers.
        let json_readable = std::fs::read_to_string(&json_path)
            .ok()
            .and_then(|text| serde_json::from_str::<WizardAnswers>(&text).ok())
            .is_some();
        if json_readable {
            let _ = rename_legacy_answers_file(&legacy_path);
        }
        return;
    }
    let answers = WizardAnswers {
        schema: WIZARD_ANSWERS_SCHEMA.to_string(),
        niu_git: legacy.niu_git.filter(|value| !value.is_empty()),
    };
    let Ok(mut body) = serde_json::to_string_pretty(&answers) else {
        return;
    };
    body.push('\n');
    if let Some(parent) = json_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::write(&json_path, body).is_ok() {
        let _ = rename_legacy_answers_file(&legacy_path);
    }
}

/// Rename a converted legacy answers file aside:
/// `<name>.migrated-<UTC stamp>` (the same backup shape as the other
/// pre-1.5.0 TOML faces' one-shot migrations).
fn rename_legacy_answers_file(path: &std::path::Path) -> std::io::Result<PathBuf> {
    let stamp = utc_timestamp();
    let mut candidate = PathBuf::from(format!("{}.migrated-{stamp}", path.display()));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{}.migrated-{stamp}-{suffix}", path.display()));
        suffix += 1;
    }
    std::fs::rename(path, &candidate)?;
    Ok(candidate)
}

/// UTC timestamp shaped for a filename: `YYYYMMDD-HHMMSSZ`.
fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant's days-from-civil inverse (proleptic Gregorian).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

/// What `niu doctor` names about the wizard answers files, when there
/// is something to name. Pure inspection: the doctor never converts or
/// repairs, it reports the state the load path left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WizardAnswersProblem {
    /// A legacy TOML answers file that parses fine but no wizard load
    /// has converted yet (it converts on the next `niu setup` run).
    LegacyPending(PathBuf),
    /// A legacy TOML answers file that does not parse: conversion
    /// refused it, the file is left untouched, and its answers are
    /// ignored until the user fixes or removes it.
    LegacyUnreadable(PathBuf),
    /// The JSON answers file exists but does not parse: the recorded
    /// answers read as not given.
    AnswersUnreadable(PathBuf),
}

impl WizardAnswersProblem {
    /// The advisory rows are informational; the unreadable states are
    /// the warnings.
    pub(crate) fn is_warning(&self) -> bool {
        !matches!(self, Self::LegacyPending(_))
    }

    pub(crate) fn describe(&self) -> String {
        match self {
            Self::LegacyPending(path) => format!(
                "legacy {} — converts on the next `niu setup` run",
                path.display()
            ),
            Self::LegacyUnreadable(path) => format!(
                "legacy {} could not be converted — left in place, its answers are ignored (fix or delete it)",
                path.display()
            ),
            Self::AnswersUnreadable(path) => format!(
                "{} is unreadable — recorded answers are treated as not given (fix or delete it)",
                path.display()
            ),
        }
    }
}

pub(crate) fn wizard_answers_problem(home: &std::path::Path) -> Option<WizardAnswersProblem> {
    let json_path = wizard_answers_path(home);
    if json_path.is_file() {
        let json_readable = std::fs::read_to_string(&json_path)
            .ok()
            .and_then(|text| serde_json::from_str::<WizardAnswers>(&text).ok())
            .is_some();
        if !json_readable {
            return Some(WizardAnswersProblem::AnswersUnreadable(json_path));
        }
    }
    let legacy_path = legacy_wizard_answers_path(home);
    if legacy_path.is_file() {
        let legacy_readable = std::fs::read_to_string(&legacy_path)
            .ok()
            .and_then(|text| toml::from_str::<WizardAnswers>(&text).ok())
            .is_some();
        return Some(if legacy_readable {
            WizardAnswersProblem::LegacyPending(legacy_path)
        } else {
            WizardAnswersProblem::LegacyUnreadable(legacy_path)
        });
    }
    None
}

/// Print the niu-git install recommendation the user explicitly picked
/// (download retraction, owner ruling 2026-10-04): niu itself installs
/// nothing — the pick prints the recipe's package-manager commands (wpm
/// first: niu-git ships in the wpm index; plus the upstream releases
/// page) and records the answer so the question does not nag again.
#[cfg(windows)]
fn recommend_niu_git(home: &std::path::Path, lang: Lang) {
    println!("  \u{1f4e6}  {NIUGIT_WPM_COMMAND}");
    match crate::plugins::recipes::install(NIUGIT_RECIPE_ID) {
        Ok(report) => {
            println!("    - {}", report.summary);
            for step in &report.next {
                println!("    {step}");
            }
        }
        Err(err) => println!("    {err:#}"),
    }
    println!(
        "  {}",
        lang.tr("niu installs nothing itself — run one of the commands above, then restart niu")
    );
    write_niu_git_answer(home, "recommended");
}

/// The final "how to change things later" block — one compact screen, in the
/// spirit of oh-my-zsh's post-install hints. Nothing here installs anything.
/// `failed` carries the retry lines for collection entries that did not
/// install, so a red apply cannot hide behind a green-looking finish
/// (journey run-13 observation: 1 entry failed, the finish screen silent).
/// There is no backup line anymore (niubash#359 create-only: an existing rc
/// is never touched, so there is never a backup — the parked proposal sample
/// is named again by its undo receipt below).
fn print_finish_screen(undo: &[String], failed: &[String], lang: Lang) {
    let t = lang;
    println!();
    // niubash#180 bottom line (mandatory minimum): the finish screen must
    // state the truth about the current session. The wizard process cannot
    // know what its parent is, so the line names both ways the new config
    // reaches a live prompt: a running niu applies the handoff marker at
    // its next prompt; anything else (PowerShell, cmd, an older niu) gets
    // it in new terminals or through an explicit `source ~/.niubashrc`.
    println!();
    println!(
        "  \u{26a1}  {}",
        t.tr("New config takes effect in new terminals.")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("A running niu session applies it at the next prompt; other shells: `source ~/.niubashrc`")
    );
    if !failed.is_empty() {
        println!();
        println!(
            "  \u{26a0}\u{fe0f}  {}",
            t.tr("Collection entries failed — retry with:")
        );
        for line in failed {
            println!("  \u{2502}    {line}");
        }
    }
    if !undo.is_empty() {
        println!();
        println!("  \u{21a9}\u{fe0f}  {}", t.tr("Undo this run:"));
        for line in undo {
            println!("  \u{2502}    {line}");
        }
    }
    println!();
    println!("  \u{1f504}  {}", t.tr("Change things later:"));
    println!(
        "  \u{2502}    {}",
        t.tr("theme      `niu plugin list`  →  `niu plugin enable <name>`")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("plugins    `niu plugin list`  ·  `niu plugin enable <name>`")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("ecosystem  `niu plugin discover`  (sources & themes, read-only)")
    );
    println!(
        "  \u{2502}    {}",
        t.tr("font / WT  `niu font`  ·  `niu --install-wt-profile`")
    );
    println!("  \u{2502}    {}", t.tr("this guide `niu setup`"));
    println!();
}

/// Apply a named preset non-interactively (`niu setup --preset <name>`).
pub fn apply_preset(name: &str) -> anyhow::Result<()> {
    let lang = Lang::detect();
    let t = lang;
    let presets = load_presets();
    let preset = presets.iter().find(|p| p.name == name).ok_or_else(|| {
        let names = presets
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        anyhow::anyhow!(
            "{} '{name}' \u{2014} {} {names}",
            t.tr("unknown preset"),
            t.tr("available:")
        )
    })?;
    let home = setup_home_dir();
    let probe = EnvProbe::collect();
    let mut notes = Vec::new();
    let cfg = preset.to_config(&probe, &mut notes, lang);
    for note in &notes {
        println!("  \u{2502}  {}", note);
    }
    let outcome = write_rc_and_mark_done(&home, &cfg, lang)?;
    write_setup_journal(
        &home,
        &SetupJournal {
            rc_sample: match &outcome {
                RcWrite::ExistingKept(sample) => Some(sample.clone()),
                RcWrite::Created => None,
            },
            rc_created: matches!(outcome, RcWrite::Created),
            preset: Some(preset.name.clone()),
            ..SetupJournal::default()
        },
    );
    println!(
        "  \u{2705}  {}",
        format!("{} '{}'.", t.tr("Preset applied:"), preset.name)
    );
    Ok(())
}

/// Render the final confirmation table before anything is written. Only the
/// explicitly picked rows appear; everything else is called out as untouched.
fn print_config_summary(
    cfg: &WizardConfig,
    theme_pick: &ThemePick,
    niu_git: NiuGitChoice,
    niugit_credential: &NiugitCredentialChoice,
    collection_pick: Option<&str>,
    lang: Lang,
) {
    let t = lang;
    let row = |en: &str, value: String| {
        println!("  \u{2502}  {} {}", pad_display(t.tr(en), 13), value);
    };
    println!();
    println!("  \u{1f4cb}  {}", t.tr("Summary"));
    row(
        "theme",
        match theme_pick {
            ThemePick::Keep => t.tr("unchanged").to_string(),
            ThemePick::External { name, .. } => format!("{} ({})", name, t.tr("oh-my-bash source")),
        },
    );
    row(
        "plugins",
        match collection_pick {
            Some(name) => format!(
                "{} ({})",
                name,
                t.tr("installed; activation stays an explicit verb")
            ),
            None => t.tr("unchanged").to_string(),
        },
    );
    row(
        "aliases",
        if cfg.aliases.is_empty() {
            t.tr("unchanged").to_string()
        } else {
            format!("{} {}", t.tr("add"), cfg.aliases.len())
        },
    );
    row(
        "niu-git",
        match niu_git {
            // The recommendation text is Windows-only (the question exists
            // only there); on other platforms the summary shows the same
            // "skipped" the wizard actually did (ask_niu_git always returns
            // Skip there).
            #[cfg(windows)]
            NiuGitChoice::Install => format!("{NIUGIT_WPM_COMMAND} ({})", t.tr("recommended")),
            NiuGitChoice::NeverShow => t.tr("don't ask again").to_string(),
            NiuGitChoice::Skip => t.tr("skipped").to_string(),
        },
    );
    match niugit_credential {
        NiugitCredentialChoice::NotApplicable => {}
        NiugitCredentialChoice::AlreadyConfigured => {
            row(
                "git creds",
                t.tr("already configured (kept untouched)").to_string(),
            );
        }
        NiugitCredentialChoice::Skip => {
            row("git creds", t.tr("skipped").to_string());
        }
        NiugitCredentialChoice::Configure(resolved) => {
            row(
                "git creds",
                format!(
                    "git config --global credential.helper {}",
                    resolved.config_value()
                ),
            );
        }
    }
    row(
        "completions",
        if cfg.external_completion_snippet {
            t.tr("carapace rc snippet").to_string()
        } else {
            t.tr("unchanged").to_string()
        },
    );
    println!("  \u{2502}  {}", t.tr("everything else stays untouched"));
    println!();
}

/// Record an external theme pick in the plugin spec (niubash#168) and
/// publish the loader generation for it (niubash#359): the spec entry must
/// carry the same ownership as the pick, or every later `niu plugin sync`
/// re-materializes the stale claim and reverts the pick — and since the rc
/// carries no activation content anymore, the pick only takes effect when
/// the generated loader is republished. Failures are printed, never fatal —
/// the reconciliation pre-pass can still heal a missed claim on the next
/// sync, and a failed publish keeps the last good generation.
fn record_theme_pick_in_spec(pick: &ThemePick) {
    let ThemePick::External { name, source_id } = pick else {
        return;
    };
    if let Err(err) = crate::plugins::assets::claim_theme(source_id, name) {
        println!("  \u{26a0}\u{fe0f}  could not record the theme pick in the plugin spec: {err:#}");
        return;
    }
    if let Err(err) = crate::plugins::sync::sync_spec(crate::plugins::sync::SyncOptions::default())
    {
        println!("  \u{26a0}\u{fe0f}  could not publish the plugin loader generation: {err:#}");
    }
}

/// Write `~/.niubashrc` from `cfg` create-only (or park the proposal as a
/// candidates sample when the rc already exists — niubash#359) and create
/// the `.setup-done` marker. Returns what happened with the rc.
fn write_rc_and_mark_done(
    home: &std::path::Path,
    cfg: &WizardConfig,
    lang: Lang,
) -> anyhow::Result<RcWrite> {
    let rc_content = generate_rc(cfg);
    let rc_path = home.join(PRIMARY_RC_FILE);
    let outcome = write_primary_rc(home, &rc_content)?;

    let niubash_dir = home.join(".niubash");
    let _ = std::fs::create_dir_all(&niubash_dir);
    let _ = std::fs::write(niubash_dir.join(SETUP_DONE_FILE), b"");
    match &outcome {
        RcWrite::Created => {
            // niubash#180: hand the new configuration to any live session.
            // The rc write already succeeded; a failed marker only costs
            // the in-session apply — the finish-screen truth line still
            // tells the user how to apply it by hand, so this stays
            // non-fatal.
            let _ = std::fs::write(niubash_dir.join(APPLY_PENDING_FILE), b"");
            println!();
            println!(
                "  \u{2705}  {}",
                fill(lang.tr("Shell rc written to {}"), &[&rc_path.display()])
            );
        }
        RcWrite::ExistingKept(sample) => {
            // The rc is byte-identical — NO apply-pending marker: there
            // is no new configuration for a live session to apply, and
            // re-sourcing an unchanged rc would lie about what happened.
            println!();
            println!(
                "  \u{2705}  {}",
                fill(
                    lang.tr("{} exists — it is yours, left untouched"),
                    &[&rc_path.display()]
                )
            );
            println!(
                "  \u{2502}  {}",
                fill(
                    lang.tr("the proposed configuration was written to {}"),
                    &[&sample.display()]
                )
            );
            println!(
                "  \u{2502}  {}",
                fill(
                    lang.tr("review and apply by hand, e.g. diff -u {} {}"),
                    &[&rc_path.display(), &sample.display()]
                )
            );
        }
    }
    Ok(outcome)
}

/// Path of the niubash#180 handoff marker.
fn apply_pending_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join(APPLY_PENDING_FILE)
}

/// Session side of the handoff (called from `shell.rs` at every prompt
/// draw): `true` exactly once per setup run — the marker is consumed before
/// the caller re-sources, so a failed apply can never loop the REPL.
pub fn take_apply_pending_marker(home: &std::path::Path) -> bool {
    let path = apply_pending_path(home);
    if !path.is_file() {
        return false;
    }
    matches!(std::fs::remove_file(&path), Ok(()))
}

/// Startup baseline (called when a session sources its rc): a marker left
/// by a setup that ran before this session started is stale by definition —
/// the rc being sourced right now already carries that configuration.
pub fn clear_stale_apply_pending_marker(home: &std::path::Path) {
    let _ = std::fs::remove_file(apply_pending_path(home));
}

/// The line the live session prints above its next prompt after it applied
/// a finished setup run's configuration (niubash#180).
pub(crate) fn session_apply_notice() -> &'static str {
    Lang::detect().tr("\u{21bb}  Applied the new configuration from ~/.niubashrc (`niu setup`).")
}

/// The honest failure line for the session side: the marker was consumed
/// but the re-source did not come back clean, so the session may still run
/// the old configuration and the user applies it by hand.
pub(crate) fn session_apply_failed_notice() -> &'static str {
    Lang::detect().tr(
        "\u{26a0}\u{fe0f}  Could not apply the new configuration \u{2014} run \
         `source ~/.niubashrc` to see the error.",
    )
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// `wpm` when the command link is on PATH, else `winuxcmd.exe wpm`. The
/// command-layer probe (environment summary / `apt` alias condition); the
/// wizard never installs anything through it — niu installs nothing at all
/// (download retraction 2026-10-04); wpm is only ever *recommended* as the
/// first-class Windows tool channel.
#[cfg(windows)]
fn wpm_command() -> Option<Command> {
    if on_path("wpm") {
        return Some(crate::console_guard::suppressed_command("wpm"));
    }
    crate::winuxcmd::find_winuxcmd().map(|exe| {
        let mut cmd = crate::console_guard::suppressed_command(exe);
        cmd.arg("wpm");
        cmd
    })
}

#[cfg(windows)]
fn wpm_available() -> bool {
    wpm_command().is_some()
}

// ── Presets ──────────────────────────────────────────────────────────────────

// ── Environment probing ─────────────────────────────────────────────────────

/// True when `tool` resolves to a file on PATH (`.exe`/`.bat`/`.cmd`/`.com`
/// or an extension-less name).
fn on_path(tool: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    const EXTS: &[&str] = &["", ".exe", ".bat", ".cmd", ".com"];
    std::env::split_paths(&path).any(|dir| {
        EXTS.iter()
            .any(|ext| dir.join(format!("{tool}{ext}")).is_file())
    })
}

fn setup_home_dir() -> PathBuf {
    shell_home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The theme note for an external oh-my-bash/bash-it pick (§3.3/§11.4).
///
/// niubash#359: the rc carries NO activation content anymore — no managed
/// block, no theme variable, no loader snippet. The pick lands in the spec
/// (`record_theme_pick_in_spec`) and the generated loader
/// (`~/.niubash/generated/plugins.niu`) carries the activation, sourced by
/// the host BEFORE this rc so a hand edit here still wins. The rc keeps
/// only the human-facing note naming the pick's source.
fn external_theme_note(cfg: &WizardConfig, theme: &str) -> Option<String> {
    cfg.theme_source_id.as_deref()?;
    if theme.is_empty() {
        return None;
    }
    Some(theme.to_string())
}

fn generate_rc(cfg: &WizardConfig) -> String {
    // Clean rc (niubash#145): no built-in plugin/theme stack lines, no
    // oh-my-niu bundle discovery, no NIU_PLUGINS/NIU_THEME assignments.
    // An external-source theme (oh-my-bash) activates through the
    // generated plugin loader (niubash#359) and renders via the
    // bash-compatible PS1 channel.
    let external = external_theme_note(cfg, &cfg.theme);
    let mut header = String::new();
    if !cfg.cwd_style.is_empty() {
        header.push_str(&format!(
            "export NIU_PROMPT_CWD_STYLE={}\n",
            shell_quote(cfg.cwd_style.as_str())
        ));
    }
    if !cfg.completion_style.is_empty() {
        header.push_str(&format!(
            "export NIU_COMPLETION_STYLE={}\n",
            shell_quote(cfg.completion_style.as_str())
        ));
    }
    if !cfg.completion_interaction.is_empty() {
        header.push_str(&format!(
            "export NIU_COMPLETION_INTERACTION={}\n",
            shell_quote(cfg.completion_interaction.as_str())
        ));
    }
    let alias_block = if cfg.aliases.is_empty() {
        String::new()
    } else {
        let mut block = String::from("# Aliases\n");
        for (name, cmd) in &cfg.aliases {
            block.push_str(&format!("alias {}={}\n", name, shell_quote(cmd)));
        }
        block
    };
    let theme_note = if external.is_some() {
        // Name the pick's ACTUAL source (run-13 journaled "the oh-my-bash
        // theme" above a bash-it BASH_IT_THEME block — the note must never
        // contradict the loader it sits on).
        format!(
            "# Prompt owned by the {} theme '{}'; PS1 renders via the bash-compatible channel.\n",
            cfg.theme_source_id.as_deref().unwrap_or("external"),
            cfg.theme
        )
    } else {
        String::new()
    };
    // External completion providers (opt-in): the standard carapace-bin
    // integration as rc data. Guarded, commented with the install
    // requirement, and a no-op until the user installs carapace-bin —
    // niu ships no provider and installs nothing.
    let provider_block = if cfg.external_completion_snippet {
        String::from(
            r#"# External completion providers (opt-in) — integrate as rc data, the
# standard bash-completion way. carapace-bin below is ONE example: any tool
# that emits standard bash completion code (complete registrations) works
# the same. niubash ships no provider: install carapace-bin yourself, e.g.
#   wpm install carapace-bin
# (or see https://github.com/carapace-sh/carapace-bin/releases). Until then
# this block is a no-op.
if command -v carapace >/dev/null 2>&1; then
  source <(carapace _carapace)
fi
"#,
        )
    } else {
        String::new()
    };
    format!(
        r#"# Niubash interactive rc - generated by the setup wizard.
# Edit this file with normal Niubash/bash syntax.
# Themes and plugins come from the external ecosystem (oh-my-bash and
# friends); the built-in plugin/theme stack is retired.

{header}
if [ -z "${{HOME:-}}" ] && [ -n "${{USERPROFILE:-}}" ]; then
  case "$USERPROFILE" in
    /[A-Za-z]/*)
      __niubash_home_drive="${{USERPROFILE#/}}"
      __niubash_home_drive="${{__niubash_home_drive%%/*}}"
      __niubash_home_rest="${{USERPROFILE#/$__niubash_home_drive/}}"
      HOME="$__niubash_home_drive:/$__niubash_home_rest"
      ;;
    *)
      HOME="${{USERPROFILE//\\//}}"
      ;;
  esac
  export HOME
fi
unset __niubash_home_drive __niubash_home_rest

{external_block}{alias_block}{theme_note}{provider_block}
# Change things later (nothing here runs automatically):
#   niu plugin discover          see external sources & themes (read-only)
#   niu plugin add <target>      declare + install a plugin source
#   niu plugin sync              reconcile ~/.niubash/plugins.json with reality
#   niu plugin enable <target>   activate a source's assets
#   niu plugin migrate-rc        review legacy managed blocks (read-only;
#                                niu never edits this file)
#   niu setup                    re-run this guide
"#,
        header = header,
        // niubash#359: no activation content is embedded — the theme's
        // managed block retired; the generated loader carries it.
        external_block = "",
        alias_block = alias_block,
        theme_note = theme_note,
        provider_block = provider_block,
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r#"'\''"#))
}

/// What `write_primary_rc` did with the generated rc text (niubash#359
/// create-only): the file was either created by this run or pre-existed
/// and was left byte-identical — a backup does not authorize replacement,
/// so there is no overwrite path at all anymore.
#[derive(Debug)]
enum RcWrite {
    /// `~/.niubashrc` did not exist and was created by this run.
    Created,
    /// An existing `~/.niubashrc` stayed untouched; the generated proposal
    /// landed in this separately named sample instead, for the user to
    /// diff and apply by hand.
    ExistingKept(PathBuf),
}

/// True when ANY directory entry occupies the primary rc path — a file,
/// a directory, or a dangling symlink all count (symlink_metadata does
/// not follow the entry away). An occupied slot is user-owned content:
/// setup leaves it alone.
fn primary_rc_occupied(home: &std::path::Path) -> bool {
    std::fs::symlink_metadata(home.join(PRIMARY_RC_FILE)).is_ok()
}

/// Where a proposed rc lands when `~/.niubashrc` already exists —
/// `~/.niubash/candidates/`, the same read-only-advice directory
/// `niu plugin migrate-rc` uses for its suggested rc.
fn setup_rc_sample_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash")
        .join("candidates")
        .join("setup-proposed.niubashrc")
}

/// Park the generated rc text as the candidates sample: the primary rc
/// slot is (or became) occupied, so this is the only place the proposal
/// may land. The occupier's bytes and metadata stay exactly as they are.
fn park_rc_sample(home: &std::path::Path, rc_content: &str) -> anyhow::Result<RcWrite> {
    let sample = setup_rc_sample_path(home);
    crate::path_utils::write_file_atomic(&sample, rc_content.as_bytes())?;
    Ok(RcWrite::ExistingKept(sample))
}

/// Monotonic-per-process suffix so two concurrent writers never share a
/// staging temp name (the same rule `path_utils::write_file_atomic` runs
/// under — a shared name would let a second writer clobber the first's
/// staging file between its write and its create-only link).
fn staged_rc_seq() -> u128 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    (COUNTER.fetch_add(1, Ordering::Relaxed) as u128) << 32 | std::process::id() as u128
}

/// Write the generated rc create-only (niubash#359). No overwrite path
/// exists at all: an existing user rc can never be clobbered, appended,
/// normalized, deduplicated, repaired, or backed-up-then-replaced — when
/// the slot is taken (file, directory, dangling symlink, or an rc a
/// concurrent process just created) the generated text lands in the
/// candidates sample instead.
///
/// Publication is atomic AND exclusive: the bytes are staged in a
/// uniquely-named SIBLING temp file, then a create-only hard link swaps
/// them in. `fs::hard_link` fails with `AlreadyExists` when anything got
/// created at the destination in the meantime, and the link itself is a
/// single atomic directory operation — so a crash can never expose a torn
/// first rc (niubash#304's same-window guarantee, restated under
/// create-only rules where a plain `rename` publish would be forbidden:
/// rename REPLACES, and replacing is exactly what this contract retires).
///
/// Where the filesystem refuses hard links AS A CLASS (niubash#728 —
/// Android app-private storage denies `link(2)` outright), the link
/// publish can never succeed, so publication falls back to an exclusive
/// create of the destination itself ([`create_rc_exclusive`]): still
/// create-only, still no-clobber under race, at the price of the atomic
/// swap (a mid-write crash could expose a partial rc — on such a
/// filesystem the alternative is setup failing outright, which is what
/// #728 shipped). Link-capable filesystems never take the fallback.
fn write_primary_rc(home: &std::path::Path, rc_content: &str) -> anyhow::Result<RcWrite> {
    write_primary_rc_with_linker(home, rc_content, &rc_hard_link)
}

/// `std::fs::hard_link` behind the concrete signature the publish step
/// injects (the same linker-injection shape `shell_links` uses, so tests
/// can refuse links the way a link-denying filesystem does).
fn rc_hard_link(source: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
    std::fs::hard_link(source, link)
}

fn write_primary_rc_with_linker(
    home: &std::path::Path,
    rc_content: &str,
    hard_link: &dyn Fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>,
) -> anyhow::Result<RcWrite> {
    let rc_path = home.join(PRIMARY_RC_FILE);
    let niubash_dir = home.join(".niubash");
    std::fs::create_dir_all(&niubash_dir)?;

    // Fast path: the slot already carries user-owned content. symlink_
    // metadata does not follow a dangling symlink away, so a broken
    // symlink occupies the slot exactly like a real file — and no
    // create-only publication may displace it.
    if primary_rc_occupied(home) {
        return park_rc_sample(home, rc_content);
    }

    let staging = rc_path.with_file_name(format!(".{PRIMARY_RC_FILE}.tmp-{}", staged_rc_seq()));
    let published = std::fs::write(&staging, rc_content.as_bytes()).and_then(|()| {
        publish_rc_create_only(&staging, &rc_path, rc_content.as_bytes(), hard_link)
    });
    // The staging copy is never the deliverable: remove it whatever the
    // publish did (a successful link made its own directory entry, and
    // the exclusive-create fallback wrote the destination directly).
    let _ = std::fs::remove_file(&staging);
    match published {
        Ok(()) => Ok(RcWrite::Created),
        // A concurrent creator won the race between our occupied check and
        // the publish: their rc is user-owned now — park the sample, touch
        // nothing (the same conservative resolution an ambiguous error at
        // the occupied-check gets). Both publish paths report the lost
        // race as AlreadyExists, so this arm covers the fallback too.
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            park_rc_sample(home, rc_content)
        }
        Err(err) => Err(err.into()),
    }
}

/// Create-only publication of the staged candidate at `rc_path`: the
/// hard link first (atomic swap), and — only when the link failed
/// because this filesystem cannot create links at all
/// ([`hard_link_unavailable`]) — the exclusive-create fallback. Every
/// other link error is a real outcome and propagates untouched.
fn publish_rc_create_only(
    staging: &std::path::Path,
    rc_path: &std::path::Path,
    rc_content: &[u8],
    hard_link: &dyn Fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match hard_link(staging, rc_path) {
        Ok(()) => Ok(()),
        Err(err) if hard_link_unavailable(&err) => create_rc_exclusive(rc_path, rc_content),
        Err(err) => Err(err),
    }
}

/// The "links cannot be created here" error class (niubash#728):
/// `link(2)` itself is refused — permission denials (EPERM/EACCES, e.g.
/// Android app-private storage), operation-not-supported reports
/// (EOPNOTSUPP/ENOSYS from filesystems without hard links), and
/// cross-device reports (EXDEV). Membership is by error CLASS, never by
/// a single errno: any member means a link publish can never succeed on
/// this target, which is the only condition under which the exclusive-
/// create fallback may run. `AlreadyExists` is deliberately NOT a
/// member — it is the lost-race verdict, not a capability statement.
fn hard_link_unavailable(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        err.kind(),
        ErrorKind::PermissionDenied | ErrorKind::Unsupported | ErrorKind::CrossesDevices
    )
}

/// Fallback publication for filesystems that refuse hard links entirely
/// (niubash#728): create the rc directly with `O_CREAT|O_EXCL`
/// (`create_new`) — still exclusive, so a concurrent creator's entry
/// makes the open fail with `AlreadyExists`, never a clobber. The
/// candidate bytes are written and synced before the create counts as
/// published; if the write itself fails, the partial entry is removed
/// again (exclusivity proves this call created it), so a failed
/// generation leaves nothing behind. The parent directory is synced
/// best-effort where the platform allows opening one.
fn create_rc_exclusive(rc_path: &std::path::Path, rc_content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(rc_path)?;
    let written = file.write_all(rc_content).and_then(|()| file.sync_all());
    if let Err(err) = written {
        drop(file);
        let _ = std::fs::remove_file(rc_path);
        return Err(err);
    }
    drop(file);
    if let Some(parent) = rc_path.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

fn timestamp_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}-{}", now.as_secs(), now.subsec_millis())
}

/// Built-in Chinese (Simplified) translations for the setup wizard. Keys are
/// the exact English literals passed to `Lang::tr`; anything missing falls
/// back to English. Keep compound lines as one template with the same
/// placeholder order so `format!` args line up in both languages.
fn zh(en: &str) -> Option<&'static str> {
    Some(match en {
        // Welcome
        "Welcome to Niubash" => "欢迎来到 Niubash",
        "A native Rust implementation of bash for Windows \u{2014} no WSL, no MSYS2, no emulation layer." =>
            "Windows 原生 Rust 实现的 bash —— 无需 WSL、MSYS2，没有模拟层。",
        "Reconfigure your interactive prompt/plugins. Your existing rc stays untouched." =>
            "重新配置交互提示符/插件。现有 rc 文件保持原样，不会改动。",
        "Let\u{2019}s get you set up." => "我们开始配置吧。",

        // Environment summary
        "Environment" => "环境",
        "classic console" => "传统控制台",
        "none detected" => "未检测到",
        "terminal" => "终端",
        "nerd font" => "Nerd 字体",
        "command links" => "命令链接",
        "tools" => "工具",
        "detected" => "已安装",
        "not found" => "未检测到",
        "ready" => "就绪",
        "missing" => "缺失",

        // MinTTY note
        "This terminal can't host interactive menus (Git Bash/MinTTY)." =>
            "当前终端（Git Bash/MinTTY）不支持交互菜单。",
        "Applying the 'minimal' preset. Re-run `niu setup` inside" =>
            "已应用 'minimal' 预设。请在 Windows Terminal、cmd 或",
        "Windows Terminal, cmd, or PowerShell for the full wizard." =>
            "PowerShell 中重新运行 `niu setup` 进入完整向导。",

        // Command-link warning
        "WinuxCmd command links look missing (ls/cat/grep/ln)." =>
            "WinuxCmd 命令链接似乎缺失（ls/cat/grep/ln）。",
        "They are created automatically on startup; if Unix commands still" =>
            "它们会在启动时自动创建；若设置完成后 Unix 命令仍",
        #[cfg(windows)]
        "fail after setup, restart niu or run `wpm links rebuild`." =>
            "无法使用，请重启 niu 或运行 `wpm links rebuild`。",

        // Theme gallery step
        // niubash#179 L05-2: keys must match the runtime literals exactly
        // (the gallery Skip row uses a plain hyphen, and the empty-gallery
        // note names the external layer).
        "Skip - keep my current theme" => "跳过 —— 保留当前主题",
        "  · built-in fallback" => "  · 内置保底",
        "  \u{1f3a8}  Pick a theme" => "  \u{1f3a8}  选择主题",
        "  │  external themes come first; entries marked 'built-in fallback' are the safe built-ins\n  \u{2502}  Skip changes nothing" =>
            "  \u{2502}  外部主题排在前面；标注“内置保底”的是安全内置项\n  \u{2502}  跳过则不做任何改动",
        "  │  external themes from your installed plugin sources; Skip changes nothing" =>
            "  \u{2502}  来自你已安装插件源的外部主题；跳过则不做任何改动",
        "No external themes installed yet - keeping the default look." =>
            "尚未安装外部主题 —— 保持默认外观。",
        "Browse the ecosystem any time with `niu plugin discover` (read-only)." =>
            "随时用 `niu plugin discover` 浏览生态（只读，不安装）。",

        // Plugin collection question (Q2.5)
        "  \u{1f9f0}  Plugin collection?" => "  \u{1f9f0}  插件合集？",
        "default — browse later with `niu plugin recipe list`" =>
            "默认 —— 以后用 `niu plugin recipe list` 再浏览",
        "bash-completion only, no frameworks" => "仅 bash-completion，不含框架",
        "oh-my-bash + its default theme + completions" =>
            "oh-my-bash + 默认主题 + 补全",
        "both frameworks + hooks + curated bash plugins; fzf/starship \
                 are suggested installs (niu downloads nothing)" =>
            "双框架 + 钩子 + 精选 bash 插件；fzf/starship 仅为安装建议（niu 不下载任何东西）",
        "  |  installs only — activation stays an explicit verb; Skip changes nothing" =>
            "  |  只安装 —— 启用仍是显式动作；跳过则不做任何改动",

        // External completion providers question (Q4, opt-in)
        "  \u{1f50c}  External completion providers (carapace-bin)?" =>
            "  \u{1f50c}  外部补全 provider（carapace-bin）？",
        "default — add a provider later by editing the rc" =>
            "默认 —— 以后编辑 rc 自行添加 provider",
        "append the standard carapace-bin snippet (requires carapace-bin)" =>
            "追加标准 carapace-bin 接入片段（需自装 carapace-bin）",
        "  \u{2502}  writes an rc snippet only — any tool speaking the bash completion protocol integrates the same way" =>
            "  \u{2502}  只写入一段 rc 片段 —— 任何说 bash completion 协议的工具都能以同样方式接入",
        "carapace rc snippet" => "carapace rc 片段",

        // Post-install theme pick (owner ruling 2026-10-03; niubash#647
        // removed the trust question — installed sources list themes
        // directly)
        "Theme pick skipped — this run's summary follows" =>
            "已跳过主题选择 —— 接下来显示本次运行的摘要",
        "no themes appeared from {} — pick later with `niu plugin enable <theme>`" =>
            "{} 没有出现主题 —— 以后用 `niu plugin enable <主题>` 选择",
        "current look unchanged" => "当前外观保持不变",
        "keep" => "保留",
        "default" => "默认",
        "rendering preview …" => "预览渲染中 …",
        "(preview unavailable: " => "（预览不可用：",
        "your theme (~/.niubash/themes)" => "你的主题（~/.niubash/themes）",
        "theme (external source, primary)" => "主题（外部源，主选）",
        "renders via the bash-compatible PS1 channel; built-in themes stay as fallback" =>
            "经 bash 兼容 PS1 通道渲染；内置主题作为保底保留",
        "needs a Nerd Font — `niu font` shows install commands (optional)" =>
            "需要 Nerd Font —— `niu font` 给出安装命令（可选）",

        // Completion opt-in
        "Skip" => "跳过",
        "Enable" => "启用",
        "add" => "添加",
        "default — nothing changes" => "默认 —— 不做任何改动",
        "  \u{2328}\u{fe0f}  Extra tab completions for tools on PATH?" =>
            "  \u{2328}\u{fe0f}  为 PATH 上的工具启用更多 Tab 补全？",
        "  \u{2502}  adds the completion packs found on PATH; skip keeps the defaults" =>
            "  \u{2502}  添加在 PATH 上找到的工具的补全包；跳过则保持默认",

        // niu-git single-choice
        "Install" => "安装",
        "Don't ask again" => "不再询问",
        "remember this and stop offering" => "记住这个选择，之后不再提供",
        "default — nothing is installed" => "默认 —— 不安装任何东西",
        "  \u{1f9e9}  niu-git — Windows-native git experience?" =>
            "  \u{1f9e9}  niu-git —— Windows 原生 git 体验？",
        "  \u{2502}  a separate GPLv2 project; your current git keeps working either way" =>
            "  \u{2502}  独立的 GPLv2 项目；无论选不选，现有 git 照常工作",
        "  \u{2502}  a separate GPLv2 project — native Windows git without MSYS" =>
            "  \u{2502}  独立的 GPLv2 项目 —— 无 MSYS 的 Windows 原生 git",
        "niu-git installed" => "niu-git 已安装",
        "niu-git install failed — no other changes were made" =>
            "niu-git 安装失败 —— 其他内容未做任何改动",
        "niu installs nothing itself — run one of the commands above, then restart niu" =>
            "niu 本身不安装任何东西 —— 运行上面的命令之一，然后重启 niu",

        // niu-git global credential.helper (Scheme A)
        "  \u{1f510}  Configure global git credential.helper for standalone niu-git?" =>
            "  \u{1f510}  是否为独立调用的 niu-git 配置全局 git credential.helper？",
        "default — leave ~/.gitconfig untouched" => "默认 —— 保持 ~/.gitconfig 不变",
        "Configure" => "配置",
        "  \u{2502}  in-session niu auto-seeds credentials; standalone winuxcmd\\bin\\git.exe calls from PowerShell/cmd/IDE need a global helper" =>
            "  \u{2502}  niu 会话内会自动注入凭据；PowerShell/cmd/IDE 直接调用 winuxcmd\\bin\\git.exe 需要全局 helper",
        "git creds" => "git 凭据",
        "already configured (kept untouched)" => "已配置（保持原样）",
        "Configured global git credential.helper = {}" =>
            "已配置全局 git credential.helper = {}",
        "Skipped global git credential.helper — already configured (kept untouched)." =>
            "已跳过全局 git credential.helper —— 已有配置（保持原样）。",
        "Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig." =>
            "已跳过全局 git credential.helper —— GIT_CONFIG_GLOBAL 已禁用全局 gitconfig。",
        "Skipped global git credential.helper — bundled niu-git was not found." =>
            "已跳过全局 git credential.helper —— 未检测到随附的 niu-git。",
        "Skipped global git credential.helper — neither host Git Credential Manager nor bundled wincred was found." =>
            "已跳过全局 git credential.helper —— 未找到宿主机 Git Credential Manager 或随附的 wincred。",
        "Skipped global git credential.helper — Windows-only niu-git setting." =>
            "已跳过全局 git credential.helper —— 仅 Windows 的 niu-git 设置。",
        "Could not configure global git credential.helper:" =>
            "无法配置全局 git credential.helper：",

        // Summary (labels shared with the environment summary above)
        "Summary" => "配置摘要",
        "theme" => "主题",
        "plugins" => "插件",
        "installed; activation stays an explicit verb" => "已安装；启用仍是显式动作",
        "plugin collection" => "插件合集",
        "installed — themes and assets are listed by `niu plugin list`" =>
            "已安装 —— 主题与资产见 `niu plugin list`",
        "plugin spec written — {} source(s) declared; `niu plugin sync` keeps them in sync" =>
            "插件规格已写入 —— 已声明 {} 个源；`niu plugin sync` 保持同步",
        "could not write the plugin spec" => "无法写入插件规格",
        "entries failed — retry with" => "个条目失败 —— 可重试：",
        "failed" => "失败",
        "completions" => "补全",
        "niu-git" => "niu-git",
        "oh-my-bash source" => "oh-my-bash 源",
        "unchanged" => "保持不变",
        "skipped" => "已跳过",
        "don't ask again" => "不再询问",
        "everything else stays untouched" => "其余一切保持原样",

        // Setup journal / undo
        "could not write the setup journal" => "无法写入设置日志",
        "Undo this run:" => "撤销本次设置：",
        "Collection entries failed — retry with:" => "合集条目安装失败 —— 重试：",

        // Confirm + final messages
        "  \u{2705}  Apply this configuration?" => "  \u{2705}  应用此配置？",
        "Apply" => "应用",
        "Cancel" => "取消",
        "Nothing was written." => "未写入任何内容。",
        "Setup cancelled \u{2014} nothing was written." =>
            "设置已取消 —— 未写入任何内容。",
        "Shell rc written to {}" => "Shell 配置已写入 {}",
        // niubash#359 create-only: an existing rc is never touched; the
        // proposal is parked as a sample for the user to diff and apply.
        "{} exists — it is yours, left untouched" =>
            "{} 已存在 —— 它属于你，未做任何改动",
        "the proposed configuration was written to {}" =>
            "建议的配置已写入 {}",
        "review and apply by hand, e.g. diff -u {} {}" =>
            "请自行审阅后手动应用，例如 diff -u {} {}",
        "could not write" => "无法写入",

        // Finish screen
        "New config takes effect in new terminals." =>
            "新配置将在新打开的终端生效。",
        "A running niu session applies it at the next prompt; other shells: `source ~/.niubashrc`" =>
            "正在运行的 niu 会话会在下一个提示符自动应用；其他终端请执行 `source ~/.niubashrc`",
        "Change things later:" => "之后想调整：",
        "theme      `niu plugin list`  →  `niu plugin enable <name>`" =>
            "主题       `niu plugin list`  →  `niu plugin enable <名称>`",
        "plugins    `niu plugin list`  ·  `niu plugin enable <name>`" =>
            "插件       `niu plugin list`  ·  `niu plugin enable <名称>`",
        "ecosystem  `niu plugin discover`  (sources & themes, read-only)" =>
            "生态       `niu plugin discover`（插件源与主题，只读）",
        "font / WT  `niu font`  ·  `niu --install-wt-profile`" =>
            "字体/终端  `niu font`  ·  `niu --install-wt-profile`",
        "this guide `niu setup`" => "本向导     `niu setup`",

        // apply_preset
        "unknown preset" => "未知预设",
        "available:" => "可用：",
        "Preset applied:" => "预设已应用：",

        // In-session apply of a finished setup run (niubash#180, shell.rs)
        "\u{21bb}  Applied the new configuration from ~/.niubashrc (`niu setup`)." =>
            "\u{21bb}  已应用新配置 —— ~/.niubashrc（来自 `niu setup`）。",
        "\u{26a0}\u{fe0f}  Could not apply the new configuration \u{2014} run \
         `source ~/.niubashrc` to see the error." =>
            "\u{26a0}\u{fe0f}  应用新配置失败 —— 请执行 `source ~/.niubashrc` 查看错误。",

        // Preset-expansion notes
        "pack '{}' skipped ('{}' not found on PATH)" =>
            "插件包 '{}' 已跳过（PATH 中未找到 '{}'）",
        "theme '{}' needs a Nerd Font \u{2014} using 'classic'" =>
            "主题 '{}' 需要 Nerd Font —— 改用 'classic'",
        "aliases for '{}' skipped (not found on PATH)" =>
            "'{}' 相关别名已跳过（PATH 中未找到）",
        "pack '{}' not in the bundle \u{2014} skipped" =>
            "插件包 '{}' 不在 bundle 中 —— 已跳过",

        _ => return None,
    })
}

#[cfg(test)]
#[path = "setup_wizard_tests.rs"]
mod tests;

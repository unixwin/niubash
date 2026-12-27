//! Setup journal and lasting wizard-answers persistence.
//!
//! Extracted from `setup_wizard.rs` (niubash#894) to keep the interactive
//! wizard flow separate from its on-disk receipt (`setup-journal.json`) and
//! lasting-answer storage / pre-1.5.0 TOML migration (`wizard-answers.json`).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{timestamp_id, Lang, PRIMARY_RC_FILE, SETUP_DONE_FILE};

/// Schema marker for the wizard answers file (`~/.niubash/wizard-answers.json`).
pub(super) const WIZARD_ANSWERS_SCHEMA: &str = "niubash:wizard-answers@0.1.0";

/// Schema marker for the setup journal (`~/.niubash/setup-journal.json`).
pub(super) const SETUP_JOURNAL_SCHEMA: &str = "niubash:setup-journal@0.1.0";

/// What one applied setup run changed — the durable side of the undo
/// contract (§0 iron law 3: every wizard write is reversible). The finish
/// screen prints one undo command per entry; `niu plugin rollback` /
/// `niu plugin source rollback` cover the bundle/source channels.
#[derive(Debug, Default)]
pub(super) struct SetupJournal {
    /// Proposal sample written because `~/.niubashrc` already existed
    /// (niubash#359 create-only: there is no rc backup anymore — an
    /// existing rc is never touched, so there is nothing to restore).
    pub(super) rc_sample: Option<PathBuf>,
    /// `true` when this run *created* the rc (fresh install: no previous
    /// rc existed). The undo receipt must then cover the write itself —
    /// remove the generated rc and the setup-done marker (niubash#179
    /// L02-1).
    pub(super) rc_created: bool,
    /// Theme picked from an external source: (name, source id).
    pub(super) theme: Option<(String, String)>,
    /// Preset name when `niu setup --preset` produced this rc.
    pub(super) preset: Option<String>,
    /// Lasting niu-git answer ("never" / "installed").
    pub(super) niu_git: Option<String>,
    /// Global `credential.helper` configured during this run, if opted in.
    pub(super) git_credential_helper: Option<String>,
    /// Plugin collection applied by this run: name + the source ids that
    /// landed, so the undo lines can name each one.
    pub(super) collection: Option<CollectionJournal>,
}

/// The journalable part of a wizard collection apply.
#[derive(Debug, Default)]
pub(super) struct CollectionJournal {
    pub(super) name: String,
    /// Source ids that actually landed (undo targets).
    pub(super) sources: Vec<String>,
    /// Entries that failed to install (recipe ids), plus a
    /// `"apply failed: <error>"` row when the whole apply errored — the
    /// journal tells the truth about partial and total failure alike
    /// (journey run-13 observation: a failed apply was journaled as a
    /// bare success line and the finish screen said nothing).
    pub(super) failed: Vec<String>,
}

pub(super) fn setup_journal_path(home: &std::path::Path) -> PathBuf {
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
pub(super) struct SetupJournalRecord<'a> {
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
pub(super) fn string_list_is_empty(list: &&[String]) -> bool {
    list.is_empty()
}

/// Write the journal for the run that was just applied. Failures are
/// reported but never fail the wizard (the rc write already succeeded).
pub(super) fn write_setup_journal(home: &std::path::Path, journal: &SetupJournal) {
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
pub(super) fn setup_undo_lines(home: &std::path::Path, journal: &SetupJournal) -> Vec<String> {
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
pub(super) fn setup_retry_lines(journal: &SetupJournal) -> Vec<String> {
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

pub(super) fn wizard_answers_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join("wizard-answers.json")
}

/// The pre-1.5.0 home of the wizard answers. Read only by the one-shot
/// load-path conversion ([`migrate_legacy_wizard_answers`]); the runtime
/// itself never reads the TOML form.
pub(super) fn legacy_wizard_answers_path(home: &std::path::Path) -> PathBuf {
    home.join(".niubash").join("wizard-answers.toml")
}

/// The on-disk form of the wizard's lasting answers
/// (`~/.niubash/wizard-answers.json`). The field names are the ones the
/// pre-1.5.0 TOML file used — only the syntax changed (the 1.5.0
/// product-TOML deletion). Today the one lasting answer is the niu-git
/// one; the struct is the whole file, so a future lasting answer is a
/// new field, not a new format.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct WizardAnswers {
    #[serde(default = "default_wizard_answers_schema")]
    pub(super) schema: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) niu_git: Option<String>,
}

pub(super) fn default_wizard_answers_schema() -> String {
    WIZARD_ANSWERS_SCHEMA.to_string()
}

/// The recorded niu-git answer, when the user gave a lasting one ("never",
/// "recommended" after a pick, or "installed" when the release bundle
/// already ships niu-git). While `None` the wizard may
/// offer the choice again on the next explicit `niu setup` run — a wizard
/// re-run is user-initiated, never a nag.
pub(super) fn read_niu_git_answer(home: &std::path::Path) -> Option<String> {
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

pub(super) fn write_niu_git_answer(home: &std::path::Path, value: &str) {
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
pub(super) fn migrate_legacy_wizard_answers(home: &std::path::Path) {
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
pub(super) fn rename_legacy_answers_file(path: &std::path::Path) -> std::io::Result<PathBuf> {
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
pub(super) fn utc_timestamp() -> String {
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
pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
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

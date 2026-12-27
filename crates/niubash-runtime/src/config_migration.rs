//! Legacy `~/.niubash/config.toml` migration and `~/.niubashrc` marker-block
//! management (split from `config.rs`, Refs #894).

use anyhow::Context;
use rubash::api::Session;
use std::path::{Path, PathBuf};

use super::{
    shell_home_dir, CommandNotFoundHint, CompletionInteraction, CompletionStyle, RcPolicy,
    COMMAND_NOT_FOUND_HINT_ENV, COMMAND_NOT_FOUND_HINT_KEY, COMPLETION_INTERACTION_ENV,
    COMPLETION_INTERACTION_KEY, COMPLETION_STYLE_ENV, COMPLETION_STYLE_KEY, RC_POLICY_ENV,
    RC_POLICY_KEY,
};

/// The legacy `config.toml` path. Nothing on the runtime path reads it;
/// [`migrate_legacy_config`] and the one-line startup notice do.
/// `$NIU_CONFIG` overrides the path (tests, portable setups); the default
/// is `~/.niubash/config.toml`.
pub fn legacy_config_path() -> PathBuf {
    if let Some(value) = std::env::var_os("NIU_CONFIG") {
        let path = PathBuf::from(value);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubash")
        .join("config.toml")
}

pub fn legacy_config_exists() -> bool {
    legacy_config_path().exists()
}

/// The one-line interactive notice for a leftover legacy file. Returns
/// `None` when there is nothing to migrate.
pub fn legacy_config_notice() -> Option<String> {
    let path = legacy_config_path();
    if !path.exists() {
        return None;
    }
    Some(format!(
        "niubash: {} is no longer read — run `niu config migrate` to move its \
         settings into ~/.niubashrc (the old file is then renamed)",
        path.display()
    ))
}

/// The primary rc every rc-policy/migration write targets.
pub fn primary_rc_path() -> PathBuf {
    shell_home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".niubashrc")
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_./:".contains(ch))
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The rc line that exports one niu-proprietary setting.
pub fn export_line(name: &str, value: &str) -> String {
    format!("export {name}={}", shell_quote(value))
}

/// The rc line that persists the personal-rc policy.
pub fn rc_policy_export_line(policy: RcPolicy) -> String {
    export_line(RC_POLICY_ENV, policy.as_str())
}

fn block_bounds(text: &str, marker: &str) -> Option<(usize, usize)> {
    let start_tag = format!("# >>> {marker} >>>");
    let end_tag = format!("# <<< {marker} <<<");
    let start = text.find(&start_tag)?;
    let end_rel = text[start..].find(&end_tag)?;
    let end = start + end_rel + end_tag.len();
    // Include the trailing newline in the replaced range when present.
    let end = if text[end..].starts_with('\n') {
        end + 1
    } else {
        end
    };
    Some((start, end))
}

fn render_block(marker: &str, comment: &str, lines: &[String]) -> String {
    let mut block = format!("# >>> {marker} >>>\n");
    if !comment.is_empty() {
        block.push_str(&format!("# {comment}\n"));
    }
    for line in lines {
        block.push_str(line);
        block.push('\n');
    }
    block.push_str(&format!("# <<< {marker} <<<\n"));
    block
}

/// Insert or replace one commented marker block in the primary rc. The
/// block is idempotent: a second run with the same lines changes nothing,
/// and a changed line rewrites only the marked region. An absent rc is
/// created for migration; callers that must not create the primary (the
/// bashrc-fallback policy) check [`primary_rc_path`] first.
pub fn upsert_primary_rc_block(
    marker: &str,
    comment: &str,
    lines: &[String],
) -> anyhow::Result<(PathBuf, bool)> {
    let path = primary_rc_path();
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).with_context(|| format!("could not read {}", path.display())),
    };
    let block = render_block(marker, comment, lines);
    let updated = match block_bounds(&existing, marker) {
        Some((start, end)) => {
            let mut next = String::with_capacity(existing.len() + block.len());
            next.push_str(&existing[..start]);
            next.push_str(&block);
            next.push_str(&existing[end..]);
            next
        }
        None => {
            let mut next = existing.clone();
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            if !next.is_empty() {
                next.push('\n');
            }
            next.push_str(&block);
            next
        }
    };
    if updated == existing {
        return Ok((path, false));
    }
    crate::path_utils::write_file_atomic(&path, updated.as_bytes())
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok((path, true))
}

/// Remove one marker block from the primary rc (revoking a setup pick).
/// Returns `(path, changed)`; an absent rc or block is a no-op.
pub fn remove_primary_rc_block(marker: &str) -> anyhow::Result<(PathBuf, bool)> {
    let path = primary_rc_path();
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((path, false)),
        Err(err) => return Err(err).with_context(|| format!("could not read {}", path.display())),
    };
    let Some((start, end)) = block_bounds(&existing, marker) else {
        return Ok((path, false));
    };
    let mut next = String::with_capacity(existing.len());
    next.push_str(&existing[..start]);
    next.push_str(&existing[end..]);
    crate::path_utils::write_file_atomic(&path, next.as_bytes())
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok((path, true))
}

/// How `niu setup --rc-policy` answers a pick (niubash#359): the command
/// never writes the user's rc. The rc is user-owned shell code, so a pick
/// is delivered as an instruction the user applies by hand — the shape the
/// no-rc case always had, now universal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RcPolicyAdvice {
    /// Apply this `export NIU_RC_POLICY=...` line yourself (in the rc or
    /// in the terminal environment). Nothing was written anywhere.
    Instruction(String),
    /// An earlier niu release persisted a pick as a marked block inside
    /// this rc. The block was left byte-identical — niu no longer edits
    /// the rc, so changing or revoking the pick means editing those
    /// marked lines by hand. `replace_with` is the export line the
    /// requested pick needs (`None` for the default: delete the block).
    StaleBlock {
        path: PathBuf,
        replace_with: Option<String>,
    },
    /// The default policy and no stale block: nothing to do anywhere.
    Default,
}

/// Answer an explicit `niu setup --rc-policy` pick WITHOUT touching the
/// primary rc (niubash#359 read-only contract). The policy is read from
/// the `NIU_RC_POLICY` environment variable at startup, so persistence is
/// the user's own export line in the rc (or the environment) — the
/// product only prints it. An rc that already carries an earlier release's
/// marked policy block is reported, never edited or removed.
pub fn advise_rc_policy(policy: RcPolicy) -> RcPolicyAdvice {
    const MARKER: &str = "niu setup rc-policy";
    let path = primary_rc_path();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        if block_bounds(&existing, MARKER).is_some() {
            return RcPolicyAdvice::StaleBlock {
                path,
                replace_with: (policy != RcPolicy::default())
                    .then(|| rc_policy_export_line(policy)),
            };
        }
    }
    if policy == RcPolicy::default() {
        RcPolicyAdvice::Default
    } else {
        RcPolicyAdvice::Instruction(rc_policy_export_line(policy))
    }
}

/// Result of a one-time legacy migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    /// The old config.toml that was consumed.
    pub legacy_path: PathBuf,
    /// The rc file the translated lines were written to.
    pub rc_path: PathBuf,
    /// Where the old file was moved (`None` when nothing was renamed).
    pub backup_path: Option<PathBuf>,
    /// The rc lines the migration produced.
    pub lines: Vec<String>,
    /// Legacy keys/values that could not be translated.
    pub skipped: Vec<String>,
    /// Whether the marked rc block was created or changed.
    pub rc_changed: bool,
}

#[derive(Debug, Default, serde::Deserialize)]
struct LegacyConfigFile {
    #[serde(rename = "command-not-found-hint", default)]
    command_not_found_hint: Option<String>,
    #[serde(default)]
    completion: Option<LegacyCompletionSection>,
    #[serde(default)]
    startup: Option<LegacyStartupSection>,
    #[serde(default)]
    keymap: Option<LegacyKeymapSection>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct LegacyCompletionSection {
    #[serde(default)]
    style: Option<String>,
    #[serde(default)]
    interaction: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct LegacyStartupSection {
    #[serde(rename = "rc-policy", default)]
    rc_policy: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct LegacyKeymapSection {
    #[serde(default)]
    bind: Option<Vec<String>>,
    #[serde(default)]
    unbind: Option<Vec<String>>,
}

fn legacy_lines(
    config: &LegacyConfigFile,
    session: &Session,
    skipped: &mut Vec<String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(value) = config.command_not_found_hint.as_deref() {
        match CommandNotFoundHint::parse(value) {
            Some(hint) => lines.push(export_line(COMMAND_NOT_FOUND_HINT_ENV, hint.as_str())),
            None => skipped.push(format!("{COMMAND_NOT_FOUND_HINT_KEY} = {value:?}")),
        }
    }
    if let Some(completion) = &config.completion {
        if let Some(value) = completion.style.as_deref() {
            match CompletionStyle::parse(value) {
                Some(style) => lines.push(export_line(COMPLETION_STYLE_ENV, style.as_str())),
                None => skipped.push(format!("{COMPLETION_STYLE_KEY} = {value:?}")),
            }
        }
        if let Some(value) = completion.interaction.as_deref() {
            match CompletionInteraction::parse(value) {
                Some(interaction) => lines.push(export_line(
                    COMPLETION_INTERACTION_ENV,
                    interaction.as_str(),
                )),
                None => skipped.push(format!("{COMPLETION_INTERACTION_KEY} = {value:?}")),
            }
        }
    }
    if let Some(startup) = &config.startup {
        if let Some(value) = startup.rc_policy.as_deref() {
            match RcPolicy::parse(value) {
                Some(policy) => lines.push(rc_policy_export_line(policy)),
                None => skipped.push(format!("{RC_POLICY_KEY} = {value:?}")),
            }
        }
    }
    if let Some(keymap) = &config.keymap {
        for spec in keymap.bind.iter().flatten() {
            match crate::repl::parse_keymap_bind_rule(session, spec) {
                Ok(_) => lines.push(format!("bind {}", shell_quote(spec))),
                Err(reason) => skipped.push(format!("keymap.bind {spec:?}: {reason}")),
            }
        }
        for key in keymap.unbind.iter().flatten() {
            match crate::repl::parse_keymap_unbind_key(key) {
                Ok(_) => lines.push(format!("bind -r {}", shell_quote(key))),
                Err(reason) => skipped.push(format!("keymap.unbind {key:?}: {reason}")),
            }
        }
    }
    lines
}

/// One-time migration from `~/.niubash/config.toml`:
///
/// 1. translate GNU-shaped keys to `bind`/`bind -r` rc lines,
/// 2. translate niu-proprietary keys to `export NIU_*` rc lines,
/// 3. append/update a commented marker block in `~/.niubashrc`,
/// 4. rename the old file to `config.toml.migrated-<UTC timestamp>`.
///
/// A missing file returns `Ok(None)`. A malformed file is refused and
/// left untouched. Re-running after a successful migration finds no
/// config.toml and appends nothing; re-running with the same marker
/// updates the block in place instead of duplicating it.
pub fn migrate_legacy_config() -> anyhow::Result<Option<MigrationReport>> {
    let legacy_path = legacy_config_path();
    let text = match std::fs::read_to_string(&legacy_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("could not read {}", legacy_path.display()))
        }
    };
    let parsed: LegacyConfigFile = toml::from_str(&text).with_context(|| {
        format!(
            "could not parse {} — fix or remove the file by hand; niu never \
             rewrites a config it cannot read",
            legacy_path.display()
        )
    })?;
    let mut skipped = Vec::new();
    // deep-audit A4-03: serde ignores unknown keys, so a misspelled key
    // or a whole section the translator does not know used to vanish
    // without a word — the migration renamed the only copy of the
    // user's settings and reported success for the rest. Diff the raw
    // document against the known key set and report every stranger as
    // skipped, like an untranslatable known value.
    if let Ok(raw) = text.parse::<toml::Value>() {
        collect_unknown_legacy_keys(&raw, &mut skipped);
    }
    // niubash#863 GAP-13: the `[keymap]` rule parser validates `-m`
    // names through the Session face, so the migration builds one
    // throwaway session for that check. Building a session reads no
    // startup files — it only constructs the executor — and this verb
    // runs before any shell exists, so there is no live session to
    // borrow.
    let session = Session::builder()
        .build()
        .with_context(|| "could not build a session to validate keymap rules")?;
    let lines = legacy_lines(&parsed, &session, &mut skipped);
    let rc_path = primary_rc_path();
    let rc_changed = if lines.is_empty() {
        false
    } else {
        let (_, changed) = upsert_primary_rc_block(
            "niu config migrate",
            "Migrated from the retired ~/.niubash/config.toml (1.5.0).",
            &lines,
        )?;
        changed
    };
    let backup_path = rename_legacy_config(&legacy_path)?;
    Ok(Some(MigrationReport {
        legacy_path,
        rc_path,
        backup_path: Some(backup_path),
        lines,
        skipped,
        rc_changed,
    }))
}

/// Report legacy config keys the typed translator does not know
/// (deep-audit A4-03). `schema` is the document's own format marker and
/// is always welcome; every other top-level key must be a translated
/// scalar or one of the known sections, and each section's keys must
/// be ones `legacy_lines` reads.
fn collect_unknown_legacy_keys(raw: &toml::Value, skipped: &mut Vec<String>) {
    let Some(table) = raw.as_table() else {
        return;
    };
    const SECTIONS: [(&str, &[&str]); 3] = [
        ("completion", &["style", "interaction"]),
        ("startup", &["rc-policy"]),
        ("keymap", &["bind", "unbind"]),
    ];
    for (key, value) in table {
        if key == "schema" || key == "command-not-found-hint" {
            continue;
        }
        match SECTIONS.iter().find(|(name, _)| name == key) {
            Some((_, known)) => {
                if let Some(section) = value.as_table() {
                    for inner in section.keys() {
                        if !known.contains(&inner.as_str()) {
                            skipped.push(format!("{key}.{inner} (unknown key)"));
                        }
                    }
                }
            }
            None => skipped.push(format!("{key} (unknown key)")),
        }
    }
}

fn rename_legacy_config(path: &Path) -> anyhow::Result<PathBuf> {
    let stamp = utc_timestamp();
    let mut candidate = PathBuf::from(format!("{}.migrated-{stamp}", path.display()));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{}.migrated-{stamp}-{suffix}", path.display()));
        suffix += 1;
    }
    std::fs::rename(path, &candidate).with_context(|| {
        format!(
            "could not rename {} to {}",
            path.display(),
            candidate.display()
        )
    })?;
    Ok(candidate)
}

/// UTC timestamp shaped for a filename: `YYYYMMDD-HHMMSSZ`.
pub(super) fn utc_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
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

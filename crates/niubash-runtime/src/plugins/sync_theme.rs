//! Theme-claim reconciliation helpers for [`super`] (extracted from `plugins/sync.rs`, Refs #894).

use std::collections::BTreeMap;

use super::record_for_entry;
use crate::plugins::assets;
use crate::plugins::sources::{self, SourceRecord};
use crate::plugins::spec::PluginSpec;

// ── Theme-claim reconciliation (niubash#168) ─────────────────────────────────
//
// The same theme name can exist in several frameworks (powerbash10k ships
// in oh-my-bash AND bash-it). When the spec disagrees about WHICH source
// owns a theme — two entries claiming it, or one entry claiming it while
// another source's rc block already displays it — the claim is resolved to
// exactly one owner and every loser is reconciled toward the rc's live
// state: the winner keeps (or is) the working block, a loser's claim is
// cleared, and a loser that declared the theme and nothing else has its
// declaration removed so the next pass drops its activation. Sync never
// re-routes a working theme block; it reports what it reconciled.

pub(super) struct ThemeReconciliation {
    pub(super) id: String,
    pub(super) detail: String,
}

/// One spec entry's standing in the theme-ownership picture.
struct ThemeClaimMember {
    /// Index into `spec.sources`.
    index: usize,
    /// The entry's identifying id/target (for the reconciliation row).
    id: String,
    /// The registry record id (for the framework priority ranking).
    record_id: String,
    /// The theme the record's managed rc block currently carries.
    live_theme: Option<String>,
    /// The entry's non-empty spec claim, if any (`"theme": ""` is an
    /// explicit "no theme here" and never joins a group).
    claim: Option<String>,
}

pub(super) fn reconcile_theme_claims(
    spec: &mut PluginSpec,
    registry: &[SourceRecord],
) -> Vec<ThemeReconciliation> {
    let mut members: Vec<ThemeClaimMember> = Vec::new();
    for (index, entry) in spec.sources.iter().enumerate() {
        let Some(record) = record_for_entry(entry, registry) else {
            continue;
        };
        // The same gate materialization applies: only a source whose tree
        // is present has a meaningful live state.
        if !record.path.is_dir() {
            continue;
        }
        let live_theme = assets::live_managed_theme(record);
        members.push(ThemeClaimMember {
            index,
            id: entry.id.clone().unwrap_or_else(|| entry.target.clone()),
            record_id: record.id.clone(),
            live_theme,
            claim: entry.theme.clone().filter(|theme| !theme.is_empty()),
        });
    }
    // Group the members by theme name: every claimant, plus entries with no
    // claim whose live block already displays the name (the rc's live
    // expression of a pick — e.g. the wizard's write — joins the group it
    // contradicts).
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (member_index, member) in members.iter().enumerate() {
        if let Some(theme) = &member.claim {
            groups.entry(theme.clone()).or_default().push(member_index);
        } else if member.claim.is_none() {
            if let Some(live) = &member.live_theme {
                groups.entry(live.clone()).or_default().push(member_index);
            }
        }
    }
    let mut out = Vec::new();
    let mut dropped: Vec<usize> = Vec::new();
    for (theme, group) in groups {
        if group.len() < 2 {
            continue;
        }
        // The owner: rc live evidence first, then an explicit spec claim
        // over a bare live block, then the framework priority
        // (`sources::primary_theme_source_rank` — oh-my-bash, the primary
        // external framework, matching the wt61 G2 gallery rank), then the
        // spec's declaration order.
        let mut ranked = group;
        ranked.sort_by(|&a, &b| {
            let key = |m: usize| (members[m].live_theme.is_some(), members[m].claim.is_some());
            key(b)
                .cmp(&key(a))
                .then_with(|| {
                    sources::primary_theme_source_rank(&members[a].record_id)
                        .cmp(&sources::primary_theme_source_rank(&members[b].record_id))
                })
                .then_with(|| a.cmp(&b))
        });
        let winner = &members[ranked[0]];
        for &member_index in &ranked[1..] {
            let member = &members[member_index];
            // Live-joiners claim nothing — there is nothing to reconcile.
            let Some(_claim) = &member.claim else {
                continue;
            };
            let entry = &mut spec.sources[member.index];
            entry.theme = Some(String::new());
            let removed = entry.enable.is_empty();
            let mut detail = format!(
                "theme '{theme}' is owned by {} — stale claim cleared (the rc's live \
                 state and the latest user pick win)",
                winner.record_id
            );
            if removed {
                dropped.push(member.index);
                detail.push_str("; declaration removed (it carried the theme only)");
            }
            out.push(ThemeReconciliation {
                id: member.id.clone(),
                detail,
            });
        }
    }
    for index in dropped.into_iter().rev() {
        spec.sources.remove(index);
    }
    out
}

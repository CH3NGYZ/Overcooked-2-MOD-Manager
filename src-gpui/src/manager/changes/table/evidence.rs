//! Keep the decision and actionable diagnostics visible, but move physical
//! paths and their backup/recovery context into the optional resource list.
use super::*;

pub(super) fn risk_summary(plan: &Value, ui: &Manager, overwrite: bool) -> Vec<String> {
    if !yes(&plan["prepared"]) {
        return vec![];
    }
    let mut lines = vec![];
    if overwrite {
        lines.push(ui.tr("modChanges.review.overwriteWithoutBackup"));
    }
    let overwrites = list(&plan["untracked_overwrites"]);
    // The explicit no-backup offer is separate; existing managed backups and
    // recovery proofs keep their meaning for all other files.
    let offered: HashSet<_> = if overwrite {
        list(&plan["overwrite_approval"]["paths"])
            .iter()
            .map(text)
            .collect()
    } else {
        HashSet::new()
    };
    let mut total = 0;
    let mut without_backup = 0;
    for file in overwrites
        .iter()
        .filter(|file| !offered.contains(field(file, "path")))
    {
        total += 1;
        without_backup += usize::from(field(file, "backup_path").trim().is_empty());
    }
    for (key, count) in [
        ("native.riskOverwriteCount", total),
        ("native.riskWithoutBackup", without_backup),
    ] {
        if count > 0 {
            lines.push(ui.tr(key).replace("{count}", &count.to_string()));
        }
    }
    if !list(&plan["recovery_conflicts"]).is_empty() {
        lines.push(ui.tr("native.riskRecoveryApproval"));
    }
    lines
}

pub(super) fn change_notes(plan: &Value, ui: &Manager) -> Vec<String> {
    let mut lines = vec![];
    let mut unique = HashSet::new();
    let mut add = |line: String| {
        if !line.is_empty() && unique.insert(line.clone()) {
            lines.push(line);
        }
    };
    for note in list(&plan["install_notes"]) {
        add(ui.localized(note, "note"));
    }
    for issue in list(&plan["blockers"]) {
        let message = text(&issue["message"]);
        if let Some(key) = reason_key(message) {
            add(ui.tr(key));
        } else if message.contains('.') {
            add(crate::locale::change_diagnostic(&ui.prefs.locale, message).0);
        }
        for step in list(&issue["traces"])
            .iter()
            .filter_map(|trace| list(trace).last())
        {
            let key = match (field(step, "reason"), field(step, "state")) {
                ("candidate_relations_unknown", _) => "modChanges.reason.metadata",
                ("duplicate_enabled_providers", _) => "modChanges.diagnostic.duplicateProviders",
                ("modChanges.multipleInstalledCopies", _) => "modChanges.multipleInstalledCopies",
                (_, "missing" | "installable") => "modChanges.relation.missing",
                (_, "disabled") => "modChanges.relation.disabled",
                (_, "version_mismatch") => "modChanges.relation.versionMismatch",
                (_, "conflict") if step["relation"]["kind"] == "compatible" => {
                    "modsOnline.incompatible"
                }
                (_, "conflict") => "modChanges.relation.fileConflict",
                _ => "modChanges.relation.unknown",
            };
            add(ui.tr(key));
        }
    }
    for notice in list(&plan["notices"]).iter().map(text) {
        add(match reason_key(notice) {
            Some(key) => ui.tr(key),
            None => crate::locale::change_diagnostic(&ui.prefs.locale, notice).0,
        });
    }
    lines
}

fn reason_key(code: &str) -> Option<&'static str> {
    Some(match code {
        "root_missing" | "root_member_missing" => "modChanges.targetChanged",
        "root_candidate_missing" => "modChanges.reason.candidateMissing",
        "root_candidate_not_installable" => "modChanges.reason.candidateUnavailable",
        "contradictory_roots" => "modChanges.reason.contradictoryRoots",
        "root_ownership_unsafe" | "duplicate_active_identity" => "modChanges.reason.ownership",
        "candidate_relations_unknown" => "modChanges.reason.metadata",
        "relation_has_no_solution" => "modChanges.reason.noSolution",
        "search_exhausted" => "modChanges.reason.searchLimit",
        _ => return None,
    })
}

use super::{
    Document, LineKind, SWITCH_LINE,
    document::{
        PRIVATE_HAT, fields, hat_field, private_chef, private_field, private_hat, private_hat_name,
    },
};
use crate::{diychef::catalog::Catalog, models::*};
use std::collections::{BTreeSet, HashMap};
pub(crate) fn names(entry: &ChefEntry, c: &Catalog) -> Result<(String, String), String> {
    let key = match &entry.chef_ref {
        ChefReference::Known { chef_id } => c
            .chefs
            .iter()
            .find(|x| x.id == *chef_id)
            .map(|x| x.config_name.clone())
            .ok_or("diychef.invalidDraft")?,
        ChefReference::Unresolved { raw_key, .. } => raw_key.clone(),
    };
    let hat = match &entry.hat_ref {
        HatReference::Known { hat_id } => c
            .hats
            .iter()
            .find(|x| x.id == *hat_id)
            .map(|x| x.config_value.clone())
            .ok_or("diychef.invalidDraft")?,
        HatReference::Unresolved { raw_value, .. } => raw_value.clone(),
    };
    Ok((key, hat))
}
fn rewrite_hat(text: &mut String, hat: &str) -> bool {
    let mut tokens = fields(text);
    let (key, _) = tokens.next().expect("chef row has a key");
    let first_is_unknown = fields(text)
        .nth(1)
        .is_some_and(|(_, token)| hat_field(token).is_none() && !private_field(token));
    let hat_fields: Vec<_> = tokens
        .filter_map(|(span, token)| hat_field(token).map(|value| (span, !value.is_empty())))
        .collect();
    if hat.is_empty() {
        for (span, _) in hat_fields
            .into_iter()
            .rev()
            .filter(|(_, nonempty)| *nonempty)
        {
            text.replace_range(span, "HAT=");
        }
        return false;
    }
    let found = hat_fields
        .iter()
        .find(|(_, nonempty)| *nonempty)
        .or_else(|| hat_fields.first());
    if let Some((span, _)) = found {
        text.replace_range(span.clone(), &format!("HAT={hat}"));
        false
    } else {
        text.insert_str(key.end, &format!(" HAT={hat}"));
        first_is_unknown
    }
}

fn rewrite_privacy(text: &mut String, desired: bool, current: bool) {
    if desired == current {
        return;
    }
    if desired {
        let end = text.trim_end_matches([' ', '\t']).len();
        text.insert_str(end, " PRIVATE");
    } else {
        let mut fields = fields(text);
        let (key, _) = fields.next().expect("chef row has a key");
        let mut last_end = key.end;
        let removals: Vec<_> = fields
            .filter_map(|(span, token)| {
                let removal = last_end..span.end;
                last_end = span.end;
                private_field(token).then_some(removal)
            })
            .collect();
        for span in removals.into_iter().rev() {
            text.replace_range(span, "");
        }
    }
}

pub(crate) fn check_privacy(draft: &ChefDraft, catalog: &Catalog) -> Result<(), String> {
    if draft.private_chef_ids.iter().any(|id| {
        !catalog.chefs.iter().any(|chef| chef.id == *id && private_chef(chef))
            || !draft.entries.iter().any(|entry| matches!(&entry.chef_ref, ChefReference::Known { chef_id } if chef_id == id))
    }) || draft.private_hat_ids.iter().any(|id| {
        !catalog.hats.iter().any(|hat| hat.id == *id && private_hat(catalog, &hat.config_value).is_some_and(|matched| matched.id == *id))
    }) {
        return Err("diychef.invalidDraft".into());
    }
    Ok(())
}

fn blank(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
}

/// Normal saves and resets share one footer rule. Preserve record bytes/endings;
/// only the trailing separator before the single switch is normalized.
fn render(mut lines: Vec<(&str, &str)>, newline: &str, add_switch: bool, preserve: bool) -> String {
    if !preserve {
        let leading = lines.iter().take_while(|(text, _)| blank(text)).count();
        lines.drain(..leading);
    }
    if add_switch {
        let last = lines.iter().rposition(|(text, _)| !blank(text));
        lines.truncate(last.map_or(0, |index| index + 1));
    }
    let separator = lines
        .last()
        .map(|(_, ending)| *ending)
        .filter(|ending| !ending.is_empty())
        .unwrap_or(newline);
    let mut text = String::new();
    for (line, ending) in lines {
        if !text.is_empty() && !text.ends_with(['\n', '\r']) {
            text.push_str(newline);
        }
        text.push_str(line);
        text.push_str(ending);
    }
    if add_switch {
        if !text.is_empty() {
            if !text.ends_with(['\n', '\r']) {
                text.push_str(separator);
            }
            text.push_str(separator);
        }
        text.push_str(SWITCH_LINE);
        text.push_str(newline);
    }
    text
}

pub(crate) fn plan(
    doc: &Document,
    draft: &ChefDraft,
    c: &Catalog,
    supports_privacy: bool,
) -> Result<(Vec<u8>, Vec<ChefChange>), String> {
    let projected = super::project(draft);
    let draft = &projected;
    if !crate::diychef::catalog::has_native_fallback(&draft.entries, c) {
        return Err(crate::diychef::validation::NATIVE_FALLBACK_REQUIRED.into());
    }
    if supports_privacy {
        check_privacy(draft, c)?;
    }
    let reset = draft.reset_intent.as_deref();
    if reset.is_some_and(|reset| !["keep_black_cat", "restore_default"].contains(&reset)) {
        return Err("diychef.invalidDraft".into());
    }
    // Historical targets without privacy records keep the existing cleanup rule.
    let preserve = reset.is_none()
        && (supports_privacy
            || doc.lines.iter().any(|line| {
                matches!(
                    line.kind,
                    LineKind::PrivateHat { .. } | LineKind::Chef { private: true, .. }
                )
            }));
    let baseline = doc.selection(c);
    let preserve_switch = preserve && baseline.lobby_switch == draft.lobby_switch;
    let active_keys: BTreeSet<_> = baseline
        .entries
        .iter()
        .map(|entry| names(entry, c).map(|(key, _)| key))
        .collect::<Result<_, _>>()?;
    let mut rendered = vec![];
    let mut changes = vec![];
    let by_key: HashMap<_, _> = doc
        .lines
        .iter()
        .filter_map(|line| match &line.kind {
            LineKind::Chef {
                key,
                duplicate: false,
                ..
            } => Some((key.as_str(), line)),
            _ => None,
        })
        .collect();
    let mut planned_keys = BTreeSet::new();
    for e in &draft.entries {
        let (key, hat) = names(e, c)?;
        let old = by_key.get(key.as_str()).copied();
        let desired = match &e.chef_ref {
            ChefReference::Known { chef_id }
                if supports_privacy
                    && c.chefs
                        .iter()
                        .any(|chef| chef.id == *chef_id && private_chef(chef)) =>
            {
                Some(draft.private_chef_ids.binary_search(chef_id).is_ok())
            }
            _ => None,
        };
        let text = if let Some(l) = old {
            let LineKind::Chef {
                hat: old_hat,
                private,
                ..
            } = &l.kind
            else {
                unreachable!()
            };
            let mut text = l.text.clone();
            if *old_hat != hat && rewrite_hat(&mut text, &hat) && reset.is_none() {
                changes.push(ChefChange {
                    id: format!("normalize:{}", l.id),
                    before: l.text.clone(),
                    after: text.clone(),
                });
            }
            if let Some(desired) = desired {
                rewrite_privacy(&mut text, desired, *private);
            }
            text
        } else {
            let mut text = if hat.is_empty() {
                key.clone()
            } else {
                format!("{key} HAT={hat}")
            };
            rewrite_privacy(&mut text, desired == Some(true), false);
            text
        };
        planned_keys.insert(key.clone());
        rendered.push((
            key,
            text,
            old.filter(|_| reset.is_none())
                .map_or(doc.newline.as_str(), |line| line.ending.as_str()),
        ));
    }
    let mut private_hats = BTreeSet::new();
    let mut index = 0;
    let mut lines = vec![];
    let mut had_switch = false;
    let mut emitted = BTreeSet::new();
    let mut pending: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for l in &doc.lines {
        match &l.kind {
            LineKind::Blank if reset.is_some() => {}
            LineKind::Blank | LineKind::Opaque => {
                lines.push((l.text.as_str(), l.ending.as_str()));
            }
            LineKind::PrivateHat { value } => {
                if supports_privacy && let Some(hat) = private_hat(c, value) {
                    if draft.private_hat_ids.binary_search(&hat.id).is_err() {
                        continue;
                    }
                    private_hats.insert(&hat.id);
                }
                lines.push((l.text.as_str(), l.ending.as_str()));
            }
            LineKind::Switch if preserve_switch => {
                lines.push((l.text.as_str(), l.ending.as_str()));
            }
            LineKind::Switch => {
                // Its old separator moves with the switch, including when new
                // chefs are appended after the document's former final slot.
                while !preserve && lines.last().is_some_and(|(text, _)| blank(text)) {
                    lines.pop();
                }
                if l.text.trim() != SWITCH_LINE {
                    changes.push(ChefChange {
                        id: format!("switch:{}", l.id),
                        before: l.text.clone(),
                        after: if draft.lobby_switch && !had_switch {
                            SWITCH_LINE.into()
                        } else {
                            String::new()
                        },
                    });
                }
                had_switch = true;
            }
            LineKind::Chef {
                key,
                duplicate: true,
                ..
            } if preserve => {
                if draft.removed_problem_row_ids.contains(&l.id) {
                    continue;
                }
                let raw = (l.text.as_str(), l.ending.as_str());
                if planned_keys.contains(key) && !emitted.contains(key.as_str()) {
                    pending.entry(key.as_str()).or_default().push(raw);
                } else if planned_keys.contains(key) || !active_keys.contains(key) {
                    lines.push(raw);
                }
            }
            LineKind::Chef { key, .. } if preserve => {
                if planned_keys.contains(key) {
                    let (key, text, _) = &rendered[index];
                    lines.push((text.as_str(), l.ending.as_str()));
                    emitted.insert(key.as_str());
                    lines.extend(pending.remove(key.as_str()).into_iter().flatten());
                    index += 1;
                } else if !active_keys.contains(key)
                    && !draft.removed_problem_row_ids.contains(&l.id)
                {
                    lines.push((l.text.as_str(), l.ending.as_str()));
                }
            }
            LineKind::Chef {
                duplicate: true, ..
            } => {
                // Duplicate and unsupported rows never survive a generated TXT.
            }
            LineKind::Chef {
                key,
                hat,
                private: true,
                ..
            } if !planned_keys.contains(key)
                && (!c
                    .chefs
                    .iter()
                    .any(|chef| chef.config_name == *key && chef.resource_state != "invalid")
                    || !c.hats.iter().any(|item| {
                        item.config_value == *hat && item.resource_state != "invalid"
                    })) =>
            {
                // An unavailable resource's marker must survive unrelated edits.
                lines.push((l.text.as_str(), l.ending.as_str()));
            }
            LineKind::Chef { .. } if reset.is_some() => {}
            LineKind::Chef { .. } => {
                if index < rendered.len() {
                    let (_, text, ending) = &rendered[index];
                    lines.push((text.as_str(), *ending));
                    index += 1;
                }
            }
        }
    }
    for (key, text, ending) in &rendered[index..] {
        lines.push((text.as_str(), *ending));
        lines.extend(pending.remove(key.as_str()).into_iter().flatten());
    }
    let directives: Vec<_> = c
        .hats
        .iter()
        .filter(|hat| {
            supports_privacy
                && draft.private_hat_ids.binary_search(&hat.id).is_ok()
                && !private_hats.contains(&hat.id)
        })
        .map(|hat| format!("{PRIVATE_HAT}{}", private_hat_name(&hat.config_value)))
        .collect();
    // Add standalone directives before an unterminated last record; its
    // original missing line ending can otherwise not be retained byte-for-byte.
    let index = lines.len()
        - usize::from(preserve && lines.last().is_some_and(|(_, ending)| ending.is_empty()));
    lines.splice(
        index..index,
        directives
            .iter()
            .map(|line| (line.as_str(), doc.newline.as_str())),
    );
    let mut output = render(
        lines,
        &doc.newline,
        draft.lobby_switch && !preserve_switch,
        preserve,
    );
    if !preserve && reset.is_none() && doc.lines.last().is_some_and(|l| l.ending.is_empty()) {
        if output.ends_with("\r\n") {
            output.truncate(output.len() - 2);
        } else if output.ends_with(['\n', '\r']) {
            output.pop();
        }
    }
    let bytes = doc.encode(&output);
    let projected = Document::parse(&bytes)?.selection(c);
    let expected: Vec<_> = draft
        .entries
        .iter()
        .map(|e| names(e, c))
        .collect::<Result<_, _>>()?;
    let actual: Vec<_> = projected
        .entries
        .iter()
        .map(|e| names(e, c))
        .collect::<Result<_, _>>()?;
    if expected != actual
        || projected.lobby_switch != draft.lobby_switch
        || (supports_privacy
            && (projected.private_chef_ids != draft.private_chef_ids
                || projected.private_hat_ids != draft.private_hat_ids))
    {
        return Err("diychef.invalidDraft".into());
    }
    if reset.is_some() {
        changes.clear();
        let before = doc.text();
        if output != before {
            changes.push(ChefChange {
                id: "reset".into(),
                before,
                after: output,
            });
        }
    }
    Ok((bytes, changes))
}

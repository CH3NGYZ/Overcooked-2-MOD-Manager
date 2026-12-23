//! Read historical Release notes without changing the authoring syntax for new notes or sources.

use super::relations::RelationSpec;
use crate::relation_tables::check_note_tables;
use toml::{Table, Value};

const KEYED_RULES: [&str; 3] = ["requires", "compatible", "conflicts"];
const FLAT_FIELDS: [&str; 2] = ["file_conflicts", "release_relations"];

/// Check the parts that are not legacy. A mixture of old and new relationship policies
/// would leave the precedence ambiguous, so do not silently discard either policy.
pub(super) fn check_tables(owner: &toml_edit::Table) -> Result<bool, String> {
    let flat_rules = owner
        .get("relations")
        .is_some_and(|rules| rules.is_array_of_tables() || rules.as_array().is_some());
    let legacy_fields = KEYED_RULES.into_iter().chain(FLAT_FIELDS);
    let legacy = flat_rules || legacy_fields.clone().any(|key| owner.contains_key(key));
    let old_version = owner.get("latest_version");
    if !legacy && old_version.is_none() {
        return check_note_tables(owner).map(|()| false);
    }
    if legacy && !flat_rules && owner.contains_key("relations") {
        return Err("oc2-map 不能混用旧关系表和 relations.default / relations.by_version".into());
    }
    if old_version.is_some_and(|value| value.as_str().is_none()) {
        return Err("oc2-map 的 latest_version 必须是字符串".into());
    }
    let mut current = owner.clone();
    for key in legacy_fields {
        current.remove(key);
    }
    if flat_rules {
        current.remove("relations");
    }
    current.remove("latest_version");
    check_note_tables(&current).map(|()| legacy)
}

/// Convert old keyed and flat relationship declarations into the internal wire shape.
/// The same deserializer validates and normalizes the final rules for both formats.
pub(super) fn unpack(table: &mut Table) -> Result<(), String> {
    unpack_scope(table)?;
    if let Some(overrides) = table.get_mut("release_relations") {
        let overrides = overrides
            .as_array_mut()
            .ok_or("oc2-map 的 release_relations 必须是表数组")?;
        for scope in overrides {
            let scope = scope
                .as_table_mut()
                .ok_or("oc2-map 的 release_relations 条目必须是表")?;
            let version = text_field(scope, "version")?;
            if version.is_empty() {
                let version = crate::version_range::fold_bounds(
                    text_field(scope, "min_version")?,
                    text_field(scope, "max_version")?,
                );
                scope.insert("version".into(), Value::String(version));
            }
            unpack_scope(scope)?;
        }
    }
    Ok(())
}

fn text_field<'a>(table: &'a Table, key: &str) -> Result<&'a str, String> {
    match table.get(key) {
        None => Ok(""),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .ok_or_else(|| format!("oc2-map 的 {key} 必须是字符串")),
    }
}

fn unpack_scope(scope: &mut Table) -> Result<(), String> {
    let mut rules = Vec::new();
    let mut files = Vec::new();
    for kind in KEYED_RULES {
        let Some(table) = scope.remove(kind) else {
            continue;
        };
        let Value::Table(table) = table else {
            return Err(format!("oc2-map 的 {kind} 必须是目标到规则的表"));
        };
        for (target, value) in table {
            let spec = match value.try_into::<RelationSpec>() {
                Ok(spec) => spec,
                Err(error) => {
                    log::warn!(
                        "Release note 的旧关系格式无效，跳过：关系={kind}，目标={target}，原因={error}"
                    );
                    continue;
                }
            };
            if let RelationSpec::File { .. } = &spec {
                if kind == "conflicts"
                    && let Some(file) = spec.file_conflict(&target)
                {
                    files.push(Value::try_from(file).map_err(|error| error.to_string())?);
                }
                continue;
            }
            let mut rule = Table::from_iter([
                ("kind".into(), Value::String(kind.into())),
                ("guid".into(), Value::String(target.trim().into())),
                ("version".into(), Value::String(spec.display_range())),
            ]);
            if let RelationSpec::Detailed {
                prerelease,
                optional,
                location,
                ..
            } = spec
            {
                if let Some(value) = prerelease {
                    rule.insert("prerelease".into(), Value::Boolean(value));
                }
                if kind == "requires" && optional {
                    rule.insert("optional".into(), Value::Boolean(true));
                }
                if let Some(paths) = location {
                    rule.insert(
                        "location".into(),
                        Value::Array(paths.into_iter().map(Value::String).collect()),
                    );
                }
            }
            rules.push(Value::Table(rule));
        }
    }
    // Historically keyed rules preceded flat rules, including in each override.
    rules.extend(take_rows(scope, "relations")?);
    files.extend(take_rows(scope, "file_conflicts")?);
    scope.insert("relations".into(), Value::Array(rules));
    scope.insert("file_conflicts".into(), Value::Array(files));
    Ok(())
}

fn take_rows(scope: &mut Table, key: &str) -> Result<Vec<Value>, String> {
    match scope.remove(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(format!("oc2-map 的 {key} 必须是表数组")),
    }
}

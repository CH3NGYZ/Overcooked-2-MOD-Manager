//! Shared authoring syntax for source documents, Release notes and oc2-info.
//! Validate array-table syntax before TOML deserialization erases that distinction.

pub(crate) const MAP: &str = "maps";
pub(crate) const MOD: &str = "mods";

/// A partially migrated document must not silently lose a whole branch.
#[allow(dead_code)] // The standalone note tool never reads source indexes.
pub(crate) fn check_source_root(root: &toml_edit::Table, kind: &str) -> Result<(), String> {
    let (sources, other, other_sources) = if kind == MOD {
        ("mod_sources", MAP, "map_sources")
    } else {
        ("map_sources", MOD, "mod_sources")
    };
    for key in [
        "repository_sources",
        "repositories",
        other,
        other_sources,
        "relations",
        "map_relations",
        "mod_relations",
        "release_relations",
        "requires",
        "conflicts",
        "compatible",
        "file_conflicts",
    ] {
        if root.contains_key(key) {
            return Err(format!(
                "源文档顶层不支持 {key}，请使用 [[{sources}]] 和 [[{kind}]]"
            ));
        }
    }
    if let Some(entries) = root.get(sources) {
        let entries = entries
            .as_array_of_tables()
            .ok_or_else(|| format!("{sources} 必须使用数组表"))?;
        for entry in entries {
            if let Some((key, _)) = entry.iter().find(|(key, _)| {
                matches!(
                    *key,
                    "relations" | "map_relations" | "mod_relations" | "release_relations"
                )
            }) {
                return Err(format!("{sources}.{key} 不能直接声明在源索引下"));
            }
        }
    }
    Ok(())
}

pub(crate) fn check_note_tables(owner: &toml_edit::Table) -> Result<(), String> {
    // oc2-info 的两个版本说明仅供作者使用，管理器的元数据模型会忽略它们。
    check_fields(owner, MAP, true)
}

#[allow(dead_code)] // oc2-info 只校验声明块。
pub(crate) fn check_namespace(owner: &toml_edit::Table, kind: &str) -> Result<(), String> {
    check_fields(owner, kind, false)
}

fn check_fields(owner: &toml_edit::Table, kind: &str, note: bool) -> Result<(), String> {
    for key in [
        "repositories",
        MOD,
        MAP,
        "map_relations",
        "mod_relations",
        "release_relations",
        "release_requires",
        "requires",
        "compatible",
        "conflicts",
        "file_conflicts",
    ] {
        if owner.contains_key(key) {
            return Err(format!(
                "条目中不支持 {key}，请使用 relations.default 或 relations.by_version"
            ));
        }
    }
    if kind == MAP {
        for key in [
            "latest_version",
            "latest_mapset_version",
            "latest_info_version",
        ] {
            if (!note || key == "latest_version") && owner.contains_key(key) {
                return Err(format!(
                    "不支持 {key}，请按从旧到新的顺序填写 asset_versions"
                ));
            }
        }
    }
    let Some(policy) = owner.get("relations") else {
        return Ok(());
    };
    let policy = policy
        .as_table()
        .ok_or("relations 必须是包含 default 或 by_version 的表")?;
    if !policy.contains_key("default") && !policy.contains_key("by_version") {
        return Err("relations 至少需要 default 或 by_version".into());
    }
    for (name, item) in policy {
        match name {
            "default" => {
                let scope = item.as_table().ok_or("relations.default 必须是表")?;
                check_scope(scope, kind, name)?;
            }
            "by_version" => {
                let groups = item
                    .as_array_of_tables()
                    .ok_or("relations.by_version 必须使用数组表")?;
                for group in groups {
                    check_scope(group, kind, name)?;
                }
            }
            _ => return Err(format!("未知关系字段 relations.{name}")),
        }
    }
    Ok(())
}

fn check_scope(scope: &toml_edit::Table, kind: &str, name: &str) -> Result<(), String> {
    let versioned = name == "by_version";
    if versioned {
        let raw = scope
            .get("version")
            .and_then(toml_edit::Item::as_str)
            .unwrap_or_default();
        if !crate::version_range::VersionRange::parse(raw.trim()).is_ok_and(|range| !range.is_any())
        {
            return Err("relations.by_version 需要明确的 version 区间".into());
        }
    }
    if !scope.contains_key("rules") && !scope.contains_key("file_conflicts") {
        return Err(format!("relations.{name} 至少需要一条关系"));
    }
    for (key, item) in scope {
        match key {
            "version" if versioned => continue,
            "file_conflicts" if kind == MAP && item.is_array_of_tables() => continue,
            "rules" => {
                let rows = item
                    .as_array_of_tables()
                    .ok_or_else(|| format!("relations.{name}.rules 必须逐条使用数组表"))?;
                for row in rows {
                    if !matches!(
                        row.get("kind").and_then(toml_edit::Item::as_str),
                        Some("requires" | "compatible" | "conflicts")
                    ) {
                        return Err(format!(
                            "relations.{name}.rules 必须指定 kind 为 requires、compatible 或 conflicts"
                        ));
                    }
                    if row.contains_key("min_version") || row.contains_key("max_version") {
                        return Err(format!(
                            "relations.{name}.rules 请使用 version 指定目标版本范围"
                        ));
                    }
                }
            }
            _ => return Err(format!("不支持的关系字段或格式 relations.{name}.{key}")),
        }
    }
    Ok(())
}

/// Project validated author tables onto the existing internal model. A missing
/// default leaves the default list empty, independently of the version groups.
pub(crate) fn unpack(owner: &mut toml::Table, kind: &str) -> Result<(), String> {
    let Some(policy) = owner.remove("relations") else {
        return Ok(());
    };
    let toml::Value::Table(mut policy) = policy else {
        return Err(format!("{kind} 条目的 relations 必须是表"));
    };
    if let Some(default) = policy.remove("default") {
        owner.extend(unpack_scope(default)?);
    }
    if let Some(groups) = policy.remove("by_version") {
        let toml::Value::Array(groups) = groups else {
            return Err("relations.by_version 必须使用数组表".into());
        };
        let groups = groups
            .into_iter()
            .map(|group| unpack_scope(group).map(toml::Value::Table))
            .collect::<Result<Vec<_>, _>>()?;
        owner.insert("release_relations".into(), toml::Value::Array(groups));
    }
    Ok(())
}

fn unpack_scope(scope: toml::Value) -> Result<toml::Table, String> {
    let toml::Value::Table(mut scope) = scope else {
        return Err("关系组必须是表".into());
    };
    if let Some(rules) = scope.remove("rules") {
        scope.insert("relations".into(), rules);
    }
    Ok(scope)
}

pub(crate) fn write_rows(output: &mut String, scope: &str, key: &str, rows: Vec<String>) {
    for row in rows {
        output.push_str(&format!("\n[[{scope}.{key}]]\n{row}\n"));
    }
}

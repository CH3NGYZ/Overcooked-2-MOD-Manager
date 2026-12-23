use super::block::NOTE_BLOCK_CLOSE;
use super::block::NOTE_BLOCK_OPEN;
use super::block::block_span;
use super::metadata::MapNoteMetadata;
use super::relations::RelationSpec;
use crate::models::MapPublishMetadata;
use crate::models::RepositoryRelation;

/// 解析模型 → 上传页可编辑形态。
pub fn publish_metadata_from_note(note: &MapNoteMetadata) -> MapPublishMetadata {
    let conflicts = note
        .file_conflicts()
        .into_iter()
        .map(|rule| {
            (
                rule.filename,
                RelationSpec::File {
                    filepath: rule.filepath,
                    hash: rule.hash,
                },
            )
        })
        .collect();
    MapPublishMetadata {
        level_set_name: note.level_set_name.clone(),
        level_set_name_zh: note.level_set_name_zh.clone(),
        level_names: note.level_names.clone(),
        author: note.author.clone(),
        mapid: note.mapid.clone(),
        name_i18n: note.name_i18n.clone(),
        group_i18n: note.group_i18n.clone(),
        note_i18n: note.note_i18n.clone(),
        asset: note.asset.clone().unwrap_or_default(),
        asset_versions: note.asset_versions.clone(),
        requires: Default::default(),
        compatible: Default::default(),
        conflicts,
        relations: note.relations(),
        release_relations: note.release_relation_overrides(),
    }
}

fn canonical_range(raw: &str) -> String {
    crate::version_range::VersionRange::parse(raw.trim())
        .map(|range| {
            if range.is_any() {
                "*".to_string()
            } else {
                range.canonical()
            }
        })
        .unwrap_or_else(|_| raw.trim().to_string())
}

/// 渲染 `<!-- oc2-map -->` 元数据块（以换行结尾）。
///
/// 这是应用内发布页的唯一写侧实现：上传页用它把表单写成 note。
/// 独立工具 `tools/oc2-info` 当前维护自己的 CLI 输出入口，不链接本模块；两者须
/// 遵守同一字段契约，并分别用各自的 Release note 往返用例验证。
///
/// `asset_versions` 一律排在所有标量键之后：它是跨行数组，夹在标量键中间会
/// 把 `key = value` 的对齐打散，读起来也像另一段。
pub fn render_metadata_block(metadata: &MapPublishMetadata) -> String {
    let mut lines: Vec<(String, String)> = Vec::new();
    let push = |key: &str, value: &str, lines: &mut Vec<(String, String)>| {
        let value = value.trim();
        if !value.is_empty() {
            lines.push((key.to_string(), toml_string(value)));
        }
    };
    push("level_set_name", &metadata.level_set_name, &mut lines);
    push("level_set_name_zh", &metadata.level_set_name_zh, &mut lines);
    push("author", &metadata.author, &mut lines);
    if let Some(mapid) = metadata.mapid.as_deref() {
        push("mapid", mapid.trim(), &mut lines);
    }
    for (locale, value) in &metadata.name_i18n {
        if !value.trim().is_empty() {
            lines.push((
                format!("name_i18n.{}", locale.trim()),
                toml_string(value.trim()),
            ));
        }
    }
    for (locale, value) in &metadata.group_i18n {
        if !value.trim().is_empty() {
            lines.push((
                format!("group_i18n.{}", locale.trim()),
                toml_string(value.trim()),
            ));
        }
    }
    for (locale, value) in &metadata.note_i18n {
        if !value.trim().is_empty() {
            lines.push((
                format!("note_i18n.{}", locale.trim()),
                toml_string(value.trim()),
            ));
        }
    }
    push("asset", &metadata.asset, &mut lines);
    let width = lines
        .iter()
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0);
    let mut block = String::from(NOTE_BLOCK_OPEN);
    block.push('\n');
    for (key, value) in &lines {
        block.push_str(key);
        block.push_str(&" ".repeat(width - key.chars().count()));
        block.push_str(" = ");
        block.push_str(value);
        block.push('\n');
    }
    if let Some(names) = crate::map_level_names::render(&metadata.level_names) {
        block.push_str(&format!("level_names = {names}\n"));
    }
    /*
     * asset_versions is a top-level array and must precede nested relation tables.
     * Empty data is omitted so older note fields still deserialize with defaults.
     */
    let rows = metadata
        .asset_versions
        .iter()
        .filter_map(|entry| {
            let mut parts: Vec<String> = Vec::new();
            for (key, value) in [
                ("mapset_version", entry.mapset_version.trim()),
                ("info_version", entry.info_version.trim()),
            ] {
                if !value.is_empty() {
                    parts.push(format!("{key} = {}", toml_string(value)));
                }
            }
            (!parts.is_empty()).then(|| format!("{{ {} }}", parts.join(", ")))
        })
        .collect::<Vec<_>>();
    if !rows.is_empty() {
        block.push('\n');
        block.push_str("asset_versions = [\n");
        for row in &rows {
            block.push_str("  ");
            block.push_str(row);
            block.push_str(",\n");
        }
        block.push_str("]\n");
    }
    render_default_relations(&mut block, metadata);
    for entry in &metadata.release_relations {
        block.push_str("\n[[relations.by_version]]\nversion = ");
        block.push_str(&toml_string(&canonical_range(&entry.version)));
        block.push('\n');
        let rows = entry.relations.iter().map(render_relation).collect();
        crate::relation_tables::write_rows(&mut block, "relations.by_version", "rules", rows);
        let files = entry
            .file_conflicts
            .iter()
            .map(render_file_conflict)
            .collect();
        crate::relation_tables::write_rows(
            &mut block,
            "relations.by_version",
            "file_conflicts",
            files,
        );
    }
    block.push_str(NOTE_BLOCK_CLOSE);
    block.push('\n');
    block
}

fn render_default_relations(block: &mut String, metadata: &MapPublishMetadata) {
    let mut rules = metadata
        .relations
        .iter()
        .map(render_relation)
        .collect::<Vec<_>>();
    for (kind, entries) in [
        (crate::models::RelationKind::Requires, &metadata.requires),
        (
            crate::models::RelationKind::Compatible,
            &metadata.compatible,
        ),
    ] {
        rules.extend(entries.iter().map(|(target, version)| {
            render_form_relation(kind, target, &RelationSpec::Range(version.clone()))
                .expect("range relation renders")
        }));
    }
    let mut files = Vec::new();
    for (target, spec) in &metadata.conflicts {
        if let RelationSpec::File { filepath, hash } = spec {
            files.push(render_file_conflict_fields(
                target,
                filepath,
                hash.as_deref(),
            ));
        } else if let Some(rule) =
            render_form_relation(crate::models::RelationKind::Conflicts, target, spec)
        {
            rules.push(rule);
        }
    }
    crate::relation_tables::write_rows(block, "relations.default", "rules", rules);
    crate::relation_tables::write_rows(block, "relations.default", "file_conflicts", files);
}

fn render_relation(relation: &RepositoryRelation) -> String {
    let selector = if relation.map_id.is_some() {
        "mapid"
    } else if relation.filename.is_some() {
        "filename"
    } else {
        "guid"
    };
    let mut fields = vec![
        format!("kind = {}", toml_string(relation.kind.as_str())),
        format!(
            "{selector} = {}",
            toml_string(relation.target_name().trim())
        ),
    ];
    if !relation.version.trim().is_empty() {
        fields.push(format!(
            "version = {}",
            toml_string(&canonical_range(&relation.version))
        ));
    }
    if let Some(prerelease) = relation.prerelease {
        fields.push(format!("prerelease = {prerelease}"));
    }
    if let Some(locations) = &relation.location {
        fields.push(format!("location = {}", toml_locations(locations)));
    }
    if let Some(hash) = &relation.hash {
        fields.push(format!("hash = {}", toml_string(hash)));
    }
    if relation.optional {
        fields.push("optional = true".to_owned());
    }
    if !relation.group.is_empty() {
        fields.push(format!("group = {}", toml_string(relation.group.trim())));
    }
    if relation.install_by_default {
        fields.push("install_by_default = true".to_owned());
    }
    fields.join("\n")
}

fn render_form_relation(
    kind: crate::models::RelationKind,
    target: &str,
    spec: &RelationSpec,
) -> Option<String> {
    let mut fields = vec![
        format!("kind = {}", toml_string(kind.as_str())),
        format!("guid = {}", toml_string(target.trim())),
    ];
    match spec {
        RelationSpec::Range(version) => {
            if !version.trim().is_empty() {
                fields.push(format!(
                    "version = {}",
                    toml_string(&canonical_range(version))
                ));
            }
        }
        RelationSpec::File { .. } => return None,
        RelationSpec::Detailed {
            prerelease,
            location,
            optional,
            ..
        } => {
            let version = spec.display_range();
            if !version.is_empty() {
                fields.push(format!("version = {}", toml_string(&version)));
            }
            if let Some(prerelease) = prerelease {
                fields.push(format!("prerelease = {prerelease}"));
            }
            if let Some(locations) = location {
                fields.push(format!("location = {}", toml_locations(locations)));
            }
            if *optional {
                fields.push("optional = true".into());
            }
        }
    }
    Some(fields.join("\n"))
}

fn toml_locations(locations: &[String]) -> String {
    if locations.len() == 1 {
        return toml_string(&locations[0]);
    }
    format!(
        "[{}]",
        locations
            .iter()
            .map(|location| toml_string(location))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn render_file_conflict(row: &crate::models::MapFileConflict) -> String {
    render_file_conflict_fields(&row.filename, &row.filepath, row.hash.as_deref())
}

fn render_file_conflict_fields(filename: &str, filepath: &str, hash: Option<&str>) -> String {
    let mut fields = vec![format!("filename = {}", toml_string(filename.trim()))];
    fields.push(format!("filepath = {}", toml_string(filepath.trim())));
    if let Some(hash) = hash {
        fields.push(format!("hash = {}", toml_string(hash.trim())));
    }
    fields.join("\n")
}

/// 只改正文时原样保留有效块。无效块中止写入，避免静默删除远端元数据。
pub fn replace_body_keeping_block(remote: &str, body: &str) -> Result<String, String> {
    let body = body.trim();
    let Some((start, end)) = block_span(remote) else {
        return Ok(body.to_string());
    };
    let block = &remote[start..end];
    super::block::parse_release_note(block)?;
    Ok(if body.is_empty() {
        format!("{block}\n")
    } else {
        format!("{block}\n\n{body}\n")
    })
}

/// 元数据块 + 块外的更新说明，一起构成 Release 的 `body`。
pub fn render_release_body(metadata: &MapPublishMetadata, body: &str) -> String {
    let block = render_metadata_block(metadata);
    let body = body.trim();
    if body.is_empty() {
        block
    } else {
        format!("{block}\n{body}\n")
    }
}

/// TOML 基本字符串转义：只做必需的四种（反斜杠、引号、换行、制表符），
/// 其余控制字符走 `\u` 转义，避免把作者的换行写成裸换行让整块 TOML 失效。
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for (index, ch) in value.char_indices() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '>' if value[..index].ends_with("--") => out.push_str("\\u003E"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests;

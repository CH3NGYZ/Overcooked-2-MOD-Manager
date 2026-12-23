use super::{
    PLUGINS_DIR, RelationDetails, RelationKind, RelationValue, Relations, VersionedMapRelations,
    canonical_spec, check_relative_path, json_text, kind_from_key, normalize_guid, plugin_path_key,
    relation_from_json, render_relation_details, toml_string, validate_file_conflict,
    validate_plugin_filepath, validate_relative_path,
};
use serde_json::Value;

#[derive(Debug)]
pub(super) struct RelationRow {
    kind: RelationKind,
    target: &'static str,
    name: String,
    details: RelationDetails,
    hash: Option<String>,
}

impl RelationRow {
    fn new(
        kind: RelationKind,
        target: &'static str,
        name: &str,
        mut details: RelationDetails,
    ) -> Result<Self, String> {
        let name = match target {
            "guid" => normalize_guid(name)?,
            "mapid" => {
                crate::map_identity::normalize(name).ok_or(crate::map_identity::INVALID_MAP_ID)?
            }
            _ => name.trim().to_owned(),
        };
        if target == "filename" {
            if kind == RelationKind::Compatible {
                return Err("filename 只支持 requires / conflicts".into());
            }
            check_relative_path(&name, "filename")?;
            if !is_exact_filename(&name) {
                return Err("filename 必须是单个文件名，不含通配符或非法字符".into());
            }
            details
                .location
                .get_or_insert_with(|| vec![PLUGINS_DIR.into()]);
        }
        validate_details(kind, target, &name, &mut details)?;
        if let Some(locations) = details.location.as_deref().filter(|_| target == "filename") {
            for directory in locations {
                validate_plugin_filepath(&format!("{directory}/{name}"))?;
            }
        }
        Ok(Self {
            kind,
            target,
            name,
            details,
            hash: None,
        })
    }

    fn with_hash(mut self, hash: Option<String>) -> Result<Self, String> {
        if let Some(hash) = hash {
            let hash = hash.trim();
            if self.target != "filename" || !crate::file_relation_hash::valid(hash) {
                return Err("hash 仅用于 filename 关系，必须是 64 位十六进制 SHA-256".into());
            }
            self.hash = Some(hash.to_ascii_lowercase());
        }
        Ok(self)
    }

    /// Returns true if the CLI supersedes the entire environment row.
    pub(super) fn apply_cli_overrides(&mut self, overrides: &Relations) -> bool {
        let named = overrides.get(self.kind);
        if self.target == "guid" {
            if let Some(group) = self.details.group.as_deref() {
                return overrides.rows.iter().any(|row| {
                    row.details.group.as_deref() == Some(group)
                        && row.name.eq_ignore_ascii_case(&self.name)
                });
            }
            return named.iter().any(|(name, value)| {
                !matches!(value, RelationValue::FileConflict { .. })
                    && name.eq_ignore_ascii_case(&self.name)
            });
        }
        if self.target == "mapid" {
            return overrides.rows.iter().any(|row| {
                row.kind == self.kind
                    && row.target == self.target
                    && row.name.eq_ignore_ascii_case(&self.name)
            });
        }
        let filename = plugin_path_key(&self.name);
        let cli_rows = || {
            overrides.rows.iter().filter(|other| {
                other.kind == self.kind
                    && other.target == self.target
                    && plugin_path_key(&other.name) == filename
            })
        };
        let locations = self
            .details
            .location
            .as_mut()
            .expect("filename has locations");
        locations.retain(|directory| {
            let path = plugin_path_key(&format!("{directory}/{}", self.name));
            let directory = plugin_path_key(directory);
            let cli_matches = cli_rows()
                .flat_map(|row| row.details.location.iter().flatten())
                .any(|location| plugin_path_key(location) == directory);
            let exact_path = named.iter().any(|(name, value)| {
                matches!(value, RelationValue::FileConflict { filepath, .. }
                    if plugin_path_key(name) == filename && plugin_path_key(filepath) == path)
            });
            !cli_matches && !exact_path
        });
        locations.is_empty()
    }
}

#[derive(Debug)]
pub(super) struct FileConflict {
    filename: String,
    filepath: String,
    hash: Option<String>,
}

impl Relations {
    pub(super) fn insert_cli(
        &mut self,
        kind: RelationKind,
        target: &str,
        name: &str,
        mut details: RelationDetails,
        hash: Option<String>,
    ) -> Result<(), String> {
        if !details.version.is_empty() {
            details.version = canonical_spec(&details.version)?;
        }
        let target = match target {
            "guid" if details.group.is_none() => {
                return self.insert(kind, name, RelationValue::Detailed(details));
            }
            "guid" => "guid",
            "mapid" => "mapid",
            "filename" => "filename",
            _ => return Err("关系目标必须是 --guid、--mapid 或 --filename".into()),
        };
        self.rows
            .push(RelationRow::new(kind, target, name, details)?.with_hash(hash)?);
        Ok(())
    }

    pub(super) fn validate_groups(&self, scope: &str) -> Result<(), String> {
        crate::relation_groups::validate(self.rows.iter().filter_map(|row| {
            Some(crate::relation_groups::GroupMember {
                group: row.details.group.as_deref()?,
                guid: &row.name,
                optional: row.details.optional,
                install_by_default: row.details.install_by_default.unwrap_or_default(),
            })
        }))
        .map_err(|error| format!("{scope}: {error}"))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.file_conflicts.is_empty()
            && RelationKind::ALL
                .iter()
                .all(|kind| self.get(*kind).is_empty())
    }

    pub(super) fn read_note_field(
        &mut self,
        key: &str,
        value: &toml::Value,
    ) -> Result<bool, String> {
        match key {
            "relations" => {
                let rows = serde_json::to_value(value).map_err(|error| error.to_string())?;
                self.rows = parse_rows("oc2-map", rows)?;
            }
            "file_conflicts" => {
                let files = serde_json::to_value(value).map_err(|error| error.to_string())?;
                self.file_conflicts = parse_file_conflicts("oc2-map", files)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn render(&self, block: &mut String, scope: &str) {
        let mut rows = Vec::new();
        let mut files = Vec::new();
        for kind in RelationKind::ALL {
            for (name, value) in self.get(kind) {
                let range;
                let details = match value {
                    RelationValue::Range(version) => {
                        range = RelationDetails {
                            version: version.clone(),
                            ..Default::default()
                        };
                        &range
                    }
                    RelationValue::Detailed(details) => details,
                    RelationValue::FileConflict { filepath, hash } => {
                        if let Some(row) = exact_filename_conflict(filepath, hash.as_deref()) {
                            rows.push(row);
                        } else {
                            files.push(render_file_conflict(name, filepath, hash.as_deref()));
                        }
                        continue;
                    }
                };
                rows.push(render_row(kind, "guid", name, details, None));
            }
        }
        rows.extend(self.rows.iter().map(|row| {
            render_row(
                row.kind,
                row.target,
                &row.name,
                &row.details,
                row.hash.as_deref(),
            )
        }));
        for file in &self.file_conflicts {
            if let Some(row) = exact_filename_conflict(&file.filepath, file.hash.as_deref()) {
                rows.push(row);
            } else {
                files.push(render_file_conflict(
                    &file.filename,
                    &file.filepath,
                    file.hash.as_deref(),
                ));
            }
        }
        crate::relation_tables::write_rows(block, scope, "rules", rows);
        crate::relation_tables::write_rows(block, scope, "file_conflicts", files);
    }
}

fn render_file_conflict(filename: &str, filepath: &str, hash: Option<&str>) -> String {
    let mut row = format!(
        "filename = {}\nfilepath = {}",
        toml_string(filename),
        toml_string(filepath)
    );
    if let Some(hash) = hash {
        row.push_str(&format!("\nhash = {}", toml_string(hash)));
    }
    row
}

fn exact_filename_conflict(filepath: &str, hash: Option<&str>) -> Option<String> {
    // A hash can find a moved file; a directory-scoped row cannot.
    let (directory, filename) = filepath.rsplit_once('/').expect("validated plugin path");
    (hash.is_none() && is_exact_filename(filename)).then(|| {
        render_row(
            RelationKind::Conflicts,
            "filename",
            filename,
            &RelationDetails {
                location: Some(vec![directory.into()]),
                ..Default::default()
            },
            None,
        )
    })
}

fn is_exact_filename(name: &str) -> bool {
    !name.contains(['/', '<', '>', '"', '|', '?', '*'])
}

fn render_row(
    kind: RelationKind,
    target: &str,
    name: &str,
    details: &RelationDetails,
    hash: Option<&str>,
) -> String {
    let mut fields = vec![
        format!("kind = {}", toml_string(kind.key())),
        format!("{target} = {}", toml_string(name)),
    ];
    fields.extend(render_relation_details(details));
    if let Some(hash) = hash {
        fields.push(format!("hash = {}", toml_string(hash)));
    }
    fields.join("\n")
}

pub(super) fn parse_file_conflicts(
    source: &str,
    value: Value,
) -> Result<Vec<FileConflict>, String> {
    let Value::Array(rows) = value else {
        return Err(format!("{source} 的 file_conflicts 必须是数组"));
    };
    rows.into_iter()
        .map(|row| {
            let Value::Object(mut fields) = row else {
                return Err(format!("{source} 的 file_conflicts 每一项都必须是对象"));
            };
            let filename = fields
                .remove("filename")
                .ok_or_else(|| format!("{source} 的 file_conflicts 缺少 filename"))?;
            let filename = json_text(&filename, source, "file_conflicts", "filename")?;
            let value = relation_from_json(source, &filename, &Value::Object(fields))?;
            let RelationValue::FileConflict { filepath, hash } = value else {
                return Err(format!("{source} 的 file_conflicts 缺少 filepath"));
            };
            let (filepath, hash) = validate_file_conflict(&filename, &filepath, hash.as_deref())?;
            Ok(FileConflict {
                filename,
                filepath,
                hash,
            })
        })
        .collect()
}

pub(super) fn parse_rows(source: &str, value: Value) -> Result<Vec<RelationRow>, String> {
    let Value::Array(rows) = value else {
        return Err(format!("{source} 的 relations 必须是数组"));
    };
    // A single GUID can have separate stable/beta or directory-specific rules.
    rows.into_iter().map(|row| parse_row(source, row)).collect()
}

fn parse_row(source: &str, row: Value) -> Result<RelationRow, String> {
    let Value::Object(mut fields) = row else {
        return Err(format!("{source} 的 relations 每一项都必须是对象"));
    };
    let kind = fields
        .remove("kind")
        .and_then(|value| kind_from_key(value.as_str()?))
        .ok_or_else(|| format!("{source} 的 relations 缺少有效的 kind"))?;
    let targets = ["guid", "mapid", "filename"];
    let mut present = targets
        .into_iter()
        .filter_map(|key| fields.remove(key).map(|value| (key, value)));
    let (target, value) = present
        .next()
        .filter(|_| present.next().is_none())
        .ok_or_else(|| format!("{source} 必须且只能指定 guid、mapid 或 filename 之一"))?;
    let name = json_text(&value, source, "relations", target)?;
    if target == "filename"
        && ["version", "min_version", "max_version", "prerelease"]
            .iter()
            .any(|key| fields.contains_key(*key))
    {
        return Err(format!("{source} 的 filename 不能带版本或预发布条件"));
    }
    let hash = fields
        .remove("hash")
        .map(|value| json_text(&value, source, &name, "hash"))
        .transpose()?;
    let group = fields
        .remove("group")
        .map(|value| match value {
            Value::String(group) => Ok(group),
            _ => Err(format!("{source} 里 {name} 的 group 必须是字符串")),
        })
        .transpose()?;
    let install_by_default = fields
        .remove("install_by_default")
        .map(|value| super::json_bool(&value, source, &name, "install_by_default"))
        .transpose()?;
    let value = relation_from_json(source, &name, &Value::Object(fields))?;
    let RelationValue::Detailed(mut details) = value else {
        return Err(format!(
            "{source} 带 filepath 的文件冲突须写在与 rules 同层的 file_conflicts 数组表中"
        ));
    };
    details.group = group;
    details.install_by_default = install_by_default;
    RelationRow::new(kind, target, &name, details)
        .and_then(|row| row.with_hash(hash))
        .map_err(|error| format!("{source}: {error}"))
}

pub(super) fn validate_details(
    kind: RelationKind,
    target: &str,
    name: &str,
    details: &mut RelationDetails,
) -> Result<(), String> {
    if let Some(group) = details.group.as_mut() {
        if kind != RelationKind::Requires || target != "guid" {
            return Err("group 仅用于 requires + guid 关系".into());
        }
        if !crate::relation_groups::valid_group_name(group) {
            return Err("group 不能为空或含有控制字符".into());
        }
        if name.len() > 256 || name.chars().any(char::is_control) {
            return Err("依赖组的 guid 最多 256 字节，不能含有控制字符".into());
        }
        *group = group.trim().to_owned();
    } else if details.install_by_default.is_some() {
        return Err("install_by_default 必须与 group 一起声明".into());
    }
    if details.optional && !kind.allows_optional() {
        return Err(format!(
            "{} 里的 {name} 标了 optional：只有 requires 可以可选",
            kind.key()
        ));
    }
    if let Some(locations) = details.location.as_mut() {
        if !matches!(
            (kind, target),
            (RelationKind::Conflicts, "guid" | "mapid")
                | (RelationKind::Requires | RelationKind::Conflicts, "filename")
        ) {
            return Err(format!(
                "{} 里的 {name} 不能使用 location；仅 conflicts 的 GUID / mapid 与 requires / conflicts 的 filename 关系支持目录范围",
                kind.key()
            ));
        }
        if locations.is_empty() {
            return Err("relations.location 不能为空数组".into());
        }
        for path in locations {
            *path = validate_relative_path(path, "relations.location")?;
        }
    }
    Ok(())
}

pub(super) fn parse_version_groups(
    value: toml::Value,
) -> Result<Vec<VersionedMapRelations>, String> {
    let toml::Value::Array(groups) = value else {
        return Err("relations.by_version 必须是表数组".into());
    };
    let mut parsed = Vec::with_capacity(groups.len());
    for group in groups {
        let toml::Value::Table(mut fields) = group else {
            return Err("relations.by_version 的每一项必须是表".into());
        };
        let version = fields
            .remove("version")
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or("relations.by_version 缺少 version")?;
        let mut entry = VersionedMapRelations::new(&version, &parsed)?;
        for (key, value) in fields {
            if !entry.relations.read_note_field(&key, &value)? {
                return Err(format!("relations.by_version 出现未知字段：{key}"));
            }
        }
        entry.require_rules()?;
        entry.validate_groups()?;
        parsed.push(entry);
    }
    Ok(parsed)
}

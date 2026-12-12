use super::{
    LevelSetMetadata, PLUGINS_DIR, RelationDetails, RelationKind, RelationValue, Relations,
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
            "map_id" => crate::map_identity::normalize(name)
                .ok_or("map_id 必须是 作者|英文集名|中文集名（字段内的 % 与 | 须转义）")?,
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
        let legacy = overrides.get(self.kind);
        if self.target == "guid" {
            return legacy.iter().any(|(name, value)| {
                !matches!(value, RelationValue::FileConflict { .. })
                    && name.eq_ignore_ascii_case(&self.name)
            });
        }
        if self.target == "map_id" {
            return overrides.rows.iter().any(|row| {
                row.kind == self.kind && row.target == self.target && row.name == self.name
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
            let exact_path = legacy.iter().any(|(name, value)| {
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
        values: Vec<String>,
        hash: Option<String>,
    ) -> Result<(), String> {
        if let Some(filename) = target.strip_prefix("filename:") {
            let details = RelationDetails {
                location: (!values.is_empty()).then_some(values),
                ..Default::default()
            };
            self.rows
                .push(RelationRow::new(kind, "filename", filename, details)?.with_hash(hash)?);
            return Ok(());
        }

        if hash.is_some() {
            return Err("--hash 仅用于 filename 关系".into());
        }
        let mut values = values.into_iter();
        let spec = values.next().unwrap_or_default();
        let is_map = target.contains('|');
        if kind == RelationKind::Conflicts && !is_map && spec.contains(['/', '\\']) {
            let hash = values.next();
            if values.next().is_some() {
                return Err("文件路径后只接受一个 SHA-256".into());
            }
            return self.insert(
                kind,
                target,
                RelationValue::FileConflict {
                    filepath: spec,
                    hash,
                },
            );
        }

        let version = if spec.is_empty() {
            spec
        } else {
            canonical_spec(&spec)?
        };
        let locations: Vec<_> = values.collect();
        if !is_map && locations.is_empty() {
            return self.insert(kind, target, RelationValue::Range(version));
        }
        let details = RelationDetails {
            version,
            location: (!locations.is_empty()).then_some(locations),
            ..Default::default()
        };
        if is_map {
            self.rows
                .push(RelationRow::new(kind, "map_id", target, details)?);
            return Ok(());
        }
        self.insert(kind, target, RelationValue::Detailed(details))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && self.file_conflicts.is_empty()
            && RelationKind::ALL
                .iter()
                .all(|kind| self.get(*kind).is_empty())
    }

    pub(super) fn render(&self) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        let mut legacy_files = Vec::new();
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
                            legacy_files.push(format!(
                                "{} = {{ {} }}",
                                toml_string(name),
                                file_conflict_fields(filepath, hash.as_deref())
                            ));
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
        let mut files = Vec::new();
        for file in &self.file_conflicts {
            if let Some(row) = exact_filename_conflict(&file.filepath, file.hash.as_deref()) {
                rows.push(row);
            } else {
                files.push(format!(
                    "{{ filename = {}, {} }}",
                    toml_string(&file.filename),
                    file_conflict_fields(&file.filepath, file.hash.as_deref())
                ));
            }
        }
        let mut result = Vec::new();
        if !rows.is_empty() {
            result.push(("relations".into(), format!("[{}]", rows.join(", "))));
        }
        if !legacy_files.is_empty() {
            result.push((
                "conflicts".into(),
                format!("{{ {} }}", legacy_files.join(", ")),
            ));
        }
        if !files.is_empty() {
            result.push(("file_conflicts".into(), format!("[{}]", files.join(", "))));
        }
        result
    }
}

fn file_conflict_fields(filepath: &str, hash: Option<&str>) -> String {
    let mut fields = format!("filepath = {}", toml_string(filepath));
    if let Some(hash) = hash {
        fields.push_str(&format!(", hash = {}", toml_string(hash)));
    }
    fields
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
    format!("{{ {} }}", fields.join(", "))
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
    let targets = ["guid", "map_id", "mapid", "filename"];
    let mut present = targets
        .into_iter()
        .filter_map(|key| fields.remove(key).map(|value| (key, value)));
    let (target, value) = present
        .next()
        .filter(|_| present.next().is_none())
        .ok_or_else(|| format!("{source} 必须且只能指定 guid、map_id 或 filename 之一"))?;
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
    let value = relation_from_json(source, &name, &Value::Object(fields))?;
    let RelationValue::Detailed(details) = value else {
        return Err(format!(
            "{source} 带 filepath/hash 的旧文件冲突须写在 conflicts 表中"
        ));
    };
    let target = if target == "mapid" { "map_id" } else { target };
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
    if details.optional && !kind.allows_optional() {
        return Err(format!(
            "{} 里的 {name} 标了 optional：只有 requires 可以可选",
            kind.key()
        ));
    }
    if let Some(locations) = details.location.as_mut() {
        if !matches!(
            (kind, target),
            (RelationKind::Conflicts, "guid" | "map_id")
                | (RelationKind::Requires | RelationKind::Conflicts, "filename")
        ) {
            return Err(format!(
                "{} 里的 {name} 不能使用 location；仅 conflicts 的 GUID / map_id 与 requires / conflicts 的 filename 关系支持目录范围",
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

pub(super) fn map_id(metadata: &LevelSetMetadata) -> Option<String> {
    crate::map_identity::encode(
        &metadata.name,
        metadata.name_zh.as_deref(),
        &metadata.author,
    )
}

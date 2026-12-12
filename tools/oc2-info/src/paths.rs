//! Path facts from the supplied file; never infer a hardcoded path from a CAB match.
use serde::Serialize;

use unityfs::{Reader, SerializedFile, UnityValue as V};

#[derive(Serialize)]
struct StringPath {
    document: String,
    object_id: i64,
    field: String,
    value: String,
}
#[derive(Serialize)]
struct External {
    document: String,
    file_id: usize,
    path: String,
}

fn walk(value: &V, field: &str, document: &str, object_id: i64, out: &mut Vec<StringPath>) {
    match value {
        V::String(text) if text.contains('/') || text.contains('\\') => out.push(StringPath {
            document: document.into(),
            object_id,
            field: field.into(),
            value: text.clone(),
        }),
        V::Map(map) => {
            for (key, value) in map {
                walk(value, &format!("{field}.{key}"), document, object_id, out);
            }
        }
        V::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                walk(
                    value,
                    &format!("{field}[{index}]"),
                    document,
                    object_id,
                    out,
                );
            }
        }
        _ => {}
    }
}

#[derive(Serialize)]
pub(super) struct ResourcePaths {
    pub bundle_path: Option<String>,
    pub folder_name: Option<String>,
    pub file_name: Option<String>,
    string_paths: Vec<StringPath>,
    external_references: Vec<External>,
}

pub(super) fn inspect(documents: &[(String, SerializedFile)]) -> Result<ResourcePaths, String> {
    let mut bundle_names = std::collections::BTreeSet::new();
    let mut strings = vec![];
    let mut externals = vec![];
    for (document, file) in documents {
        for (index, external) in file.externals.iter().enumerate() {
            externals.push(External {
                document: document.clone(),
                file_id: index + 1,
                path: external.path_name.clone(),
            });
        }
        let mut reader = Reader::new(file.data.to_vec(), file.unity_version.clone());
        reader.endian = file.endian;
        // Text-bearing declarations only; texture payloads must not expand into millions of values.
        for object in &file.objects {
            if object.byte_size > 1024 * 1024 || !matches!(object.class_id, 114 | 142) {
                continue;
            }
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                object.read_typetree(&mut reader, &[])
            }))
            .map_err(|_| "Object type tree panicked".to_string())?
            .map_err(|e| e.to_string())?;
            if object.class_id == 142 {
                if let V::Map(map) = &value {
                    if let Some(V::String(name)) = map.get("m_AssetBundleName") {
                        if !name.is_empty() {
                            bundle_names.insert(name.clone());
                        }
                    }
                }
            }
            walk(&value, "$", document, object.path_id, &mut strings);
        }
    }
    if bundle_names.len() > 1 {
        return Err("Multiple declared AssetBundle names".into());
    }
    let bundle_path = bundle_names.into_iter().next();
    let normalized = bundle_path.as_deref().map(|p| p.replace('\\', "/"));
    let folder_name = normalized
        .as_deref()
        .and_then(|p| p.rsplit_once('/').map(|(folder, _)| folder.to_owned()));
    let file_name = normalized
        .as_deref()
        .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned());
    Ok(ResourcePaths {
        bundle_path,
        folder_name,
        file_name,
        string_paths: strings,
        external_references: externals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_walk_keeps_field_and_raw_value() {
        let value = V::Map(std::collections::BTreeMap::from([
            (
                "directory".into(),
                V::String("levels/pear_music/info_my".into()),
            ),
            ("name".into(), V::String("Pear".into())),
        ]));
        let mut paths = vec![];
        walk(&value, "$", "CAB-test", 42, &mut paths);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].field, "$.directory");
        assert_eq!(paths[0].value, "levels/pear_music/info_my");
        assert_eq!(paths[0].object_id, 42);
    }
}

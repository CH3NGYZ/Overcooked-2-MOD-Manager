//! 只读预览的目录校验、缓存与重活入口。
use super::LevelSetRoots;
use super::{info_cache::content_sha256, locate_level_set_directory, scan::locate_info_file};
use crate::file_metadata::Stamp;
use crate::level_sets::preview_reader::{Context, HordePlayer, Level, Picture, Recipe};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
struct Entry {
    key: String,
    context: Context,
}
fn cache() -> &'static Mutex<Option<Entry>> {
    static C: OnceLock<Mutex<Option<Entry>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}
#[derive(serde::Serialize)]
pub(crate) struct Detail {
    pub picture: Option<Picture>,
    pub recipes: Option<Vec<Recipe>>,
    pub horde: Option<Vec<HordePlayer>>,
}
/// Native identity and change time cover CAB and streamed texture updates, including
/// same-length rewrites that preserve last-write time.
fn fingerprint(roots: &LevelSetRoots, local: &Path, info: &Path) -> Option<String> {
    let root = roots.game_root();
    use super::preview_reader::sources::{common_sources, game_sources, sibling_info_sources};
    let paths: BTreeSet<_> = std::iter::once(info.to_path_buf())
        .chain(common_sources(root, local))
        .chain(game_sources(root))
        .chain(sibling_info_sources(roots))
        .collect();
    let mut keys = vec![format!(
        "preview-v14|{root:?}|{:?}|{local:?}|{info:?}",
        roots.package_root()
    )];
    for path in paths {
        let stamp = Stamp::for_file(&path)?;
        keys.push(format!("{path:?}|{stamp:?}"));
    }
    Some(content_sha256(keys.join("\n").as_bytes()))
}
fn with_context<T>(
    roots: &LevelSetRoots,
    dir: &str,
    enabled: bool,
    f: impl FnOnce(&mut Context, Option<&str>) -> Result<T, String>,
) -> Result<T, String> {
    let local = locate_level_set_directory(roots, dir, enabled)?;
    let info = locate_info_file(&local).ok_or("assetBundle.missingLevelSetInfo")?;
    let canonical = info
        .canonicalize()
        .map_err(|_| "assetBundle.previewUnavailable")?;
    if !canonical.starts_with(
        local
            .canonicalize()
            .map_err(|_| "assetBundle.previewUnavailable")?,
    ) {
        return Err("archive.pathEscape".into());
    }
    let Some(key) = fingerprint(roots, &local, &canonical) else {
        return f(&mut Context::load_file(&canonical, &local, roots)?, None);
    };
    let mut cache = cache().lock().map_err(|_| "lock.poisoned")?;
    if cache.as_ref().is_none_or(|e| e.key != key) {
        *cache = Some(Entry {
            key: key.clone(),
            context: Context::load_file(&canonical, &local, roots)?,
        });
    }
    f(&mut cache.as_mut().unwrap().context, Some(&key))
}
pub(crate) fn catalog(
    roots: &LevelSetRoots,
    dir: &str,
    enabled: bool,
) -> Result<Vec<Level>, String> {
    with_context(roots, dir, enabled, |c, _| {
        c.refresh_files();
        Ok(c.levels.clone())
    })
}
fn disk_dir() -> Option<PathBuf> {
    crate::user_paths::root()
        .ok()
        .map(|p| p.join("cache/level-preview-v4"))
}
fn read_disk_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Option<T> {
    let meta = path.metadata().ok()?;
    if meta.len() > limit {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
fn write_disk_json<T: serde::Serialize>(path: &Path, value: &T, limit: usize) {
    let Ok(bytes) = serde_json::to_vec(value) else {
        return;
    };
    if bytes.len() > limit || std::fs::create_dir_all(path.parent().unwrap()).is_err() {
        return;
    }
    let temp = path.with_extension("tmp");
    if std::fs::write(&temp, bytes).is_ok() {
        let _ = std::fs::rename(&temp, path);
    }
    let _ = std::fs::remove_file(temp);
}
pub(crate) fn detail(
    roots: &LevelSetRoots,
    dir: &str,
    enabled: bool,
    index: usize,
    part: &str,
) -> Result<Detail, String> {
    if !matches!(part, "picture" | "recipes" | "horde") {
        return Err("assetBundle.previewUnavailable".into());
    }
    with_context(roots, dir, enabled, |c, key| {
        if index >= c.levels.len() {
            return Err("assetBundle.previewUnavailable".into());
        }
        if part != "picture" {
            let cache_part = if part == "recipes" {
                "recipes"
            } else {
                "horde"
            };
            let path = key.and_then(|key| {
                disk_dir().map(|p| p.join(format!("{key}-{index}-{cache_part}.json")))
            });
            if let Some(path) = &path {
                if part == "recipes" {
                    if let Some(recipes) = read_disk_json(path, 32 * 1024 * 1024) {
                        return Ok(Detail {
                            picture: None,
                            recipes: Some(recipes),
                            horde: None,
                        });
                    }
                } else if let Some(horde) = read_disk_json(path, 32 * 1024 * 1024) {
                    return Ok(Detail {
                        picture: None,
                        recipes: None,
                        horde: Some(horde),
                    });
                }
            }
            let (recipes, horde) = if part == "recipes" {
                (Some(c.recipes(index)?), None)
            } else {
                (None, c.horde(index)?)
            };
            if let Some(path) = path {
                if part == "recipes" {
                    write_disk_json(&path, recipes.as_ref().unwrap(), 32 * 1024 * 1024);
                } else if let Some(horde) = &horde {
                    write_disk_json(&path, horde, 32 * 1024 * 1024);
                }
            }
            return Ok(Detail {
                picture: None,
                recipes,
                horde,
            });
        }
        let path = key.and_then(|key| disk_dir().map(|p| p.join(format!("{key}-{index}.json"))));
        if let Some(path) = &path {
            if let Some(picture) = read_disk_json(path, 12 * 1024 * 1024) {
                return Ok(Detail {
                    picture: Some(picture),
                    recipes: None,
                    horde: None,
                });
            }
        }
        let picture = c.picture(index)?;
        if picture.state != "error" {
            if let Some(path) = path {
                write_disk_json(&path, &picture, 12 * 1024 * 1024);
            }
        }
        Ok(Detail {
            picture: Some(picture),
            recipes: None,
            horde: None,
        })
    })
}
pub(crate) fn clear() -> Result<usize, String> {
    *cache().lock().unwrap_or_else(|p| p.into_inner()) = None;
    super::preview_reader::clear_shared_textures();
    let mut count = 0;
    if let Some(dir) = disk_dir() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if matches!(
                    path.extension().and_then(|x| x.to_str()),
                    Some("json" | "tmp")
                ) && path.is_file()
                {
                    std::fs::remove_file(path).map_err(|_| "assetBundle.previewUnavailable")?;
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detail_cache_files_include_the_horde_part() {
        let key = "preview-key";
        let index = 4;
        assert_ne!(
            format!("{key}-{index}-recipes.json"),
            format!("{key}-{index}-horde.json")
        );
    }

    #[test]
    fn preview_revision_changes_when_stream_sources_are_rewritten() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let local = root.join("BepInEx/plugins/OC2DIYLevel/levels/map");
        let resources = root.join("Overcooked2_Data/StreamingAssets/Windows");
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&resources).unwrap();
        let info = local.join("info");
        let bundle = resources.join("bundle18");
        fs::write(&info, b"info").unwrap();
        fs::write(&bundle, b"old").unwrap();

        let roots = crate::level_sets::paths::test_roots(&root);
        let original = fingerprint(&roots, &local, &info).unwrap();
        assert_eq!(fingerprint(&roots, &local, &info).unwrap(), original);

        let modified = bundle.metadata().unwrap().modified().unwrap();
        fs::write(&bundle, b"new").unwrap();
        fs::File::options()
            .write(true)
            .open(&bundle)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(bundle.metadata().unwrap().modified().unwrap(), modified);
        assert_ne!(fingerprint(&roots, &local, &info).unwrap(), original);
    }
}

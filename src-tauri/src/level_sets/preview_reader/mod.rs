//! 按引用读取关卡声明；图片/配方与普通扫描分离。
use crate::{
    asset_bundle::{
        MAX_METADATA_OBJECT_BYTES, int_of, is_external_resource_node as is_resource_node,
        is_level_metadata_object, string_of, try_read_serialized,
    },
    file_metadata::NativeStamp,
};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use unityfs::{Reader, SerializedFile, UnityValue as V};
mod external;
mod horde;
#[cfg(test)]
mod large_fixture_tests;
mod menu;
mod recipes;
pub(crate) mod sources;
mod texture;
pub(super) use texture::clear_shared_textures;

type Map = BTreeMap<String, V>;
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Level {
    pub name: String,
    pub name_zh: String,
    pub scene_name: String,
    pub min_order_count: i32,
    pub max_order_count: i32,
    pub dependencies: Vec<String>,
    pub scene_exists: bool,
    pub recipe_count: usize,
    pub active_recipe_count: usize,
    #[serde(default)]
    pub horde_players: Vec<u8>,
}
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct MenuIcon {
    #[serde(default)]
    pub source: String,
    pub name: String,
    pub data_url: Option<String>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MenuTile {
    pub pictures: Vec<MenuIcon>,
    pub modifiers: Vec<MenuIcon>,
    pub children: Vec<usize>,
    pub large: bool,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Recipe {
    pub name: String,
    pub score: Option<i32>,
    pub active: bool,
    pub resolved: bool,
    pub ingredients: Vec<String>,
    pub icon: Option<String>,
    #[serde(default)]
    pub icon_source: String,
    pub source: String,
    pub error: Option<String>,
    pub tiles: Vec<MenuTile>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HordePlayer {
    pub players: u8,
    pub waves: Vec<HordeWave>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HordeWave {
    pub enemies: Vec<HordeEnemy>,
    pub recipes: Vec<Recipe>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HordeEnemy {
    pub name: String,
    pub count: usize,
    pub spawn_times: Vec<HordeSpawnTime>,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct HordeSpawnTime {
    pub time_seconds: Option<i32>,
    pub count: usize,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Picture {
    pub data_url: Option<String>,
    pub width: u32,
    pub height: u32,
    pub state: String,
}
#[derive(Clone, Copy, Debug)]
struct Ref {
    file: usize,
    id: i64,
}
struct Document {
    backing: Option<(PathBuf, String)>,
    name: String,
    source: String,
    file: SerializedFile,
}
pub struct Context {
    documents: Vec<Document>,
    raw: HashMap<String, Vec<u8>>,
    streams: HashMap<String, Vec<(PathBuf, String)>>,
    source_stamps: HashMap<PathBuf, NativeStamp>,
    blocks: crate::asset_bundle::BundleBlockCache,
    objects: HashMap<(usize, i64), Map>,
    images: HashMap<(usize, i64, u32), (String, u32, u32)>,
    textures: HashMap<(usize, i64), std::sync::Arc<image::RgbaImage>>,
    recipe_cache: HashMap<(usize, i64, bool), Recipe>,
    menu_budget: usize,
    recipe_budget: usize,
    assets: HashMap<String, (Ref, V)>,
    indexed_docs: std::collections::HashSet<usize>,
    loaded: std::collections::HashSet<PathBuf>,
    failed: std::collections::HashSet<PathBuf>,
    external_index: Option<HashMap<String, PathBuf>>,
    pub levels: Vec<Level>,
    level_refs: Vec<Ref>,
    local_root: PathBuf,
    info_path: Option<PathBuf>,
    game_root: PathBuf,
    roots: crate::level_sets::LevelSetRoots,
}
fn failure() -> String {
    "assetBundle.previewUnavailable".into()
}
fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn array<'a>(map: &'a Map, key: &str) -> &'a [V] {
    match map.get(key) {
        Some(V::Array(a)) => a,
        _ => &[],
    }
}
fn reference(value: &V, file: usize, docs: &[Document]) -> Option<Ref> {
    let V::PPtr { file_id, path_id } = value else {
        return None;
    };
    if *path_id == 0 {
        return None;
    }
    let target = if *file_id == 0 {
        file
    } else {
        let external = docs
            .get(file)?
            .file
            .externals
            .get((*file_id as usize).checked_sub(1)?)?;
        let name = basename(&external.path_name);
        docs.iter()
            .position(|d| d.name.eq_ignore_ascii_case(name))?
    };
    Some(Ref {
        file: target,
        id: *path_id,
    })
}
impl Context {
    #[cfg(test)]
    pub fn load(
        bytes: &[u8],
        local_root: &Path,
        roots: &crate::level_sets::LevelSetRoots,
    ) -> Result<Self, String> {
        let mut context = Self::new(local_root, roots);
        let entries = crate::asset_bundle::read_bundle_entries(bytes).map_err(|e| e.to_string())?;
        context.add_entries(entries)?;
        context.read_levels()?;
        Ok(context)
    }

    pub fn load_file(
        path: &Path,
        local_root: &Path,
        roots: &crate::level_sets::LevelSetRoots,
    ) -> Result<Self, String> {
        let mut context = Self::new(local_root, roots);
        context.info_path = Some(path.to_path_buf());
        // A large CAB only needs its object table to open a range-backed preview.
        // Keep the whole-node path for older layouts that fail the prefix reader.
        if context.load_external(path, "info").is_err() {
            let names = crate::asset_bundle::bundle_file_names(path).map_err(|_| failure())?;
            let entries =
                crate::asset_bundle::read_bundle_metadata_file(path).map_err(|e| e.to_string())?;
            context.add_entries(entries)?;
            for node in names {
                let name = basename(&node);
                if is_resource_node(name) {
                    context.add_stream(name.to_string(), path, node);
                }
            }
        }
        context.loaded.insert(path.to_path_buf());
        context.read_levels()?;
        Ok(context)
    }

    fn new(local_root: &Path, roots: &crate::level_sets::LevelSetRoots) -> Self {
        Self {
            documents: vec![],
            raw: HashMap::new(),
            streams: HashMap::new(),
            source_stamps: HashMap::new(),
            blocks: Default::default(),
            objects: HashMap::new(),
            images: HashMap::new(),
            textures: HashMap::new(),
            menu_budget: 0,
            recipe_cache: HashMap::new(),
            recipe_budget: 0,
            assets: HashMap::new(),
            indexed_docs: Default::default(),
            loaded: Default::default(),
            failed: Default::default(),
            external_index: None,
            levels: vec![],
            level_refs: vec![],
            local_root: local_root.into(),
            info_path: None,
            game_root: roots.game_root().into(),
            roots: roots.clone(),
        }
    }

    fn read_levels(&mut self) -> Result<(), String> {
        let candidates: Vec<_> = self
            .documents
            .iter()
            .enumerate()
            .flat_map(|(file, document)| {
                document
                    .file
                    .objects
                    .iter()
                    .filter(|object| document.backing.is_some() && is_level_metadata_object(object))
                    .map(move |object| Ref {
                        file,
                        id: object.path_id,
                    })
            })
            .collect();
        self.prefetch_catalog_objects(candidates);
        let mut set = None;
        // Metadata only: never walk arbitrary scene objects or texture byte arrays here.
        for i in 0..self.documents.len() {
            let ids: Vec<_> = self.documents[i]
                .file
                .objects
                .iter()
                .filter(|o| {
                    o.class_id == 114
                        && o.byte_size <= MAX_METADATA_OBJECT_BYTES
                        && o.serialized_type.as_ref().is_some_and(|ty| {
                            ty.nodes.iter().any(|node| node.m_Name == "levelSetName")
                        })
                })
                .map(|o| o.path_id)
                .collect();
            for id in ids {
                let r = Ref { file: i, id };
                if let Ok(m) = self.object(r) {
                    if m.contains_key("levelSetName") {
                        set = Some((i, m));
                        break;
                    }
                }
            }
            if set.is_some() {
                break;
            }
        }
        let (file, set) = set.ok_or_else(failure)?;
        if array(&set, "levelInfos").len() > 4096 {
            return Err(failure());
        }
        let mut configs = Vec::new();
        for v in array(&set, "levelInfos") {
            let r = reference(v, file, &self.documents).ok_or_else(failure)?;
            if !self.is_catalog_object(r) {
                return Err(failure());
            }
            let m = self.object(r)?;
            let scene = string_of(&m, "sceneName");
            let count = array(&m, "recipes").len();
            if count > 4096 {
                return Err(failure());
            }
            let limit = int_of(&m, "debugRecipeCount");
            let config: [Option<Ref>; 4] = std::array::from_fn(|i| {
                let value = m.get(&format!("config_{}p", i + 1))?;
                self.resolve(r, value)
                    .ok()
                    .filter(|&r| self.is_catalog_object(r))
            });
            configs.push(config);
            self.levels.push(Level {
                name: string_of(&m, "levelName"),
                name_zh: string_of(&m, "levelNameZH"),
                scene_exists: self.safe_file(&self.local_root, &scene).is_some(),
                scene_name: scene,
                min_order_count: int_of(&m, "minOrderCount"),
                max_order_count: int_of(&m, "maxOrderCount"),
                dependencies: array(&m, "dependencies")
                    .iter()
                    .filter_map(|v| {
                        if let V::String(s) = v {
                            Some(s.clone())
                        } else {
                            None
                        }
                    })
                    .collect(),
                recipe_count: count,
                active_recipe_count: if limit == 0 {
                    count
                } else {
                    count.min(limit.max(0) as usize)
                },
                horde_players: Vec::new(),
            });
            self.level_refs.push(r);
        }
        // Catalog availability is needed before the user opens a Horde tab, but
        // independent reads of each config replay the same LZMA prefix.
        self.prefetch_catalog_objects(configs.iter().flatten().flatten().copied());
        for (level, configs) in configs.into_iter().enumerate() {
            for (player, r) in configs.into_iter().enumerate() {
                let Some(r) = r else { continue };
                let map = self.object(r).ok();
                if matches!(map.as_ref().and_then(|map| map.get("hordeLevelConfig")),
                    Some(V::PPtr { path_id, .. }) if *path_id != 0)
                {
                    self.levels[level].horde_players.push(player as u8 + 1);
                }
            }
        }
        Ok(())
    }

    fn is_catalog_object(&self, r: Ref) -> bool {
        let file = &self.documents[r.file].file;
        file.object_map
            .get(&r.id)
            .is_some_and(|&index| file.objects[index].byte_size <= MAX_METADATA_OBJECT_BYTES)
    }

    fn add_entries(&mut self, entries: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        let retained: usize = self
            .documents
            .iter()
            .map(|d| d.file.data.len())
            .sum::<usize>()
            + self.raw.values().map(Vec::len).sum::<usize>();
        if retained.saturating_add(entries.iter().map(|(_, b)| b.len()).sum()) > 512 * 1024 * 1024 {
            return Err(failure());
        }
        for (name, bytes) in entries {
            let basename = basename(&name).to_string();
            if self.raw.contains_key(&basename) || self.documents.iter().any(|d| d.name == basename)
            {
                continue;
            }
            // resource streams aren't SerializedFiles; never feed arbitrary bytes to its panic-prone parser.
            if !is_resource_node(&basename)
                && bytes.len() >= 20
                && matches!(u32::from_be_bytes(bytes[8..12].try_into().unwrap()), 9..=30)
            {
                let mut reader = Reader::new(bytes, unityfs::UnityVersion::default());
                let file = try_read_serialized(&mut reader).ok_or_else(failure)?;
                self.documents.push(Document {
                    backing: None,
                    name: basename,
                    source: "info".into(),
                    file,
                });
            } else {
                self.raw.insert(basename, bytes);
            }
        }
        Ok(())
    }
    fn object(&mut self, r: Ref) -> Result<Map, String> {
        if let Some(m) = self.objects.get(&(r.file, r.id)) {
            return Ok(m.clone());
        }
        let file = &self.documents.get(r.file).ok_or_else(failure)?.file;
        let object = file
            .objects
            .iter()
            .find(|o| o.path_id == r.id)
            .ok_or_else(failure)?;
        let backing = self.documents[r.file]
            .backing
            .as_ref()
            .map(|(path, node)| crate::unity_assets::Source::Bundle(path.clone(), node.clone()));
        let v = crate::unity_assets::object(file, object, backing.as_ref(), &mut self.blocks)?;
        let V::Map(m) = v else {
            return Err(failure());
        };
        // Avoid retaining decoded texture payloads twice.
        if object.class_id != 28 {
            self.objects.insert((r.file, r.id), m.clone());
        }
        Ok(m)
    }
    fn safe_file(&self, root: &Path, relative: &str) -> Option<PathBuf> {
        if relative.is_empty()
            || relative.contains(':')
            || relative.contains('\\')
            || Path::new(relative)
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let base = root.canonicalize().ok()?;
        let p = base.join(relative).canonicalize().ok()?;
        (p.starts_with(base) && p.is_file()).then_some(p)
    }
    fn ensure_external(&mut self, r: Ref, v: &V) {
        let V::PPtr { file_id, .. } = v else {
            return;
        };
        if *file_id <= 0 {
            return;
        }
        let Some(e) = self.documents[r.file]
            .file
            .externals
            .get(*file_id as usize - 1)
        else {
            return;
        };
        let name = basename(&e.path_name);
        if self
            .documents
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(name))
        {
            return;
        }
        // Read only the directory tables first: unrelated commonW* texture bundles
        // must not be decompressed just to discover which CAB owns this pointer.
        if self.external_index.is_none() {
            let mut index = HashMap::new();
            for path in sources::common_sources(&self.game_root, &self.local_root)
                .into_iter()
                .chain(sources::game_sources(&self.game_root))
                .chain(sources::sibling_info_sources(&self.roots))
            {
                if let Ok(names) = crate::asset_bundle::bundle_file_names(&path) {
                    for name in names {
                        index
                            .entry(basename(&name).to_ascii_lowercase())
                            .or_insert_with(|| path.clone());
                    }
                }
            }
            self.external_index = Some(index);
        }
        if let Some(path) = self
            .external_index
            .as_ref()
            .and_then(|index| index.get(&name.to_ascii_lowercase()))
            .cloned()
        {
            let _ = self.load_resource_bundle(&path);
        }
    }
    fn load_resource_bundle(&mut self, path: &Path) -> Result<(), String> {
        if self.loaded.contains(path) {
            return Ok(());
        }
        if self.failed.contains(path) {
            return Err(failure());
        }
        let source = path.file_name().unwrap_or_default().to_string_lossy();
        let result = self.load_external(path, &source);
        if result.is_ok() {
            self.loaded.insert(path.into());
        } else {
            self.failed.insert(path.into());
        }
        result
    }

    pub fn refresh_files(&mut self) {
        for i in 0..self.levels.len() {
            self.levels[i].scene_exists = self
                .safe_file(&self.local_root, &self.levels[i].scene_name)
                .is_some();
        }
    }

    fn resolve(&mut self, r: Ref, v: &V) -> Result<Ref, String> {
        self.ensure_external(r, v);
        reference(v, r.file, &self.documents).ok_or_else(failure)
    }
    pub fn picture(&mut self, index: usize) -> Result<Picture, String> {
        let r = *self.level_refs.get(index).ok_or_else(failure)?;
        let m = self.object(r)?;
        let Some(v) = m.get("screenshot") else {
            return Ok(Picture::missing());
        };
        if matches!(v, V::PPtr { path_id: 0, .. }) {
            return Ok(Picture::missing());
        }
        let image = self.resolve(r, v).and_then(|r| self.image(r, 1280));
        Ok(match image {
            Ok((data_url, width, height)) => Picture {
                data_url: Some(data_url),
                width,
                height,
                state: "ready".into(),
            },
            Err(_) => Picture {
                data_url: None,
                width: 0,
                height: 0,
                state: "error".into(),
            },
        })
    }
    pub fn recipes(&mut self, index: usize) -> Result<Vec<Recipe>, String> {
        self.recipe_budget = 4096;
        self.menu_budget = 512;
        let r = *self.level_refs.get(index).ok_or_else(failure)?;
        let m = self.object(r)?;
        let active = self.levels[index].active_recipe_count;
        let mut icon_bytes = 0usize;
        Ok(array(&m, "recipes")
            .iter()
            .enumerate()
            .map(|(i, v)| {
                self.menu_budget = 512;
                let result = self.resolve(r, v).and_then(|r| self.recipe(r, 0));
                match result {
                    Ok(mut recipe) => {
                        recipe.active = i < active;
                        icon_bytes += recipe.icon.as_ref().map_or(0, String::len);
                        if icon_bytes > 32 * 1024 * 1024 {
                            recipe.icon = None;
                            for tile in &mut recipe.tiles {
                                for icon in tile.pictures.iter_mut().chain(&mut tile.modifiers) {
                                    icon.data_url = None;
                                }
                            }
                        }
                        for tile in &mut recipe.tiles {
                            for icon in tile.pictures.iter_mut().chain(&mut tile.modifiers) {
                                icon_bytes += icon.data_url.as_ref().map_or(0, String::len);
                                if icon_bytes > 32 * 1024 * 1024 {
                                    icon.data_url = None;
                                    continue;
                                }
                            }
                        }
                        recipe
                    }
                    Err(_) => Recipe {
                        name: String::new(),
                        score: None,
                        active: i < active,
                        resolved: false,
                        ingredients: vec![],
                        icon: None,
                        icon_source: String::new(),
                        source: String::new(),
                        error: Some(failure()),
                        tiles: vec![],
                    },
                }
            })
            .collect())
    }
}
impl Picture {
    fn missing() -> Self {
        Self {
            data_url: None,
            width: 0,
            height: 0,
            state: "missing".into(),
        }
    }
}

/// Read fixtures for the byte-backed preview regression tests.
#[cfg(test)]
fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| failure())?;
    if file.metadata().map_err(|_| failure())?.len()
        > crate::asset_bundle::MAX_BUNDLE_RANGE_BYTES as u64
    {
        return Err(failure());
    }
    let mut bytes = Vec::new();
    file.take(crate::asset_bundle::MAX_BUNDLE_RANGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure())?;
    if bytes.len() > crate::asset_bundle::MAX_BUNDLE_RANGE_BYTES {
        return Err(failure());
    }
    Ok(bytes)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires local real map and game fixtures"]
    fn real_preview_acceptance() {
        let game = Path::new("E:/SteamLibrary/steamapps/common/Overcooked! 2");
        let report: serde_json::Value = serde_json::from_slice(
            &std::fs::read("../.tmp/map-preview-inspection.json")
                .or_else(|_| std::fs::read(".tmp/map-preview-inspection.json"))
                .expect("inspection fixture required"),
        )
        .unwrap();
        let mut total = 0;
        let mut ready = 0;
        let mut recipes = 0;
        let mut resolved = 0;
        for sample in report.as_array().unwrap() {
            let relative = sample["info"].as_str().unwrap();
            let mut path = PathBuf::from(relative);
            if !path.exists() {
                path = Path::new("..").join(relative);
            }
            let start = std::time::Instant::now();
            let mut c = Context::load_file(
                &path,
                path.parent().unwrap(),
                &crate::level_sets::paths::test_roots(game),
            )
            .unwrap();
            assert_eq!(c.levels.len(), sample["levels"].as_array().unwrap().len());
            for i in 0..c.levels.len() {
                let picture = c.picture(i).unwrap();
                assert_ne!(picture.state, "error", "{} level {}", path.display(), i);
                if picture.state == "ready" {
                    ready += 1;
                    if total == 0 {
                        use base64::Engine;
                        let png = base64::engine::general_purpose::STANDARD
                            .decode(picture.data_url.unwrap().split(',').nth(1).unwrap())
                            .unwrap();
                        let out = if Path::new(".tmp").exists() {
                            ".tmp/preview-rust-first.png"
                        } else {
                            "../.tmp/preview-rust-first.png"
                        };
                        std::fs::write(out, png).unwrap();
                    }
                }
                let entries = c.recipes(i).unwrap();
                recipes += entries.len();
                resolved += entries.iter().filter(|r| r.resolved).count();
                total += 1;
                eprintln!(
                    "{} {} picture={} recipes={}/{}",
                    path.display(),
                    i,
                    picture.state,
                    entries.iter().filter(|r| r.resolved).count(),
                    entries.len()
                );
            }
            eprintln!("sample elapsed {:?}", start.elapsed());
        }
        assert_eq!(total, 17);
        assert_eq!(ready, 13);
        eprintln!("ACCEPTANCE levels={total} pictures={ready} recipes={resolved}/{recipes}");
    }
    pub(super) fn empty_context() -> Context {
        Context::new(
            Path::new(""),
            &crate::level_sets::LevelSetRoots::new(PathBuf::new(), None),
        )
    }
    #[test]
    fn loads_large_info_preview_without_whole_cab_fallback() {
        let Some(path) = std::env::var_os("OC2_LARGE_INFO_FIXTURE") else {
            return;
        };
        let path = PathBuf::from(path);
        let local_root = path.parent().expect("fixture parent");
        let roots = crate::level_sets::LevelSetRoots::new(PathBuf::new(), None);
        let started = std::time::Instant::now();
        let context = Context::load_file(&path, local_root, &roots)
            .expect("load large info through range-backed preview");
        assert!(!context.levels.is_empty());
        assert!(context.raw.is_empty());
        assert!(!context.documents.is_empty());
        assert!(
            context
                .documents
                .iter()
                .all(|document| document.backing.is_some())
        );
        assert!(!context.objects.is_empty());
        eprintln!(
            "Large preview catalog: levels={}, prefix_bytes={}, cached_block_bytes={}, elapsed={:?}",
            context.levels.len(),
            context
                .documents
                .iter()
                .map(|doc| doc.file.data.len())
                .sum::<usize>(),
            context.blocks.stats().0,
            started.elapsed()
        );
    }
    #[test]
    fn rejects_unsafe_paths_and_missing_sources() {
        let c = empty_context();
        for p in [
            "../escape",
            "/absolute",
            "C:/game",
            "archive:/CAB",
            "a\\b",
            "",
        ] {
            assert!(c.safe_file(Path::new("."), p).is_none());
        }
        assert!(
            Context::load(
                b"invalid",
                Path::new("."),
                &crate::level_sets::paths::test_roots(Path::new("."))
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod real_regressions {
    use super::*;
    use crate::asset_bundle::read_bundle_entries;
    fn fixture() -> Vec<u8> {
        read_limited(Path::new("../.tmp/info_rw.bin"))
            .or_else(|_| read_limited(Path::new(".tmp/info_rw.bin")))
            .expect("real RW fixture required")
    }
    fn lz4_bundle(bytes: &[u8]) -> Vec<u8> {
        const BLOCK_SIZE: usize = 128 * 1024;
        let entries = read_bundle_entries(bytes).unwrap();
        let blocks: Vec<_> = entries
            .iter()
            .flat_map(|(_, bytes)| bytes.chunks(BLOCK_SIZE))
            .map(|block| (block.len(), lz4_flex::block::compress(block)))
            .collect();
        let mut table = vec![0u8; 16];
        table.extend((blocks.len() as u32).to_be_bytes());
        for (size, compressed) in &blocks {
            table.extend((*size as u32).to_be_bytes());
            table.extend((compressed.len() as u32).to_be_bytes());
            table.extend(2u16.to_be_bytes());
        }
        table.extend((entries.len() as u32).to_be_bytes());
        let mut offset = 0i64;
        for (name, b) in entries {
            table.extend(offset.to_be_bytes());
            table.extend((b.len() as i64).to_be_bytes());
            table.extend(0u32.to_be_bytes());
            table.extend(name.as_bytes());
            table.push(0);
            offset += b.len() as i64;
        }
        let mut output = b"UnityFS\0".to_vec();
        output.extend(6u32.to_be_bytes());
        output.extend(b"5.x.x\0");
        output.extend(b"5.6.7f1\0");
        let size_offset = output.len();
        output.extend(0u64.to_be_bytes());
        output.extend((table.len() as u32).to_be_bytes());
        output.extend((table.len() as u32).to_be_bytes());
        output.extend(0x40u32.to_be_bytes());
        output.extend(table);
        for (_, compressed) in blocks {
            output.extend(compressed);
        }
        let len = output.len() as u64;
        output[size_offset..size_offset + 8].copy_from_slice(&len.to_be_bytes());
        output
    }
    #[test]
    #[ignore = "real info fixture required"]
    fn lz4_renamed_directory_and_broken_reference_regression() {
        let bytes = fixture();
        let game = Path::new("E:/SteamLibrary/steamapps/common/Overcooked! 2");
        let root = std::env::temp_dir().join(format!(
            "oc2-preview-real-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let before = root.join("before");
        let after = root.join("renamed");
        std::fs::create_dir_all(&before).unwrap();
        std::fs::write(before.join("info"), &bytes).unwrap();
        std::fs::write(before.join("s_rw_1"), b"scene-presence-fixture").unwrap();
        let mut c =
            Context::load(&bytes, &before, &crate::level_sets::paths::test_roots(game)).unwrap();
        assert!(c.levels[0].scene_exists);
        let first = c.picture(0).unwrap();
        assert_eq!(first.state, "ready");
        assert_eq!((first.width, first.height), (524, 308));
        let lz4 = lz4_bundle(&bytes);
        // Seeked file ranges must equal the existing in-memory parser for both codecs.
        for (name, source) in [("lzma", &bytes), ("lz4", &lz4)] {
            let path = before.join(name);
            std::fs::write(&path, source).unwrap();
            let roots = crate::level_sets::paths::test_roots(game);
            let mut file_preview = Context::load_file(&path, &before, &roots).unwrap();
            assert!(file_preview.raw.is_empty());
            assert!(file_preview.levels[0].scene_exists);
            if name == "lz4" {
                assert!(file_preview.documents.iter().all(|d| d.backing.is_some()));
                let unpacked_total: usize = read_bundle_entries(source)
                    .unwrap()
                    .iter()
                    .map(|(_, bytes)| bytes.len())
                    .sum();
                assert!(file_preview.blocks.stats().0 < unpacked_total);
            }
            assert_eq!(file_preview.picture(0).unwrap().data_url, first.data_url);
            let mut cache = crate::asset_bundle::BundleBlockCache::default();
            for (node, data) in read_bundle_entries(source).unwrap() {
                let n = data.len().min(127);
                let offset = data.len().saturating_sub(n) / 2;
                assert_eq!(
                    crate::asset_bundle::read_bundle_file_range(
                        &path,
                        &node,
                        offset,
                        Some(n),
                        None
                    )
                    .unwrap(),
                    data[offset..offset + n]
                );
                for _ in 0..2 {
                    assert_eq!(
                        crate::asset_bundle::read_bundle_file_range(
                            &path,
                            &node,
                            offset,
                            Some(n),
                            Some(&mut cache)
                        )
                        .unwrap(),
                        data[offset..offset + n]
                    );
                }
                assert!(
                    crate::asset_bundle::read_bundle_file_range(
                        &path,
                        &node,
                        data.len(),
                        Some(1),
                        None
                    )
                    .is_err()
                );
            }
        }
        let mut converted =
            Context::load(&lz4, &before, &crate::level_sets::paths::test_roots(game)).unwrap();
        assert_eq!(converted.picture(0).unwrap().data_url, first.data_url);
        assert_eq!(
            crate::asset_bundle::parse_level_set(&lz4).unwrap(),
            crate::asset_bundle::parse_level_set(&bytes).unwrap()
        );
        std::fs::rename(&before, &after).unwrap();
        let mut renamed = Context::load_file(
            &after.join("info"),
            &after,
            &crate::level_sets::paths::test_roots(game),
        )
        .unwrap();
        assert!(renamed.levels[0].scene_exists);
        assert_eq!(renamed.picture(0).unwrap().data_url, first.data_url);
        let r = renamed.level_refs[0];
        let mut map = renamed.object(r).unwrap();
        map.insert(
            "screenshot".into(),
            V::PPtr {
                file_id: 0,
                path_id: i64::MAX,
            },
        );
        map.insert(
            "recipes".into(),
            V::Array(vec![V::PPtr {
                file_id: 0,
                path_id: i64::MAX,
            }]),
        );
        renamed.objects.insert((r.file, r.id), map);
        assert_eq!(renamed.picture(0).unwrap().state, "error");
        let recipes = renamed.recipes(0).unwrap();
        assert_eq!(recipes.len(), 1);
        assert!(!recipes[0].resolved);
        assert!(renamed.picture(usize::MAX).is_err());
        std::fs::remove_file(after.join("s_rw_1")).unwrap();
        renamed.refresh_files();
        assert!(!renamed.levels[0].scene_exists);
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("LZMA/LZ4, rename, missing scene, corrupt pointer and invalid index: passed");
    }
}

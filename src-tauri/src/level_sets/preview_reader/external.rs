//! External bundles retain only their object directory/type metadata. Referenced
//! objects and texture streams are read through the shared bounded block reader.
use super::*;
impl Context {
    pub(super) fn add_stream(&mut self, name: String, path: &Path, node: String) {
        self.streams
            .entry(name)
            .or_default()
            .push((path.to_path_buf(), node));
    }

    pub(super) fn load_external(&mut self, path: &Path, source_name: &str) -> Result<(), String> {
        let stamp = crate::file_metadata::Stamp::for_file(path);
        let names = crate::asset_bundle::bundle_file_names(path).map_err(|_| failure())?;
        let mut documents = vec![];
        let mut streams = vec![];
        let mut retained = self
            .documents
            .iter()
            .map(|d| d.file.data.len())
            .sum::<usize>()
            + self.raw.values().map(Vec::len).sum::<usize>();
        for node in names {
            let name = basename(&node).to_string();
            if is_resource_node(&name) {
                streams.push((name, node));
                continue;
            }
            if self.documents.iter().any(|d| d.name == name) {
                continue;
            }
            let source = crate::unity_assets::Source::Bundle(path.into(), node.clone());
            let file = crate::unity_assets::metadata(&source, &mut self.blocks)?;
            retained += file.data.len();
            if retained > crate::asset_bundle::MAX_MAP_METADATA_INPUT_BYTES {
                return Err(failure());
            }
            documents.push(Document {
                backing: Some((path.into(), node)),
                name,
                source: source_name.into(),
                file,
            });
        }
        self.documents.extend(documents);
        for (name, node) in streams {
            self.add_stream(name, path, node);
        }
        if let Some(stamp) = stamp {
            self.source_stamps.insert(path.to_path_buf(), stamp);
        }
        Ok(())
    }

    /// Read each needed LZMA block once for this group's catalog objects, not per object.
    pub(super) fn prefetch_catalog_objects(&mut self, refs: impl IntoIterator<Item = Ref>) {
        use crate::asset_bundle::{
            MAX_BUNDLE_RANGE_BYTES, MAX_METADATA_OBJECT_BYTES, read_bundle_file_ranges,
            read_serialized_object,
        };
        let mut grouped = BTreeMap::<_, std::collections::BTreeSet<_>>::new();
        for r in refs {
            if !self.objects.contains_key(&(r.file, r.id)) {
                grouped.entry(r.file).or_default().insert(r.id);
            }
        }
        let mut retained = 0;
        for (index, ids) in grouped {
            let document = &self.documents[index];
            let Some((path, node)) = &document.backing else {
                continue;
            };
            let objects: Vec<_> = ids
                .into_iter()
                .filter_map(|id| {
                    let object = &document.file.objects[*document.file.object_map.get(&id)?];
                    (object.byte_size <= MAX_METADATA_OBJECT_BYTES).then_some(object)
                })
                .collect();
            let size: usize = objects.iter().map(|object| object.byte_size).sum();
            if size > MAX_BUNDLE_RANGE_BYTES
                || retained + size > crate::asset_bundle::MAX_MAP_METADATA_INPUT_BYTES
            {
                continue;
            }
            let requests: Vec<_> = objects
                .iter()
                .map(|object| (object.byte_start, Some(object.byte_size)))
                .collect();
            let Ok(bytes) = read_bundle_file_ranges(path, node, &requests, Some(&self.blocks))
            else {
                continue;
            };
            retained += size;
            for (object, bytes) in objects.into_iter().zip(bytes) {
                if let Some(V::Map(map)) = read_serialized_object(&document.file, object, bytes) {
                    self.objects.insert((index, object.path_id), map);
                }
            }
        }
    }
}

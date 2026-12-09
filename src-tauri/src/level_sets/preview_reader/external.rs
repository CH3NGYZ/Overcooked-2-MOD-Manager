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
            documents.push(Document {
                backing: Some((path.into(), node)),
                name,
                source: source_name.into(),
                file,
            });
        }
        let retained: usize = self
            .documents
            .iter()
            .chain(&documents)
            .map(|d| d.file.data.len())
            .sum::<usize>()
            + self.raw.values().map(Vec::len).sum::<usize>();
        if retained > 512 * 1024 * 1024 {
            return Err(failure());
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
}

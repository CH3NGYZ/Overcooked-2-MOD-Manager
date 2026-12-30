use crate::archive::{self, InstallManifest};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub(crate) const OLD_MARKER: &str = "diychef_resources_imported";
const DLL: &str = "BepInEx/plugins/Old/Old.dll";
const MODEL: &str = "BepInEx/plugins/Old/Resources/user-model.obj";

pub(crate) fn edit_journal(root: &Path, id: &str, update: impl FnOnce(&mut Value)) {
    let path = root.join(id).join("record.json");
    let mut journal = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    update(&mut journal);
    fs::write(path, serde_json::to_vec(&journal).unwrap()).unwrap();
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LegacyRecord {
    Archive,
    PackageWithExtraModel,
}

impl LegacyRecord {
    pub(crate) fn files(self) -> &'static [&'static str] {
        match self {
            Self::Archive => &[DLL],
            Self::PackageWithExtraModel => &[DLL, MODEL],
        }
    }

    pub(crate) fn write_fixture(self, recycle: &Path, manifests: &Path, game: &Path) -> String {
        let dll = game.join(DLL);
        fs::create_dir_all(dll.parent().unwrap()).unwrap();
        // Match the historical GUID/version and Resources subtree which qualified
        // for the former out-of-manifest exception, not just an arbitrary OBJ.
        fs::write(
            dll,
            crate::mods::plugin_blob("dev.gua.overcooked.diychef", "Old plugin", "1.9.0"),
        )
        .unwrap();
        match self {
            Self::Archive => {
                let id = super::stage(
                    recycle,
                    manifests,
                    game,
                    "old archive".into(),
                    None,
                    None,
                    vec![],
                    vec![DLL.into()],
                    None,
                    &mut || Ok(()),
                )
                .unwrap()
                .id;
                edit_journal(recycle, &id, |journal| journal[OLD_MARKER] = true.into());
                id
            }
            Self::PackageWithExtraModel => {
                let manifest = InstallManifest {
                    repository_id: "old-package".into(),
                    release_tag: "v1.9.0".into(),
                    repository_binding: None,
                    manual_install: None,
                    package_name_i18n: archive::single_language("Old package"),
                    note_i18n: Default::default(),
                    group_i18n: Default::default(),
                    prerelease: false,
                    relations: vec![],
                    installed_at: "2026-10-07T00:00:00Z".into(),
                    files: vec![DLL.into()],
                    installed_dll_versions: Default::default(),
                };
                archive::write_manifest(manifests, &manifest).unwrap();
                let id =
                    super::recycle_package(recycle, manifests, game, &manifest.repository_id, None)
                        .unwrap()
                        .id;
                let model = recycle.join(&id).join("files").join(MODEL);
                fs::create_dir_all(model.parent().unwrap()).unwrap();
                fs::write(&model, b"old user model").unwrap();
                let (size, sha256) = super::file_io::fingerprint(&model, None).unwrap();
                edit_journal(recycle, &id, |journal| {
                    journal[OLD_MARKER] = false.into();
                    journal["files"].as_array_mut().unwrap().push(json!({
                        "relative": MODEL, "size": size, "sha256": sha256,
                    }));
                });
                id
            }
        }
    }
}

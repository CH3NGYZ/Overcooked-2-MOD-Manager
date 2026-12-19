use super::*;
use crate::map_sources::local;
use crate::mod_changes::downloaded_source::{DownloadInspection, Source};

fn response(body: &[u8]) -> Vec<u8> {
    let header = format!(
        "200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    [header.as_bytes(), body].concat()
}

#[tokio::test]
async fn developer_map_install_and_upgrade_keep_the_local_source_binding() {
    let f = setup(vec![], vec![]);
    let mut replies = Vec::new();
    let versions = [
        (
            "1.0.0",
            "HEAD /packs/hhm_v1.0.0.zip",
            "GET /packs/hhm_v1.0.0.zip",
        ),
        (
            "2.0.0",
            "HEAD /packs/hhm_v2.0.0.zip",
            "GET /packs/hhm_v2.0.0.zip",
        ),
    ];
    for (version, head, get) in versions {
        let request = import_version(&f, version, &[]);
        let bytes = fs::read(request.map_import.unwrap().zip_path).unwrap();
        let note = format!(
            "<!-- oc2-map\nlevel_set_name = '{MAP_NAME}'\nauthor = '{AUTHOR}'\nasset = 'hhm_v${{version}}.zip'\nasset_versions = [{{mapset_version = '{version}', info_version = '{version}'}}]\n-->"
        );
        replies.push(("GET /hhm.txt", response(note.as_bytes())));
        replies.push((
            head,
            format!(
                "200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                bytes.len()
            )
            .into_bytes(),
        ));
        replies.push((get, response(&bytes)));
    }
    local::tests::serve(replies, "Local", async move |source| {
        let mut config = f.state.config.load().unwrap();
        config.developer.enabled = true;
        config.developer.sources.push(source.clone());
        let mut binding = None;
        for (version, _, _) in versions {
            let map = local::load(&source).await.unwrap().remove(0);
            assert_eq!(binding.get_or_insert_with(|| map.id.clone()), &map.id);
            config.map_repositories = vec![map.clone()];
            f.state.config.save(&config).unwrap();
            let release = &map.cached_releases[0];
            let asset = crate::map_sources::select_map_stage_asset(&map, release, None).unwrap();
            let download = crate::level_sets::staging::download_map_release(
                &f.state, &config, &map, release, asset, None,
            )
            .await
            .unwrap();
            let path = download.path();
            let sets = crate::level_sets::inspect_zip(path).unwrap();
            let primary = &sets[0];
            let selected = vec![primary.dir_name.clone()];
            let origin = MapInstallOrigin {
                repository_id: Some(map.id.clone()),
                mapid: map.mapid.clone(),
                level_set_name: primary.metadata.name.clone(),
                level_set_name_zh: primary.metadata.name_zh.clone().unwrap_or_default(),
                author: primary.metadata.author.clone(),
                release_published_at: None,
                mapset_version: release.tag_name.clone(),
            };
            let receipt = uuid::Uuid::new_v4();
            f.state
                .downloaded_sources
                .record_inspection(
                    receipt,
                    path,
                    Fingerprint::capture(path).unwrap(),
                    Source::Map(Some(origin.clone())),
                    DownloadInspection {
                        file_name: asset.name.clone(),
                        maps: Some(sets),
                    },
                )
                .unwrap();
            let request = PlanRequest {
                map_import: Some(MapImport {
                    zip_path: path.to_string_lossy().into_owned(),
                    download_id: Some(receipt),
                    selected,
                    origin: Some(origin),
                }),
                ..Default::default()
            };
            let before = snapshot(&f);
            let plan = planning::create(&f.state, request).unwrap();
            assert_eq!(plan.result.status, SolveStatus::Ready, "{:?}", plan.result);
            let prepared = ready(prepare(&f, &plan).await);
            assert_eq!(snapshot(&f), before);
            execution::commit(&f.state, &mut take(&f, &prepared), |_| {}).unwrap();
            let info =
                crate::level_sets::read_info_metadata(&installed_map(&f).join("info")).unwrap();
            assert_eq!(info.version, version);
            let records = archive::read_map_relation_snapshots(&f.state.config.manifests_dir());
            assert_eq!(records.entries[&map.id].installed_mapset_version, version);
        }
    })
    .await;
}

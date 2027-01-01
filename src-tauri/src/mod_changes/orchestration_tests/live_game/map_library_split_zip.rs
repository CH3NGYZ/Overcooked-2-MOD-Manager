use super::*;

#[tokio::test]
async fn downloaded_map_split_zip_requires_verified_volume_receipt() {
    use archive::release_download::{
        self,
        tests::{
            Server,
            reuse_tests::{direct, served},
            split_zip_parts,
        },
    };

    let directory = format!("{}/levels/{MAP_NAME}", crate::framework::DIYLEVEL_DIR);
    let new = [OLD_LIBRARY, b"updated library"].concat();
    let volumes = split_zip_parts(&[
        (
            &format!("{directory}/info"),
            &live_game_info::bundle(MAP_NAME, AUTHOR, VERSION),
        ),
        (&format!("{directory}/scene"), &vec![0; 150_000]),
        (JONNY_DLL, &new),
    ]);
    let server = Server::new(volumes.clone(), false);
    assert_eq!(volumes.len(), 3);
    let assets = volumes
        .iter()
        .enumerate()
        .map(|(i, bytes)| {
            let name = if i + 1 == volumes.len() {
                "map.zip".to_owned()
            } else {
                format!("map.z{:02}", i + 1)
            };
            served(&server, i, &name, bytes)
        })
        .collect::<Vec<_>>();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    archive::start_download();

    for case in [
        "verified",
        "no receipt",
        "no digest",
        "missing volume",
        "changed digest",
        "changed ZIP",
    ] {
        let f = setup(vec![], vec![]);
        write(&f.game.join(JONNY_DLL), OLD_LIBRARY);
        let before = snapshot(&f);
        let mut assets = assets.clone();
        if case == "no digest" {
            assets[0].digest = None;
        }
        let download = release_download::download(
            &client,
            assets.clone(),
            &f.state.config.cache_dir(),
            None,
            "split map fixture",
            None,
            &NetworkConfig::default(),
            direct,
        )
        .await
        .unwrap();
        let proof = download.split_proof().unwrap().unwrap();
        let zip = download.into_path();
        match case {
            "missing volume" => {
                assets.remove(1);
            }
            "changed digest" => assets[0].digest = Some("0".repeat(64)),
            "changed ZIP" => {
                // Change a central directory timestamp without changing size or CRCs.
                let mut bytes = fs::read(&zip).unwrap();
                let directory = bytes
                    .windows(4)
                    .position(|record| record == b"PK\x01\x02")
                    .unwrap();
                bytes[directory + 12] ^= 1;
                fs::write(&zip, bytes).unwrap();
            }
            _ => (),
        }
        let mut request = PlanRequest {
            map_import: Some(MapImport {
                zip_path: zip.to_string_lossy().into_owned(),
                download_id: None,
                selected: vec![],
                origin: None,
            }),
            ..Default::default()
        };
        record_catalog_map(
            &f,
            &mut request,
            &format!("v{VERSION}"),
            assets,
            (case != "no receipt").then_some(proof),
        );

        match case {
            "verified" => {
                let plan = planning::create(&f.state, request).unwrap();
                let prepared = ready(prepare(&f, &plan).await);
                assert!(!reviewed_backup(&f, &prepared, JONNY_DLL).exists());
                execution::cancel(&f.state, &prepared.plan_id).unwrap();
            }
            "no digest" => assert_map_library_blocked(
                &f,
                request,
                "modChanges.installTargetPluginIdentityUnknown",
                JONNY_DLL,
            ),
            _ => {
                let error = planning::create(&f.state, request).unwrap_err();
                if case == "changed ZIP" {
                    assert!(error.starts_with("download.checksumMismatch?"), "{error}");
                } else {
                    assert_eq!(error, "modChanges.targetChanged", "{case}");
                }
            }
        }
        assert_eq!(snapshot(&f), before, "{case}");
        assert!(!f.state.config.backups_dir().exists());
    }
}

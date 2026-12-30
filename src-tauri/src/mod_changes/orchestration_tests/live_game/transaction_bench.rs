//! Offline benchmark of the host entry points (no mocked solver, scanner, ZIP,
//! staging or commit). Run serially with `--ignored --nocapture`.
use super::*;
use crate::mod_changes::downloaded_source::{DownloadInspection, Source};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const MAP: &str = "SmallRestaurant";
const MAP_VERSION: &str = "0.3.2";
const TINGYU_VERSION: &str = "0.8.3";
const RESOURCE_COUNT: usize = 10;
const WARMUP: usize = 2;
const ROUNDS: usize = 7;

fn dependency_name(index: usize) -> String {
    format!("Chain{index:02}")
}

fn dependency_guid(index: usize) -> String {
    format!("fixture.workload.chain{index:02}")
}

fn map_workload(chain: usize, other_maps: usize) -> (Fixture, PlanRequest) {
    let mut repos = (0..chain)
        .map(|index| {
            let relations = (index + 1 < chain)
                .then(|| requires(&dependency_guid(index + 1), "=1.0.0"))
                .into_iter()
                .collect();
            repository(
                &dependency_name(index),
                &dependency_guid(index),
                &["1.1.0", "1.0.0", "0.9.0"],
                relations,
            )
        })
        .collect::<Vec<_>>();
    if chain > 0 {
        repos.extend((0..60).map(|index| {
            repository(
                &format!("Other{index:02}"),
                &format!("fixture.workload.other{index:02}"),
                &["2.0.0", "1.4.0", "1.0.0", "0.9.0"],
                vec![],
            )
        }));
    }
    let f = setup(repos, vec![]);
    for index in 0..chain {
        install(
            &f,
            &dependency_name(index),
            &dependency_guid(index),
            "1.0.0",
            true,
        );
    }
    let mut config = f.state.config.load().unwrap();
    let mut source: MapRepositoryConfig = serde_json::from_value(serde_json::json!({
        "id": "small-restaurant-fixture", "username": "Fixture", "repository": MAP,
        "level_set_name": MAP, "level_set_name_zh": "小餐馆", "author": AUTHOR,
        "mapid": "fixture.small-restaurant", "region": "global",
    }))
    .unwrap();
    if chain > 0 {
        source
            .relations
            .push(requires(&dependency_guid(0), "=1.0.0"));
    }
    let origin = MapInstallOrigin {
        repository_id: Some(source.id.clone()),
        mapid: source.mapid.clone(),
        level_set_name: MAP.into(),
        level_set_name_zh: "小餐馆".into(),
        author: AUTHOR.into(),
        mapset_version: "v0.3.2".into(),
        release_published_at: None,
    };
    config.map_repositories.push(source);
    f.state.config.save(&config).unwrap();
    let levels = installed_map(&f).with_file_name(MAP);
    let large_scene = vec![0x59; 16 * 1024];
    for index in 0..other_maps {
        let name = format!("OtherMap{index:02}");
        let directory = levels.with_file_name(&name);
        write(
            &directory.join("info"),
            &live_game_info::bundle(&name, AUTHOR, "1.2.0"),
        );
        for scene in 0..14 {
            write(
                &directory.join(format!("Scenes/{scene:02}.bundle")),
                &large_scene,
            );
        }
    }
    let zip_path = f.game.parent().unwrap().join("restaurant.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
    let base = format!("{}/levels/{MAP}", crate::framework::DIYLEVEL_DIR);
    let mut entry = |path: &str, content: &[u8]| {
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(content).unwrap();
    };
    entry(
        &format!("{base}/info"),
        &live_game_info::bundle_with_chinese_name(MAP, Some("小餐馆"), AUTHOR, MAP_VERSION),
    );
    entry(
        &format!("{base}/Mods/TingyuLevels.dll"),
        &mods::plugin_blob("fixture.tingyu-levels", "TingyuLevels", TINGYU_VERSION),
    );
    let asset = vec![0x88; 96 * 1024];
    for index in 0..RESOURCE_COUNT {
        entry(&format!("{base}/Scenes/{index:02}.bundle"), &asset);
    }
    zip.finish().unwrap();
    let receipt = uuid::Uuid::new_v4();
    let maps = crate::level_sets::inspect_zip(&zip_path).unwrap();
    assert_eq!(maps[0].metadata.version, MAP_VERSION);
    f.state
        .downloaded_sources
        .record_inspection(
            receipt,
            &zip_path,
            Fingerprint::capture(&zip_path).unwrap(),
            Source::Map(Some(origin.clone())),
            DownloadInspection {
                file_name: "restaurant.zip".into(),
                maps: Some(maps.clone()),
            },
        )
        .unwrap();
    let request = PlanRequest {
        map_import: Some(MapImport {
            zip_path: zip_path.to_string_lossy().into_owned(),
            download_id: Some(receipt),
            selected: vec![maps[0].dir_name.clone()],
            origin: Some(origin),
        }),
        ..Default::default()
    };
    (f, request)
}

fn plan_digest(plan: &ChangePlan, original_id: &str) -> String {
    let mut value = serde_json::to_value(plan).unwrap();
    let contents = value.as_object_mut().unwrap();
    contents.remove("plan_id");
    contents.remove("replan_scope");
    // Staged candidate IDs embed the originating plan's random identifier.
    let normalized = serde_json::to_string(&value)
        .unwrap()
        .replace(original_id, "fixture-plan");
    format!("{:x}", Sha256::digest(normalized))
}

fn staging(f: &Fixture, plan: &ChangePlan) -> PathBuf {
    f.state.mod_changes.lock().unwrap().plans[&plan.plan_id]
        .staging
        .clone()
}

fn cancel(f: &Fixture, plan: &ChangePlan, private: &Path) {
    execution::cancel(&f.state, &plan.plan_id).unwrap();
    assert!(!private.exists());
    assert!(f.state.mod_changes.lock().unwrap().plans.is_empty());
}

fn median_us(mut durations: Vec<Duration>) -> u128 {
    durations.sort_unstable();
    durations[durations.len() / 2].as_micros()
}

async fn prepare_offline(f: &Fixture, plan: &ChangePlan) -> ChangePlan {
    {
        let sessions = f.state.mod_changes.lock().unwrap();
        let solved = sessions.plans[&plan.plan_id].solved.as_ref().unwrap();
        assert!(
            solved.nodes.iter().all(|node| node
                .current
                .as_ref()
                .is_none_or(|c| !c.verification_pending)),
            "benchmark must never require a download"
        );
    }
    ready(prepare(f, plan).await)
}

async fn measure(chain: usize, other_maps: usize) {
    let (f, request) = map_workload(chain, other_maps);
    let before_install = snapshot(&f);
    let initial = planning::create(&f.state, request.clone()).unwrap();
    let installed = prepare_offline(&f, &initial).await;
    assert_eq!(snapshot(&f), before_install);
    let mut session = take(&f, &installed);
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    execution::cleanup(&f.state, &session.staging).unwrap();
    let before = snapshot(&f);
    let mut comparison = None;
    let mut plan_times = Vec::new();
    let mut prepare_times = Vec::new();
    let mut totals = Vec::new();
    let inspected_file_count = walkdir::WalkDir::new(&f.game)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .count();
    for round in 0..WARMUP + ROUNDS {
        // Deliberately cold application-level inventory for every sample; OS cache
        // and filesystem stay identical between variants. Preparation then reuses
        // that transaction's own trusted state as it would in the app.
        f.state.mod_changes.lock().unwrap().snapshot = None;
        let start = Instant::now();
        let plan = planning::create(&f.state, request.clone()).unwrap();
        let planned_in = start.elapsed();
        let prepared = prepare_offline(&f, &plan).await;
        let total = start.elapsed();
        assert!(
            plan.result
                .actions
                .iter()
                .any(|action| action.kind == ActionKind::Replace)
        );
        assert!(
            prepared
                .bundled_dlls
                .values()
                .flatten()
                .any(|dll| dll.dll_file.ends_with("TingyuLevels.dll")
                    && dll.to_version.as_deref() == Some(TINGYU_VERSION))
        );
        assert_eq!(prepared.file_changes.len(), RESOURCE_COUNT + 2);
        assert_eq!(snapshot(&f), before, "prepare touched live roots");
        let digests = (
            plan_digest(&plan, &plan.plan_id),
            plan_digest(&prepared, &plan.plan_id),
        );
        assert_eq!(&digests, comparison.get_or_insert(digests.clone()));
        if round >= WARMUP {
            let prepared_in = total - planned_in;
            eprintln!(
                "bench_sample chain={chain} round={} plan_us={} prepare_us={} total_us={}",
                round - WARMUP + 1,
                planned_in.as_micros(),
                prepared_in.as_micros(),
                total.as_micros(),
            );
            plan_times.push(planned_in);
            prepare_times.push(prepared_in);
            totals.push(total);
        }
        let private = staging(&f, &prepared);
        cancel(&f, &prepared, &private);
    }
    let (plan, prepared) = comparison.unwrap();
    eprintln!(
        "{MAP} {MAP_VERSION}: chain={chain} other_maps={other_maps} game_files={inspected_file_count} warmup={WARMUP} rounds={ROUNDS} plan_us={} prepare_us={} total_us={} plan_digest={plan} prepared_digest={prepared}",
        median_us(plan_times),
        median_us(prepare_times),
        median_us(totals)
    );
    let final_plan = planning::create(&f.state, request).unwrap();
    let final_prepared = prepare_offline(&f, &final_plan).await;
    assert_eq!(plan_digest(&final_plan, &final_plan.plan_id), plan);
    assert_eq!(plan_digest(&final_prepared, &final_plan.plan_id), prepared);
    assert_eq!(
        snapshot(&f),
        before,
        "final confirmation is the first live write"
    );
    let mut session = take(&f, &final_prepared);
    let start = Instant::now();
    execution::commit(&f.state, &mut session, |_| {}).unwrap();
    eprintln!(
        "{MAP} {MAP_VERSION}: chain={chain} apply_us={}",
        start.elapsed().as_micros()
    );
    execution::cleanup(&f.state, &session.staging).unwrap();
    assert!(!session.staging.exists());
    let entries = crate::recycle_bin::list(&f.state.config.mod_recycle_bin_dir()).unwrap();
    assert_eq!(entries.len(), 1);
}

#[tokio::test]
#[ignore = "offline transaction timings, run serially"]
async fn map_reinstall() {
    measure(0, 0).await;
    measure(24, 44).await;
}

use crate::app_state::AppState;
use crate::map_sources::progress::MapTreeProgress;
use std::future::Future;
use tauri::State;

#[test]
fn only_explicit_cross_region_candidates_are_marked_on_the_wire() {
    let mut config = crate::config::default_config();
    config.region = "cn".into();
    config.map_repositories = [("cn", "home"), ("global", "mirror")]
        .into_iter()
        .map(|(region, id)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "source_id": id, "region": region, "mapid": "winter.01", "author": "A",
                "username": "u", "repository": id, "level_set_name": "Winter",
                "asset_rules": [{"type":"exact", "value": "winter.zip"}]
            }))
            .unwrap()
        })
        .collect();
    let maps = serde_json::to_value(super::catalog_info(config)).unwrap();
    assert_eq!(maps.as_array().unwrap().len(), 2);
    assert!(maps[0].get("region_alternative").is_none());
    assert_eq!(maps[1]["region_alternative"], true);
}

#[test]
fn refresh_map_sources_task_fits_the_windows_ipc_stack_budget() {
    // Inspect the real command type without invoking it or constructing State.
    // Release IPC passes this type through several by-value dispatch layers on
    // the Windows main thread, whose default reserved stack is only 1 MiB.
    fn check<F: Future<Output = Result<MapTreeProgress, String>> + Send>(
        _: impl FnOnce(
            State<'static, AppState>,
            Option<String>,
            Option<bool>,
            Option<String>,
            tauri::ipc::Channel<MapTreeProgress>,
        ) -> F,
    ) {
        let bytes = std::mem::size_of::<F>();
        assert!(
            bytes <= 64 * 1024,
            "refresh_map_sources task is {bytes} bytes"
        );
    }
    check(super::refresh_map_sources);
}

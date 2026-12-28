//! Local-only transaction fixtures for the renderer smoke example.
use super::*;

pub(in crate::manager) const OVERWRITE_ZIP: &str = "Overwrite-Snow.zip";
pub(in crate::manager) const OVERWRITE_PATH: &str = "BepInEx/plugins/SnowKitchen/Presets/CommunityWinterFestivalEdition/SeasonalKitchenAccessibilityConfigurationWithAnIntentionallyLongUnbrokenName.json";
const DROP_RECEIPT: &str = "fixture-snow-drop";
const APPROVAL: &str = "fixture-snow-overwrite";

pub(in crate::manager) fn reply(command: &str, args: &Value) -> Option<Value> {
    match command {
        "classify_drop_source" if args["path"] == OVERWRITE_ZIP => {
            Some(json!({"kind":"map","drop_id":DROP_RECEIPT}))
        }
        "stage_map_source" => {
            let path = text(&args["source"]["value"]);
            if !matches!(path, "Short-Snow.zip" | "Long-Snow.zip" | OVERWRITE_ZIP) {
                return None;
            }
            if path == OVERWRITE_ZIP {
                assert!(args["source"]["kind"] == "local" && args["drop_id"] == DROP_RECEIPT);
            }
            Some(
                json!({"path":path,"staged":false,"sets":[{"dir_name":"snow","name":"雪地厨房","version":"1.2.0"}]}),
            )
        }
        "plan_mod_changes" => {
            let size = match text(&args["request"]["map_import"]["zip_path"]) {
                "Short-Snow.zip" => "short",
                "Long-Snow.zip" => "long",
                OVERWRITE_ZIP => "overwrite",
                _ => return None,
            };
            Some(plan(size, false))
        }
        "prepare_mod_changes" => {
            let size = match text(&args["plan_id"]) {
                "short-plan" => "short",
                "long-plan" => "long",
                "overwrite-plan" => "overwrite",
                _ => return None,
            };
            Some(json!({"plan":plan(size, true)}))
        }
        "execute_mod_changes" if args["plan_id"] == "overwrite-plan" => {
            Some(if args["overwrite_approval"] == APPROVAL {
                json!({"ok":true})
            } else {
                json!({"ok":false,"message":"modChanges.overwriteApprovalRequired"})
            })
        }
        _ => None,
    }
}

fn plan(size: &str, prepared: bool) -> Value {
    let count = if size == "long" { 28 } else { 3 };
    let mut value = json!({
        "plan_id":format!("{size}-plan"), "replan_scope": "demo:snow", "status":"ready", "prepared":prepared,
        "roots":[{"node_id":"map:snow","label":"雪地厨房","tag":"1.2.0"}],
        "nodes":[
            {"node_id":"map:snow","kind":"map","label":"雪地厨房","enabled":true},
            {"node_id":"map-dll:runtime","kind":"mod","label":"SnowRuntime"},
            {"node_id":"mod:helper","kind":"mod","label":"厨房助手"}
        ],
        "actions":[
            {"node_id":"map:snow","kind":"replace","from_tag":"1.2.0","to_tag":"1.2.0","to_candidate_id":"map:new","reason":"version_required_by_plan"},
            {"node_id":"map-dll:runtime","kind":"replace","from_tag":"0.8.3","to_tag":"0.8.3","to_candidate_id":"dll:new","reason":"version_required_by_plan"},
            {"node_id":"mod:helper","kind":"enable","reason":"enable_required_plugin","caused_by":["map:snow"]}
        ],
        "bundled_dlls":{"map:snow":[{
            "parent_node_id":"map:snow","node_id":"map-dll:runtime","member_key":"plugins/SnowRuntime.dll","candidate_id":"dll:new",
            "dll_file":"BepInEx/plugins/SnowKitchen/SnowRuntime.dll","kind":"replace","action_kind":"replace",
            "from_version":"0.8.3","to_version":"0.8.3","role":"dependency"
        }]}
    });
    if prepared {
        let files = (0..count)
            .map(|index| json!({"node_id":"map:snow","kind":"replaced","path":format!("BepInEx/cache/modmanager_disabled_maps/SnowKitchen/levels/雪地厨房_{index:02}.bundle")}))
            .collect::<Vec<_>>();
        value["file_changes"] = json!(files);
        if size == "overwrite" {
            value["roots"][0]["label"] = json!("庖厨绘录");
            value["nodes"][0]["label"] = json!("庖厨绘录");
            value["actions"][0]["kind"] = json!("upgrade");
            value["actions"][0]["from_tag"] = json!("1.1.0");
            value["actions"][0]["to_tag"] = json!("2.9.1");
            value["file_changes"] = json!([
                {"node_id":"map:snow","kind":"replaced","path":OVERWRITE_PATH},
                {"node_id":"map-dll:runtime","kind":"added","path":"BepInEx/patchers/SnowKitchen/SnowRuntime.dll"}
            ]);
            value["overwrite_approval"] = json!({"token":APPROVAL,"paths":[OVERWRITE_PATH]});
        }
        if size == "long" {
            let overlap = "BepInEx/plugins/SnowKitchen/CommunityWinterFestivalEdition/SeasonalKitchenRuntime/LocalOverrides/PreservedCustomGameplayAndAccessibilityConfiguration/SnowKitchenWinterFestivalRuntimeConfiguration.json";
            let mut overwrites = vec![
                json!({"node_id":"map-dll:runtime", "path":"BepInEx/plugins/SnowKitchen/SnowRuntime.dll", "backup_path":"Backups/SnowKitchen/SnowRuntime.dll", "unverified_source":true}),
            ];
            overwrites.extend((1..15).map(|index| json!({
                "node_id":"map:snow",
                "path":format!("BepInEx/plugins/SnowKitchen/CommunityWinterFestivalEdition/Settings/PreviousCustomLayout{index:02}.json"),
                "backup_path":format!("Backups/SnowKitchen/PreviousCustomLayout{index:02}.json")
            })));
            overwrites.push(json!({"node_id":"map:snow", "path":overlap, "backup_path":null}));
            value["untracked_overwrites"] = json!(overwrites);
            value["recovery_conflicts"] = json!([
                {"transaction_id":"snow-winter-festival-paused", "state":"paused", "paths":[overlap]}
            ]);
            value["recovery_approval"] = json!("fixture-long-snow-current-proof");
        }
    }
    value
}

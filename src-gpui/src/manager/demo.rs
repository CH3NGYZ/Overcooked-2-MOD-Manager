//! A tutorial has its own view state and in-memory transport. Background scans
//! keep updating the real session while the example is visible.
use super::*;

#[cfg(feature = "visual-check")]
pub(super) mod change_preview;
mod chef;
mod kitchen;

fn map_rules() -> Value {
    json!([
        {"guid":"dev.gua.overcooked.diylevel","kind":"requires","version":">=0.11.1"},
        {"guid":"demo.assistant","kind":"requires","optional":true},
        {"guid":"demo.shared","kind":"compatible","version":">=4.2.0,<5"},
        {"filename":"Weather.dll","kind":"conflicts","location":"BepInEx/plugins"},
        {"filename":"Lighting.dll","kind":"conflicts","location":"BepInEx/plugins"}
    ])
}

fn evaluation(args: &Value) -> Value {
    let mut nodes =
        vec![json!({"node_id":"kit","kind":"mod","dll_files":["Kitchen/Assistant.dll"]})];
    let mut evaluations = vec![json!({"node_id":"kit","enabled":true,"metadata_known":true,
        "runtime":[{"relation":{"guid":"demo.shared","kind":"requires","version":">=1.0"},"state":"satisfied"}]})];
    for subject in list(&args["subjects"]) {
        let tag = &subject["tag"];
        if let Some(id) = subject["map_id"].as_str() {
            let owner = format!("subject:map:{id}:{}", text(tag));
            nodes.push(json!({"node_id":owner,"kind":"map","map_id":id,"subject_tag":tag}));
            let rows = list(&map_rules())
                .iter()
                .map(|rule| json!({"relation":rule,"state":"satisfied","owner_id":owner}))
                .collect::<Vec<_>>();
            evaluations.push(
                json!({"node_id":owner,"enabled":false,"metadata_known":true,"readiness":rows}),
            );
        } else if subject["repository_id"] == "a" && tag == "1.3.0" {
            nodes.push(
                json!({"node_id":"subject:a","kind":"mod","repository_id":"a","subject_tag":tag,
                "candidates":[{"id":"release:a:1.3.0","tag":tag}]}),
            );
            evaluations.push(json!({"node_id":"subject:a","enabled":false,"metadata_known":true,
                "readiness":[{"relation":{"guid":"demo.shared","kind":"requires","version":">=1.0"},"state":"disabled","owner_id":"subject:a"}]}));
        }
    }
    json!({"nodes":nodes,"evaluations":evaluations})
}

fn example_plan(prepared: bool) -> Value {
    json!({
        "plan_id":"sample","status":"ready","prepared":prepared,
        "nodes":[{"node_id":"mod:a","label":"Kitchen Assistant"},{"node_id":"mod:b","label":"Chef Studio"}],
        "actions":[
            {"node_id":"mod:a","kind":"upgrade","from_tag":"1.2.3","to_tag":"1.3.0","reason":"modChanges.reason.version"},
            {"node_id":"mod:b","kind":"enable","from_tag":"2.4.0","to_tag":"2.4.0","reason":"modChanges.reason.enable"}
        ]
    })
}

fn reply(command: &str, args: &Value) -> Value {
    #[cfg(feature = "visual-check")]
    if let Some(fixture) = change_preview::reply(command, args) {
        return fixture;
    }
    match command {
        "show_system_notification" => json!("unavailable"),
        "native_catalog" => {
            let mut config = reply("get_dashboard", args)["config"].take();
            config["tutorial_watched_steps"] = json!(utilities::all_steps().collect::<Vec<_>>());
            config
        }
        "native_refresh_sources" => json!({"catalog":reply("native_catalog",args),"targets":[]}),
        "refresh_map_sources" => json!({"maps":reply("get_maps",args),
            "nodes":[{"id":"official-map-index","label":"Map Index","label_i18n":{"zh-CN":"地图索引"},"status":"ready"},
            {"id":"winter","parent_id":"official-map-index","label":"Studio","status":"ready"}]}),
        "rebind_local_mods" => args["installed"].clone(),
        "get_mod_updates" => {
            json!([{"repository_id":"a","state":"update_available","remote_version":"1.3.0"}])
        }
        "get_app_distribution" => json!("microsoft_store"),
        "refresh_game_state" => reply("get_dashboard", args)["game"].take(),
        "native_preferences" => {
            json!({"preferences":{"locale":"zh-CN","mode":"dark"},"version":"preview","development":true})
        }
        "refresh_user_region" => json!("global"),
        "probe_startup_source" => json!({"reachable":true}),
        "get_dashboard" => json!({
            "game":{"game_exists":true,"path":"Steam / Overcooked! 2","winhttp_state":"modenabled",
                "bepinex":{"version":"5.4.23.2","installed":true,"has_config":true,"backups":[]}},
            "config":{"ui_zoom":1.0,"data_provider":"builtin","region":"global","recycle_deleted_mods":true,
                "available_sources":["official-repository-index","team"],
                "repository_sources":[
                    {"id":"official-repository-index","nickname":"Official","nickname_i18n":{"zh-CN":"官方仓库源"},"builtin":true,"url":"https://example.invalid/mods.toml"},
                    {"id":"team","parent_id":"official-repository-index","nickname":"Kitchen Team","nickname_i18n":{"zh-CN":"厨房工作室"},"note_i18n":{"zh-CN":"工具与玩法扩展"},"url":"https://example.invalid/team.toml"}
                ],
                "repositories":[{"id":"a","source_id":"team","name":"Kitchen Assistant","group":"Kitchen","group_i18n":{"zh-CN":"厨房工具"},"enabled":true,"download_mode":"release","provider":"github","username":"Team","repository":"KitchenAssistant","note":"厨房助手 · Demo","asset_rules":[{"type":"glob","value":"*.zip"}],
                    "plugin_guid":"demo.assistant","relations":[{"guid":"demo.shared","version":">=1.0","kind":"requires"}],
                    "cached_releases":[{"tag_name":"1.3.0","body":"## 厨房助手\n\n- 新增菜谱搜索和快速切换。\n- 修复联机时的计时器显示。","published_at":"2026-09-12T03:37:10Z",
                        "assets":[{"name":"Kitchen.zip","size":1701265,"download_url":"https://example.invalid/Kitchen.zip","download_count":150},
                            {"name":"Kitchen-Lite.zip","size":843021,"download_url":"https://example.invalid/Lite.zip","download_count":61}]}]},
                    {"id":"b","source_id":"team","name":"Chef Studio","plugin_guid":"demo.shared","group":"Kitchen","group_i18n":{"zh-CN":"厨房工具"},"enabled":true,"download_mode":"release","provider":"gitcode","username":"Team","repository":"ChefStudio","note":"厨师与帽子管理"},
                    {"id":"orders","source_id":"team","name":"Recipe Board","name_i18n":{"zh-CN":"记菜器"},"group":"Kitchen","group_i18n":{"zh-CN":"厨房工具"},"enabled":true,
                        "download_mode":"release","provider":"github","username":"Team","repository":"RecipeBoard",
                        "note":"显示当前关卡的菜谱与烹饪步骤，支持按玩家分组。\n\n**快捷键**\n\n- 按 `F6` 打开菜单。\n- 按住方向键移动菜谱，滚动鼠标滚轮调整大小。\n\n### 每关设置\n\n关卡会分别保存显示位置、缩放比例和分组方式。",
                        "asset_rules":[{"type":"glob","value":"*.zip"}],"cached_releases":[{"tag_name":"v1.4.0","assets":[{"name":"RecipeBoard.zip","download_url":"https://example.invalid/RecipeBoard.zip","download_count":196}]}]},
                    {"id":"timer","source_id":"team","name":"Kitchen Timer","name_i18n":{"zh-CN":"厨房计时器"},"group":"Gameplay","group_i18n":{"zh-CN":"玩法调整"},"enabled":true,
                        "download_mode":"release","provider":"gitee","username":"Team","repository":"Timer",
                        "note":"自定义每个工作台的倒计时，提醒玩家及时取出食材。",
                        "asset_rules":[{"type":"glob","value":"*.zip"}],"cached_releases":[{"tag_name":"v2.1.3-beta.2","assets":[{"name":"Timer.zip","download_url":"https://example.invalid/Timer.zip","download_count":327}]}]}],
                "alternatives":{"timer":["timer-mirror"]},
                "regional_repositories":[{"id":"timer-mirror","name":"Kitchen Timer","enabled":true,"provider":"github","username":"Team","repository":"Timer","download_mode":"release","note":"自定义每个工作台的倒计时。"}],
                "network":{"proxy_enabled":false,"proxy_url":"127.0.0.1:7890","timeout_seconds":60,"api_timeout_seconds":20,"first_byte_timeout_seconds":8,"download_threads":4}}
        }),
        "evaluate_mod_changes" => evaluation(args),
        "plan_mod_changes" if args["request"]["roots"][0]["candidate_id"] == "release:a:1.3.0" => {
            example_plan(false)
        }
        "prepare_mod_changes" if args["plan_id"] == "sample" => json!({"plan":example_plan(true)}),
        "execute_mod_changes" if args["plan_id"] == "sample" => {
            json!({"ok":true,"message":"tutorial.demo.repoNote"})
        }
        "get_local_mods" => json!({"generation":1,"mods":[
            {"dll_file":"Kitchen/Assistant.dll","name":"Kitchen Assistant","version":"1.2.3","enabled":true,"group":"Kitchen","has_config":true,"repository_id":"a","update_available":true,"original_filename":"Assistant.dll","version_source":"metadata","company":"Team","guid":"demo.assistant","title":"Kitchen Assistant","plugin_name":"Assistant","product_name":"KitchenAssistant"},
            {"dll_file":"Chef/Editor.dll","name":"Chef Studio","version":"2.4.0","enabled":false,"group":"Kitchen","has_logs":true,"repository_id":"b"}]}),
        "get_diy_level_info" => json!({"enabled":true,"installed":true,"version":"4.0"}),
        "get_level_sets" => {
            json!([{"dir_name":"winter","name":"Winter's Kitchen","author":"Studio",
            "version":"1.0","enabled":true,"level_count":2}])
        }
        "get_level_set_preview" => json!([
            {"name":"Snowy Kitchen","name_zh":"雪地厨房","scene_name":"Snow_01",
             "scene_exists":true,"min_order_count":1,"max_order_count":4,
             "recipe_count":2,"active_recipe_count":2,"dependencies":["Kitchen","Snow"]},
            {"name":"Northern Gate","name_zh":"北门","scene_name":"Castle_01","scene_exists":true,
             "min_order_count":0,"max_order_count":3,"horde_players":[1,2]}
        ]),
        "get_level_preview_detail" => match text(&args["part"]) {
            "picture" => json!({"picture":{"state":"ready","data_url":kitchen::overview()}}),
            "horde" => json!({"horde":[{"players":1,"waves":[
                    {"enemies":[{"name":"Apple","count":2,"spawn_times":[{"count":2,"time_seconds":14}]}]},
                    {"enemies":[{"name":"Pear","count":4,"spawn_times":[{"count":2,"time_seconds":20},{"count":2,"time_seconds":24}]}]}
                ]},{"players":2,"waves":[{}]}]}),
            _ => json!({"recipes":[{"name":"Salad","score":40,"active":true,"resolved":true,
                    "icon":kitchen::dish(false),"ingredients":["Lettuce","Cucumber"],"source":"Salad",
                    "tiles":[{"pictures":[{"name":"Lettuce","data_url":kitchen::dish(false)}]}]},
                    {"name":"Soup","score":60,"active":true,"resolved":true,"icon":kitchen::dish(true)}]}),
        },
        "get_maps" => {
            json!(["雪地厨房","北门","星光餐厅","夜市"].iter().enumerate().map(|(index,title)|json!({
                "id":format!("winter-{index}"),"map_identity":format!("winter-{index}"),"source_id":"winter","name":title,
                "group":if index < 3 { "Studio" } else { "" },"provider":"github","username":"Studio",
                "repository":"Demo","enabled":true,"release_derived":true,"latest_tag":"1.2.0",
                "note":if index == 0 {
                    "从山脚出发，乘升降台把热汤送到雪山上的车站。\n\n### 通关提示\n\n- 两侧厨房共用一台升降机。\n- 提前分好食材，别忘了把空盘运回山脚。\n- 第三轮开始会有暴风雪，记得留意路面的冰块。"
                } else { "原创地图集 · 支持 1 至 4 人一起游玩。" },"source_name":"示例仓库源",
                "relations":map_rules(),
                "cached_releases":(0..36).map(|i| json!({
                    "tag_name":if i==0 {"1.2.0".to_owned()} else {format!("1.1.{}",36-i)},
                    "body":"## 雪地厨房\n\n- 新增双人关卡「最后一班车」。\n- 调整了高峰期的订单节奏。\n- 修复暴风雪结束后升降机偶尔停止的问题。\n\n### 游玩提示\n\n请在关卡选择界面找到雪地厨房，建议先熟悉升降机的运行方向。",
                    "published_at":"2026-09-12T03:37:10Z",
                    "assets":[{"name":"Map.zip","download_url":"https://example.invalid/Map.zip","download_count":46,"size":139880038}]
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>())
        }
        "get_mod_change_recoveries" | "get_level_compression_recoveries" => json!([]),
        "check_publish_session" => json!({
            "outcome":{"status":"valid"},
            "auth":{"authenticated":true,"login":"Kitchen Studio","installed":true,"secret_configured":true}
        }),
        "list_publish_repositories" => json!({
            "installations":1,"all_repositories":false,
            "repositories":[
                {"owner":"kitchen","name":"winter","full_name":"kitchen/winter","push":true},
                {"owner":"kitchen","name":"arcade","full_name":"kitchen/arcade","push":true}
            ]
        }),
        "list_publish_releases" => json!([{
            "id":"1","tag":"winter","body":"雪地厨房 · 支持 1 至 4 人一起游玩。",
            "metadata":{"level_set_name":"Snowy Kitchen","level_set_name_zh":"雪地厨房",
                "author":"Kitchen Studio","asset_versions":[{"mapset_version":"1.2.0"}]},
            "assets":[{"id":"2","name":"winter_v1.2.0.zip","size":62040}]
        }]),
        "permission_status" => json!({"game_writable":true,"data_writable":true}),
        "get_announcements" => json!({"announcements":[
            {"id":"kitchen","title":"厨房工作室 · 地图更新","published_at":"2026-09-15T04:12:45Z","body":"**雪地厨房** 新增了两张地图，可在地图安装页查看更新说明。"},
            {"id":"demo","title":"离线示例","published_at":"2026-09-12T03:37:10Z","body":"示例操作仅保存在内存中，不会写入游戏目录。"}
        ]}),
        "get_cache_usage" => json!({"bytes":23456789,"clearable":true}),
        "get_mod_recycle_bin" => json!([{
            "id":"recipe","name":"Recipe Board","name_i18n":{"zh-CN":"配方看板"},
            "file_count":2,"size_bytes":243213,"game_path":"Steam / Overcooked! 2",
            "release_tag":"v1.4.0","deleted_at":"2026-09-15T04:12:45Z",
            "files":["Kitchen/RecipeBoard.dll","Kitchen/RecipeBoard.cfg"]
        },{
            "id":"helpers","name":"Kitchen Utils","release_tag":"v1.2.1",
            "file_count":1,"size_bytes":806401,"game_path":"Steam / Overcooked! 2",
            "deleted_at":"2026-09-12T03:37:10Z","files":["Kitchen/Utils.dll"]
        }]),
        "get_manager_data_directory" => json!("OC2ModManagerData"),
        "native_chef_thumbnail" => chef::thumbnail(text(&args["chef_id"]), text(&args["hat_id"])),
        "get_diychef_preview" => chef::scene(text(&args["chef_id"]), text(&args["hat_id"])),
        "read_diychef_preview_asset" => chef::read(text(&args["asset_id"])),
        "open_diychef_editor" => json!({"status":"ready","snapshot":{
            "target":{"generation":1,"display_path":"Demo","supports_privacy":true},"session_id":"fixture","catalog_revision":"1",
            "source":{"revision":"1","state":"present"},
            "chefs":[{"id":"a","display_name":"Azure","source_kind":"native","resource_state":"valid"},
                {"id":"b","display_name":"Amber","source_kind":"custom","resource_state":"valid"},
                {"id":"c","display_name":"Jade","source_kind":"native","resource_state":"valid"}],
            "hats":[{"id":"hat:","kind":"auto","resource_state":"valid"},
                {"id":"hat:None","kind":"none","resource_state":"valid"},
                {"id":"hat:Baseballcap","kind":"native","config_value":"Baseballcap","resource_state":"valid"},
                {"id":"hat:Citrus","kind":"custom","display_name":"Citrus","config_value":"Hat_Citrus","resource_state":"valid"}],
            "selection":{"entries":(["a","b"].map(|id|json!({"entry_id":id,"chef_ref":{"kind":"known","chef_id":id},
                "hat_ref":{"kind":"known","hat_id":"hat:"}})))}}}),
        "colorful_name_ready" => json!(true),
        _ => Value::Null,
    }
}

pub(super) fn host(cx: &App) -> (Submit, async_channel::Receiver<Message>) {
    let (out, requests) = async_channel::unbounded::<Request>();
    let (sender, messages) = async_channel::unbounded();
    // Keep the fixture ordered and off the UI thread. Using the app's
    // executor also lets GPUI drive examples deterministically in tests.
    cx.background_executor()
        .spawn(async move {
            while let Ok(request) = requests.recv().await {
                let value = reply(&request.command, &request.args);
                if sender
                    .send(Message::Reply {
                        id: request.id,
                        result: Ok(value),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    (
        Box::new(move |request| out.try_send(request).is_ok()),
        messages,
    )
}

impl Manager {
    pub(super) fn show_example(
        &mut self,
        page: Page,
        step: &str,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let zoom = self.data("config")["ui_zoom"].clone();
        let guide = self.onboarding.guide.as_ref().expect("tutorial is active");
        let example = self.onboarding.example.get_or_insert_with(|| {
            let (out, messages) = host(cx);
            cx.new(|cx| {
                let mut ui = Self::connected(window, cx, out, messages, self.release_order, false);
                ui.dark = self.dark;
                ui.prefs.sort_modes[0] = "time".into();
                ui.prefs.locale.clone_from(&self.prefs.locale);
                ui.prefs.mode.clone_from(&self.prefs.mode);
                ui.prefs.accent.clone_from(&self.prefs.accent);
                ui.updates.version.clone_from(&self.updates.version);
                let mut config = reply("native_catalog", &Value::Null);
                config["ui_zoom"] = zoom;
                ui.data.insert("config", config);
                ui.data
                    .insert("game", reply("get_dashboard", &Value::Null)["game"].take());
                ui.data
                    .insert("updates", reply("get_mod_updates", &Value::Null));
                for key in [
                    "get_local_mods",
                    "get_level_sets",
                    "get_diy_level_info",
                    "get_maps",
                    "colorful_name_ready",
                ] {
                    ui.data.insert(key, reply(key, &Value::Null));
                }
                ui.name.edit(
                    serde_json::from_value(json!({
                        "name":"Chef","styles":[
                            {"color":0xffa339,"size":40},{"color":0xffa339,"size":40},
                            {"color":0x297aee,"size":40},{"color":0x297aee,"size":40}
                        ]
                    }))
                    .unwrap(),
                );
                ui.reindex(false);
                ui.reindex(true);
                ui
            })
        });
        example.update(cx, |ui, cx| {
            ui.onboarding.target = Some(guide.target.clone());
            ui.close_menu(window, cx);
            ui.chef.close_fitting();
            if ui.page != page {
                if page == Page::Chefs {
                    let snapshot = reply("open_diychef_editor", &Value::Null)["snapshot"].take();
                    ui.chef_snapshot(snapshot, window, cx);
                }
                ui.navigate(page, window, cx);
            }
            ui.dialog = None;
            ui.expand_package(None);
            match step {
                "mods-online-detail" | "mods-detail-tabs" => ui.open_detail("a", false),
                "mods-detail-version" | "mods-detail-install" => ui.open_detail("a", true),
                "mods-local-card" => ui.expand_package(Some("Kitchen/Assistant.dll".into())),
                "diychef-hats" => ui.select_chef("a".into(), window, cx),
                "diychef-more" => ui.chef_menu("b", window, cx),
                _ => {}
            }
            window.focus(&guide.focus, cx);
            cx.notify();
        });
    }
}

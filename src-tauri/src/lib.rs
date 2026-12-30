// Cargo's rustc-link-arg-tests covers integration tests, not this unit-test harness.
// Reuse Tauri's generated resource (and native search path) only for this harness;
// application binaries already link it through tauri_build.
#[cfg(all(test, target_os = "windows", target_env = "msvc"))]
#[link(name = "resource", kind = "static")]
unsafe extern "C" {}

// Visible branding is independent of the installed executable and bundle identity.
const APP_DISPLAY_NAME: &str = "OC2ModHub";

mod announcements;
mod api_scheduler;
mod app_state;
mod app_update;
mod archive;
// DIYLevel 关卡集的 info 是 Unity AssetBundle，关卡集名/作者/版本只能从里面解析
mod asset_bundle;
mod avatars;
mod bepinex;
mod commands;
mod community;
mod concurrency;
mod config;
mod direct_mod;
mod diy_maintenance;
// 展示用路径归一化：送给前端的路径只从这里出口，不参与 I/O
mod display_path;
mod dns;
mod download;
#[cfg(windows)]
mod elevation;
mod file_check;
mod file_metadata;
mod framework;
mod game;
mod game_state;
mod gitee_community;
mod gitee_webview;
mod github_proxies;
mod github_proxy_runtime;
mod gpui_host;
mod http_diagnostics;
mod http_user_agent;
mod install_guard;
// 地图（DIYLevel 关卡集）的扫描、开关与 ZIP 导入
mod level_sets;
// 关卡集目录的外部变更监听：资源管理器里增删目录后让列表自动刷新
mod directory_watch;
mod level_watch;
mod locale_tag;
mod manager_data;
// 地图仓库源（与 repository_sources 对称：源树、相对路径、Release 刷新）
mod map_sources;
// Release note 里的地图元数据块（`<!-- oc2-map ... -->`）：一个仓库放多张地图时
// 每张地图的信息跟着自己的 Release 走，不再需要一份集中式 TOML
mod file_relation_hash;
mod map_identity;
mod map_level_names;
mod map_note;
mod relation_groups;
mod relation_tables;
// 社区地图发布：GitHub App 网页授权、安装范围查询与 Release / 附件写入
mod map_publish;
// 元数据并行读取的中间层：MOD 的 DLL 与地图的 info 都走它编排
mod metadata_read;
mod mod_changes;
mod mod_config;
mod mod_preview;
mod models;
mod mods;
mod native_notifications;
mod network_policy;
mod providers;
mod recycle_bin;
mod release_cache;
mod releases;
mod repository_readme;
mod repository_sources;
// 系统 Shell 交互：打开目录/URL 与在文件管理器中定位（不硬编码 explorer.exe）
mod shell_open;
mod unity_assets;
mod update_migration;
mod user_paths;
mod webview_download;
// 版本区间语法（`version = ">=1.8,<2"`）：std-only，工具 `tools/oc2-info` 也复用
#[cfg(any(target_os = "macos", test))]
mod user_region;
mod version_range;
#[cfg(any(unix, test))]
mod wine;

use tauri::{Emitter, Manager};
use tauri_plugin_log::{Target, TargetKind};

pub fn run() {
    if std::env::args_os().nth(1).as_deref() == Some(oc2_native::protocol::RENDERER_ARG.as_ref()) {
        oc2_native::run(crate::releases::compare_release_versions, || {
            #[cfg(target_os = "macos")]
            if let Err(error) = app_update::staged::mac_quit::install_renderer() {
                eprintln!("无法为 GPUI 注册 macOS 退出处理：{error}");
            }
        });
        return;
    }
    #[cfg(windows)]
    app_update::staged::windows::run_if_requested();
    install_guard::run_if_requested();
    update_migration::run_if_requested();
    manager_data::run_if_requested();
    #[cfg(windows)]
    if !elevation::complete_handoff() {
        return;
    }
    let _data_session = match manager_data::initialize() {
        Ok(Some(session)) => session,
        Ok(None) => return,
        Err(error) => {
            manager_data::show_startup_error(&error);
            return;
        }
    };
    #[cfg(target_os = "macos")]
    let skip_legacy_migration = _data_session.skip_legacy_migration;
    let allow_legacy_preferences = _data_session.completed_reset_token.is_none();
    let data_startup = _data_session.startup_diagnostics.clone();
    let data_operation_completed = _data_session.completed_operation_diagnostics.clone();
    let data_operation_failure = _data_session.failure_diagnostics.clone();
    let data_helper_failure = _data_session.helper_failure_diagnostics.clone();
    commands::logs::install_panic_logger();
    /*
     * 不再在启动时无条件自提权。
     *
     * 提权会给整个应用带来三个副作用：
     *   1. Windows UIPI 阻止跨完整性级别的 OLE 拖放 —— 提权窗口收不到任何
     *      文件拖放事件（资源管理器是 Medium，本进程是 High）；
     *   2. 每次启动都弹 UAC；
     *   3. 退出时普通权限无法结束自己，更新前必须先让用户手动关闭。
     *
     * 现在改为按需提权：安装器默认 perUser 装到用户目录，游戏 MOD 目录
     * 通常也可直接写入；只有真的遇到「拒绝访问」时，才由前端提示用户
     * 以管理员身份重启（见 `relaunch_as_admin` 命令）。
     */
    let context = tauri::generate_context!();
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            let _ = app.emit("manager-activate", ());
        }))
        .plugin(tauri_plugin_dialog::init());
    // An MSIX package must never expose updater plugin IPCs that can launch an
    // independent installer. Keep the same policy as check/install commands.
    match app_update::distribution::current() {
        Ok(models::AppDistribution::Standalone) => {
            builder = builder.plugin(
                tauri_plugin_updater::Builder::new()
                    .header("User-Agent", http_user_agent::app_user_agent())
                    .expect("valid updater User-Agent")
                    .build(),
            );
        }
        Ok(models::AppDistribution::MicrosoftStore) => {}
        Err(error) => eprintln!("Independent updater disabled: {error}"),
    }
    builder
        .setup(move |app| {
            // Only macOS retains the historical install-directory migration.
            #[cfg(target_os = "macos")]
            let migration = if skip_legacy_migration {
                user_paths::LegacyMigration::None
            } else {
                user_paths::migrate_legacy_root()
            };
            let data_root = user_paths::root()?;
            if allow_legacy_preferences
                && config::existing_config_path(&data_root)
                    .ok()
                    .flatten()
                    .is_some()
            {
                app.manage(gpui_host::PreviousInstall);
            }
            let logs_directory = user_paths::logs_dir()?;
            let history_target = commands::logs::start(&logs_directory, &data_root)?;
            app.handle().plugin(
                tauri_plugin_log::Builder::default()
                    .targets([Target::new(TargetKind::Stdout), history_target])
                    .level(log::LevelFilter::Trace)
                    .level_for("tao", log::LevelFilter::Info)
                    .level_for("tauri_plugin_updater", log::LevelFilter::Off)
                    .build(),
            )?;
            log::info!("{data_startup}");
            if let Some(diagnostic) = &data_operation_completed {
                log::info!("{diagnostic}");
            }
            if let Some(diagnostic) = &data_operation_failure {
                log::warn!("{diagnostic}");
            }
            if let Some(diagnostic) = &data_helper_failure {
                log::warn!("{diagnostic}");
            }
            let state = app_state::AppState::new().map_err(|error| {
                log::error!(
                    "初始化应用状态失败：原因={}",
                    crate::locale_tag::diagnostic_tag(&error)
                );
                std::io::Error::other(error.to_string())
            })?;
            let proxy_config = state.config.clone();
            // Bind the desktop session before exposing state to startup commands.
            proxy_config.bind_dns_region();
            proxy_config.set_source_browser(app.handle().clone());
            let mut provider_changes = state.config.data_selection_changes();
            let provider_events = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while provider_changes.changed().await.is_ok() {
                    let _ = provider_events.emit("data-provider-changed", ());
                }
            });
            app.manage(state.clone());
            state
                .asset_watch
                .sync(app.handle(), &state.config.load_or_default().developer);
            download::preferred_ip::start(app.handle().clone(), proxy_config.clone());
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let mut recovery_changes = state.mod_change_recovery_events.subscribe();
            let mut latest = *recovery_changes.borrow_and_update();
            let recovery_events = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while recovery_changes.changed().await.is_ok() {
                    let current = *recovery_changes.borrow_and_update();
                    let _ = recovery_events.emit("mod-change-recovery-changed", ());
                    if current.1 != latest.1 {
                        let _ = recovery_events.emit("local-mods-changed", ());
                    }
                    latest = current;
                }
            });
            tauri::async_runtime::spawn_blocking(move || {
                if let Ok(_operation) = state.operation.lock() {
                    let _ = mod_changes::guard::try_automatic(&state);
                }
            });
            #[cfg(target_os = "macos")]
            if let Err(error) = app_update::staged::mac_quit::install(app.handle()) {
                log::warn!("无法为 macOS 应用菜单接入安全退出：{error}");
            }
            tauri::async_runtime::spawn(async move {
                if let Err(error) = proxy_config.refresh_proxies().await {
                    log::warn!(
                        "启动代理策略刷新未完成：原因={}，当前会话来源={:?}",
                        crate::locale_tag::diagnostic_tag(&error),
                        proxy_config.data_selection().0,
                    );
                }
            });
            #[cfg(target_os = "macos")]
            match migration {
                user_paths::LegacyMigration::Moved { legacy, target } => log::info!(
                    "已将旧数据目录迁移到新位置：旧={:?}，新={:?}",
                    crate::file_check::log_path(&legacy),
                    crate::file_check::log_path(&target)
                ),
                user_paths::LegacyMigration::Failed {
                    legacy,
                    target,
                    error,
                } => log::warn!(
                    "旧数据目录迁移未完成，继续使用新位置：旧={:?}，新={:?}，分类={:?}，OS码={:?}",
                    crate::file_check::log_path(&legacy),
                    crate::file_check::log_path(&target),
                    error.kind(),
                    error.raw_os_error()
                ),
                user_paths::LegacyMigration::None => {}
            }
            log::info!(
                "{APP_DISPLAY_NAME} started; version={}",
                env!("CARGO_PKG_VERSION")
            );
            if let Ok(executable) = std::env::current_exe() {
                log::info!(
                    "当前运行程序={:?}，数据根={:?}，Rust 日志目录={:?}",
                    crate::file_check::log_path(&executable),
                    crate::file_check::log_path(&data_root),
                    crate::file_check::log_path(&logs_directory)
                );
            }
            match gpui_host::start(app.handle()) {
                Ok(()) => game_state::start_observer(app.handle().clone()),
                Err(error) => {
                    log::error!("无法启动 GPUI 窗口：{error}");
                    commands::system::exit_renderer_session(app.handle().clone(), true);
                }
            }
            Ok(())
        })
        .build(context)
        .expect("error while building tauri application")
        .run(gpui_host::keep_host_alive);
}

/// 当前进程是否已具备管理员权限。
#[cfg(windows)]
pub(crate) fn is_elevated() -> bool {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn IsUserAnAdmin() -> i32;
    }
    unsafe { IsUserAnAdmin() != 0 }
}

#[cfg(not(windows))]
pub(crate) fn is_elevated() -> bool {
    // 非 Windows 没有 UAC；用 euid 判断是否 root。
    #[cfg(unix)]
    {
        // Rust 2024 要求 extern 块自身标 unsafe（旧写法只在 Windows 之外编译，
        // 本机 Windows 检查不到，macOS 目标第一次跑 CI 就会红）。
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        unsafe { geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

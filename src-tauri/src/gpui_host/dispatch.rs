//! Native calls share the web command implementations, including the update
//! gate, filesystem locks, validation, staging and recovery. Arguments are
//! deserialized into the function's Rust types. No script is evaluated.
use super::Output;
use crate::{app_state::AppState, native_notifications};
use oc2_native::protocol::{Message, Request};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Instant;
use tauri::{
    AppHandle, Manager,
    ipc::{Channel, InvokeResponseBody, IpcResponse},
};

fn argument<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(args[key].clone()).map_err(|_| format!("Invalid argument ({key})"))
}

// A byte array represented as individual JSON numbers costs significantly
// more memory than the original PNG. Decode once at the command boundary.
fn png_argument(args: &Value) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let invalid = || "levelPreview.screenshotFailed".to_string();
    let encoded = args["png_base64"].as_str().ok_or_else(invalid)?;
    if encoded.len() > 45 * 1024 * 1024 {
        return Err(invalid());
    }
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| invalid())
}

fn decode(body: InvokeResponseBody) -> Result<Value, String> {
    match body {
        InvokeResponseBody::Json(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        InvokeResponseBody::Raw(bytes) => {
            use base64::Engine;
            Ok(Value::String(
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ))
        }
    }
}

fn encode(value: impl IpcResponse) -> Result<Value, String> {
    decode(value.body().map_err(|e| e.to_string())?)
}

fn progress<T>(output: Output, id: u64) -> Channel<T> {
    Channel::new(move |body| {
        if let Ok(value) = decode(body) {
            let _ = output.send(Message::Progress { id, value });
        }
        Ok(())
    })
}

// Every accepted request owns exactly one terminal reply, even if its
// asynchronous task is cancelled or a worker unwinds.
struct Reply {
    id: u64,
    name: &'static str,
    start: Instant,
    output: Option<Output>,
}

impl Reply {
    fn new(id: u64, output: Output) -> Self {
        Self {
            id,
            name: "unregistered",
            start: Instant::now(),
            output: Some(output),
        }
    }

    // Parse arguments inside the operation so an early `?` still reaches
    // send. Dropping the task continues to use the interruption reply.
    fn blocking(self, operation: impl FnOnce() -> Result<Value, String> + Send + 'static) {
        tauri::async_runtime::spawn_blocking(move || self.send(operation()));
    }

    fn task(self, operation: impl Future<Output = Result<Value, String>> + Send + 'static) {
        tauri::async_runtime::spawn(async move { self.send(operation.await) });
    }

    fn send(mut self, result: Result<Value, String>) {
        let failure = match &result {
            Err(error) => Some(error.as_str()),
            Ok(value) if value["ok"] == false => value["message"].as_str(),
            _ => None,
        };
        if let Some(error) = failure {
            log::warn!(
                "[ipc] GPUI 命令未成功：command={}，tag={}，elapsed_ms={}",
                self.name,
                crate::locale_tag::diagnostic_tag(error),
                self.start.elapsed().as_millis()
            );
        }
        if let Some(output) = self.output.take() {
            let _ = output.send(Message::Reply {
                id: self.id,
                result,
            });
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(output) = self.output.take() {
            log::error!("[ipc] GPUI 命令中断：command={}", self.name);
            let _ = output.send(Message::Reply {
                id: self.id,
                result: Err("common.commandInterrupted".into()),
            });
        }
    }
}

pub(super) fn dispatch(app: AppHandle, request: Request, output: Output) {
    let Request { id, command, args } = request;
    let mut reply = Reply::new(id, output.clone());
    if command != "native_preferences"
        && crate::app_update::staged::requires_current(&command)
        && let Err(error) = app.state::<AppState>().app_updates.ensure_current()
    {
        reply.send(Err(error));
        return;
    }

    macro_rules! arg {
        (state) => {
            app.state::<AppState>()
        };
        (app) => {
            app.clone()
        };
        (progress) => {
            progress(output.clone(), id)
        };
        (png_base64) => {
            png_argument(&args)?
        };
        ($key:ident) => {
            argument(&args, stringify!($key))?
        };
    }
    macro_rules! response {
        (result, $result:expr) => {
            encode($result?)
        };
        (value, $result:expr) => {
            encode($result)
        };
    }
    macro_rules! run {
        (blocking, $kind:ident, $call:expr) => {
            reply.blocking(move || response!($kind, $call))
        };
        (task, $kind:ident, $call:expr) => {
            reply.task(async move { response!($kind, $call.await) })
        };
    }

    // Keep the names and argument order checked against actual command
    // signatures. A missing Option is decoded from null, like the web client.
    macro_rules! routes {
        ($($mode:ident $kind:ident $module:ident $(:: $sub:ident)? => $name:ident($($arg:ident),*);)*) => {
            match command.as_str() {
                $(stringify!($name) => {
                    reply.name=stringify!($name);
                    run!($mode, $kind, crate::$module $(::$sub)? ::$name($(arg!($arg)),*))
                },)*
                "show_system_notification" => {
                    reply.name="show_system_notification";
                    run!(task, value, native_notifications::submit(app.clone(),arg!(body),arg!(foreground)))
                },
                "native_preferences" => {
                    reply.name="native_preferences";
                    run!(blocking,result,super::profile::preferences(&app,&args))
                },
                _ => reply.send(Err("Unknown native command".into())),
            }
        }
    }
    routes! {
        blocking result gpui_host::catalog => native_catalog(state);
        task result gpui_host::document => native_document_image(url);
        blocking result gpui_host::map_status => native_map_status(state, installed);
        blocking result gpui_host::publish => native_publish_rules(metadata, version);
        task result gpui_host::thumbnails => native_chef_thumbnail(state, session_id, chef_id, hat_id);
        task result gpui_host::catalog => native_refresh_sources(state, source_id, force, progress);
        task result commands::mod_changes => evaluate_mod_changes(state, subjects);
        task result commands::mod_changes => preview_mod_install_note(state, repository_id);
        task result commands::mod_changes => plan_mod_changes(state, request);
        task result commands::mod_changes => prepare_mod_changes(state, plan_id, progress);
        task result commands::mod_changes => execute_mod_changes(app, state, plan_id, recovery_approval, progress);
        task result commands::mod_changes => cancel_mod_changes(state, plan_id);
        task result commands::mod_changes => get_mod_change_recoveries(state);
        task result commands::mod_changes => pause_mod_change_recovery(state, transaction_id, revision);
        task result commands::mod_changes => retry_mod_change_recovery(state, transaction_id, revision);
        task result commands::mod_changes => abandon_mod_change_recovery(state, transaction_id, revision, high_risk);
        task result commands::diy_maintenance => inspect_diy_maintenance(state, repair);
        task result commands::diy_maintenance => repair_diy_levels(app, state, request, progress);
        task result commands::diy_maintenance => backup_diy_savefiles(state, revision);
        task result commands::dashboard => get_dashboard(state);
        task result commands::dashboard => get_local_mods(app, state);
        blocking value download::preferred_ip => get_preferred_ip_status();
        blocking value download::preferred_ip => restart_preferred_ip_benchmark();
        task result commands::diychef_editor => open_diychef_editor(app, state, generation, target_id);
        task result commands::diychef_editor => migrate_diychef_resources(state, generation, target_id);
        task result commands::diychef_editor => initialize_diychef_config(state, session_id, expected_revision);
        task result commands::diychef_editor => validate_diychef_draft(state, session_id, draft);
        task result commands::diychef_editor => save_diychef_config(state, session_id, draft);
        task result commands::diychef_editor => delete_diychef_resource(state, session_id, chef_id);
        task result commands::diychef_preview => get_diychef_preview(state, session_id, chef_id, hat_id);
        task result commands::diychef_preview => read_diychef_preview_asset(state, session_id, asset_id);
        task result commands::diychef_preview => clear_diychef_cache();
        task result commands::diychef_thumbnail => diychef_thumbnail_cache(key, png, partial);
        task result commands::diychef_thumbnail => get_diychef_preview_fingerprint(state, session_id, chef_id, hat_id);
        blocking value commands::dashboard => rebind_local_mods(state, installed);
        blocking value commands::dashboard => get_mod_updates(state, installed);
        blocking result commands::settings => get_config(state);
        blocking value commands::settings => get_install_language();
        task result commands::cache => get_cache_usage(state);
        task result commands::cache => clear_cache(state);
        blocking result commands::manager_data => get_manager_data_directory();
        blocking result commands::manager_data => open_manager_data_directory();
        task result commands::manager_data => clear_all_config(state, locale);
        task result commands::manager_data => migrate_manager_data(state, parent_directory, locale);
        task result commands::logs => list_log_files(kind);
        task result commands::logs => read_log(kind, id);
        task result commands::logs => copy_log_file(kind, id);
        task result commands::logs => clear_log(kind, id);
        task result commands::logs => write_frontend_log(level, message);
        blocking value commands::logs => record_ipc_failure(command, elapsed_ms, rejected, tag);
        blocking value commands::logs => record_file_drop(result, update_stage, file_type, count);
        blocking result commands::mods_local => save_mod_note(state, dll_file, note);
        task result commands::mods_local => install_local_mod(state, source_path);
        task result direct_mod => install_online_mod(app, state, url);
        task result mod_preview::commands => analyze_mod_source(state, source, progress);
        task result mod_preview::commands => confirm_mod_install(state, preview_id);
        blocking result mod_preview::commands => cancel_mod_preview(state, preview_id);
        task result commands::mods_local => uninstall_local_mod(state, dll_file, allow_unmanaged, duplicate_only);
        task result commands::mods_local => uninstall_mod_dll(state, dll_file, package_id);
        task result commands::recycle => get_mod_recycle_bin(state, app);
        task result commands::recycle => restore_recycled_mod(state, id);
        task result commands::recycle => delete_recycled_mod(state, id);
        task result commands::recycle => delete_all_recycled_mods(state);
        blocking result commands::mods_local => toggle_local_mod(state, dll_file, enabled);
        blocking result commands::mods_local => toggle_local_mod_package(state, package_id, enabled);
        blocking result commands::mods_local => set_all_local_mods_enabled(state, enabled);
        blocking result commands::settings => save_settings(app, state, patch);
        task result commands::settings => refresh_github_proxies(app, state);
        blocking result commands::settings => save_tokens(state, patch);
        blocking result commands::game => detect_game(state);
        blocking value commands::game => check_crossover_running();
        blocking result commands::game => set_game_path(state, path);
        blocking result commands::game => reset_game_path(state);
        task result commands::mod_repository_releases => refresh_mod_repository(state, repository_id, force);
        blocking result commands::relations => sync_dependency_snapshots(state);
        task result community::commands => refresh_community_repositories(app, state, provider);
        blocking value community::commands => cancel_community_search(state, provider);
        task result map_publish::authorization => start_publish_authorization(state, provider, force_authorize);
        task result map_publish::authorization => poll_publish_authorization(state, provider);
        blocking value map_publish::authorization => cancel_publish_authorization();
        blocking value map_publish::session => map_publish_state(state, provider);
        task result map_publish::session => check_publish_session(state, provider);
        task result map_publish::session => sign_out_map_publish(state, provider);
        task result map_publish::repositories => list_publish_repositories(state, provider);
        task result map_publish::releases => list_publish_releases(state, provider, owner, repository);
        task result map_publish::releases => save_publish_release(state, request);
        task result map_publish::releases => delete_publish_release(state, request);
        task result map_publish::assets => upload_publish_asset(state, request, progress);
        task result map_publish::assets => delete_publish_asset(state, provider, tag, owner, repository, asset_id);
        task result map_publish::zip => inspect_publish_zip(path);
        task result map_publish::zip => stage_publish_zip(state, path, file_name);
        task result repository_readme => get_repository_readme(state, repository_id, request_id);
        blocking value repository_readme => cancel_repository_readme(state, request_id);
        blocking result commands::mod_repository_releases => get_repository_releases(state, repository_id);
        task result commands::bepinex => install_bepinex(state, reinstall, provider, progress);
        blocking result commands::bepinex => repair_native_bepinex_overlay(state);
        task result commands::bepinex => uninstall_bepinex(state);
        task result commands::bepinex => backup_bepinex(state);
        task result commands::bepinex => restore_bepinex(state, backup_path);
        task result commands::bepinex => delete_bepinex_backup(state, backup_path);
        task result commands::mod_repository_install => install_mod_repository(state, repository_id, tag, asset_name, asset_proxy_mode, asset_proxy_id, preview_only, locale, progress);
        blocking result commands::download => cancel_download();
        blocking result commands::download => control_download_race(id, action, source);
        task result commands::mod_repository_install => uninstall_repository(state, repository_id);
        blocking result commands::mod_repositories => export_mod_repositories(state, ids);
        blocking result commands::mod_repositories => export_mod_repositories_to_file(state, path, ids);
        blocking result commands::mod_repositories => copy_mod_repositories(state, ids);
        blocking result commands::clipboard => read_clipboard();
        blocking result commands::clipboard => copy_text(text);
        task result commands::clipboard => copy_image(png_base64);
        task result commands::colorful_name => colorful_name_ready(state);
        task result commands::colorful_name => push_colorful_name(state, name);
        blocking result commands::mod_repositories => preview_mod_repository_import(state, text);
        blocking result commands::mod_repositories => import_mod_repositories(state, text, conflict);
        task result commands::repository_sources => clear_repository_source_cache(state, source_ids);
        task result commands::repository_sources => import_repository_source(state, source_id, source_url, builtin_fallback, force);
        blocking result commands::repository_sources => save_repository_source(state, id, nickname, url, nickname_i18n);
        blocking result commands::repository_sources => save_repository_sources(state, sources);
        blocking result commands::repository_sources => delete_repository_source(state, id);
        blocking result commands::repository_sources => reorder_repository_sources(state, ids);
        blocking result commands::mod_repositories => save_mod_repository(state, patch);
        blocking result commands::mod_repositories => delete_mod_repository(state, repository_id);
        blocking result commands::game => launch_normal(state);
        task result commands::game => stop_game(app, state);
        blocking result commands::game => refresh_game_state(app, state);
        blocking result commands::game => launch_no_mod(state);
        blocking result commands::game => restore_mod(state);
        blocking result commands::game => switch_winhttp(state, enabled);
        blocking result commands::paths => open_game_directory(state);
        blocking result commands::paths => open_mod_directory(state);
        blocking result commands::paths => open_bepinex_directory(state);
        task result commands::avatars => get_repository_avatars(state, owners);
        blocking result commands::avatars => clear_repository_avatars(state);
        task result commands::diy_level => get_diy_level_info(state);
        task result commands::levels => get_level_sets(app, state);
        blocking value commands::levels => get_level_compression_progress();
        task result commands::levels => inspect_level_common_cleanup(state);
        task result commands::levels => apply_level_common_cleanup(state, revision);
        blocking result commands::levels => get_level_compression_recoveries(state);
        task result commands::levels => retry_level_compression_recovery(state, recovery_id);
        task result commands::levels => ignore_level_compression_recovery(state, recovery_id);
        task result commands::levels => get_level_set_preview(state, dir_name, enabled);
        task result commands::levels => get_level_preview_detail(state, dir_name, enabled, index, part);
        blocking result commands::levels => set_level_set_enabled(state, dir_name, enabled);
        blocking result commands::levels => set_all_level_sets_enabled(state, enabled);
        task result commands::drop_source => classify_drop_source(path);
        task result commands::map_install => import_level_sets(app, state, zip_path, selected, origin);
        blocking result commands::levels => open_level_set_directory(state, dir_name, enabled);
        task result commands::levels => delete_level_set(state, dir_name, enabled);
        task result commands::levels => flatten_level_sets(state, dry_run);
        blocking result commands::levels => clear_level_set_cache();
        blocking result commands::developer => change_developer_source(app, state, source, remove_id);
        task result commands::developer => probe_developer_source(state, source);
        task result commands::developer => refresh_developer_source(state, id);
        blocking result commands::maps => get_maps(state);
        task result commands::maps => discover_map_sources(state, map_id, pass_id, force);
        blocking value api_scheduler => set_repository_api_focus(prefer_mods);
        task result commands::maps => refresh_map_sources(state, pass_id, force, source_id, progress);
        task result commands::maps => refresh_map_releases(state, map_id, force, pass_id);
        task result commands::map_install => stage_map_release(app, state, map_id, tag, asset_name, locale, catalog_preview, progress);
        task result commands::map_install => stage_map_source(app, state, source, progress);
        blocking result commands::map_install => discard_map_source(state, path);
        task result commands::diy_level => set_diy_level_enabled(state, enabled);
        task result commands::diy_level => open_diy_level_directory(state);
        task result commands::diy_level => backup_diy_level(state);
        task result commands::diy_level => restore_diy_level(state, backup_path);
        task result commands::diy_level => delete_diy_level_backup(state, backup_path);
        task result commands::diy_level => uninstall_diy_level(state);
        blocking result commands::mod_settings => open_mod_file_location(state, dll_file, exact);
        blocking result commands::mod_settings => open_mod_logs_directory(state, dll_file);
        blocking result commands::mod_settings => read_mod_config(state, dll_file);
        blocking result commands::mod_settings => save_mod_config(state, dll_file, revision, content);
        blocking result commands::mod_settings => read_bepinex_config(state);
        blocking result commands::mod_settings => save_bepinex_config(state, revision, content);
        blocking result commands::paths => open_backup_directory(state, backup_path);
        blocking result commands::system => open_external_page(url);
        task value commands::announcements => get_announcements(language, fresh);
        blocking result commands::update => open_release_page(url);
        blocking result commands::update => get_app_distribution();
        blocking result commands::update => open_app_update_website();
        blocking result commands::update => open_update_repository(state, version);
        task result commands::system => exit_app(app, state);
        blocking result commands::settings => reset_ui(state);
        blocking result commands::system => permission_status(state);
        blocking value commands::system => refresh_user_region(state);
        task result commands::system => probe_startup_source(state);
        blocking value commands::system => cancel_startup_probe();
        task result commands::system => relaunch_as_admin(state);
        task result commands::update => check_app_update(app, state, force, progress, region);
        task result commands::update => stage_app_update(app, state, channel, progress, progress);
        task result commands::update => open_app_update_website_and_exit(app, state);
        task result commands::system => apply_staged_app_update(app, state, locale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    #[test]
    fn clipboard_images_use_a_single_encoded_buffer() {
        assert_eq!(
            png_argument(&json!({"png_base64":"AAEC"})).unwrap(),
            vec![0, 1, 2]
        );
        assert!(png_argument(&json!({"png_base64":"<invalid>"})).is_err());
        assert!(png_argument(&json!({})).is_err());
    }

    #[test]
    fn request_completes_once_even_if_a_task_is_dropped() {
        let (tx, rx) = mpsc::channel();
        Reply::new(1, tx.clone()).send(Ok(json!({"ok":true})));
        drop(Reply::new(2, tx));
        assert!(matches!(
            rx.recv().unwrap(),
            Message::Reply {
                id: 1,
                result: Ok(_)
            }
        ));
        assert!(matches!(
            rx.recv().unwrap(),
            Message::Reply {
                id: 2,
                result: Err(_)
            }
        ));
        assert!(rx.recv().is_err());
    }

    #[test]
    fn invalid_arguments_complete_both_kinds_of_request_exactly_once() {
        use std::time::Duration;

        let invalid = || {
            let args = json!({"token":"secret-value"});
            let number = argument::<u64>(&args, "token")?;
            Ok(json!(number))
        };
        let (tx, rx) = mpsc::channel();
        Reply::new(1, tx.clone()).blocking(invalid);
        Reply::new(2, tx).task(async move { invalid() });
        let mut ids = Vec::new();
        let timeout = Duration::from_secs(5);
        for _ in 0..2 {
            let Message::Reply { id, result } = rx.recv_timeout(timeout).unwrap() else {
                panic!("expected a command reply");
            };
            assert_eq!(result.unwrap_err(), "Invalid argument (token)");
            ids.push(id);
        }
        ids.sort_unstable();
        assert_eq!(ids, [1, 2]);
        assert_eq!(
            rx.recv_timeout(timeout).unwrap_err(),
            mpsc::RecvTimeoutError::Disconnected
        );
    }

    #[test]
    fn missing_options_and_invalid_inputs_have_distinct_results() {
        let args = json!({"token":"secret-value"});
        assert_eq!(argument::<Option<String>>(&args, "region").unwrap(), None);
        assert_eq!(
            argument::<u64>(&args, "token").unwrap_err(),
            "Invalid argument (token)"
        );
        assert!(argument::<bool>(&args, "enabled").is_err());
    }
}

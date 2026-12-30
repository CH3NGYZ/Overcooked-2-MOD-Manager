use super::*;
use crate::{app_state::AppState, commands::logs, user_paths};
use serde_json::json;
use std::{fs, path::Path, time::Duration};

const FIXTURE: &str = "OC2_GPUI_LIFECYCLE_FIXTURE";
const SCENARIO: &str = "OC2_GPUI_LIFECYCLE_SCENARIO";
const CASE: &str = "gpui_host::lifecycle_tests::isolated_host_fixture";
const CRASH: i32 = 0xC000_0409_u32 as i32;

fn fixture_command() -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        CASE,
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    command
}

fn run_fixture(root: &Path, scenario: &str) -> std::process::Output {
    fixture_command()
        .env(FIXTURE, root)
        .env(SCENARIO, scenario)
        .env("LOCALAPPDATA", root.parent().unwrap())
        .env("APPDATA", root.parent().unwrap())
        .output()
        .unwrap()
}

#[test]
fn renderer_wait_ends_the_real_guarded_host_without_a_manager_webview() {
    let directory = tempfile::tempdir().unwrap();
    for (scenario, status) in [("clean", 0), ("crash", 1)] {
        let root = directory
            .path()
            .join(scenario)
            .join(user_paths::DATA_DIRECTORY);
        let result = run_fixture(&root, scenario);
        assert_eq!(result.status.code(), Some(status), "{result:?}");
        let mut crashes = fs::read_dir(root.join("logs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("crash-")
            });
        let report = fs::read_to_string(crashes.next().unwrap()).unwrap();
        assert!(crashes.next().is_none());
        if status == 0 {
            assert!(
                report.is_empty(),
                "normal renderer exit must not be recorded as a crash"
            );
        } else {
            assert!(report.contains("role=gpui-renderer"));
            assert!(report.contains("exit_hex=0xC0000409"));
        }
    }
}

#[test]
#[ignore = "requires a Windows WebView2 desktop and --features tauri/custom-protocol"]
fn old_same_origin_preferences_import_and_survive_reopen() {
    assert!(
        !tauri::is_dev(),
        "run with --features tauri/custom-protocol"
    );
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join(user_paths::DATA_DIRECTORY);
    let result = run_fixture(&root, "preferences");
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    let persisted: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("native-ui.json")).unwrap()).unwrap();
    assert_eq!(persisted["locale"], "ja");
    assert_eq!(persisted["mode"], "light");
    let reopened = run_fixture(&root, "preferences-reopened");
    assert_eq!(reopened.status.code(), Some(0), "{reopened:?}");
}

#[test]
#[ignore = "spawned by the isolated GPUI host tests"]
fn isolated_host_fixture() {
    let root = std::path::PathBuf::from(std::env::var_os(FIXTURE).unwrap());
    let scenario = std::env::var(SCENARIO).unwrap();
    if scenario == "renderer-clean" {
        std::process::exit(0);
    }
    if scenario == "renderer-crash" {
        std::process::exit(CRASH);
    }
    assert!(matches!(
        scenario.as_str(),
        "clean" | "crash" | "preferences" | "preferences-reopened"
    ));
    fs::create_dir_all(&root).unwrap();
    user_paths::freeze_root(user_paths::DataRoot {
        path: root.clone(),
        custom: true,
    })
    .unwrap();
    let mut context = tauri::generate_context!();
    assert!(context.config().app.windows.is_empty());
    assert!(context.config().build.dev_url.is_none());
    context.config_mut().identifier =
        format!("com.ch3ngyz.oc2.validation.{}", uuid::Uuid::new_v4());
    context.config_mut().app.app_directories_override =
        Some(serde_json::from_value(json!(root.join("webview-data"))).unwrap());
    // Report a distinct failure if the host ever stays invisible instead of quitting.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(25));
        std::process::exit(124);
    });
    let code = tauri::Builder::default()
        .any_thread()
        .plugin(tauri_plugin_single_instance::init(|_, _, _| {}))
        .setup(move |app| {
            assert!(app.webview_windows().is_empty());
            match scenario.as_str() {
                "preferences" => exercise_storage(app.handle()),
                "preferences-reopened" => {
                    let saved = profile::preferences(app.handle(), &json!({}))?;
                    assert_eq!(saved["preferences"]["locale"], "ja");
                    assert_eq!(saved["preferences"]["mode"], "light");
                    assert!(app.webview_windows().is_empty());
                    app.handle().exit(0);
                }
                "clean" | "crash" => {
                    logs::start(&root.join("logs"), &root)?;
                    app.manage(AppState::new().map_err(io::Error::other)?);
                    launch(
                        app.handle(),
                        fixture_command().env(SCENARIO, format!("renderer-{scenario}")),
                    )?;
                }
                _ => unreachable!(),
            }
            Ok(())
        })
        .build(context)
        .unwrap()
        .run_return(keep_host_alive);
    // The real lifecycle cases quit via the same guarded process-exit path as production.
    assert!(matches!(
        std::env::var(SCENARIO).unwrap().as_str(),
        "preferences" | "preferences-reopened"
    ));
    assert_eq!(code, 0);
}

fn exercise_storage(app: &AppHandle) {
    use tauri::{WebviewUrl, WebviewWindowBuilder, webview::PageLoadEvent};

    let (ready, seeded) = mpsc::channel();
    let writer = WebviewWindowBuilder::new(app, "fixture-legacy-storage", WebviewUrl::App("native-profile.html".into()))
        .visible(false)
        .on_page_load(move |window, page| {
            if page.event() == PageLoadEvent::Finished {
                assert_eq!(page.url().as_str(), "http://tauri.localhost/native-profile.html");
                let ready = ready.clone();
                window.eval_with_callback(
                    "(() => { localStorage.setItem('oc2-locale', 'ja'); localStorage.setItem('oc2-theme-mode', 'dark'); localStorage.setItem('unrelated-demo', 'must-not-import'); return true; })()",
                    move |value| { let _ = ready.send(value); },
                ).unwrap();
            }
        })
        .build()
        .unwrap();
    let handle = app.clone();
    std::thread::spawn(move || {
        assert_eq!(
            seeded.recv_timeout(Duration::from_secs(10)).unwrap(),
            "true"
        );
        writer.destroy().unwrap();
        assert!(profile::preferences(&handle, &json!({})).unwrap()["preferences"].is_null());
        handle.manage(PreviousInstall);
        let mut imported =
            profile::preferences(&handle, &json!({})).unwrap()["preferences"].clone();
        assert_eq!(imported["locale"], "ja");
        assert_eq!(imported["mode"], "dark");
        assert!(!imported.to_string().contains("must-not-import"));
        imported["mode"] = json!("light");
        profile::preferences(&handle, &json!({"save":imported})).unwrap();
        assert_eq!(
            profile::preferences(&handle, &json!({})).unwrap()["preferences"],
            imported
        );
        assert!(handle.webview_windows().is_empty());
        handle.exit(0);
    });
}

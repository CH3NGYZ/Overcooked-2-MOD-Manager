use super::*;
use crate::commands::logs::{History, MAX_RUST_BYTES};
use oc2_native::protocol::{CatalogDetailKind, CatalogDetailStage, read_frame, write_frame};
use std::io::Read;
use std::process::{Command, Stdio};

const FIXTURE: &str = "OC2_RENDERER_CRASH_TEST_MODE";
const CHILD_CASE: &str = "commands::logs::crash::tests::renderer_child_fixture";
#[cfg(windows)]
const FAILURE: i32 = 0xC000_0409_u32 as i32;
#[cfg(not(windows))]
const FAILURE: i32 = 9;

#[test]
#[ignore = "spawned by the crash-log tests"]
fn renderer_child_fixture() {
    let mode = std::env::var(FIXTURE).unwrap();
    match mode.as_str() {
        "detail" | "clean" => {
            let mut output = io::stdout().lock();
            // Separate the fixture frames from the libtest progress line.
            std::io::Write::write_all(&mut output, b"\n").unwrap();
            for (kind, stage) in [
                (CatalogDetailKind::Mod, CatalogDetailStage::Expand),
                (CatalogDetailKind::Map, CatalogDetailStage::SelectInstall),
            ] {
                write_frame(
                    &mut output,
                    &CatalogDetailTrace { kind, stage }.into_request(),
                )
                .unwrap();
            }
        }
        "plain" => {}
        mode => panic!("unknown fixture mode: {mode}"),
    }
    std::process::exit(if mode == "clean" { 0 } else { FAILURE });
}

fn spawn(mode: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            CHILD_CASE,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(FIXTURE, mode)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn collect_detail(child: &mut Child) -> RendererCrash {
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let mut state = RendererCrash::default();
    for line in output.lines().filter(|line| line.starts_with('{')) {
        let request = read_frame::<Request>(&mut line.as_bytes()).unwrap();
        assert!(state.observe(&request));
    }
    state
}

#[test]
fn renderer_wait_records_abnormal_exit_with_only_latest_received_detail() {
    let temp = tempfile::tempdir().unwrap();
    let mut history = History::start(temp.path(), MAX_RUST_BYTES, "").unwrap();
    let entries = history.list(LogKind::Crash).unwrap();
    let id = &entries[0].id;
    let mut child = spawn("detail");
    let pid = child.id();
    let mut state = collect_detail(&mut child);
    assert_eq!(
        state.latest.as_ref().unwrap().1.stage,
        CatalogDetailStage::SelectInstall
    );
    let mut malformed = CatalogDetailTrace {
        kind: CatalogDetailKind::Mod,
        stage: CatalogDetailStage::SelectInfo,
    }
    .into_request();
    malformed.args["title"] = serde_json::json!("not part of the allowlist");
    assert!(state.observe(&malformed));
    let status = state
        .wait_with(&mut child, |report| {
            history.append(LogKind::Crash, report.as_bytes())
        })
        .unwrap();
    assert_eq!(status.code(), Some(FAILURE));
    let report = history.read(LogKind::Crash, id).unwrap().content;
    assert!(report.starts_with('['));
    assert!(report.contains(&format!("role=gpui-renderer pid={pid} host_pid=")));
    assert!(report.contains(concat!(" version=", env!("CARGO_PKG_VERSION"))));
    assert!(report.contains("last_received_detail: kind=Map stage=SelectInstall received_at="));
    assert!(!report.contains("kind=Mod"));
    assert!(!report.contains("allowlist"));
    #[cfg(windows)]
    assert!(report.contains("exit_code=-1073740791 exit_hex=0xC0000409"));
}

#[test]
fn renderer_wait_does_not_write_for_clean_exit_and_accepts_missing_detail() {
    let temp = tempfile::tempdir().unwrap();
    let mut history = History::start(temp.path(), MAX_RUST_BYTES, "").unwrap();
    let id = history.list(LogKind::Crash).unwrap().remove(0).id;
    let mut clean = spawn("clean");
    let state = collect_detail(&mut clean);
    assert!(
        state
            .wait_with(&mut clean, |_| panic!("clean exit must not write"))
            .unwrap()
            .success()
    );
    assert!(
        history
            .read(LogKind::Crash, &id)
            .unwrap()
            .content
            .is_empty()
    );
    assert_eq!(history.list(LogKind::Crash).unwrap().len(), 1);

    let mut child = spawn("plain");
    let state = collect_detail(&mut child);
    assert_eq!(
        state
            .wait_with(&mut child, |report| history
                .append(LogKind::Crash, report.as_bytes()))
            .unwrap()
            .code(),
        Some(FAILURE)
    );
    assert!(
        history
            .read(LogKind::Crash, &id)
            .unwrap()
            .content
            .contains("last_received_detail: none")
    );
}

#[test]
fn renderer_wait_preserves_status_if_crash_log_write_fails() {
    let mut child = spawn("plain");
    let state = collect_detail(&mut child);
    let mut attempted = false;
    let status = state
        .wait_with(&mut child, |_| {
            attempted = true;
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
    assert!(attempted);
    assert_eq!(status.code(), Some(FAILURE));
}

#[test]
fn host_panic_log_omits_payload_and_keeps_bounded_backtrace() {
    const MODE: &str = "OC2_HOST_PANIC_TEST_LOGS";
    const CASE: &str =
        "commands::logs::crash::tests::host_panic_log_omits_payload_and_keeps_bounded_backtrace";
    if let Some(directory) = std::env::var_os(MODE) {
        let directory = Path::new(&directory);
        let _target = crate::commands::logs::start(directory, directory).unwrap();
        crate::commands::logs::install_panic_logger();
        panic!("test payload control: not for disk");
    }
    let temp = tempfile::tempdir().unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--nocapture", "--test-threads=1"])
        .env(MODE, temp.path())
        .output()
        .unwrap();
    assert!(!result.status.success());
    let directory = std::fs::read_dir(temp.path()).unwrap();
    let path = directory
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("crash-")
        })
        .unwrap();
    let report = std::fs::read_to_string(path).unwrap();
    assert!(report.contains("[panic] role=host pid="));
    assert!(report.contains("source=tests.rs:"));
    assert!(report.contains("backtrace (symbols only):\n   0:"));
    assert!(!report.contains("test payload control"));
    assert!(report.len() < 17_000);
}

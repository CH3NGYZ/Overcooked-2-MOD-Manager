//! The selected folder only signals a refresh. Metadata and ZIPs still use loopback HTTP.
use crate::directory_watch::{DirectoryWatcher, RootScope};
use crate::models::DeveloperSettings;
use notify::Event;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub(crate) struct AssetWatcher(DirectoryWatcher<Vec<(String, String)>>);

fn local_folder(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        && (!cfg!(windows)
            || !path
                .to_string_lossy()
                .replace('/', "\\")
                .starts_with("\\\\"))
}

pub(crate) fn validate_directory(raw: &str) -> Result<(), String> {
    let path = Path::new(raw);
    if local_folder(path) && path.is_dir() {
        Ok(())
    } else {
        Err("source.invalidWatchDirectory".into())
    }
}

impl AssetWatcher {
    pub(crate) fn sync(&self, app: &AppHandle, settings: &DeveloperSettings) {
        let app = app.clone();
        self.watch(settings, move |ids, reattach| {
            if reattach {
                // The old worker is joined by stop(), so never reattach on that worker.
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let state = app.state::<crate::app_state::AppState>();
                    if let Ok(_guard) = state.operation.lock() {
                        state.asset_watch.0.stop();
                        state
                            .asset_watch
                            .sync(&app, &state.config.load_or_default().developer);
                    }
                });
            }
            let _ = app.emit("developer-assets-changed", ids);
        });
    }

    pub(super) fn watch(
        &self,
        settings: &DeveloperSettings,
        mut emit: impl FnMut(Vec<String>, bool) + Send + 'static,
    ) {
        let mut roots = Vec::new();
        let mut keys = Vec::new();
        for source in &settings.sources {
            let root = PathBuf::from(&source.watch_directory);
            if !settings.enabled || !source.enabled || !local_folder(&root) {
                continue;
            }
            let Ok((url, _)) = super::endpoints(source) else {
                continue;
            };
            let Ok(name) = crate::providers::repository_file_name(url.path()) else {
                continue;
            };
            roots.push(root);
            keys.push((source.id.clone(), name));
        }
        if roots.is_empty() {
            self.0.stop();
            return;
        }
        let scopes: Vec<_> = roots
            .iter()
            .cloned()
            .map(RootScope::for_directory)
            .collect();
        let guards: Vec<_> = scopes.iter().flat_map(RootScope::guards).collect();
        // Project each notification to affected source IDs before the shared quiet window.
        self.0.watch(
            keys.clone(),
            roots,
            &guards,
            None,
            move |event| project_event(event, &scopes, &keys),
            move |_, mut batch| {
                let reattach = batch.iter().any(|path| path.as_os_str().is_empty());
                batch.retain(|path| !path.as_os_str().is_empty());
                emit(
                    batch
                        .into_iter()
                        .map(|id| id.to_string_lossy().into_owned())
                        .collect(),
                    reattach,
                );
            },
        );
    }
}

pub(super) fn project_event(
    event: &mut Event,
    scopes: &[RootScope],
    keys: &[(String, String)],
) -> bool {
    let mut hits = Vec::new();
    for (scope, (id, metadata)) in scopes.iter().zip(keys) {
        // Writing an unrelated file can also update its parent directory's timestamp.
        if event.need_rescan()
            || event
                .paths
                .iter()
                .any(|path| scope.topology_changed(path, event.kind))
        {
            hits.push(PathBuf::new());
            hits.push(PathBuf::from(id));
        } else if event
            .paths
            .iter()
            .filter_map(|p| scope.content(p))
            .any(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                    || path.file_name().is_some_and(|name| {
                        name.eq_ignore_ascii_case(std::ffi::OsStr::new(metadata))
                    })
            })
        {
            hits.push(PathBuf::from(id));
        }
    }
    event.paths = hits;
    !event.paths.is_empty()
}

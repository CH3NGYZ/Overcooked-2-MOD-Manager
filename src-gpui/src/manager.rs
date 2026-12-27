use crate::{
    client,
    locale::{LABELS, translate},
    protocol::{Message, Request},
};
use gpui_kit::{
    component::{
        Theme, ThemeMode,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        scroll::ScrollableElement,
    },
    prelude::*,
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc};

mod announcements;
mod benchmark;
mod catalog;
mod catalog_status;
mod changes;
mod chef_draft;
mod chefs;
mod chrome;
mod config_editor;
mod controls;
mod demo;
mod documents;
mod downloads;
mod exit;
mod forms;
mod framework;
mod game;
mod imports;
#[cfg(all(test, feature = "visual-check"))]
mod interaction_tests;
mod inventory_refresh;
mod levels;
mod menu;
mod motion;
mod notifications;
mod onboarding;
mod overview;
mod popup;
mod portrait;
use popup::Panel;
mod profile;
pub use profile::migrate_profile;
mod publish;
mod raster;
pub use raster::document_image;
mod refresh;
mod relations;
mod rename;
mod settings;
mod shortcuts;
mod sources;
mod startup;
mod storage;
mod tutorial;
use tutorial::TutorialTarget;
mod utilities;
#[cfg(feature = "visual-check")]
mod visual;
#[cfg(feature = "visual-check")]
pub use visual::visual_check;

type Cx<'a> = Context<'a, Manager>;
use controls::DialogKind;
// Generate grid thumbnails alongside the session assets in the host. Only the
// selected, interactive portrait needs to transfer its mesh to the UI process.
pub fn render_thumbnail(
    scene: &Value,
    read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    portrait::Scene::read(scene, read)?.render(-22.)
}

type Submit = Box<dyn Fn(Request) -> bool + Send>;
type Handler = Rc<dyn Fn(&mut Manager, &mut Window, &mut Cx)>;
type Completion = Box<dyn FnOnce(&mut Manager, Result<Value, String>, &mut Window, &mut Cx)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Overview,
    OnlineMods,
    LocalMods,
    OnlineMaps,
    LocalMaps,
    Rename,
    Chefs,
    Tools,
    Settings,
    Publish,
    Sources,
    Recovery,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Preferences {
    locale: String,
    mode: String,
    accent: String,
    names: Vec<rename::Draft>,
    read_announcements: Vec<String>,
    sort_modes: [String; 2],
    publish_provider: String,
    collapsed: HashMap<String, std::collections::BTreeSet<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Retirement {
    Reply,
    Exclusive,
}

struct Pending {
    command: &'static str,
    callback: Completion,
    progress: Value,
    retired: Option<Retirement>,
}

pub(crate) struct Manager {
    out: Submit,
    next: u64,
    pending: HashMap<u64, Pending>,
    latest: HashMap<&'static str, u64>,
    page: Page,
    page_motion: u64,
    modal_echo: Option<controls::ModalEcho>,
    drawer_echo: Option<catalog::DrawerEcho>,
    page_scroll: ScrollHandle,
    diy_first: bool,
    framework_provider: Option<&'static str>,
    prefs: Preferences,
    dark: bool,
    icon: Arc<Image>,
    data: HashMap<&'static str, Value>,
    game_revision: u64,
    game_pending: bool,
    release_order: crate::ReleaseOrder,
    online: [catalog::online::Index; 2],
    selected_sources: [HashMap<String, String>; 2],
    readme: Option<String>,
    avatars: catalog::avatars::Avatars,
    rescan_requested: bool,
    inventory_refresh: inventory_refresh::InventoryRefresh,
    prefs_dirty: bool,
    settings_edits: settings::Edits,
    exit_after_save: Option<exit::Exit>,
    window_active: bool,
    notifications: notifications::Notifications,
    status: String,
    transfer: Option<downloads::Transfer>,
    error: bool,
    button_id: Cell<usize>,
    dialog: Option<controls::Dialog>,
    menu: Option<menu::Menu>,
    menu_echo: Option<menu::MenuEcho>,
    popup: Option<popup::Popup>,
    config_editor: Option<config_editor::Editor>,
    search: Entity<InputState>,
    changes: changes::Changes,
    filter: String,
    catalog_scope: String,
    expanded: Option<String>,
    detail: catalog::Detail,
    cards: catalog::Expansion,
    recycle_files: std::collections::HashSet<String>,
    name: rename::Editor,
    chef: chefs::Editor,
    preview: Option<levels::Preview>,
    updates: startup::Updates,
    onboarding: onboarding::Onboarding,
    refresh: refresh::Refresh,
    relations: relations::Relations,
    publish: publish::Publisher,
}

// Keep canonical paths for host calls, but show ordinary drive and UNC paths.
fn display_path(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).into()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or_default()
}

impl Manager {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Cx,
        release_order: crate::ReleaseOrder,
    ) -> Self {
        let (out, messages) = client::connect();
        Self::with_client(
            window,
            cx,
            Box::new(move |request| out.send(request).is_ok()),
            messages,
            release_order,
        )
    }

    fn with_client(
        window: &mut Window,
        cx: &mut Cx,
        out: Submit,
        messages: async_channel::Receiver<Message>,
        release_order: crate::ReleaseOrder,
    ) -> Self {
        Self::shortcuts(window, cx);
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.quit(window, cx));
            false
        });
        cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_theme(window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |ui, window, _| {
            ui.window_active = window.is_window_active();
            if ui.window_active
                && !ui.updates.locked
                && ui.data.contains_key("game")
                && !ui.busy("refresh_game_state")
                && !ui.game_pending
                && !ui.exiting()
            {
                ui.load("refresh_game_state");
            }
        })
        .detach();
        let mut this = Self::connected(window, cx, out, messages, release_order, true);
        this.apply_theme(window, cx);
        this.begin_session();
        this
    }

    fn connected(
        window: &mut Window,
        cx: &mut Cx,
        out: Submit,
        messages: async_channel::Receiver<Message>,
        release_order: crate::ReleaseOrder,
        close_on_disconnect: bool,
    ) -> Self {
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.receive(message, window, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            // The host exits only after completing its guarded shutdown.
            if close_on_disconnect {
                cx.update(|_, cx| crate::finish(cx)).ok();
            }
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |ui, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if ui.page != Page::Publish {
                    ui.scroll_to_top();
                }
                if ui.page == Page::Chefs {
                    ui.chef.clear_selected();
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            out,
            next: 0,
            pending: HashMap::new(),
            latest: HashMap::new(),
            page: Page::Overview,
            page_motion: 0,
            modal_echo: None,
            drawer_echo: None,
            page_scroll: ScrollHandle::new(),
            diy_first: false,
            framework_provider: None,
            prefs: Preferences::default(),
            dark: false,
            icon: Arc::new(Image::from_bytes(ImageFormat::Png, crate::ICON.to_vec())),
            data: HashMap::new(),
            game_revision: 0,
            game_pending: false,
            release_order,
            online: Default::default(),
            selected_sources: Default::default(),
            readme: None,
            avatars: Default::default(),
            rescan_requested: false,
            inventory_refresh: Default::default(),
            prefs_dirty: false,
            settings_edits: Default::default(),
            exit_after_save: None,
            window_active: window.is_window_active(),
            notifications: Default::default(),
            status: String::new(),
            transfer: None,
            error: false,
            button_id: Cell::new(0),
            dialog: None,
            menu: None,
            menu_echo: None,
            popup: None,
            config_editor: None,
            search,
            changes: changes::Changes::default(),
            filter: String::new(),
            catalog_scope: String::new(),
            expanded: None,
            detail: Default::default(),
            cards: Default::default(),
            recycle_files: Default::default(),
            name: rename::Editor::new(window, cx),
            chef: chefs::Editor::default(),
            preview: None,
            updates: startup::Updates::default(),
            onboarding: onboarding::Onboarding::default(),
            refresh: refresh::Refresh::default(),
            relations: relations::Relations::default(),
            publish: publish::Publisher::default(),
        }
    }

    fn tr(&self, tag: &str) -> String {
        translate(&self.prefs.locale, tag)
    }

    fn data(&self, key: &str) -> &Value {
        self.data.get(key).unwrap_or(&Value::Null)
    }

    fn call(
        &mut self,
        command: &'static str,
        args: Value,
        callback: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) -> u64 {
        self.call_result(command, args, move |ui, result, window, cx| match result {
            Ok(value) => callback(ui, value, window, cx),
            Err(tag) => {
                if matches!(
                    command,
                    "get_app_distribution" | "check_app_update" | "stage_app_update"
                ) {
                    ui.updates.failure = tag.clone();
                }
                if command == "clear_cache" {
                    ui.load("get_cache_usage");
                }
                ui.report(&tag, true);
            }
        })
    }

    fn call_result(
        &mut self,
        command: &'static str,
        args: Value,
        callback: impl FnOnce(&mut Self, Result<Value, String>, &mut Window, &mut Cx) + 'static,
    ) -> u64 {
        if let Some(id) = self.submit(command, args, Box::new(callback)) {
            return id;
        }
        // The host pipe is closed. Keep this error local.
        self.report_in_app("common.action.retry", true);
        self.next
    }

    fn submit(&mut self, command: &'static str, args: Value, callback: Completion) -> Option<u64> {
        self.next += 1;
        let id = self.next;
        if !(self.out)(Request {
            id,
            command: command.into(),
            args,
        }) {
            return None;
        }
        self.pending.insert(
            id,
            Pending {
                command,
                callback,
                progress: Value::Null,
                retired: None,
            },
        );
        Some(id)
    }

    fn busy(&self, command: &str) -> bool {
        self.pending.values().any(|p| p.command == command)
    }

    fn load(&mut self, command: &'static str) {
        if self.should_defer_inventory_load(command) {
            return;
        }
        // Beginning a scan invalidates the snapshot consumed by level and chef
        // commands. Collapse watcher bursts and publish only the final result.
        if command == "get_local_mods" {
            if self.busy(command) {
                self.rescan_requested = true;
                return;
            }
            for dependent in ["get_level_sets", "get_diy_level_info"] {
                self.latest.insert(dependent, self.next + 1);
            }
        }
        if matches!(command, "get_level_sets" | "get_diy_level_info")
            && (self.busy("get_local_mods") || !self.data.contains_key("get_local_mods"))
        {
            return;
        }
        if matches!(command, "get_local_mods" | "get_level_sets") {
            self.invalidate_relations();
        }
        self.inventory_load_started(command);
        let revision = self.game_revision;
        let id = self.call(command, Value::Null, move |ui, value, w, c| match command {
            "get_dashboard" => {
                if revision == ui.game_revision {
                    ui.data.insert("game", value["game"].clone());
                }
            }
            "refresh_game_state" => {
                if revision == ui.game_revision {
                    ui.game_revision += 1;
                    ui.data.insert("game", value);
                }
            }
            "get_preferred_ip_status" => ui.accept_benchmark(value),
            "get_mod_change_recoveries" | "get_level_compression_recoveries" => {
                ui.accept_recoveries(command, value);
            }
            "native_catalog" => {
                ui.accept_catalog(value);
                ui.start_welcome(w, c);
            }
            "get_maps" | "get_level_sets" => {
                ui.data.insert(command, value);
                if command == "get_maps" {
                    ui.reindex(true);
                }
                ui.load_map_status();
            }
            "get_local_mods" => {
                ui.data.insert(command, value);
                ui.load("get_diy_level_info");
                ui.load("get_level_sets");
                ui.load_updates(false);
                ui.after_chef_scan();
            }
            _ => {
                ui.data.insert(command, value);
            }
        });
        self.latest.insert(command, id);
    }

    fn reload(&mut self) {
        if self.updates.locked {
            if self.updates.recovery.is_some() {
                self.load_recoveries();
            }
            return;
        }
        for command in [
            "get_dashboard",
            "native_catalog",
            "get_local_mods",
            "get_maps",
            "get_mod_change_recoveries",
            "get_level_compression_recoveries",
            "get_level_compression_progress",
        ] {
            self.load(command);
        }
        self.load_page();
    }

    fn load_page(&mut self) {
        if let Some(popup) = &self.popup {
            self.load_panel(popup.panel);
        }
        match self.page {
            Page::OnlineMods | Page::OnlineMaps => self.load_avatars(),
            Page::Rename => self.load("colorful_name_ready"),
            Page::Publish => self.load_publisher(),
            Page::Chefs if self.chef.empty() => self.open_chefs(None),
            Page::Settings => {
                self.load("permission_status");
                self.load("get_manager_data_directory");
                self.load("get_preferred_ip_status");
            }
            Page::Tools => self.load("get_manager_data_directory"),
            Page::Recovery => self.load_recoveries(),
            _ => {}
        }
    }

    fn receive(&mut self, message: Message, window: &mut Window, cx: &mut Cx) {
        match message {
            Message::Reply { id, result } => {
                let Some(job) = self.pending.remove(&id) else {
                    return;
                };
                self.track_download(id, window, cx);
                if job.command == "get_local_mods" && std::mem::take(&mut self.rescan_requested) {
                    self.load("get_local_mods");
                } else if self.changes.job == Some(id)
                    || job.retired.is_some()
                    || self
                        .latest
                        .get(job.command)
                        .is_none_or(|latest| *latest <= id)
                {
                    (job.callback)(self, result, window, cx);
                    self.flush_inventory_refresh();
                    if matches!(job.command, "get_level_sets" | "get_maps") {
                        self.refresh_relations();
                    }
                    if self.exit_after_save.is_some()
                        && !self.saving_preferences()
                        && let Some(action) = self.exit_after_save.take()
                    {
                        self.confirm_exit(action);
                    }
                    return;
                }
                self.flush_inventory_refresh();
            }
            Message::Progress { id, value } => {
                if let Some(job) = self.pending.get(&id) {
                    if job.retired.is_some()
                        || !self.accepts_change_progress(id, job.command, &value)
                    {
                        return;
                    }
                    let job = self.pending.get_mut(&id).unwrap();
                    if matches!(job.command, "check_app_update" | "stage_app_update")
                        && value.is_string()
                    {
                        if self
                            .latest
                            .get(job.command)
                            .is_none_or(|latest| *latest == id)
                        {
                            self.updates.channel = text(&value).to_owned();
                        }
                    } else if job.command == "execute_mod_changes" {
                        downloads::merge_execution(&mut job.progress, value);
                    } else {
                        job.progress = value;
                    }
                    self.track_download(id, window, cx);
                }
            }
            Message::Event { name, value } => match name.as_str() {
                "manager-activate" => {
                    window.activate_window();
                    cx.activate(true);
                }
                "app-quit-requested" => self.quit(window, cx),
                "game-state-changed" => {
                    self.game_revision += 1;
                    self.data.insert("game", value);
                    self.change_game_changed();
                    self.initialize_missing_chefs();
                    if self.page == Page::Rename && !self.updates.locked {
                        self.load("colorful_name_ready");
                    }
                }
                "data-provider-changed" => self.provider_changed(),
                _ if self.updates.locked => {}
                "diychef-files-changed" => self.chef_changed(&value),
                "local-mods-changed" => self.load("get_local_mods"),
                "level-sets-changed" => self.load("get_level_sets"),
                "level-set-scan-progress" | "level-set-zip-progress" => {
                    for (id, job) in &mut self.pending {
                        // The legacy ZIP event has no request ID. It must not
                        // leak an earlier inspection into a new transaction.
                        if job.retired.is_some() || self.changes.job == Some(*id) {
                            continue;
                        }
                        match (name.as_str(), job.command) {
                            ("level-set-scan-progress", "get_level_sets") => {
                                job.progress = value.clone()
                            }
                            (
                                "level-set-zip-progress",
                                "stage_map_source"
                                | "stage_map_release"
                                | "prepare_mod_changes"
                                | "execute_mod_changes",
                            ) if job.progress.is_null() || job.progress.is_object() => {
                                job.progress["zip"] = value.clone();
                            }
                            _ => {}
                        }
                    }
                }
                "developer-assets-changed" => self.reload(),
                "recycle-bin-changed" => self.load("get_mod_recycle_bin"),
                "mod-change-recovery-changed" => self.recovery_changed(),
                "level-set-compression-progress" => {
                    self.data.insert("get_level_compression_progress", value);
                }
                "preferred-ip-status" => self.accept_benchmark(value),
                _ => {}
            },
        }
    }

    fn perform(&mut self, command: &'static str, args: Value) {
        if matches!(command, "launch_normal" | "stop_game") {
            self.toggle_game(command);
            return;
        }
        if self.busy(command) {
            return;
        }
        self.call(command, args, move |ui, result, _, _| {
            // Avoid immediately scanning every directory and repopulating the
            // metadata that the user just removed.
            if ui.clear_one_cache(command, &result) {
                return;
            }
            if command == "clear_cache" {
                ui.clear_display_cache(command);
                ui.data.insert("get_cache_usage", result);
                ui.report("tools.cacheCleared", false);
                return;
            }
            ui.report(
                result["message"].as_str().unwrap_or("common.action.done"),
                result["ok"] == false,
            );
            if matches!(
                command,
                "retry_mod_change_recovery"
                    | "pause_mod_change_recovery"
                    | "abandon_mod_change_recovery"
            ) {
                ui.load_recoveries();
            } else {
                ui.reload();
            }
        });
    }

    fn save_prefs(&mut self) {
        if self.busy("native_preferences") {
            self.prefs_dirty = true;
            return;
        }
        self.prefs_dirty = false;
        self.call_result(
            "native_preferences",
            json!({"save": self.prefs}),
            |ui, result, _, _| {
                if let Err(tag) = result {
                    ui.exit_after_save = None;
                    ui.report(&tag, true);
                }
                if ui.prefs_dirty {
                    ui.save_prefs();
                }
            },
        );
    }

    fn scroll_to_top(&self) {
        self.page_scroll.set_offset(Point::default());
    }

    fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Cx) {
        if self.updates.locked || self.changes.active() {
            return;
        }
        self.status.clear();
        if self.page == Page::Chefs && page != self.page && !self.leave_chefs(page) {
            return;
        }
        if self.page == Page::Publish && page != self.page {
            if self.draft_dirty() {
                self.ask(
                    "mapPublish.discardDraftTitle",
                    "mapPublish.discardDraftConfirm",
                    move |ui, w, c| {
                        ui.discard_draft();
                        ui.navigate(page, w, c);
                    },
                );
                return;
            }
            self.discard_draft();
            self.stop_authorization();
        }
        self.close_menu(window, cx);
        self.close_popup(window, cx);
        if self.page != page {
            self.page_motion += 1;
        }
        self.page = page;
        self.page_scroll = ScrollHandle::new();
        self.diy_first = false;
        self.recycle_files.clear();
        self.framework_provider = None;
        if !self.onboarding.playing
            && matches!(
                page,
                Page::OnlineMods | Page::LocalMods | Page::OnlineMaps | Page::LocalMaps
            )
        {
            self.call(
                "set_repository_api_focus",
                json!({"prefer_mods":matches!(page,Page::OnlineMods|Page::LocalMods)}),
                |_, _, _, _| {},
            );
        }
        self.filter.clear();
        self.catalog_scope.clear();
        self.expand_package(None);
        self.scroll_to_top();
        self.dialog = None;
        let placeholder = self.tr(if page == Page::Publish {
            "mapPublish.searchRepository"
        } else {
            "dialogs.search"
        });
        self.search.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(placeholder, window, cx);
        });
        if !self.onboarding.playing {
            self.load_page();
        }
        cx.notify();
    }
}

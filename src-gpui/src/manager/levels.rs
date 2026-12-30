//! A preview owns its search input and the current selection. Replies for a
//! dismissed preview or for a previous selection must never reopen a window.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

mod cards;
#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction_tests;
mod recipes;
mod screenshot;
mod view;

#[derive(Clone, Default)]
pub(super) struct Sheet {
    pub(super) title: String,
    image: Option<Arc<Image>>,
    pub(super) facts: Vec<(String, String)>,
    pub(super) recipes: Vec<Recipe>,
}

#[derive(Clone, Default)]
pub(super) struct Recipe {
    pub(super) name: String,
    summary: String,
    details: Vec<(String, String)>,
    icons: Vec<Arc<Image>>,
    tiles: Vec<MenuTile>,
    score: String,
    active: bool,
}

#[derive(Clone, Default)]
struct MenuTile {
    pictures: Vec<MenuIcon>,
    modifiers: Vec<MenuIcon>,
    children: Vec<usize>,
}

#[derive(Clone)]
struct MenuIcon {
    name: String,
    image: Option<Arc<Image>>,
}

pub(super) struct Preview {
    pub search: Entity<InputState>,
    args: Value,
    ticket: u64,
    levels: Vec<Value>,
    selected: usize,
    player: usize,
    wave: usize,
    pub(super) recipe: Option<usize>,
    zoomed: bool,
    bundles_expanded: bool,
    copying: bool,
    pub(super) loading: usize,
    notice: String,
    pub(super) errors: Vec<String>,
    detail: Value,
    pub(super) sheet: Sheet,
}

fn png(data: &Value) -> Option<Arc<Image>> {
    let data = text(data).strip_prefix("data:image/png;base64,")?;
    Some(Arc::new(Image::from_bytes(
        ImageFormat::Png,
        STANDARD.decode(data).ok()?,
    )))
}

impl Preview {
    fn matches(level: &Value, query: &str) -> bool {
        ["name", "name_zh", "scene_name"]
            .iter()
            .any(|&key| text(&level[key]).to_lowercase().contains(query))
    }

    fn current(&self) -> &Value {
        self.levels.get(self.selected).unwrap_or(&Value::Null)
    }

    pub(super) fn inspecting(&self) -> bool {
        self.zoomed || self.recipe.is_some()
    }

    fn selected_player(&self) -> &Value {
        &self.detail["horde"][self.player]
    }

    fn selected_wave(&self) -> &Value {
        &self.selected_player()["waves"][self.wave]
    }

    fn horde(&self) -> bool {
        !list(&self.current()["horde_players"]).is_empty()
    }
}

impl Manager {
    pub(super) fn levels(&mut self, args: Value, window: &mut Window, cx: &mut Cx) {
        let placeholder = self.tr("levelPreview.search");
        let search = cx.new(|c| InputState::new(window, c));
        search.update(cx, |input, c| input.set_placeholder(placeholder, window, c));
        cx.subscribe(&search, |_, _, event: &InputEvent, c| {
            if matches!(event, InputEvent::Change) {
                c.notify();
            }
        })
        .detach();
        let ticket = self.next + 1;
        self.preview = Some(Preview {
            search,
            ticket,
            args: args.clone(),
            levels: vec![],
            selected: 0,
            player: 0,
            wave: 0,
            recipe: None,
            zoomed: false,
            bundles_expanded: false,
            copying: false,
            loading: 1,
            notice: String::new(),
            errors: vec![],
            detail: Value::Null,
            sheet: Sheet::default(),
        });
        self.call_result("get_level_set_preview", args, move |ui, result, _, _| {
            let Some(preview) = ui.preview.as_mut().filter(|p| p.ticket == ticket) else {
                return;
            };
            preview.loading = 0;
            match result {
                Ok(Value::Array(levels)) if !levels.is_empty() => {
                    preview.levels = levels;
                    ui.select_level(0);
                }
                Ok(_) => preview.notice = "levelPreview.noResults".into(),
                Err(tag) => preview.errors.push(tag),
            }
        });
    }

    pub(super) fn close_preview(&mut self) {
        let Some(p) = self.preview.as_mut() else {
            return;
        };
        if p.zoomed {
            p.zoomed = false;
        } else if p.recipe.is_none() {
            self.preview = None;
        } else {
            p.recipe = None;
        }
    }

    pub(super) fn select_level(&mut self, index: usize) {
        let Some(p) = self.preview.as_mut().filter(|p| index < p.levels.len()) else {
            return;
        };
        let ticket = self.next + 1;
        p.ticket = ticket;
        p.selected = index;
        p.loading = 2;
        p.player = 0;
        p.wave = 0;
        p.recipe = None;
        p.bundles_expanded = false;
        p.zoomed = false;
        p.copying = false;
        p.notice.clear();
        p.errors.clear();
        p.detail = Value::Null;
        p.sheet = Sheet::default();
        let mut args = p.args.clone();
        args["index"] = json!(index);
        let part = if p.horde() { "horde" } else { "recipes" };
        self.refresh_sheet();
        for key in ["picture", part] {
            args["part"] = json!(key);
            self.call_result(
                "get_level_preview_detail",
                args.clone(),
                move |ui, result, _, _| {
                    let Some(p) = ui.preview.as_mut().filter(|p| p.ticket == ticket) else {
                        return;
                    };
                    p.loading -= 1;
                    match result {
                        Ok(value) if key == "picture" => {
                            let picture = &value["picture"];
                            p.sheet.image = png(&picture["data_url"]);
                            if picture["state"] == "error" {
                                p.errors.push("levelPreview.error".into());
                            }
                        }
                        Ok(detail) => {
                            p.detail = detail;
                            ui.refresh_sheet();
                        }
                        Err(tag) => p.errors.push(tag),
                    }
                },
            );
        }
    }

    fn select_wave(&mut self, player: usize, wave: usize) {
        if let Some(p) = self.preview.as_mut() {
            p.player = player;
            p.wave = wave;
            p.recipe = None;
            p.notice.clear();
            self.refresh_sheet();
        }
    }

    fn copy_preview(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(p) = self
            .preview
            .as_mut()
            .filter(|p| !p.copying && p.loading == 0)
        else {
            return;
        };
        let ticket = p.ticket;
        p.copying = true;
        p.notice.clear();
        let sheet = p.sheet.clone();
        let palette = self.palette();
        let worker = cx.background_executor().spawn(async move {
            screenshot::compose(&sheet, palette).map(|png| STANDARD.encode(png))
        });
        cx.spawn_in(window, async move |ui, cx| {
            let result = worker.await;
            let _ = ui.update_in(cx, |ui, _, c| {
                let Some(p) = ui.preview.as_mut().filter(|p| p.ticket == ticket) else {
                    return;
                };
                if let Some(png) = result {
                    ui.call_result(
                        "copy_image",
                        json!({"png_base64":png}),
                        move |ui, result, _, _| {
                            if let Some(p) = ui.preview.as_mut().filter(|p| p.ticket == ticket) {
                                p.copying = false;
                                p.notice = if result.as_ref().is_ok_and(|v| yes(&v["ok"])) {
                                    "common.action.copied"
                                } else {
                                    "levelPreview.screenshotFailed"
                                }
                                .into();
                            }
                        },
                    );
                } else {
                    p.copying = false;
                    p.notice = "levelPreview.screenshotFailed".into();
                }
                c.notify();
            });
        })
        .detach();
    }
}

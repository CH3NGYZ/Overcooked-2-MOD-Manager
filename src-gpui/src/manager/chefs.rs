mod fitting;
mod grid;
mod selection;
mod session;
#[cfg(all(test, feature = "visual-check"))]
mod session_tests;

use super::*;
use chef_draft::{Draft, usable};
use controls::glyph;
use portrait::Scene;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Editor {
    snapshot: Value,
    original: Draft,
    draft: Draft,
    undo: Vec<Draft>,
    selected: BTreeSet<String>,
    selection: selection::Selection,
    active: String,
    picker: Option<fitting::Picker>,
    stale: bool,
    pending_target: Option<String>,
    migration_available: bool,
    legacy_paths: Vec<String>,
    initializing_deferred: bool,
    generation: u64,
    angle: f32,
    scene: Option<Arc<Scene>>,
    portrait: Option<Arc<Image>>,
    grid: grid::Grid,
    rotating: Option<Pixels>,
    rendering: bool,
}

impl Editor {
    #[cfg(feature = "visual-check")]
    pub(super) fn portrait_ready(&self) -> bool {
        self.portrait.is_some()
    }

    pub(super) fn clear_thumbnails(&mut self) {
        self.grid = grid::Grid::default();
    }

    pub fn dirty(&self) -> bool {
        self.original != self.draft
    }
    pub fn empty(&self) -> bool {
        self.snapshot.is_null()
    }

    fn edit(&mut self, action: impl FnOnce(&mut Draft, &Value)) -> Result<(), &'static str> {
        if self.stale {
            return Err("diychef.staleScan");
        }
        let mut draft = self.draft.clone();
        action(&mut draft, &self.snapshot);
        draft.validate_edit(&self.snapshot)?;
        if draft != self.draft {
            self.undo.push(std::mem::replace(&mut self.draft, draft));
            if self.undo.len() > 40 {
                self.undo.remove(0);
            }
        }
        Ok(())
    }
}

struct Assets {
    generation: u64,
    session: String,
    description: Value,
    keys: Vec<String>,
    buffers: HashMap<String, String>,
    bytes: usize,
}

impl Manager {
    fn preview_fitting(&mut self) {
        let Some(picker) = self.chef.picker.as_ref() else {
            return;
        };
        let hat = picker.selected.clone();
        let id = self.chef.active.clone();
        self.chef.generation += 1;
        self.chef.scene = None;
        self.chef.portrait = None;
        self.chef.rendering = false;
        self.chef.rotating = None;
        if hat.is_empty() {
            return;
        }
        self.chef.angle = -22.;
        let session = text(&self.chef.snapshot["session_id"]).to_owned();
        let generation = self.chef.generation;
        self.call(
            "get_diychef_preview",
            json!({"session_id":session,"chef_id":id,"hat_id":hat}),
            move |ui, description, w, c| {
                if generation != ui.chef.generation {
                    return;
                }
                let keys = list(&description["meshes"])
                    .iter()
                    .flat_map(|v| [text(&v["geometry_asset"]), text(&v["texture_asset"])])
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                ui.read_mesh(
                    Assets {
                        generation,
                        session,
                        description,
                        keys,
                        buffers: HashMap::new(),
                        bytes: 0,
                    },
                    w,
                    c,
                );
            },
        );
    }

    fn read_mesh(&mut self, mut assets: Assets, w: &mut Window, c: &mut Cx) {
        if assets.generation != self.chef.generation {
            return;
        }
        if let Some(id) = assets.keys.pop() {
            self.call(
                "read_diychef_preview_asset",
                json!({"session_id":assets.session,"asset_id":id}),
                move |ui, value, w, c| {
                    let Value::String(bytes) = value else {
                        return;
                    };
                    assets.bytes += bytes.len();
                    if assets.bytes > 256 * 1024 * 1024 {
                        ui.report("diychef.previewInvalid", true);
                        return;
                    }
                    assets.buffers.insert(id, bytes);
                    ui.read_mesh(assets, w, c);
                },
            );
        } else {
            self.chef.rendering = true;
            let generation = assets.generation;
            let worker = c
                .background_executor()
                .spawn(async move { Scene::load(&assets.description, assets.buffers) });
            c.spawn_in(w, async move |ui, c| {
                let scene = worker.await;
                let _ = ui.update_in(c, |ui, w, c| {
                    if generation != ui.chef.generation {
                        return;
                    }
                    ui.chef.rendering = false;
                    ui.chef.scene = scene.map(Arc::new);
                    ui.turn_chef(0., w, c);
                    c.notify();
                });
            })
            .detach();
        }
    }

    fn turn_chef(&mut self, angle: f32, w: &mut Window, c: &mut Cx) {
        let Some(scene) = self.chef.scene.clone() else {
            return;
        };
        self.chef.angle += angle;
        if self.chef.rendering {
            return;
        }
        self.chef.rendering = true;
        let angle = self.chef.angle;
        let generation = self.chef.generation;
        let worker = c
            .background_executor()
            .spawn(async move { scene.render(angle) });
        c.spawn_in(w, async move |ui, c| {
            let png = worker.await;
            let _ = ui.update_in(c, |ui, w, c| {
                if generation == ui.chef.generation {
                    ui.chef.rendering = false;
                    ui.chef.portrait =
                        png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                    if ui.chef.angle != angle {
                        ui.turn_chef(0., w, c);
                    }
                    c.notify();
                }
            });
        })
        .detach();
    }

    fn can_delete_chef(&self, id: &str) -> bool {
        let chef = &self.chef;
        !chef.dirty()
            && self.chef_save_blocker().is_none()
            && !yes(&self.data("game")["kitchen_running"])
            && chef.snapshot["source"]["state"] == "present"
            && list(&chef.snapshot["chefs"])
                .iter()
                .any(|item| item["id"] == id && item["source_kind"] == "custom")
    }

    fn confirm_delete_chef(&mut self, id: String) {
        if !self.can_delete_chef(&id) {
            self.report("diychef.staleTarget", true);
            return;
        }
        let name = list(&self.chef.snapshot["chefs"])
            .iter()
            .find(|item| item["id"] == id)
            .map(|item| text(&item["display_name"]))
            .unwrap_or(&id);
        let body = self
            .tr("diychef.chefContextDeleteHint")
            .replace("{name}", name);
        let args = json!({"chef_id":id,"session_id":self.chef.snapshot["session_id"]});
        self.ask("diychef.chefContextDeleteTitle", &body, move |ui, _, _| {
            if !ui.can_delete_chef(&id) || ui.chef.snapshot["session_id"] != args["session_id"] {
                ui.report("diychef.staleTarget", true);
                return;
            }
            ui.call("delete_diychef_resource", args.clone(), |ui, s, w, c| {
                ui.chef_snapshot(s, w, c);
            });
        });
    }

    pub(super) fn chef_menu(&mut self, id: &str, w: &mut Window, c: &mut Cx) {
        if self.chef.read_only() || self.chef.stale || self.chef_busy() {
            return;
        }
        let Some(item) = list(&self.chef.snapshot["chefs"])
            .iter()
            .find(|item| item["id"] == id)
        else {
            return;
        };
        let session = self.chef.snapshot["session_id"].clone();
        let mut choices = Vec::<(String, Handler)>::new();
        let mut add = |title: &str, action: Handler| {
            let expected = session.clone();
            choices.push((
                self.tr(title),
                Rc::new(move |ui: &mut Self, w: &mut Window, c: &mut Cx| {
                    if ui.chef.snapshot["session_id"] != expected || ui.chef.stale || ui.chef_busy()
                    {
                        ui.report("diychef.staleTarget", true);
                        return;
                    }
                    action(ui, w, c);
                }),
            ));
        };
        if usable(item) {
            let enable = self.chef.draft.position(id).is_none();
            let target = id.to_owned();
            add(
                if enable {
                    "diychef.chefContextEnable"
                } else {
                    "diychef.chefContextDisable"
                },
                Rc::new(move |ui, _, _| {
                    ui.chef_edit(|d, s| d.toggle(s, std::slice::from_ref(&target), enable))
                }),
            );
        }
        let target = id.to_owned();
        add(
            "diychef.chefContextChangeHat",
            Rc::new(move |ui, w, c| ui.select_chef(target.clone(), w, c)),
        );
        if self.chef.draft.position(id).is_some_and(|i| i > 0) {
            let target = id.to_owned();
            add(
                "diychef.defaultChef",
                Rc::new(move |ui, _, _| ui.chef_edit(|d, s| d.reposition(s, &target, 0))),
            );
        }
        if self.can_delete_chef(id) {
            let id = id.to_owned();
            add(
                "diychef.chefContextDelete",
                Rc::new(move |ui, _, _| ui.confirm_delete_chef(id.clone())),
            );
        }
        self.dropdown("diychef.more", choices, None, w, c);
    }

    fn chef_privacy(&mut self, id: String, hat: bool) {
        self.chef_edit(|d, _| {
            let ids = if hat {
                &mut d.private_hat_ids
            } else {
                &mut d.private_chef_ids
            };
            if !ids.remove(&id) {
                ids.insert(id);
            }
        });
    }

    fn chef_controls(&self, all: Rc<[String]>, cx: &Cx) -> Div {
        let chef = &self.chef;
        let snapshot = &chef.snapshot;
        let mut row = self
            .row()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(self.tr("diychef.title")),
            )
            .child(div().flex_1())
            .child(self.tool("refresh-cw", "diychef.reload", cx, |ui, w, c| {
                ui.reload_chefs(w, c)
            }));
        if chef.empty() {
            return row.child(self.button("common.action.install", cx, |ui, w, c| {
                ui.navigate(Page::OnlineMods, w, c);
                ui.search.update(c, |v, c| v.set_value("DIYChef", w, c));
            }));
        }
        if let Some(file) = snapshot["target"]["display_path"].as_str() {
            let file = file.to_string();
            row = row.child(
                self.tool("folder", "modsLocal.openFolder", cx, move |ui, _, _| {
                    ui.call(
                        "open_mod_file_location",
                        json!({"dll_file":file,"exact":false}),
                        |ui, result, _, _| {
                            if result["ok"] == false {
                                ui.report(text(&result["message"]), true);
                            }
                        },
                    );
                }),
            );
        }
        if chef.migration_available
            && !chef.dirty()
            && !chef.stale
            && !yes(&self.data("game")["kitchen_running"])
        {
            row = row
                .child(self.button("diychef.migrationImport", cx, |ui, _, _| ui.migrate_chefs()))
                .child(self.button("diychef.migrationIgnore", cx, |ui, _, _| {
                    ui.chef.migration_available = false
                }));
        }
        if chef.read_only() {
            return row;
        }
        for enabled in [true, false] {
            let targets = all.clone();
            let label = match (enabled, chef.selected.is_empty()) {
                (true, true) => "diychef.enableAll",
                (false, true) => "diychef.disableAll",
                (true, false) => "diychef.chefContextEnable",
                (false, false) => "diychef.chefContextDisable",
            };
            row = row.child(self.tool(
                if enabled { "circle-check" } else { "circle-x" },
                label,
                cx,
                move |ui, _, _| ui.chef_edit(|draft, s| draft.toggle(s, &targets, enabled)),
            ));
        }
        let lobby = chef.draft.lobby_switch;
        let p = self.palette();
        row = row
            .child(
                self.action_button("shirt", "diychef.bulkChangeHat", cx, move |ui, w, c| {
                    ui.try_hats(all.to_vec(), w, c);
                }),
            )
            .child(
                self.row()
                    .gap_2()
                    .mx_2()
                    .child(self.sub("diychef.lobbySwitch").text_xs())
                    .child(self.toggle_control(
                        lobby,
                        false,
                        "diychef.lobbySwitch",
                        cx,
                        move |ui, _, _| {
                            ui.chef_edit(|draft, _| draft.lobby_switch = !lobby);
                        },
                    )),
            )
            .child(
                self.tool("rotate-ccw", "diychef.restoreDefaults", cx, |ui, _, _| {
                    ui.ask("diychef.restoreDefaults", "diychef.title", |ui, _, _| {
                        ui.chef_edit(|d, s| d.reset(s));
                    })
                }),
            );
        if !chef.undo.is_empty() {
            row = row.child(self.tool("undo", "diychef.undo", cx, |ui, w, c| ui.undo_chef(w, c)));
        }
        let save = self.chef_save_blocker().is_none()
            && (snapshot["source"]["state"] == "missing"
                || (chef.dirty() && snapshot["source"]["state"] == "present"));
        if save {
            row.child(self.primary_button("save", "diychef.save", cx, |ui, _, _| ui.save_chefs()))
        } else {
            row.child(
                self.row()
                    .gap_2()
                    .px_3()
                    .min_h_8()
                    .rounded_lg()
                    .bg(rgb(p.tile))
                    .text_color(rgb(p.muted))
                    .text_sm()
                    .opacity(0.6)
                    .child(glyph("save", p.muted))
                    .child(self.tr("diychef.save")),
            )
        }
    }

    pub(super) fn chefs(&self, opacity: f32, cx: &Cx) -> Div {
        let chef = &self.chef;
        let snap = &chef.snapshot;
        // The toolbar and drag handles operate on the same ordered selection,
        // even when a filter hides some of the chefs.
        let items = chef.ordered_chefs();
        let targets: Rc<[String]> = items
            .iter()
            .filter(|(item, _)| usable(item))
            .map(|(item, _)| text(&item["id"]))
            .filter(|id| chef.selected.is_empty() || chef.selected.contains(*id))
            .map(str::to_owned)
            .collect();
        let page = self.column().child(self.chef_controls(targets.clone(), cx));
        if chef.empty() {
            return page.child(
                self.sub(if self.busy("open_diychef_editor") {
                    "diychef.loading"
                } else {
                    "common.state.notInstalled"
                })
                .opacity(opacity),
            );
        }
        let mut body = self.column().opacity(opacity);
        if let Some(reason) = self.chef_save_blocker() {
            body = body.child(self.sub(reason));
        } else if snap["source"]["state"] == "missing" {
            body = body.child(self.sub("diychef.missingConfig"));
        }
        for diagnostic in list(&snap["diagnostics"]) {
            body = body.child(
                self.sub(text(&diagnostic["code"]))
                    .when(yes(&diagnostic["save_blocking"]), |el| {
                        el.text_color(rgb(self.palette().danger))
                    }),
            );
        }
        let mut left = self.chef_grid(&items, &targets, cx);
        for row in list(&snap["document_rows"]) {
            let id = text(&row["row_id"]).to_owned();
            if matches!(
                text(&row["category"]),
                "duplicate" | "unresolved" | "invalid"
            ) && !chef.draft.removed_problem_row_ids.contains(&id)
            {
                left = left.child(self.row().child(self.sub(text(&row["raw_display"]))).child(
                    self.button("diychef.removeProblem", cx, move |ui, _, _| {
                        ui.chef_edit(|d, _| {
                            d.entries.retain(|e| e.row_id.as_deref() != Some(&id));
                            d.removed_problem_row_ids.insert(id.clone());
                        });
                    }),
                ));
            }
        }
        page.child(body.child(left))
    }
}

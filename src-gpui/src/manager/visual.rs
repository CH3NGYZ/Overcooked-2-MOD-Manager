//! Opt-in rendering check. All commands go to an in-memory fixture. No game
//! files, credentials, remote resources or normal manager settings are read.
use super::*;
use std::{path::PathBuf, time::Duration};

mod change_preview;

pub fn visual_check() {
    // Without an output directory, keep the same fixture open for manual testing.
    let mut args = std::env::args_os().skip(1);
    let directory = args.next().map(PathBuf::from);
    let mode = args.next();
    if let Some(path) = &directory {
        std::fs::create_dir_all(path).expect("create screenshot directory");
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let (out, messages) = demo::host(cx);
            let (minimum, initial) = crate::window_sizes(
                cx.primary_display()
                    .map(|display| display.visible_bounds().size)
                    .unwrap_or_else(|| size(px(1280.), px(720.))),
            );
            let interactive = directory.is_none();
            let bounds = if interactive {
                initial
            } else {
                size(px(1280.), px(800.))
            };
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("OC2ModHub · Offline preview · 离线示例".into()),
                    ..Default::default()
                }),
                icon: image::load_from_memory(crate::ICON)
                    .ok()
                    .map(|v| v.into_rgba8().into()),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, bounds, cx))),
                window_min_size: interactive.then_some(minimum),
                ..Default::default()
            };
            let opening = gpui_kit::open_window(options, cx, move |w, c| {
                c.new(|c| Manager::with_client(w, c, out, messages, |a, b| Some(a.cmp(b))))
            });
            cx.spawn(async move |cx| {
                let (window, manager) = opening.await.expect("open test window");
                let Some(directory) = directory else {
                    return;
                };
                let captures = Captures {
                    window,
                    manager,
                    directory,
                };
                match mode.as_deref().and_then(|mode| mode.to_str()) {
                    Some("--changes-only") => captures.change_tables(cx, minimum).await,
                    Some("--catalog-groups-only") => captures.catalog_groups(cx, minimum).await,
                    _ => captures.run(cx).await,
                }
                // End the session through the same guarded exit as the interactive preview.
                captures.update(cx, Manager::quit);
                cx.background_executor()
                    .timer(Duration::from_secs(10))
                    .await;
                panic!("the preview did not close");
            })
            .detach();
            if interactive {
                cx.activate(true);
            }
        });
}

struct Captures {
    window: AnyWindowHandle,
    manager: Entity<Manager>,
    directory: PathBuf,
}

// Text antialiasing can produce hundreds of isolated blue or green pixels.
// Look for a continuous strip of the fixture color after the texture upload.
fn painted(image: &image::RgbaImage, matches: impl Fn(u8, u8, u8) -> bool) -> bool {
    image.rows().any(|mut row| {
        let mut run = 0;
        row.any(|pixel| {
            let [r, g, b, _] = pixel.0;
            run = if matches(r, g, b) { run + 1 } else { 0 };
            run >= 12
        })
    })
}

fn blue_shell(r: u8, g: u8, b: u8) -> bool {
    b > 135 && g > 80 && b.saturating_sub(r) > 90
}

impl Captures {
    async fn wait_for(&self, cx: &mut AsyncApp, ready: impl Fn(&Manager) -> bool) {
        for _ in 0..100 {
            if self
                .window
                .update(cx, |_, _, c| ready(self.manager.read(c)))
                .unwrap()
            {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        panic!("timed out waiting for preview data");
    }

    fn update(&self, cx: &mut AsyncApp, change: impl FnOnce(&mut Manager, &mut Window, &mut Cx)) {
        self.window
            .update(cx, |_, w, c| {
                self.manager.update(c, |ui, c| {
                    change(ui, w, c);
                    c.notify();
                })
            })
            .expect("update test window");
    }

    fn click_target(&self, cx: &mut AsyncApp, name: &'static str) {
        use gpui_kit::InputEvent as _;
        self.update(cx, |ui, _, _| {
            ui.onboarding.target = Some(tutorial::Target::new(name))
        });
        self.window
            .update(cx, |_, w, c| {
                w.refresh();
                w.draw(c).clear(c);
                let position = self
                    .manager
                    .read(c)
                    .onboarding
                    .target
                    .as_ref()
                    .unwrap()
                    .bounds
                    .get()
                    .unwrap_or_else(|| panic!("missing preview control {name}"))
                    .center();
                w.dispatch_event(
                    MouseMoveEvent {
                        position,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
                w.dispatch_event(
                    MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
                w.dispatch_event(
                    MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
                // A later resize must not hover a toolbar button at the old
                // click position. This only moves the test window's pointer.
                w.dispatch_event(
                    MouseMoveEvent {
                        position: point(px(-1.), px(-1.)),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
            })
            .unwrap();
        self.update(cx, |ui, _, _| ui.onboarding.target = None);
    }

    async fn frame(&self, cx: &mut AsyncApp, delay: u64) -> image::RgbaImage {
        cx.background_executor()
            .timer(Duration::from_millis(delay))
            .await;
        self.window
            .update(cx, |_, w, c| {
                // An occluded window may still have the previous frame in its scene.
                w.refresh();
                w.draw(c).clear(c);
                w.render_to_image()
            })
            .expect("access test window")
            .expect("render frame")
    }

    async fn save(&self, cx: &mut AsyncApp, name: &str, delay: u64) {
        self.save_when(cx, name, delay, |_| true).await;
    }

    async fn save_when(
        &self,
        cx: &mut AsyncApp,
        name: &str,
        delay: u64,
        painted: impl Fn(&image::RgbaImage) -> bool,
    ) {
        for attempt in 0..100 {
            let image = self.frame(cx, if attempt == 0 { delay } else { 100 }).await;
            assert!(image.width() > 0 && image.height() > 0);
            if painted(&image) {
                image
                    .save(self.directory.join(format!("{name}.png")))
                    .expect("write frame");
                return;
            }
        }
        panic!("{name} was not painted");
    }

    // SVG decoding and texture upload can take more than one frame on a busy runner.
    async fn overview(&self, cx: &mut AsyncApp) {
        self.save_when(cx, "Overview", 300, |image| {
            image
                .enumerate_pixels()
                .filter(|(x, y, pixel)| {
                    let [r, g, b, _] = pixel.0;
                    *x > image.width() * 2 / 3
                        && *y > image.height() / 6
                        && *y < image.height() * 2 / 5
                        && r > 230
                        && g > 130
                        && b < 125
                })
                .nth(500)
                .is_some()
        })
        .await;
    }

    async fn chef_preview(&self, cx: &mut AsyncApp) {
        self.update(cx, |ui, w, c| ui.select_chef("a".into(), w, c));
        // Asset loading, rasterization and the GPUI upload finish separately.
        // Wait for the sample robot's blue shell on the left side of the fitting dialog.
        self.wait_for(cx, |ui| ui.chef.portrait_ready()).await;
        self.save_when(cx, "ChefPreview", 100, |image| painted(image, blue_shell))
            .await;
    }

    async fn pages(&self, cx: &mut AsyncApp) {
        for page in [
            Page::Overview,
            Page::OnlineMods,
            Page::LocalMods,
            Page::OnlineMaps,
            Page::LocalMaps,
            Page::Rename,
            Page::Chefs,
            Page::Tools,
            Page::Settings,
            Page::Publish,
            Page::Sources,
            Page::Recovery,
        ] {
            self.update(cx, |ui, w, c| {
                ui.navigate(page, w, c);
                let (mode, locale) = if page == Page::Settings {
                    ("light", "en")
                } else {
                    ("dark", "zh-CN")
                };
                ui.prefs.mode = mode.into();
                ui.prefs.locale = locale.into();
                ui.apply_theme(w, c);
                if page == Page::Sources {
                    ui.data.get_mut("config").unwrap()["developer"] = json!({
                        "enabled":true,
                        "sources":[{"id":"dev-map","name":"Snow Lab","kind":"local","enabled":true,
                            "url":"http://127.0.0.1:8080/oc2-map.toml","asset_base":"http://127.0.0.1:8080/"}]
                    });
                }
                if page == Page::LocalMods {
                    ui.expanded = Some("Kitchen/Assistant.dll".into());
                }
                if page == Page::Rename {
                    ui.name.edit(
                        serde_json::from_value(json!({
                            "name":"厨房伙伴","styles":[
                                {"color":0xffa339,"size":40},{"color":0xffa339,"size":40},
                                {"color":0x297aee,"size":40},{"color":0x297aee,"size":40}
                            ]
                        }))
                        .unwrap(),
                    );
                    ui.name.select(Some((0, 1)), w, c);
                }
            });
            if page == Page::Overview {
                self.overview(cx).await;
                continue;
            }
            if page == Page::Chefs {
                // The blue and green chefs are in separate scroll sections.
                self.save_when(cx, "Chefs", 300, |image| {
                    painted(image, blue_shell)
                        && painted(image, |r, g, b| {
                            g > 110 && g.saturating_sub(r) > 55 && g.saturating_sub(b) > 15
                        })
                })
                .await;
                self.chef_preview(cx).await;
                continue;
            }
            self.save(cx, &format!("{page:?}"), 300).await;
            if page == Page::Settings {
                self.update(cx, |ui, _, _| {
                    ui.prefs.locale = "zh-CN".into();
                    ui.page_scroll
                        .set_offset(point(px(0.), -ui.page_scroll.max_offset().y));
                });
                self.save(cx, "ProxySettings", 300).await;
            }
            if page == Page::Sources {
                self.update(cx, |ui, w, c| {
                    let source = ui.data("config")["developer"]["sources"][0].clone();
                    ui.edit_source(source, w, c);
                });
                self.save(cx, "SourceEditor", 300).await;
                self.update(cx, |ui, _, _| {
                    ui.dialog = None;
                    ui.data.get_mut("config").unwrap()["developer"] = Value::Null;
                });
            }
            if page == Page::OnlineMods {
                self.update(cx, |ui, _, _| {
                    ui.refresh.sample_progress(true);
                    ui.prefs
                        .collapsed
                        .entry(ui.page.label().into())
                        .or_default()
                        .insert("team::group:kitchen".into());
                });
                self.save(cx, "FoldedCatalog", 250).await;
                self.update(cx, |ui, _, _| {
                    ui.refresh.sample_progress(false);
                    ui.filter = "common.action.update".into();
                    ui.catalog_scope = "team::group:kitchen".into();
                });
                self.save(cx, "FilteredCatalog", 250).await;
                self.update(cx, |ui, w, c| {
                    ui.filter.clear();
                    ui.catalog_scope.clear();
                    ui.prefs.collapsed.remove(ui.page.label());
                    ui.open_install(w, c);
                });
                self.save(cx, "InstallSource", 250).await;
                self.update(cx, |ui, w, c| {
                    ui.dismiss(w, c);
                    ui.open_detail("a", false);
                });
                self.save(cx, "ModDetails", 300).await;
                self.update(cx, |ui, _, _| ui.detail.install = true);
                self.save(cx, "ModInstall", 300).await;
            }
            if page == Page::Tools {
                self.window
                    .update(cx, |_, w, c| w.toggle_inspector(c))
                    .unwrap();
                self.save(cx, "Inspector", 400).await;
                self.window
                    .update(cx, |_, w, c| w.toggle_inspector(c))
                    .unwrap();
            }
        }
    }

    async fn panels(&self, cx: &mut AsyncApp) {
        self.update(cx, |ui, w, c| ui.navigate(Page::Overview, w, c));
        for panel in [Panel::Announcements, Panel::Framework, Panel::Recycle] {
            self.click_target(cx, panel.label());
            self.wait_for(cx, |ui| ui.showing_panel(panel)).await;
            self.save(cx, &format!("{panel:?}Popover"), 300).await;
            self.update(cx, |ui, w, c| ui.close_popup(w, c));
        }
        for panel in [Panel::Framework, Panel::Cache, Panel::Recycle] {
            self.update(cx, |ui, w, c| {
                ui.open_tool(panel, w, c);
                if panel == Panel::Recycle {
                    ui.recycle_files.insert("recipe".into());
                }
                if panel == Panel::Framework {
                    ui.data.get_mut("game").unwrap()["bepinex"]["backups"] =
                        json!(["Backups/BepInEx.backup-20260914092217-demo"]);
                }
            });
            self.save(cx, &format!("{panel:?}"), 350).await;
            if panel == Panel::Recycle {
                self.update(cx, |ui, _, _| {
                    ui.data.insert("get_mod_recycle_bin", json!([]));
                });
                self.save(cx, "RecycleEmpty", 200).await;
            }
            if panel == Panel::Framework {
                self.update(cx, |ui, _, _| {
                    ui.show_setup(false, "/Users/chef/Library/Application Support/Steam/steamapps/common/Overcooked! 2", Rc::new(|_, _, _| {}));
                });
                self.save(cx, "MacSetup", 350).await;
                self.update(cx, |ui, _, _| {
                    ui.show_setup(
                        true,
                        "/Users/chef/Library/Application Support/CrossOver/Bottles/Steam",
                        Rc::new(|_, _, _| {}),
                    );
                });
                self.save(cx, "CrossOver", 350).await;
            }
            self.update(cx, |ui, w, c| {
                ui.dialog = None;
                ui.close_popup(w, c);
            });
        }
    }

    async fn dialogs(&self, cx: &mut AsyncApp) {
        self.update(cx, |ui, w, c| {
            ui.navigate(Page::LocalMods, w, c);
            let mods = ui.data.get_mut("get_local_mods").unwrap()["mods"]
                .as_array_mut()
                .unwrap();
            mods[0]["package_id"] = json!("kitchen");
            mods.push(json!({
                "package_id":"kitchen","dll_file":"Kitchen/Shared.dll","name":"Shared",
                "version":"1.0.0","enabled":false,"is_dependency":true
            }));
            ui.expand_package(Some("pkg:kitchen".into()));
            ui.cards.package = true;
        });
        self.save(cx, "Package", 350).await;
        self.update(cx, |ui, w, c| {
            ui.navigate(Page::OnlineMods, w, c);
            let notes = concat!(
                "# English\nFixes\n# 简体中文\n修复 **多人模式** 下的显示问题。\n\n",
                "- 新增配方\n- [查看详情](https://example.com/project)\n- 支持自定义快捷键",
            );
            let repo = json!({
                "id":"a","name":"Kitchen Assistant",
                "asset_rules":[{"type":"exact","value":"Kitchen.zip"}],
                "cached_releases":[{
                    "tag_name":"1.4.0", "prerelease":true, "body":notes,
                    "assets":[{
                        "name":"Kitchen.zip", "download_url":"https://example.invalid/Kitchen.zip",
                        "size":154000,"download_count":123
                    }]
                }]
            });
            ui.releases(repo, false, None);
            let choose = ui.dialog.take().unwrap().actions.remove(0).1;
            choose(ui, w, c);
        });
        self.save(cx, "Notes", 750).await;
        self.update(cx, |ui, _, _| {
            ui.info(
                "README",
                concat!(
                    "## Kitchen Assistant\n\n",
                    "安装前请先确认游戏已退出。\n\n",
                    "~~~mermaid\nflowchart LR\nA[选择版本] --> B[检查依赖] --> C[安装]\n~~~\n\n",
                    "![示例截图](https://example.invalid/screenshot.png)",
                ),
            );
            ui.dialog.as_mut().unwrap().kind = DialogKind::Markdown;
        });
        self.save(cx, "Figures", 2200).await;
        self.update(cx, |ui, w, c| {
            ui.dismiss(w, c);
            ui.navigate(Page::Tools, w, c);
        });
        for (name, target) in [
            ("TutorialSidebar", "sidebar"),
            ("TutorialVersion", "mods-detail-version"),
            ("Tutorial", "mods-local-card"),
            ("TutorialMore", "diychef-more"),
            ("TutorialFeedback", "tools-feedback"),
            ("TutorialSettings", "settings-data-sources"),
        ] {
            self.update(cx, |ui, w, c| {
                let index = utilities::all_steps().position(|id| id == target).unwrap();
                ui.tutorial(None, index, w, c);
            });
            // An occluded window may only draw on request. Allow the measured
            // control to reveal itself before taking the frame.
            self.window
                .update(cx, |_, w, c| {
                    for _ in 0..2 {
                        w.refresh();
                        w.draw(c).clear(c);
                    }
                })
                .unwrap();
            self.save(cx, name, 600).await;
        }
        self.update(cx, |ui, w, c| {
            ui.dismiss(w, c);
            ui.navigate(Page::LocalMaps, w, c);
            let set = &mut ui.data.get_mut("get_level_sets").unwrap()[0];
            set["plugins"] = json!([{
                "name":"Snow Effects","file_name":"Weather.dll","path":"Snow/Weather.dll",
                "enabled":true,"role":"plugin","company":"Studio","version":"1.2.0","guid":"demo.snow"
            },{
                "name":"Kitchen Tools","file_name":"Tools.dll","path":"Snow/Tools.dll",
                "enabled":false,"role":"dependency","version":"2.0"
            }]);
            ui.expand_package(Some("winter".into()));
            ui.cards.members.insert("Snow/Weather.dll".into());
        });
        self.save(cx, "MapPlugin", 300).await;
        self.update(cx, |ui, w, c| {
            ui.expand_package(None);
            ui.levels(json!({"dir_name":"winter","enabled":true}), w, c);
        });
        // Wait for both the blue kitchen floor and the green salad icon.
        self.save_when(cx, "Preview", 300, |image| {
            painted(image, |r, g, b| {
                b > 190 && g > 135 && b.saturating_sub(r) > 55
            }) && painted(image, |r, g, b| g > 130 && g.saturating_sub(r.max(b)) > 60)
        })
        .await;
        self.update(cx, |ui, _, _| ui.preview.as_mut().unwrap().recipe = Some(0));
        self.save(cx, "Recipe", 300).await;
        self.update(cx, |ui, _, _| ui.select_level(1));
        self.save(cx, "Horde", 850).await;
    }

    async fn download(&self, cx: &mut AsyncApp) {
        // The simulated archive never leaves this process. Send the same
        // progress packets as the host, including a route change and failure.
        let mut id = 0;
        let mut progress = json!({
            "phase":"downloading","file_name":"Snow_Kitchen_v1.2.0.zip","route":"direct","route_id":"GitHub",
            "downloaded":73400320,"total":134217728,"speed_bytes":7549747,
            "segments":[
                {"start":0,"end":33554432,"downloaded":33554432},
                {"start":33554432,"end":67108864,"downloaded":20971520,"active":true,"speed_bytes":4404020},
                {"start":67108864,"end":100663296,"downloaded":18874368,"active":true,"speed_bytes":3145727},
                {"start":100663296,"end":134217728,"downloaded":0}
            ]
        });
        self.update(cx, |ui, w, c| {
            ui.next += 1;
            id = ui.next;
            ui.pending.insert(
                id,
                Pending {
                    command: "stage_map_release",
                    progress: Value::Null,
                    retired: None,
                    callback: Box::new(|ui, result, _, _| {
                        if let Err(message) = result {
                            ui.download_failed(
                                "Snow_Kitchen_v1.2.0.zip".into(),
                                &message,
                                Rc::new(|_, _, _| {}),
                            )
                        }
                    }),
                },
            );
            ui.receive(
                Message::Progress {
                    id,
                    value: progress.clone(),
                },
                w,
                c,
            );
        });
        self.save(cx, "Download", 300).await;
        progress["segments"] = Value::Null;
        progress["race"] = json!({"id":"example","can_lock":true,"primary_id":1,"waiting":1,"sources":[
            {"id":1,"phase":"downloading","route":"direct","route_id":"GitHub","downloaded":73400320,"total":134217728,"speed_bytes":7549747},
            {"id":2,"phase":"downloading","route":"direct","route_id":"GitCode","downloaded":25312400,"total":134217728,"speed_bytes":1900802,"history_preferred":true},
            {"id":3,"phase":"connecting","route":"direct","route_id":"Gitee","downloaded":0},
            {"id":4,"phase":"queued","route":"direct","route_id":"Mirror","downloaded":0}
        ]});
        self.update(cx, |ui, w, c| {
            ui.receive(
                Message::Progress {
                    id,
                    value: progress,
                },
                w,
                c,
            )
        });
        self.save(cx, "DownloadRoutes", 350).await;
        self.update(cx, |ui, w, c| {
            ui.receive(
                Message::Reply {
                    id,
                    result: Err("download.firstByteTimeout".into()),
                },
                w,
                c,
            )
        });
        self.save(cx, "DownloadRetry", 300).await;
        self.update(cx, |ui, w, c| ui.dismiss(w, c));
    }

    async fn catalog_groups(&self, cx: &mut AsyncApp, minimum: Size<Pixels>) {
        self.wait_for(cx, |ui| {
            !ui.updates.locked
                && !list(ui.data("get_maps")).is_empty()
                && !list(&ui.data("config")["repositories"]).is_empty()
        })
        .await;
        self.update(cx, |ui, _, _| {
            ui.prefs.sort_modes = ["name".into(), "name".into()];
        });
        let (compact, _) = crate::window_sizes(size(px(840.), px(600.)));
        for (page, name) in [
            (Page::OnlineMods, "ModGroups"),
            (Page::OnlineMaps, "MapGroups"),
        ] {
            self.update(cx, |ui, w, c| {
                w.resize(size(px(1280.), px(800.)));
                ui.navigate(page, w, c);
            });
            self.save(cx, name, 350).await;
            self.update(cx, |_, w, _| w.resize(minimum));
            self.save(cx, &format!("{name}Minimum"), 250).await;
            self.update(cx, |_, w, _| w.resize(compact));
            self.save(cx, &format!("{name}Compact"), 250).await;
            self.update(cx, |ui, _, _| {
                let scroll = &ui.page_scroll;
                scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            });
            self.save(cx, &format!("{name}CompactBottom"), 250).await;
        }
    }

    async fn run(&self, cx: &mut AsyncApp) {
        self.wait_for(cx, |ui| {
            !ui.updates.locked
                && ui.data.contains_key("config")
                && ui.data.contains_key("game")
                && ui.data.contains_key("get_local_mods")
                && ui.data.contains_key("get_maps")
        })
        .await;
        let mut session = None;
        self.update(cx, |ui, _, _| {
            session = Some(std::mem::take(&mut ui.updates));
            ui.updates.locked = true;
            ui.language_prompt();
        });
        self.save(cx, "Language", 350).await;
        self.update(cx, |ui, _, _| {
            ui.dialog = None;
            ui.updates.failure = "dialogs.updateCheckFailed".into();
        });
        self.save(cx, "UpdateBlocked", 250).await;
        self.update(cx, |ui, _, _| ui.display_staged_example());
        self.save(cx, "UpdateReady", 500).await;
        self.update(cx, |ui, _, _| ui.updates = session.unwrap());
        self.pages(cx).await;
        self.panels(cx).await;
        self.dialogs(cx).await;
        for (page, scale, name) in [
            (Page::LocalMods, 2., "Zoom"),
            (Page::OnlineMaps, 2., "ZoomMaps"),
            (Page::LocalMaps, 0.5, "SmallMaps"),
        ] {
            self.update(cx, |ui, w, c| {
                ui.preview = None;
                ui.prefs.locale = "de".into();
                ui.navigate(page, w, c);
                ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(scale);
            });
            self.save(cx, name, 350).await;
        }
        self.update(cx, |ui, w, c| {
            ui.prefs.locale = "zh-CN".into();
            ui.prefs.sort_modes[0] = "time".into();
            ui.data.get_mut("config").unwrap()["ui_zoom"] = json!(1.);
            w.resize(size(px(1640.), px(884.)));
            ui.navigate(Page::OnlineMods, w, c);
        });
        self.save(cx, "WideCatalog", 400).await;
        self.update(cx, |ui, _, _| assert!(ui.popup.is_none()));
        self.update(cx, |ui, _, _| ui.open_detail("orders", false));
        self.save(cx, "CatalogNote", 350).await;
        self.update(cx, |ui, w, c| {
            w.resize(size(px(1316.), px(720.)));
            ui.navigate(Page::OnlineMaps, w, c);
            ui.open_detail("winter-0", true);
        });
        self.save(cx, "MapInstall", 400).await;
        self.click_target(cx, "mods-detail-version");
        self.wait_for(cx, |ui| ui.menu.is_some()).await;
        self.save(cx, "MapVersions", 300).await;
        self.window
            .update(cx, |_, w, c| {
                use gpui_kit::InputEvent as _;
                let handle = self.manager.read(c).menu.as_ref().unwrap().scroll.clone();
                let position = handle.bounds().center();
                w.dispatch_event(
                    MouseMoveEvent {
                        position,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
                w.dispatch_event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-288.))),
                        modifiers: Default::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }
                    .to_platform_input(),
                    c,
                );
                w.refresh();
                w.draw(c).clear(c);
                assert!(
                    handle.offset().y < px(0.),
                    "the version list should own the wheel"
                );
                let position = handle.bounds().top_right() + point(px(-6.), px(90.));
                w.dispatch_event(
                    MouseMoveEvent {
                        position,
                        ..Default::default()
                    }
                    .to_platform_input(),
                    c,
                );
            })
            .unwrap();
        self.save(cx, "ScrolledVersions", 100).await;
        self.update(cx, |ui, w, c| ui.close_menu(w, c));
        self.download(cx).await;
        let (minimum, _) = crate::window_sizes(
            self.window
                .update(cx, |_, _, c| {
                    c.primary_display()
                        .map(|d| d.visible_bounds().size)
                        .unwrap_or_else(|| size(px(1280.), px(720.)))
                })
                .unwrap(),
        );
        self.change_tables(cx, minimum).await;
    }
}

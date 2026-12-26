//! Commands are displayed and copied on request, never executed by the app.
use super::*;

fn setup_command(crossover: bool, path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    if crossover {
        let prefix = path.replace('\'', "'\\''");
        return format!("WINEPREFIX='{prefix}' winetricks corefonts");
    }
    let mut launch = String::from("\"");
    for ch in path.trim_end_matches('/').chars() {
        if matches!(ch, '\\' | '"' | '$' | '\x60') {
            launch.push('\\');
        }
        launch.push(ch);
    }
    launch.push_str("/run_bepinex.sh\" %command%");
    launch
}

impl Manager {
    pub(in crate::manager) fn show_setup(&mut self, crossover: bool, path: &str, done: Handler) {
        let title = if crossover {
            "framework.beforeInstalling"
        } else {
            "framework.oneMoreStep"
        };
        self.choices(
            title,
            vec![(self.tr("overlays.iHaveCompletedTheseSteps"), done)],
        );
        let dialog = self.dialog.as_mut().unwrap();
        dialog.kind = DialogKind::FrameworkGuide {
            crossover,
            copied: false,
        };
        dialog.body = setup_command(crossover, path);
    }

    fn copy_setup_command(&mut self, command: String) {
        if self.busy("copy_text") {
            return;
        }
        self.call(
            "copy_text",
            json!({"text":command}),
            move |ui, result, _, _| {
                if let Some(dialog) = ui.dialog.as_mut()
                    && let DialogKind::FrameworkGuide { copied, .. } = &mut dialog.kind
                    && dialog.body == command
                {
                    *copied = yes(&result["ok"]);
                }
            },
        );
    }

    pub(in crate::manager) fn setup_steps(
        &self,
        command: &str,
        crossover: bool,
        copied: bool,
        cx: &Cx,
    ) -> Div {
        let p = self.palette();
        let steps = if crossover {
            [
                (
                    "framework.prepareTheCrossoverBottle",
                    "framework.makeSureTheGameLaunchesInCrossover",
                ),
                (
                    "framework.installFonts",
                    "framework.addCorefontsOrTheBepinexConsoleShowsGarbledText",
                ),
                (
                    "framework.installBepinex",
                    "overlays.comeBackHereAndContinueBelow",
                ),
            ]
        } else {
            [
                (
                    "overlays.rightClickTheGameInYourLibrary",
                    "overlays.steamLibraryRightClickOvercooked2",
                ),
                (
                    "overlays.openProperties",
                    "overlays.choosePropertiesGeneral",
                ),
                (
                    "overlays.pasteTheLaunchOptions",
                    "overlays.pasteTheCommandAboveIntoLaunchOptions",
                ),
            ]
        };
        let mut content = self.column().w_full().gap_4();
        if self.error && !self.status.is_empty() {
            content = content.child(self.sub(&self.status).text_color(rgb(p.danger)));
        }
        if command.is_empty() {
            content = content.child(self.sub(if crossover {
                "overlays.noCrossoverBottleDetectedLaunchOvercooked2OnceThroughCrossoverSoTheBottleIsCreatedThenComeBack"
            } else {
                "overlays.noGameFolderDetectedSoTheLaunchCommandCannotBeGeneratedCheckTheGameFolderInSettingsFirst"
            }).text_color(rgb(p.danger)));
        } else if !crossover {
            content = content.child(self.sub("overlays.bepinexIsInstalledLastStepPasteTheCommandBelowIntoTheSteamLaunchOptionsForOvercooked2"));
        }
        if !command.is_empty() {
            let value = command.to_owned();
            let label = if copied {
                "modsOnline.copied"
            } else {
                "modsOnline.copy"
            };
            let color = if copied { self.positive() } else { p.accent };
            let row = self
                .row()
                .flex_nowrap()
                .w_full()
                .rounded_lg()
                .p_3()
                .bg(rgb(p.tile))
                .child(div().flex_1().min_w_0().text_sm().child(value.clone()))
                .child(glyph(if copied { "check" } else { "copy" }, color))
                .child(self.sub(label).text_color(rgb(color)));
            content = content.child(
                self.column()
                    .gap_2()
                    .child(self.sub(if crossover {
                        "overlays.runThisInATerminalToInstallFonts"
                    } else {
                        "overlays.launchOptions"
                    }))
                    .child(
                        self.interactive_row(row, label, cx, move |ui, _, _| {
                            ui.copy_setup_command(value.clone())
                        })
                        .debug_selector(|| "setup-command".into()),
                    ),
            );
        }
        for (index, (label, detail)) in steps.iter().enumerate() {
            content = content.child(
                self.row()
                    .flex_nowrap()
                    .items_start()
                    .gap_3()
                    .child(self.badge(&(index + 1).to_string(), p.accent))
                    .child(
                        self.column()
                            .flex_1()
                            .gap_1()
                            .child(self.heading(label).text_sm())
                            .child(self.sub(detail).text_xs()),
                    ),
            );
        }
        if crossover {
            content = content.child(self.sub("overlays.optionalSkippingItOnlyMakesChineseTextInTheBepinexConsoleShowAsBoxesModsStillLoad").text_xs());
        }
        content
    }
}

#[cfg(test)]
mod tests {
    use super::setup_command;

    #[test]
    fn launch_options_and_bottle_commands_quote_special_characters() {
        assert_eq!(
            setup_command(false, "/Steam/Overcooked! 2/"),
            "\"/Steam/Overcooked! 2/run_bepinex.sh\" %command%"
        );
        assert_eq!(
            setup_command(false, "/A$\"\\\x60"),
            "\"/A\\$\\\"\\\\\\\x60/run_bepinex.sh\" %command%"
        );
        assert_eq!(
            setup_command(true, "/A/Bob's Bottle"),
            "WINEPREFIX='/A/Bob'\\''s Bottle' winetricks corefonts"
        );
        for crossover in [true, false] {
            assert!(setup_command(crossover, "").is_empty());
        }
    }
}

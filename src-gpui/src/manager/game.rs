use super::*;
use std::time::Duration;

impl Manager {
    pub(super) fn toggle_game(&mut self, command: &'static str) {
        let was_running = command == "stop_game";
        let game = self.data("game");
        if self.updates.locked
            || self.game_pending
            || self.exiting()
            || self.applying()
            || self.onboarding.playing
            || yes(&game["kitchen_running"]) != was_running
        {
            return;
        }
        if text(&game["path"]).trim().is_empty() {
            self.report("game.notFound", true);
            return;
        }
        self.game_pending = true;
        self.call_result(command, Value::Null, move |ui, result, _, _| match result {
            Ok(value) if yes(&value["ok"]) => {
                ui.report(text(&value["message"]), false);
                ui.wait_for_game(was_running, 6);
            }
            Ok(value) => {
                ui.game_pending = false;
                ui.report(text(&value["message"]), true);
            }
            Err(error) => {
                ui.game_pending = false;
                ui.report(&error, true);
            }
        });
    }

    // Launching Steam is asynchronous. Use the lightweight game snapshot here
    // so polling cannot invalidate MOD, map, or DIYChef editor generations.
    fn wait_for_game(&mut self, was_running: bool, attempts: u8) {
        if attempts == 0
            || self.updates.locked
            || self.exiting()
            || yes(&self.data("game")["kitchen_running"]) != was_running
        {
            self.game_pending = false;
            return;
        }
        let revision = self.game_revision;
        let id = self.call_result(
            "refresh_game_state",
            Value::Null,
            move |ui, result, w, c| {
                if let Ok(snapshot) = result
                    && revision == ui.game_revision
                {
                    ui.game_revision += 1;
                    ui.data.insert("game", snapshot);
                }
                if yes(&ui.data("game")["kitchen_running"]) != was_running || attempts == 1 {
                    ui.game_pending = false;
                } else {
                    c.spawn_in(w, async move |ui, c| {
                        c.background_executor()
                            .timer(Duration::from_millis(700))
                            .await;
                        let _ = ui.update_in(c, |ui, _, c| {
                            ui.wait_for_game(was_running, attempts - 1);
                            c.notify();
                        });
                    })
                    .detach();
                }
            },
        );
        self.latest.insert("refresh_game_state", id);
    }
}

//! Route ordinary messages through the manager's desktop notification service.
//! Keep progress and recovery messages in the window that owns the operation.
use super::*;
use controls::glyph;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Notifications {
    generation: usize,
    request: Option<u64>,
    timer: Option<Task<()>>,
    hovered: bool,
}

// Match src/notifyDuration.ts in half units. Whitespace is free and each
// CJK character has the same reading time as two Latin characters.
fn display_time(message: &str) -> Duration {
    let mut units = 0u64;
    for c in message.chars().filter(|c| !c.is_whitespace()) {
        units += match c as u32 {
            0x2e80..=0x9fff
            | 0xa960..=0xa97f
            | 0xac00..=0xd7ff
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xff60
            | 0x20000..=0x2fa1f => 2,
            _ => 1,
        };
    }
    Duration::from_millis((3000 + units.saturating_sub(20) * 70).min(15000))
}

impl Manager {
    pub(super) fn report_in_app(&mut self, message: &str, error: bool) {
        // A late receipt must not dismiss a newer message, even if the two
        // messages have identical text.
        if let Some(id) = self.notifications.request.take() {
            self.pending.remove(&id);
        }
        self.notifications = Notifications {
            generation: self.notifications.generation.wrapping_add(1),
            ..Default::default()
        };
        self.status = crate::locale::backend_message(&self.prefs.locale, message);
        self.error = error;
    }

    pub(super) fn report(&mut self, message: &str, error: bool) {
        self.report_in_app(message, error);
        if self.status.trim().is_empty() || self.updates.locked || self.exiting() {
            return;
        }
        self.notifications.request = self.submit(
            "show_system_notification",
            json!({"body":self.status,"foreground":self.window_active}),
            Box::new(|ui, result, _, _| {
                ui.notifications.request = None;
                // As in useNotify, a missing receipt doesn't prove the system
                // rejected the notification. Only retry a confirmed failure.
                if !matches!(result.as_ref().map(text), Ok("unavailable" | "failed")) {
                    ui.status.clear();
                }
            }),
        );
    }

    pub(super) fn notification(
        &mut self,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Option<Stateful<Div>> {
        if self.status.is_empty() || self.notifications.request.is_some() {
            return None;
        }
        // A new report drops the old timer. Even two identical messages each
        // get their own display time. Errors stay until explicitly dismissed.
        if !self.error && !self.notifications.hovered && self.notifications.timer.is_none() {
            let duration = display_time(&self.status);
            self.notifications.timer = Some(cx.spawn(async move |ui, cx| {
                cx.background_executor().timer(duration).await;
                let _ = ui.update(cx, |ui, c| {
                    ui.status.clear();
                    c.notify();
                });
            }));
        }
        let p = self.palette();
        let (icon, color) = if self.error {
            ("circle-alert", p.danger)
        } else {
            ("circle-check", self.positive())
        };
        let opacity = motion::arrival(
            ("notification-motion", self.notifications.generation),
            window,
            cx,
        );
        Some(
            self.row()
                .opacity(opacity)
                .id("notification")
                .occlude()
                .on_hover(cx.listener(|ui, hovered: &bool, _, c| {
                    ui.notifications.hovered = *hovered;
                    ui.notifications.timer = None;
                    c.notify();
                }))
                .debug_selector(|| "notification".into())
                .absolute()
                .right_5()
                .bottom_5()
                .max_w(relative(0.85))
                .flex_nowrap()
                .bg(rgb(p.card))
                .border_1()
                .border_color(rgb(p.line))
                .rounded_xl()
                .shadow_lg()
                .p_2()
                .pl_4()
                .gap_3()
                .child(glyph(icon, color).size_5())
                .child(
                    div()
                        .min_w_0()
                        .max_w(rems(34.))
                        .max_h(rems(7.))
                        .overflow_y_scrollbar()
                        .id("notification-body")
                        .child(div().text_sm().child(self.status.clone())),
                )
                .child(
                    self.tool("x", "nav.close", cx, |ui, _, _| ui.status.clear())
                        .debug_selector(|| "notification-close".into()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::display_time;
    use std::time::Duration;

    #[test]
    fn reading_time_counts_full_width_text_and_ignores_spaces() {
        assert_eq!(display_time("Saved"), Duration::from_secs(3));
        assert_eq!(display_time(&"a ".repeat(21)), Duration::from_millis(3070));
        assert_eq!(display_time(&"字 ".repeat(11)), Duration::from_millis(3140));
        assert_eq!(display_time(&"字".repeat(200)), Duration::from_secs(15));
    }
}

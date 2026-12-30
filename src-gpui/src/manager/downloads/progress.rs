//! Download presentation follows the same units, segment intervals and
//! route selection as downloadPresentation.ts. All byte ranges are [start,end).
use super::*;

pub(super) fn title(phase: &str) -> &'static str {
    match phase {
        "connecting" => "tools.connectingToDownloadSource",
        "switching" => "tools.downloadRace.switching",
        "verifying" => "tools.downloadRace.verifying",
        "locked_failed" => "tools.downloadRace.lockedFailed",
        "merging" => "tools.mergingVolumes",
        _ => "tools.downloading",
    }
}

pub(super) fn fraction(progress: &Value) -> Option<f32> {
    let received = &progress["downloaded"];
    if received == 0 && progress["phase"] != "downloading" {
        return None;
    }
    ratio(received, &progress["total"])
}

fn rate(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB/s", bytes as f64 / 1048576.)
    } else {
        format!("{:.0} KB/s", (bytes as f64 / 1024.).round())
    }
}

pub(super) fn speed(ui: &Manager, progress: &Value) -> String {
    if progress["phase"] != "downloading" {
        return String::new();
    }
    let race = &progress["race"];
    let route = list(&race["sources"])
        .iter()
        .find(|source| source["id"] == race["primary_id"])
        .unwrap_or(progress);
    route["speed_bytes"]
        .as_u64()
        .map(rate)
        .unwrap_or_else(|| ui.tr("tools.downloadRace.measuring"))
}

pub(super) fn amount(ui: &Manager, progress: &Value) -> String {
    let value = size_text(&progress["downloaded"]);
    if progress["total"].as_u64().is_some_and(|n| n > 0) {
        format!("{} / {}", value, size_text(&progress["total"]))
    } else {
        ui.tr("tools.downloadReceived").replace("{amount}", &value)
    }
}

pub(super) fn route(ui: &Manager, progress: &Value) -> String {
    let kind = match text(&progress["route"]) {
        "proxy" => ui.tr("common.proxy"),
        "direct" => ui.tr("common.direct"),
        _ => String::new(),
    };
    [kind.as_str(), text(&progress["route_id"])]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

struct Segment {
    start: u64,
    end: u64,
    received: u64,
    speed: Option<u64>,
}

impl Segment {
    fn state(&self) -> &'static str {
        if self.speed.is_some() {
            "tools.downloadSegments.active"
        } else if self.received == self.end - self.start {
            "tools.downloadSegments.complete"
        } else {
            "tools.downloadSegments.pending"
        }
    }
}

fn segments(progress: &Value) -> Option<Vec<Segment>> {
    let total = progress["total"].as_u64().filter(|&n| n > 0)?;
    let mut offset = 0;
    let mut received = 0u64;
    let mut parts = vec![];
    for part in list(&progress["segments"]) {
        let start = part["start"].as_u64()?;
        let end = part["end"].as_u64()?;
        let done = part["downloaded"].as_u64()?;
        if start != offset || end <= start || end > total || done > end - start {
            return None;
        }
        parts.push(Segment {
            start,
            end,
            received: done,
            speed: yes(&part["active"]).then(|| part["speed_bytes"].as_u64().unwrap_or_default()),
        });
        received += done;
        offset = end;
    }
    (offset == total && received == progress["downloaded"].as_u64()?).then_some(parts)
}

impl Manager {
    pub(super) fn progress_stats(&self, progress: &Value) -> Div {
        let p = self.palette();
        let speed = speed(self, progress);
        let mut row = self.row().gap_3().child(
            self.row()
                .gap_1()
                .child(controls::glyph("database", p.muted))
                .child(self.sub(&amount(self, progress))),
        );
        if !speed.is_empty() {
            row = row.child(
                self.row()
                    .gap_1()
                    .child(controls::glyph("gauge", p.muted))
                    .child(self.sub(&speed)),
            );
        }
        let label = route(self, progress);
        if progress["race"].is_null() && !label.is_empty() {
            row = row
                .child(div().flex_1())
                .child(self.sub(&label).text_xs().truncate());
        }
        row
    }

    pub(super) fn progress_body(
        &self,
        id: u64,
        progress: &Value,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let p = self.palette();
        let parts = segments(progress).unwrap_or_default();
        let fraction = fraction(progress);
        let mut track = div()
            .id("download-track")
            .debug_selector(|| "download-track".into())
            .role(Role::ProgressIndicator)
            .aria_label(self.tr("tools.downloadProgress"))
            .aria_value(amount(self, progress))
            .when_some(fraction, |el, f| el.aria_numeric_value(f as f64 * 100.))
            .w_full()
            .h_2()
            .flex_shrink_0()
            .bg(rgb(p.line))
            .rounded_full()
            .relative()
            .overflow_hidden();
        // Keep numeric/accessible progress authoritative. Only the isolated
        // track fill interpolates; retries and new route/segment IDs do not
        // inherit another transfer's presentation state.
        let track_id = ElementId::from(("download-fill", id));
        let route = SharedString::from(format!(
            "{}:{}:{}:{}",
            text(&progress["file_name"]),
            text(&progress["route"]),
            progress["route_id"],
            progress["race"]["primary_id"]
        ));
        let track_id = ElementId::from((track_id, route));
        if let Some(last) = parts.last() {
            let total = last.end as f32;
            for part in &parts {
                let length = part.end - part.start;
                let fill = motion::progress(
                    part.received as f32 / length as f32,
                    (track_id.clone(), format!("{}:{}", part.start, part.end)).into(),
                    window,
                    cx,
                );
                track = track.child(
                    div()
                        .absolute()
                        .h_full()
                        .left(relative(part.start as f32 / total))
                        .w(relative(length as f32 / total))
                        .when(part.start > 0, |el| {
                            el.border_l_1().border_color(rgb(p.card))
                        })
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .h_full()
                                .bg(rgb(self.brand()))
                                .when(part.start == 0, |fill| fill.rounded_l_full())
                                .when(part.end == last.end && fill == 1., |fill| {
                                    fill.rounded_r_full()
                                })
                                .w(relative(fill)),
                        ),
                );
            }
        } else if let Some(fraction) = fraction {
            let value = motion::progress(fraction, track_id, window, cx);
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(value))
                    .rounded_full()
                    .bg(rgb(self.brand()))
                    .debug_selector(|| "download-fill".into()),
            );
        } else if progress["phase"] != "locked_failed" {
            let bar = div()
                .absolute()
                .h_full()
                .rounded_full()
                .bg(rgb(self.brand()));
            track = track.child(motion::connecting_bar(bar, cx));
        }
        let mut body = self
            .column()
            .gap_3()
            .child(track)
            .child(self.progress_stats(progress));
        if !parts.is_empty() {
            let show = self.transfer.as_ref().is_some_and(|state| state.segments);
            let active = parts.iter().filter(|p| p.speed.is_some()).count();
            let label = format!(
                "{} · {}",
                self.tr("tools.downloadSegments.details"),
                self.tr(&format!(
                    "tools.downloadSegments.activeCount?count={active}"
                ))
            );
            body = body.child(
                self.download_toggle(&label, show, cx, move |state| {
                    state.segments = !state.segments
                })
                .debug_selector(|| "download-segments".into()),
            );
            if show {
                for part in &parts {
                    let range = self.tr(&format!(
                        "tools.downloadSegments.offset?start={}&end={}",
                        part.start,
                        part.end - 1
                    ));
                    let stats = format!(
                        "{} / {}",
                        size_text(&json!(part.received)),
                        size_text(&json!(part.end - part.start))
                    );
                    let row = self
                        .row()
                        .gap_2()
                        .child(self.sub(&range).text_xs())
                        .child(div().flex_1())
                        .child(self.sub(part.state()).text_xs())
                        .child(self.sub(&stats).text_xs())
                        .when_some(part.speed, |row, v| row.child(self.sub(&rate(v)).text_xs()));
                    body = body.child(row);
                }
            }
        }
        body.children(self.race_details(id, progress, cx))
            .children(self.volume_details(id, progress, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{fraction, json, rate, segments};
    #[test]
    fn segments_must_match_the_entire_current_transfer() {
        let mut p = json!({"total":10,"downloaded":7,"phase":"downloading","segments":[
            {"start":0,"end":6,"downloaded":6},
            {"start":6,"end":10,"downloaded":1,"active":true,"speed_bytes":256}
        ]});
        let parts = segments(&p).unwrap();
        assert_eq!(parts[0].state(), "tools.downloadSegments.complete");
        assert_eq!(parts[1].state(), "tools.downloadSegments.active");
        assert_eq!(fraction(&p), Some(0.7));
        for (key, number) in [
            ("start", 5),
            ("end", 11),
            ("end", 6),
            ("downloaded", 0),
            ("downloaded", 5),
        ] {
            let mut stale = p.clone();
            stale["segments"][1][key] = json!(number);
            assert!(segments(&stale).is_none());
        }
        p["downloaded"] = json!(0);
        p["phase"] = json!("connecting");
        assert_eq!(fraction(&p), None);
        assert_eq!(rate(512), "1 KB/s");
        assert_eq!(rate(1572864), "1.5 MB/s");
    }
}

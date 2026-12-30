//! Keep the connection test in sync with the host even if an older snapshot
//! arrives after an event. Opening the details never restarts a measurement.
use super::*;
use framework::size_text;

const KEY: &str = "get_preferred_ip_status";
const TITLE: &str = "proxy.benchmark.title";

fn ranked_speeds(status: &Value) -> Vec<u64> {
    let mut samples = list(&status["speeds"])
        .iter()
        .filter_map(Value::as_u64)
        .collect::<Vec<_>>();
    samples.sort_unstable_by(|a, b| b.cmp(a));
    samples.truncate(10);
    samples
}

impl Manager {
    pub(super) fn accept_benchmark(&mut self, status: Value) {
        let Some(generation) = status["generation"].as_u64() else {
            return;
        };
        if self.data(KEY)["generation"]
            .as_u64()
            .is_some_and(|n| generation <= n)
        {
            return;
        }
        self.data.insert(KEY, status);
        if self
            .dialog
            .as_ref()
            .is_some_and(|d| d.kind == DialogKind::Benchmark)
        {
            self.benchmark();
        }
    }

    pub(super) fn benchmark(&mut self) {
        self.dialog = Some(self.benchmark_details());
    }

    pub(super) fn benchmark_details(&self) -> controls::Dialog {
        let status = self.data(KEY);
        let total = status["total"].as_u64().unwrap_or_default();
        let completed = status["completed"].as_u64().unwrap_or_default();
        let state = if yes(&status["running"]) {
            "proxy.benchmark.running"
        } else if total > 0 && completed >= total {
            "proxy.benchmark.complete"
        } else {
            "proxy.benchmark.idle"
        };
        let mut body = format!(
            "{}    {}\n{}    {completed}/{total}\n\n{}",
            self.tr("proxy.benchmark.state"),
            self.tr(state),
            self.tr("proxy.benchmark.progress"),
            self.tr("proxy.benchmark.topSpeeds")
        );
        for (rank, speed) in ranked_speeds(status).into_iter().enumerate() {
            body.push_str(&format!("\n{}.  {}/s", rank + 1, size_text(&speed.into())));
        }
        let restart = yes(&status["configured"]) && yes(&status["canRestart"]);
        let mut dialog = controls::Dialog {
            kind: DialogKind::Benchmark,
            title: self.tr(TITLE),
            body,
            actions: vec![],
            fields: vec![],
            editor: None,
            pictures: vec![],
        };
        if restart && !self.busy("restart_preferred_ip_benchmark") {
            let label = self.tr("proxy.benchmark.restart");
            dialog.actions.push((
                label,
                Rc::new(|ui, _, _| {
                    ui.call(
                        "restart_preferred_ip_benchmark",
                        Value::Null,
                        |ui, _, _, _| ui.load(KEY),
                    );
                }),
            ));
        }
        dialog
    }
}

#[cfg(test)]
mod tests {
    use super::{json, ranked_speeds};

    #[test]
    fn rank_only_the_ten_best_measurements() {
        let status = json!({"speeds":[3,4,2,1,5,6,8,7,9,10,11,-1,null]});
        assert_eq!(ranked_speeds(&status), vec![11, 10, 9, 8, 7, 6, 5, 4, 3, 2]);
    }
}

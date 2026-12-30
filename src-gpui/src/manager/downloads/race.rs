//! Keep route controls stable while speeds fluctuate. The thresholds and
//! visible-row policy match downloadRaceRanking.ts and downloadRaceRetirement.ts.
use super::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const VISIBLE: usize = 5;
const LEAD_MS: u64 = 1500;
pub(super) const GRACE: Duration = Duration::from_secs(3);

fn group(source: &Value) -> u8 {
    match text(&source["phase"]) {
        "downloading" if source["speed_bytes"].is_u64() => 0,
        "connecting" | "downloading" | "verifying" => 1,
        "queued" => 2,
        _ => 3,
    }
}

#[derive(Default)]
pub(super) struct Ranking {
    order: Vec<u64>,
    elapsed: u64,
    leads: HashMap<(u64, u64), u64>,
    retired: HashMap<u64, (bool, Instant)>,
    pub expanded: bool,
    pub show_retired: bool,
}

impl Ranking {
    // Return true if the view needs a timer for a new retiring route.
    pub fn update(&mut self, race: &Value, now: Instant) -> bool {
        let elapsed = race["elapsed_ms"].as_u64().unwrap_or_default();
        if elapsed < self.elapsed {
            *self = Self::default();
        }
        self.elapsed = elapsed;
        let sources = list(&race["sources"]);
        let by_id = sources
            .iter()
            .filter_map(|s| Some((s["id"].as_u64()?, s)))
            .collect::<HashMap<_, _>>();
        self.order.retain(|id| by_id.contains_key(id));
        let mut added = false;
        let mut old = std::mem::take(&mut self.retired);
        for source in sources {
            let Some(id) = source["id"].as_u64() else {
                continue;
            };
            if !self.order.contains(&id) {
                self.order.push(id)
            }
            if source["id"] != race["locked_id"]
                && matches!(text(&source["phase"]), "failed" | "slow")
            {
                let failed = source["phase"] == "failed";
                let entry = old
                    .remove(&id)
                    .filter(|(prev, _)| *prev == failed)
                    .unwrap_or_else(|| {
                        added = true;
                        (failed, now + GRACE)
                    });
                self.retired.insert(id, entry);
            }
        }
        if self.retired.is_empty() {
            self.show_retired = false;
        }
        if !race["locked_id"].is_null() {
            self.leads.clear();
            return added;
        }
        self.order.sort_by_key(|id| group(by_id[id]));
        let mut sustained = HashSet::new();
        let measured = self
            .order
            .iter()
            .take_while(|id| group(by_id[id]) == 0)
            .count();
        for i in 0..measured {
            let first = self.order[i];
            let before = by_id[&first]["speed_bytes"].as_u64().unwrap() as u128;
            for &second in &self.order[i + 1..measured] {
                let after = by_id[&second]["speed_bytes"].as_u64().unwrap() as u128;
                if after > before && after * 10 >= before * 13 {
                    self.leads.entry((first, second)).or_insert(elapsed);
                    sustained.insert((first, second));
                }
            }
        }
        self.leads.retain(|pair, _| sustained.contains(pair));
        for i in 1..measured {
            for j in (1..=i).rev() {
                let Some(since) = self.leads.get(&(self.order[j - 1], self.order[j])) else {
                    break;
                };
                if elapsed - since < LEAD_MS {
                    break;
                }
                self.order.swap(j - 1, j);
            }
        }
        added
    }

    pub fn rows<'a>(&self, race: &'a Value, now: Instant) -> Rows<'a> {
        let mut rows = Rows::default();
        let sources = list(&race["sources"]);
        for id in &self.order {
            let Some(source) = sources.iter().find(|s| s["id"] == *id) else {
                continue;
            };
            if self
                .retired
                .get(id)
                .is_some_and(|(_, expiry)| now >= *expiry)
            {
                rows.retired.push(source);
            } else {
                rows.active += usize::from(group(source) < 2);
                rows.live.push(source);
            }
        }
        rows.count = rows.live.len();
        if !self.expanded && rows.count > VISIBLE {
            let pinned = |s: &&Value| s["id"] == race["primary_id"] || s["id"] == race["locked_id"];
            let mut spare = VISIBLE - rows.live.iter().filter(|s| pinned(s)).count();
            rows.live.retain(|s| {
                if pinned(s) {
                    true
                } else if spare > 0 {
                    spare -= 1;
                    true
                } else {
                    false
                }
            });
        }
        rows
    }
}

#[derive(Default)]
pub(super) struct Rows<'a> {
    pub live: Vec<&'a Value>,
    pub retired: Vec<&'a Value>,
    pub count: usize,
    pub active: usize,
}

impl Rows<'_> {
    pub fn can_expand(&self) -> bool {
        self.count > VISIBLE
    }
}

#[cfg(test)]
mod tests {
    use super::{GRACE, Instant, Ranking, json};
    #[test]
    fn speeds_have_to_lead_continuously_and_locked_routes_keep_their_place() {
        let mut ranking = Ranking::default();
        let now = Instant::now();
        let mut race = json!({"sources":[{"id":1,"phase":"downloading","speed_bytes":100},{"id":2,"phase":"downloading","speed_bytes":131}]});
        for (ms, speed, expected) in [
            (1, 131, 1),
            (1010, 129, 1),
            (1500, 130, 1),
            (2999, 130, 1),
            (3000, 130, 2),
        ] {
            race["elapsed_ms"] = json!(ms);
            race["sources"][1]["speed_bytes"] = json!(speed);
            ranking.update(&race, now);
            assert_eq!(ranking.order[0], expected);
        }
        race["locked_id"] = json!(1);
        race["sources"][1]["phase"] = json!("slow");
        ranking.update(&race, now);
        assert_eq!(ranking.order, [2, 1]);
    }

    #[test]
    fn primary_and_locked_routes_stay_visible_and_retired_sources_can_return() {
        let mut ranking = Ranking::default();
        let now = Instant::now();
        let mut race = json!({"sources":(0..9).map(|id|json!({"id":id,"phase":"connecting"})).collect::<Vec<_>>(),"primary_id":7,"locked_id":8});
        race["sources"][1]["phase"] = json!("slow");
        race["sources"][8]["phase"] = json!("failed");
        assert!(ranking.update(&race, now));
        let rows = ranking.rows(&race, now);
        assert_eq!(rows.live.len(), 5);
        assert!(rows.retired.is_empty());
        assert!(rows.live.iter().any(|s| s["id"] == 7));
        assert!(rows.live.iter().any(|s| s["id"] == 8));
        let rows = ranking.rows(&race, now + GRACE);
        assert_eq!(rows.retired.len(), 1);
        assert_eq!(rows.retired[0]["id"], 1);
        race["sources"][1]["phase"] = json!("connecting");
        ranking.update(&race, now + GRACE);
        ranking.expanded = true;
        assert_eq!(ranking.rows(&race, now + GRACE).live.len(), 9);
    }
}

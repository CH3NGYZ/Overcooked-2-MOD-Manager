use super::groups::Origin;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 256 * 1024;
const MAX_ENTRIES: usize = 512;
const SUCCESS_SECONDS: u64 = 6 * 60 * 60;
const FAILURE_SECONDS: u64 = 15 * 60;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Score {
    region: String,
    origin: Origin,
    ip: IpAddr,
    at: u64,
    speed: Option<u64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Scores {
    benchmark_url: Option<String>,
    entries: Vec<Score>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Score {
    fn fresh(&self, time: u64) -> bool {
        time.checked_sub(self.at).is_some_and(|age| {
            age < if self.speed.is_some() {
                SUCCESS_SECONDS
            } else {
                FAILURE_SECONDS
            }
        })
    }
}

impl Scores {
    pub(super) fn load(path: &Path) -> Self {
        fn read(path: &Path) -> Option<Scores> {
            let mut bytes = Vec::new();
            File::open(path)
                .ok()?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_BYTES {
                return None;
            }
            let scores = serde_json::from_slice::<Scores>(&bytes).ok()?;
            (scores.entries.len() <= MAX_ENTRIES).then_some(scores)
        }
        read(path).unwrap_or_default()
    }

    pub(super) fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        super::super::history::write(path, &bytes)
    }

    pub(super) fn get(&self, region: &str, origin: &Origin, ip: IpAddr) -> Option<Option<u64>> {
        let time = now();
        self.entries
            .iter()
            .find(|entry| {
                entry.region == region
                    && entry.origin == *origin
                    && entry.ip == ip
                    && entry.fresh(time)
            })
            .map(|entry| entry.speed.filter(|speed| *speed > 0))
    }

    pub(super) fn select_benchmark_url(&mut self, url: String) -> bool {
        if self.benchmark_url.as_ref() == Some(&url) {
            return false;
        }
        self.benchmark_url = Some(url);
        self.entries.clear();
        true
    }

    pub(super) fn clear_samples(&mut self, region: &str, addresses: &super::Addresses) {
        self.entries.retain(|entry| {
            entry.region != region
                || !addresses
                    .get(&entry.origin)
                    .is_some_and(|ips| ips.contains(&entry.ip))
        });
    }

    pub(super) fn record(
        &mut self,
        region: &str,
        origin: &Origin,
        ip: IpAddr,
        speed: Option<u64>,
        transfer: bool,
    ) {
        self.record_at(region, origin, ip, speed, transfer, now());
    }

    fn record_at(
        &mut self,
        region: &str,
        origin: &Origin,
        ip: IpAddr,
        speed: Option<u64>,
        transfer: bool,
        time: u64,
    ) {
        self.entries.retain(|entry| entry.fresh(time));
        let index = self
            .entries
            .iter()
            .position(|entry| entry.region == region && entry.origin == *origin && entry.ip == ip);
        let old = index.map(|index| self.entries.remove(index));
        let speed = match (old.as_ref().and_then(|entry| entry.speed), speed) {
            (Some(old), Some(new)) => {
                // A real file is a better signal than a short synthetic sample.
                let (old_weight, new_weight) = if transfer { (2, 2) } else { (3, 1) };
                Some(((u128::from(old) * old_weight + u128::from(new) * new_weight) / 4) as u64)
            }
            (Some(_), None) => {
                // Do not overwrite a successful transfer that finished during a probe round.
                self.entries.extend(old);
                return;
            }
            (None, speed) => speed,
        };
        self.entries.push(Score {
            region: region.to_owned(),
            origin: origin.clone(),
            ip,
            at: time,
            speed,
        });
        if self.entries.len() > MAX_ENTRIES {
            self.entries.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_sample_asset_invalidates_cached_scores() {
        let mut scores = Scores::default();
        let origin = ("com.example.score".into(), 443);
        let ip = "1.1.1.1".parse().unwrap();
        assert!(scores.select_benchmark_url("first".into()));
        scores.record("cn", &origin, ip, Some(1000), false);
        assert!(!scores.select_benchmark_url("first".into()));
        assert_eq!(scores.get("cn", &origin, ip), Some(Some(1000)));
        assert!(scores.select_benchmark_url("second".into()));
        assert_eq!(scores.get("cn", &origin, ip), None);
    }

    #[test]
    fn retest_clears_current_addresses_without_resetting_other_regions() {
        let mut scores = Scores::default();
        let origin = ("com.example.score".into(), 443);
        let first = "1.1.1.1".parse().unwrap();
        let second = "8.8.8.8".parse().unwrap();
        scores.record("cn", &origin, first, Some(1000), false);
        scores.record("cn", &origin, second, None, false);
        scores.record("global", &origin, first, Some(2000), false);
        scores.clear_samples(
            "cn",
            &super::super::Addresses::from([(origin.clone(), [first, second].into())]),
        );
        assert_eq!(scores.get("cn", &origin, first), None);
        assert_eq!(scores.get("cn", &origin, second), None);
        assert_eq!(scores.get("global", &origin, first), Some(Some(2000)));
    }

    #[test]
    fn scores_persist_by_region_origin_and_ip_and_expire() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("preferred.json");
        let mut scores = Scores::default();
        let origin = ("com.example.score".into(), 443);
        let other = ("com.example.other".into(), 443);
        let ip = "1.1.1.1".parse().unwrap();
        let missing = "1.0.0.1".parse().unwrap();
        let stale = "8.8.8.8".parse().unwrap();
        scores.record_at(
            "cn",
            &origin,
            stale,
            Some(9000),
            false,
            now() - SUCCESS_SECONDS,
        );
        scores.record("cn", &origin, ip, Some(1000), false);
        scores.record("cn", &origin, ip, Some(3000), true);
        scores.record("cn", &origin, ip, None, false);
        scores.record("cn", &origin, missing, None, false);
        scores.save(&path).unwrap();
        let loaded = Scores::load(&path);
        assert_eq!(loaded.get("cn", &origin, ip), Some(Some(2000)));
        assert_eq!(loaded.get("us", &origin, ip), None);
        assert_eq!(loaded.get("cn", &other, ip), None);
        assert_eq!(loaded.get("cn", &origin, missing), Some(None));
        assert_eq!(loaded.get("cn", &origin, stale), None);
    }
}

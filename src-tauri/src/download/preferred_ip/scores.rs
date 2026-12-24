use crate::models::DataProvider;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ROUNDS: usize = 8;
pub(super) const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Sample {
    Pending,
    Failed,
    Speed(u64),
}

pub(super) type Results = BTreeMap<IpAddr, Sample>;

#[derive(Serialize, Deserialize)]
struct Round {
    scope: String,
    at: u64,
    samples: Results,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Store(Vec<Round>);

pub(super) fn scope(
    provider: DataProvider,
    region: &str,
    sample: &str,
    domains: &[String],
) -> String {
    // Do not reuse speeds measured with the old truncated response body.
    let bytes = serde_json::to_vec(&("full-body", provider, region, sample, domains))
        .expect("serializable benchmark scope");
    format!("{:x}", Sha256::digest(bytes))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Round {
    fn remaining(&self, time: u64) -> Option<Duration> {
        let elapsed = Duration::from_secs(time.checked_sub(self.at)?);
        (elapsed < LIFETIME).then(|| LIFETIME - elapsed)
    }
}

impl Store {
    pub(super) fn load(path: &Path) -> Self {
        fn read(path: &Path) -> Option<Store> {
            let mut bytes = Vec::new();
            File::open(path)
                .ok()?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_BYTES {
                return None;
            }
            let store: Store = serde_json::from_slice(&bytes).ok()?;
            (store.0.len() <= MAX_ROUNDS).then_some(store)
        }
        read(path).unwrap_or_default()
    }

    pub(super) fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Ok(());
        }
        super::super::history::write(path, &bytes)
    }

    pub(super) fn get(&self, scope: &str) -> Option<(Results, Duration)> {
        let round = self.0.iter().find(|round| round.scope == scope)?;
        let remaining = round.remaining(now())?;
        round
            .samples
            .iter()
            .all(|(ip, sample)| {
                crate::dns::is_public_ip(*ip)
                    && !matches!(sample, Sample::Pending | Sample::Speed(0))
            })
            .then(|| (round.samples.clone(), remaining))
    }

    pub(super) fn remove(&mut self, scope: &str) {
        self.0.retain(|round| round.scope != scope);
    }

    pub(super) fn record(&mut self, scope: String, results: Results) {
        let at = now();
        self.0
            .retain(|round| round.scope != scope && round.remaining(at).is_some());
        if self.0.len() >= MAX_ROUNDS {
            self.0.remove(0);
        }
        self.0.push(Round {
            scope,
            at,
            samples: results,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_round_persists_for_24_hours_and_is_scoped_to_source_and_samples() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("preferred.json");
        let sample = "https://mirror.example/sample";
        let domains = ["com.example.dns".into()];
        let id = scope(DataProvider::Github, "cn", sample, &domains);
        assert_ne!(id, scope(DataProvider::Builtin, "cn", sample, &domains));
        assert_ne!(id, scope(DataProvider::Github, "global", sample, &domains));
        assert_ne!(id, scope(DataProvider::Github, "cn", sample, &[]));
        let results = Results::from([
            ("1.1.1.1".parse().unwrap(), Sample::Speed(42)),
            ("8.8.8.8".parse().unwrap(), Sample::Failed),
        ]);
        let mut store = Store::default();
        store.record(id.clone(), results.clone());
        store.save(&path).unwrap();
        let mut loaded = Store::load(&path);
        assert_eq!(loaded.get(&id).unwrap().0, results);
        let at = loaded.0[0].at;
        assert_eq!(
            loaded.0[0].remaining(at + LIFETIME.as_secs() - 1),
            Some(Duration::from_secs(1))
        );
        assert_eq!(loaded.0[0].remaining(at + LIFETIME.as_secs()), None);
        let changed = scope(
            DataProvider::Github,
            "cn",
            "https://mirror.example/other",
            &domains,
        );
        assert!(loaded.get(&changed).is_none());
        loaded.remove(&id);
        assert!(loaded.get(&id).is_none());
    }

    #[test]
    fn old_per_proxy_cache_and_unusable_scores_do_not_enter_the_shared_ranking() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("preferred.json");
        std::fs::write(
            &path,
            format!(r#"[{{"scope":"old","at":{},"entries":[]}}]"#, now()),
        )
        .unwrap();
        let mut store = Store::load(&path);
        assert!(store.0.is_empty());
        for (ip, sample) in [
            ("127.0.0.1", Sample::Speed(100)),
            ("8.8.8.8", Sample::Pending),
            ("8.8.8.8", Sample::Speed(0)),
        ] {
            store.record(
                "test".into(),
                Results::from([(ip.parse().unwrap(), sample)]),
            );
            assert!(store.get("test").is_none());
        }
    }
}

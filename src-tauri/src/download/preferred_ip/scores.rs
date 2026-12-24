use super::groups::{Groups, Key};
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

pub(super) type Results = BTreeMap<Key, BTreeMap<IpAddr, Sample>>;

#[derive(Serialize, Deserialize)]
struct Round {
    scope: String,
    at: u64,
    entries: Vec<(Key, BTreeMap<IpAddr, Sample>)>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Store(Vec<Round>);

pub(super) fn scope(provider: DataProvider, region: &str, groups: &Groups) -> String {
    let definition: Vec<_> = groups
        .iter()
        .map(|(key, group)| (key, &group.ids, &group.domains, group.sample.as_str()))
        .collect();
    let bytes =
        serde_json::to_vec(&(provider, region, definition)).expect("serializable benchmark scope");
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

    pub(super) fn get(&self, scope: &str, groups: &Groups) -> Option<(Results, Duration)> {
        let round = self.0.iter().find(|round| round.scope == scope)?;
        let remaining = round.remaining(now())?;
        let results = Results::from_iter(round.entries.iter().cloned());
        (round.entries.len() == groups.len()
            && results.keys().eq(groups.keys())
            && results.values().flatten().all(|(ip, sample)| {
                crate::dns::is_public_ip(*ip)
                    && !matches!(sample, Sample::Pending | Sample::Speed(0))
            }))
        .then_some((results, remaining))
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
            entries: results.into_iter().collect(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::groups::Group;
    use super::*;
    use crate::network_policy::Intent;

    #[test]
    fn complete_round_persists_for_24_hours_and_is_scoped_to_source_and_samples() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("preferred.json");
        let key = (Intent::Raw, ("com.example.mirror".into(), 443));
        let mut groups = Groups::from([(
            key.clone(),
            Group {
                ids: ["raw".into()].into(),
                domains: ["com.example.dns".into()].into(),
                sample: "https://mirror.example/sample".parse().unwrap(),
            },
        )]);
        let id = scope(DataProvider::Github, "cn", &groups);
        assert_ne!(id, scope(DataProvider::Builtin, "cn", &groups));
        assert_ne!(id, scope(DataProvider::Github, "global", &groups));
        let results = Results::from([(
            key.clone(),
            BTreeMap::from([
                ("1.1.1.1".parse().unwrap(), Sample::Speed(42)),
                ("8.8.8.8".parse().unwrap(), Sample::Failed),
            ]),
        )]);
        let mut store = Store::default();
        store.record(id.clone(), results.clone());
        store.save(&path).unwrap();
        let mut loaded = Store::load(&path);
        assert_eq!(loaded.get(&id, &groups).unwrap().0, results);
        let at = loaded.0[0].at;
        assert_eq!(
            loaded.0[0].remaining(at + LIFETIME.as_secs() - 1),
            Some(Duration::from_secs(1))
        );
        assert_eq!(loaded.0[0].remaining(at + LIFETIME.as_secs()), None);
        groups
            .get_mut(&key)
            .unwrap()
            .sample
            .set_path("/replacement");
        assert!(
            loaded
                .get(&scope(DataProvider::Github, "cn", &groups), &groups)
                .is_none()
        );
        loaded.remove(&id);
        assert!(loaded.get(&id, &groups).is_none());
    }
}

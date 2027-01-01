//! Release pages are display history, not a complete repository cache entry.
use super::{FetchResult, STALE_RETENTION};
use crate::models::ReleaseInfo;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

pub(crate) type ReleasePageReader<'a> = dyn Fn(&ReleasePageUpdate) + Sync + 'a;

pub(crate) struct ReleasePageUpdate {
    pub(crate) number: u32,
    pub(crate) size: u32,
    pub(crate) releases: Arc<Vec<ReleaseInfo>>,
    pub(crate) history: Arc<Vec<ReleaseInfo>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReleaseApi {
    #[default]
    Provider,
    GitcodeWeb,
}

pub(crate) struct AcceptedPage<'a> {
    pub(crate) number: u32,
    pub(crate) size: u32,
    pub(crate) terminal: bool,
    pub(crate) releases: &'a [ReleaseInfo],
}

#[derive(Clone, Default)]
pub(crate) struct ReleasePages(Arc<Mutex<Subscribers>>);

#[derive(Default)]
struct Subscribers {
    latest: Option<Arc<ReleasePageUpdate>>,
    accepted_live_page: bool,
    readers: Vec<mpsc::UnboundedSender<Arc<ReleasePageUpdate>>>,
}

impl ReleasePages {
    pub(crate) fn send(&self, update: ReleasePageUpdate) {
        let update = Arc::new(update);
        let mut shared = self.0.lock().unwrap_or_else(|error| error.into_inner());
        shared
            .readers
            .retain(|reader| reader.send(update.clone()).is_ok());
        shared.accepted_live_page |= update.number > 0;
        shared.latest = Some(update);
    }

    pub(super) fn reset(&self) {
        let mut shared = self.0.lock().unwrap_or_else(|error| error.into_inner());
        shared.latest = None;
        shared.accepted_live_page = false;
    }

    pub(super) fn finish(&self, failed: bool) -> bool {
        let mut shared = self.0.lock().unwrap_or_else(|error| error.into_inner());
        shared.latest = shared.latest.take().filter(|_| failed).map(|page| {
            // Same-pass readers can still show history after failure, but must
            // not inherit live preview authorization from the finished request.
            Arc::new(ReleasePageUpdate {
                number: 0,
                size: 0,
                releases: Arc::default(),
                history: page.history.clone(),
            })
        });
        shared.accepted_live_page
    }

    pub(super) async fn receive(
        &self,
        observer: &ReleasePageReader<'_>,
        work: impl Future<Output = FetchResult>,
    ) -> FetchResult {
        let (send, mut receive) = mpsc::unbounded_channel();
        {
            let mut shared = self.0.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(latest) = &shared.latest {
                let _ = send.send(latest.clone());
            }
            shared.readers.retain(|reader| !reader.is_closed());
            shared.readers.push(send);
        }
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                Some(page) = receive.recv() => observer(&page),
                result = &mut work => {
                    // The last request may complete in the same poll as its page update.
                    while let Ok(page) = receive.try_recv() {
                        observer(&page);
                    }
                    return result;
                }
            }
        }
    }
}

type PageRows = BTreeMap<u64, Vec<ReleaseInfo>>;

#[derive(Default)]
pub(super) struct Histories(Mutex<HashMap<String, (Instant, Arc<Mutex<History>>)>>);

#[derive(Default)]
struct History {
    revision: u64,
    last_api: ReleaseApi,
    by_api: BTreeMap<ReleaseApi, PageRows>,
}

pub(crate) struct HistoryRefresh {
    entry: Arc<Mutex<History>>,
    revision: u64,
    initial: Arc<Vec<ReleaseInfo>>,
}

impl Histories {
    pub(super) fn begin(&self, key: String) -> HistoryRefresh {
        let now = Instant::now();
        let entry = {
            let mut entries = self.0.lock().unwrap_or_else(|error| error.into_inner());
            entries.retain(|scope, (touched, entry)| {
                scope == &key
                    || Arc::strong_count(entry) > 1
                    || now.duration_since(*touched) < STALE_RETENTION
            });
            let (touched, entry) = entries.entry(key).or_insert_with(|| (now, Arc::default()));
            *touched = now;
            entry.clone()
        };
        let (revision, initial) = {
            let mut history = entry.lock().unwrap_or_else(|error| error.into_inner());
            history.revision += 1;
            let initial = history
                .by_api
                .get(&history.last_api)
                .map_or_else(Vec::new, flatten);
            (history.revision, Arc::new(initial))
        };
        HistoryRefresh {
            entry,
            revision,
            initial,
        }
    }
}

impl HistoryRefresh {
    pub(crate) fn initial(&self) -> &Arc<Vec<ReleaseInfo>> {
        &self.initial
    }

    pub(crate) fn update(
        &self,
        api: ReleaseApi,
        page: AcceptedPage<'_>,
        current: &[ReleaseInfo],
    ) -> ReleasePageUpdate {
        let releases = Arc::new(current.to_vec());
        // A newer request owns the shared history, not this caller's Channel.
        let history = self.accept(api, &page).unwrap_or_else(|| releases.clone());
        ReleasePageUpdate {
            number: page.number,
            size: page.size,
            releases,
            history,
        }
    }

    fn accept(&self, api: ReleaseApi, page: &AcceptedPage<'_>) -> Option<Arc<Vec<ReleaseInfo>>> {
        let mut entry = self.entry.lock().unwrap_or_else(|error| error.into_inner());
        if entry.revision != self.revision {
            return None;
        }
        entry.last_api = api;
        let offset = u64::from(page.number - 1) * u64::from(page.size);
        let rows = entry.by_api.entry(api).or_default();
        rows.insert(offset, page.releases.to_vec());
        if page.terminal {
            rows.retain(|start, _| *start <= offset);
        }
        Some(Arc::new(flatten(rows)))
    }
}

fn flatten(rows: &PageRows) -> Vec<ReleaseInfo> {
    let mut tags = HashSet::new();
    rows.values()
        .flatten()
        .filter(|release| tags.insert(release.tag_name.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests;

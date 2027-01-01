use crate::{models::ReleaseInfo, release_cache::AcceptedPage};
use std::future::Future;

pub(crate) const RELEASE_PAGE_SIZE: u32 = 100;

type WindowObserver<'a> = Option<&'a (dyn Fn(AcceptedPage<'_>, &[ReleaseInfo]) + Sync)>;

/// The raw response count controls pagination, before invalid releases or source
/// assets are filtered. Errors never turn an incomplete snapshot into success.
pub(crate) async fn collect_release_pages<T, E, F, Fut>(mut fetch: F) -> Result<Vec<T>, E>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, usize), E>>,
{
    let mut all = Vec::new();
    let mut page = 1;
    loop {
        let (items, received) = fetch(page).await?;
        all.extend(items);
        if received < RELEASE_PAGE_SIZE as usize {
            return Ok(all);
        }
        page += 1;
    }
}

pub(crate) async fn collect_release_pages_with_expiry<T, E, F, Fut>(
    page_size: u32,
    mut fetch: F,
    mut publish: impl FnMut(&[T]),
) -> Result<(Vec<T>, i64), E>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, usize, i64), E>>,
{
    let mut all = Vec::new();
    let mut page = 1;
    let mut expires_at = i64::MAX;
    loop {
        let (items, received, page_expires_at) = fetch(page).await?;
        let has_items = !items.is_empty();
        all.extend(items);
        expires_at = expires_at.min(page_expires_at);
        if has_items {
            publish(&all);
        }
        if received < page_size as usize {
            return Ok((all, expires_at));
        }
        page += 1;
    }
}

/// Provider offsets are (page - 1) * per_page. Reduce only the final
/// bounded window, preserving the offset without fetching beyond the cap.
fn page_at(offset: u64, per_page: u32, limit: Option<u32>) -> (u32, u32) {
    let remaining = limit.map_or(per_page, |limit| {
        per_page.min((u64::from(limit) - offset) as u32)
    });
    let size = (1..=remaining)
        .rev()
        .find(|size| offset.is_multiple_of(u64::from(*size)))
        .expect("nonempty window");
    ((offset / u64::from(size) + 1) as u32, size)
}

pub(super) async fn collect_release_window<E, F, Fut>(
    per_page: u32,
    limit: Option<u32>,
    mut fetch: F,
    observer: WindowObserver<'_>,
) -> Result<(Vec<ReleaseInfo>, i64), E>
where
    F: FnMut(u32, u32) -> Fut,
    Fut: Future<Output = Result<(Vec<ReleaseInfo>, usize, i64), E>>,
{
    let mut all = Vec::new();
    let mut tags = std::collections::HashSet::new();
    let mut offset = 0;
    let mut expiry = i64::MAX;
    loop {
        let (number, size) = page_at(offset, per_page, limit);
        let (items, received, page_expiry) = fetch(number, size).await?;
        all.extend(
            items
                .iter()
                .filter(|item| tags.insert(item.tag_name.clone()))
                .cloned(),
        );
        expiry = expiry.min(page_expiry);
        offset += received as u64;
        let terminal =
            received < size as usize || limit.is_some_and(|cap| offset >= u64::from(cap));
        if let Some(publish) = observer {
            // Accepted empty and duplicate-only pages still replace their history window.
            publish(
                AcceptedPage {
                    number,
                    size,
                    terminal,
                    releases: &items,
                },
                &all,
            );
        }
        if terminal {
            return Ok((all, expiry));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_raw_page_continues_even_when_projection_discards_items() {
        let mut pages = Vec::new();
        let result = collect_release_pages(|page| {
            pages.push(page);
            std::future::ready(Ok::<_, ()>((
                vec![page],
                if page < 3 {
                    RELEASE_PAGE_SIZE as usize
                } else {
                    9
                },
            )))
        })
        .await
        .unwrap();
        assert_eq!(pages, [1, 2, 3]);
        assert_eq!(result, [1, 2, 3]);
    }

    #[tokio::test]
    async fn exact_multiple_requires_the_final_empty_page() {
        let mut pages = Vec::new();
        collect_release_pages(|page| {
            pages.push(page);
            std::future::ready(Ok::<_, ()>((
                Vec::<()>::new(),
                if page < 3 {
                    RELEASE_PAGE_SIZE as usize
                } else {
                    0
                },
            )))
        })
        .await
        .unwrap();
        assert_eq!(pages, [1, 2, 3]);
    }

    #[tokio::test]
    async fn later_failure_does_not_publish_a_partial_snapshot() {
        let result = collect_release_pages(|page| {
            std::future::ready(if page == 1 {
                Ok((vec![1], RELEASE_PAGE_SIZE as usize))
            } else {
                Err("page failed")
            })
        })
        .await;
        assert_eq!(result, Err("page failed"));
    }

    #[tokio::test]
    async fn complete_list_expires_when_its_earliest_page_expires() {
        let mut snapshots = Vec::new();
        let result = collect_release_pages_with_expiry(
            10,
            |page| {
                std::future::ready(Ok::<_, ()>((
                    vec![page],
                    if page == 1 { 10 } else { 1 },
                    if page == 1 { 500 } else { 250 },
                )))
            },
            |items| snapshots.push(items.to_vec()),
        )
        .await
        .unwrap();
        assert_eq!(result, (vec![1, 2], 250));
        assert_eq!(snapshots, [vec![1], vec![1, 2]]);
    }
}

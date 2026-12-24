use std::future::Future;

pub(crate) const RELEASE_PAGE_SIZE: u32 = 100;
const MAP_PAGE_SIZE: u32 = 10;

pub(super) type PageObserver<'a> = Option<&'a (dyn Fn(&[crate::models::ReleaseInfo]) + Sync)>;

pub(super) fn listing_page_size(observer: PageObserver<'_>) -> u32 {
    if observer.is_some() {
        MAP_PAGE_SIZE
    } else {
        RELEASE_PAGE_SIZE
    }
}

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
            MAP_PAGE_SIZE,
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

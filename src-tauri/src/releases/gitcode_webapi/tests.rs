use super::*;
use crate::models::Channel;
use crate::releases::project_mod_releases;
use crate::releases::test_support::{ApiTestServer, api_test_client, api_test_repository};

const UPLOAD_TIME: &str = "2026-12-01T12:31:01.123+08:00";
const SHA: &str = concat!(
    "0123456789abcdef",
    "0123456789abcdef",
    "0123456789abcdef",
    "0123456789abcdef",
);
const SOURCE_NOTE: &str = "# Notes\n\n<!-- oc2-map\nasset = '地图.zip'\n-->\n";

fn item(tag: &str, status: u8) -> Value {
    json!({
        "id": 123,
        "tag_name": tag,
        "name": "Version",
        "description": SOURCE_NOTE,
        "description_html": "wrong representation",
        "release_status": status,
        "created_at": "2026-12-01T12:40:01.123+08:00",
        "assets": {
            "sources": [{ "name": "archive.zip" }],
            "links": [{
                "name": "地图.zip",
                "url": format!("https://gitcode.com/Owner/Repo/releases/download/{tag}/%E5%9C%B0%E5%9B%BE.zip"),
                "external": false,
                "attachment_id": "upload-id",
                "size": 4,
                "size_bytes": 4021,
                "created_at": UPLOAD_TIME,
                "sha256": SHA,
            }, {
                "name": "external link",
                "url": "https://example.invalid/file.zip",
                "external": true,
                "sha256": null,
            }]
        },
    })
}

fn adapt(value: Value) -> Result<Value, ReleaseError> {
    serde_json::from_value::<WebRelease>(value)
        .map_err(|_| invalid())?
        .into_release_json("owner", "repo")
}

#[test]
fn projections_keep_raw_description_time_and_channel_semantics() {
    let values = [
        ("v1.0.0", 0),
        ("v1.0.1", 1),
        ("v1.0.2", 2),
        ("v1.0.3-rc.1", 2),
    ]
    .into_iter()
    .map(|(tag, status)| adapt(item(tag, status)).unwrap())
    .collect::<Vec<_>>();
    let releases = parse_release_json(&Value::Array(values), &Provider::Gitcode).unwrap();
    let release = &releases[0];
    assert_eq!(release.release_id, Some(123));
    assert_eq!(release.body, SOURCE_NOTE);
    assert_eq!(release.assets.len(), 1);
    assert_eq!(release.assets[0].size, 4021);
    assert_eq!(release.assets[0].digest.as_deref(), Some(SHA));
    assert_eq!(release.assets[0].created_at.as_deref(), Some(UPLOAD_TIME));
    assert_eq!(release.published_at, release.release_created_at);
    assert!(release.tag_created_at.is_none());
    let stable = project_mod_releases(releases.clone(), &Channel::Stable);
    let beta = project_mod_releases(releases, &Channel::Beta);
    assert_eq!(stable.release_prerelease_metadata["v1.0.0"], false);
    assert_eq!(stable.release_prerelease_metadata["v1.0.1"], true);
    assert_eq!(stable.release_prerelease_metadata["v1.0.2"], false);
    assert_eq!(stable.release_prerelease_metadata["v1.0.3-rc.1"], false);
    assert_eq!(stable.cached_releases.len(), 2);
    assert_eq!(beta.cached_releases.len(), 2);
    assert!(beta.cached_releases.iter().any(|r| r.tag_name == "v1.0.1"));
    assert!(
        beta.cached_releases
            .iter()
            .any(|r| r.tag_name == "v1.0.3-rc.1")
    );
}

#[test]
fn rounded_kib_is_never_a_byte_count_and_known_legacy_links_are_preserved() {
    let mut value = item("v1.0.0", 2);
    let asset = &mut value["assets"]["links"][0];
    asset["size_bytes"] = Value::Null;
    assert!(adapt(value.clone()).unwrap()["assets"][0]["size"].is_null());
    let asset = &mut value["assets"]["links"][0];
    asset["sha256"] = Value::Null;
    assert!(
        adapt(value.clone()).is_err(),
        "do not drop the digest of a stored upload"
    );
    let asset = &mut value["assets"]["links"][0];
    asset["created_at"] = Value::Null;
    asset["size"] = Value::Null;
    asset["attachment_id"] = Value::Null;
    assert!(adapt(value).unwrap()["assets"][0]["sha256"].is_null());
}

#[test]
fn unknown_web_status_or_unbound_asset_fails_closed() {
    assert!(adapt(item("v1.0.0", 3)).is_err());
    let mut wrong = item("v1.0.0", 2);
    wrong["draft"] = json!(true);
    assert!(adapt(wrong).is_err());
    for url in [
        "https://gitcode.com/Owner/OtherRepo/releases/download/v1.0.0/%E5%9C%B0%E5%9B%BE.zip",
        "https://gitcode.com/Owner/Repo/releases/download/v2.0.0/%E5%9C%B0%E5%9B%BE.zip",
        "https://gitcode.com/Owner/Repo/releases/download/v1.0.0/other.zip",
        "https://example.invalid/Owner/Repo/releases/download/v1.0.0/%E5%9C%B0%E5%9B%BE.zip",
        "https://not-allowed@gitcode.com/Owner/Repo/releases/download/v1.0.0/%E5%9C%B0%E5%9B%BE.zip",
    ] {
        let mut wrong = item("v1.0.0", 2);
        wrong["assets"]["links"][0]["url"] = json!(url);
        assert!(adapt(wrong).is_err(), "{url}");
    }
}

#[tokio::test]
async fn progressive_pages_publish_before_retrying_the_next_page() {
    let page = |number, tags: std::ops::Range<u32>| {
        json!({
            "page_num": number, "page_size": 10, "total": 11, "page_count": 2,
            "content": tags.map(|tag| item(&format!("v1.0.{tag}"), 2)).collect::<Vec<_>>(),
        })
        .to_string()
    };
    let first: &'static str = page(1, 1..11).leak();
    let last: &'static str = page(2, 11..12).leak();
    for completed in [true, false] {
        let mut replies = vec![
            ("200 OK", &*first),
            ("502 Bad Gateway", ""),
            ("200 OK", "{}"),
            ("503 Service Unavailable", ""),
        ];
        replies.push(if completed {
            ("200 OK", &*last)
        } else {
            ("502 Bad Gateway", "")
        });
        let server = ApiTestServer::new(replies);
        let web = GitcodeWebApi::for_test(&server.url, api_test_client());
        let mut repo = api_test_repository();
        repo.provider = Provider::Gitcode;
        repo.kind = crate::models::RepositoryKind::Map;
        let snapshots = std::sync::Mutex::new(Vec::new());
        let publish = |releases: &[ReleaseInfo]| {
            snapshots
                .lock()
                .unwrap()
                .push((releases.len(), server.requests().len()));
        };
        let result = web.releases_with_pages(&repo, 60, Some(&publish)).await;
        if completed {
            assert_eq!(result.unwrap().0.len(), 11);
            assert_eq!(*snapshots.lock().unwrap(), [(10, 1), (11, 5)]);
        } else {
            assert!(matches!(result, Err(ReleaseError::Status(code)) if code.as_u16() == 502));
            assert_eq!(*snapshots.lock().unwrap(), [(10, 1)]);
        }
        assert_eq!(server.requests().len(), 5);
        for (i, request) in server.requests().iter().enumerate() {
            let page = if i == 0 { 1 } else { 2 };
            assert!(
                request.contains(&format!("?page={page}&per_page=10 ")),
                "{request}"
            );
        }
    }
}

#[tokio::test]
async fn web_returns_403_and_429_without_retry_or_cooldown() {
    let server = ApiTestServer::with_headers(
        vec![
            ("403 Forbidden", ""),
            ("429 Too Many Requests", ""),
            (
                "200 OK",
                r#"{"page_num":1,"page_size":100,"total":0,"page_count":0,"content":[]}"#,
            ),
        ],
        Duration::ZERO,
        "Retry-After: 60\r\n",
    );
    let web = GitcodeWebApi::for_test(&server.url, api_test_client());
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    for (index, expected) in [403, 429].into_iter().enumerate() {
        let error = web.releases(&repo, 60).await.unwrap_err();
        assert!(matches!(error, ReleaseError::Status(code) if code.as_u16() == expected));
        assert_eq!(server.requests().len(), index + 1);
    }
    assert!(web.releases(&repo, 60).await.unwrap().0.is_empty());
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
#[ignore = "reads public GitCode web data"]
async fn real_gitcode_web_preserves_upload_times_and_map_descriptions() {
    let cache = crate::release_cache::RepoReleaseCache::default();
    let client = crate::releases::build_client(Duration::from_secs(10)).unwrap();
    let tag_times = crate::release_cache::TagTimes::new();
    let mut repo = api_test_repository();
    repo.provider = Provider::Gitcode;
    repo.username = "xingkong123456".into();
    repo.repository = "maxorderfix".into();
    let (releases, _) = crate::releases::cached_releases_with_expiry(
        &cache,
        &client,
        &repo,
        "global",
        None,
        None,
        true,
        Some(&tag_times),
    )
    .await
    .unwrap();
    let release = releases
        .iter()
        .find(|release| release.tag_name == "v1.0.0")
        .unwrap();
    let upload_time = release
        .assets
        .iter()
        .find(|asset| asset.name.ends_with("v1.0.0.zip") && asset.digest.is_some())
        .and_then(|asset| asset.created_at.as_deref())
        .expect("MOD ZIP has an upload time and SHA-256 digest");
    println!("maxorderfix upload time {upload_time}");
    repo.username = "CH3NGY2".into();
    repo.repository = "OC2-Map-Bundle".into();
    let (releases, _) = crate::releases::cached_releases_with_expiry(
        &cache,
        &client,
        &repo,
        "global",
        None,
        None,
        true,
        Some(&tag_times),
    )
    .await
    .unwrap();
    assert!(releases.iter().any(|release| {
        crate::map_note::parse_release_note(&release.body).is_ok_and(|note| note.is_some())
            && release
                .assets
                .iter()
                .any(|asset| asset.created_at.is_some())
    }));
    println!("OC2-Map-Bundle releases {}", releases.len());
}

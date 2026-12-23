use super::*;

fn direct_url(provider: &Provider, owner: &str) -> String {
    plan_avatar_download(provider, "global", owner)
        .unwrap()
        .candidates[0]
        .url
        .clone()
}

#[test]
fn avatar_cache_key_separates_providers_and_ignores_case() {
    let gh = cache_key(&Provider::Github, "BepInEx");
    let gh_lower = cache_key(&Provider::Github, "  bepinex  ");
    assert_eq!(gh, gh_lower, "owner 比较应忽略大小写与首尾空白");

    let gitee = cache_key(&Provider::Gitee, "BepInEx");
    assert_ne!(gh, gitee, "不同平台必须分开缓存");
}

/*
 * 返回给前端的键必须**小写化**，与 `avatars.ts::avatarKey()` 完全一致。
 *
 * 真实事故：后端曾用原样大小写的 owner 作键，前端用小写去查。
 * `CH3NGY2`、`QingyuQingxue` 这类含大写的 owner 于是查不到 ——
 * 日志显示「可用=8/8」，界面却只有 6 个头像，另外两个回落成平台图标。
 * 全小写的 owner 恰好一致，所以症状看起来像「某几个 owner 特别」。
 */
#[test]
fn response_key_is_lowercase_and_matches_frontend_rule() {
    assert_eq!(
        response_key(&Provider::Github, "CH3NGY2"),
        "github:ch3ngy2",
        "provider 前缀 + 小写 owner"
    );
    assert_eq!(
        response_key(&Provider::Github, "  QingyuQingxue  "),
        "github:qingyuqingxue",
        "首尾空白要去掉"
    );
    assert_eq!(response_key(&Provider::Gitee, "ch3ngyz"), "gitee:ch3ngyz");
    // 与前端 avatarKey() 的模板字符串 `${provider}:${owner.trim().toLowerCase()}` 同构
    for owner in ["BepInEx", "gua248", "CH3NGY2", "QingyuQingxue"] {
        let key = response_key(&Provider::Github, owner);
        assert_eq!(key, format!("github:{}", owner.to_lowercase()), "{owner}");
    }
}

/*
 * 头像缓存的有效期是 12 小时。这条规则有两面：
 *   · 太短 → 每次启动都重下几十张图，白费流量且首屏变慢；
 *   · 太长（或永久）→ 用户换了头像后界面一直显示旧图。
 * 用文件修改时间判定，所以测试直接把 mtime 拨到过去，而不是等 12 小时。
 */
#[test]
fn avatar_cache_expires_after_twelve_hours() {
    let dir = std::env::temp_dir().join(format!(
        "oc2-avatar-ttl-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    // `cache_path` 会再套一层 `avatars/`，测试里要先把这层建出来
    std::fs::create_dir_all(dir.join(AVATAR_DIR)).unwrap();
    assert_eq!(
        AVATAR_CACHE_TTL,
        std::time::Duration::from_secs(12 * 60 * 60)
    );

    let path = cache_path(&dir, &Provider::Github, "someone");
    std::fs::write(&path, b"\x89PNG\r\n\x1a\npayload").unwrap();
    assert!(cache_is_fresh(&path), "刚写入的文件必须算新鲜");
    assert!(
        read_cached(&dir, &Provider::Github, "someone").is_some(),
        "有效期内应直接命中磁盘缓存"
    );

    // 把修改时间拨到 TTL 之外 → 过期，read_cached 必须重新下载
    let stale =
        std::time::SystemTime::now() - AVATAR_CACHE_TTL - std::time::Duration::from_secs(60);
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(stale).unwrap();
    drop(file);
    assert!(!cache_is_fresh(&path), "超过 12 小时必须判过期");
    assert!(
        read_cached(&dir, &Provider::Github, "someone").is_none(),
        "过期后不能再拿旧图当缓存"
    );
    assert!(path.is_file(), "过期只判未命中，不删文件");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn direct_url_uses_the_platform_owner_endpoint() {
    assert_eq!(
        direct_url(&Provider::Gitcode, "CH3NGY2"),
        "https://gitcode.com/CH3NGY2.png"
    );
    assert_eq!(
        direct_url(&Provider::Github, "BepInEx"),
        "https://github.com/BepInEx.png"
    );
    assert_eq!(
        direct_url(&Provider::Gitee, "ch3ngyz"),
        "https://gitee.com/ch3ngyz.png"
    );
}

/// 用户名里出现特殊字符时不能拼出畸形 URL，也不能逃出缓存目录。
#[test]
fn unsafe_owner_characters_are_encoded() {
    let url = direct_url(&Provider::Github, "a b/c?d");
    assert!(!url.contains(' '), "{url}");
    assert!(!url.contains("/c"), "斜杠应被编码：{url}");
    assert!(url.contains("%20"), "{url}");
}

#[test]
fn avatar_plans_use_only_matching_proxies_in_both_regions() {
    use crate::archive::DownloadRoute;
    for region in ["global", "cn"] {
        for provider in [Provider::Github, Provider::Gitee, Provider::Gitcode] {
            let candidates = plan_avatar_download(&provider, region, "ch3ngyz")
                .unwrap()
                .candidates;
            assert!(matches!(candidates[0].route, DownloadRoute::Direct));
            if provider == Provider::Github {
                assert!(candidates.len() > 1);
                for candidate in &candidates[1..] {
                    assert!(matches!(candidate.route, DownloadRoute::Proxy));
                    assert!(!candidate.url.contains("raw.githubusercontent.com"));
                    assert!(!candidate.url.contains("//main"));
                    assert!(candidate.url.ends_with("/ch3ngyz.png"));
                }
                assert!(candidates.iter().any(|candidate| candidate.url
                    == "https://cdn.akaere.online/https://github.com/ch3ngyz.png"));
                assert!(
                    candidates
                        .iter()
                        .all(|candidate| !candidate.url.starts_with("https://oc2gh."))
                );
            } else {
                assert_eq!(candidates.len(), 1, "{provider:?}");
            }
        }
    }
    assert!(plan_avatar_download(&Provider::Github, "global", " ").is_err());
}

/// Exercise the actual HTTP/validation/cache chain: 200 HTML must fall through,
/// a valid second image wins, and neither the third URL nor a cache hit connects.
#[tokio::test]
async fn sequential_avatar_fetch_stops_after_valid_image_and_reuses_cache() {
    use crate::archive::DownloadRoute;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let paths = Arc::new(Mutex::new(Vec::new()));
    let recorded = paths.clone();
    let (stop, stopped) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && stopped.try_recv().is_err() {
            let (mut socket, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(std::time::Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split_whitespace().nth(1).unwrap().to_owned();
            recorded.lock().unwrap().push(path.clone());
            let body: &[u8] = if path == "/first" {
                b"<html>proxy failed</html>"
            } else {
                b"\x89PNG\r\n\x1a\npayload"
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(body).unwrap();
        }
    });
    let cache = std::env::temp_dir().join(format!(
        "oc2-avatar-http-{}-{}",
        std::process::id(),
        address.port()
    ));
    std::fs::create_dir(&cache).unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let plan = AvatarDownloadPlan {
        max_parallelism: 1,
        candidates: [
            ("first", DownloadRoute::Direct),
            ("second", DownloadRoute::Proxy),
            ("third", DownloadRoute::Proxy),
        ]
        .into_iter()
        .map(|(path, route)| DownloadCandidate {
            route,
            url: format!("http://{address}/{path}"),
            identity: None,
        })
        .collect(),
    };
    let bytes = fetch_and_store_candidates(
        &client,
        &cache,
        &Provider::Github,
        "owner",
        plan,
        &crate::models::NetworkConfig::default(),
    )
    .await
    .unwrap();
    assert!(bytes.starts_with(b"\x89PNG"));
    assert_eq!(
        load(
            &crate::config::default_config(),
            &cache,
            &Provider::Github,
            "owner"
        )
        .await
        .unwrap(),
        bytes
    );
    stop.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(*paths.lock().unwrap(), ["/first", "/second"]);
    std::fs::remove_dir_all(cache).unwrap();
}

#[tokio::test]
async fn avatar_fallback_honors_snapshot_parallelism_and_cancels_pending_requests() {
    use crate::network_policy::NetworkPolicy;
    use std::{collections::BTreeMap, io::ErrorKind, sync::Arc, time::Duration};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;

    async fn request(listener: &TcpListener) -> (String, TcpStream) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            assert!(header.len() < 8192);
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
        }
        let path = std::str::from_utf8(&header)
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_owned();
        (path, socket)
    }

    async fn respond(mut socket: TcpStream, body: &[u8]) {
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(header.as_bytes()).await.unwrap();
        socket.write_all(body).await.unwrap();
    }

    let provider = Provider::Github;
    let mut policy = NetworkPolicy::bundled().unwrap();
    let request_plan = policy.plans.get_mut("github-public").unwrap();
    request_plan.avatars.as_mut().unwrap().max_parallelism = 3;
    let mut plan = NetworkPolicy::with_snapshot(Arc::new(policy), || {
        plan_avatar_download(&provider, "global", "owner").unwrap()
    });
    assert_eq!(plan.max_parallelism, 3);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let paths = ["/direct", "/slow-a", "/invalid", "/slow-b", "/winner"];
    assert!(plan.candidates.len() >= paths.len());
    plan.candidates.truncate(paths.len());
    for (candidate, path) in plan.candidates.iter_mut().zip(paths) {
        candidate.url = format!("http://{address}{path}");
    }

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let network = crate::models::NetworkConfig {
        first_byte_timeout_seconds: 30,
        ..Default::default()
    };
    let image = b"\x89PNG\r\n\x1a\nwinning avatar";
    let server = async {
        let silence = Duration::from_millis(100);
        let (path, direct) = request(&listener).await;
        assert_eq!(path, "/direct");
        assert!(
            timeout(silence, listener.accept()).await.is_err(),
            "parallel backups must wait for direct to fail"
        );
        respond(direct, b"<html>not an avatar</html>").await;

        let mut pending = BTreeMap::new();
        for _ in 0..3 {
            let (path, socket) = request(&listener).await;
            assert!(pending.insert(path, socket).is_none());
        }
        assert_eq!(
            pending.keys().map(String::as_str).collect::<Vec<_>>(),
            ["/invalid", "/slow-a", "/slow-b"]
        );
        assert!(
            timeout(silence, listener.accept()).await.is_err(),
            "fourth backup must wait for a slot"
        );
        respond(
            pending.remove("/invalid").unwrap(),
            b"<html>proxy error</html>",
        )
        .await;
        let (path, winner) = request(&listener).await;
        assert_eq!(path, "/winner");
        respond(winner, image).await;

        for (_, mut socket) in pending {
            match socket.read(&mut [0]).await {
                Ok(0) => (),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                    ) =>
                {
                    ()
                }
                other => panic!("expected unfinished connection to close: {other:?}"),
            }
        }
    };
    let download =
        fetch_and_store_candidates(&client, cache.path(), &provider, "owner", plan, &network);
    let (result, ()) = timeout(Duration::from_secs(8), async {
        tokio::join!(download, server)
    })
    .await
    .expect("winner should refill the failed slot and cancel both stalled requests");
    assert_eq!(result.unwrap().as_slice(), image.as_slice());
    assert_eq!(
        read_cached(cache.path(), &provider, "owner").as_deref(),
        Some(image.as_slice())
    );
}

#[test]
fn non_image_payloads_are_rejected() {
    assert!(validate(b"<html>rate limited</html>").is_err());
    assert!(validate(b"").is_err());
    assert!(validate(&vec![0u8; MAX_AVATAR_BYTES + 1]).is_err());
    // 真实图片头通过
    assert!(validate(&[0xFF, 0xD8, 0xFF, 0, 0]).is_ok());
    assert!(validate(b"\x89PNG\r\n\x1a\n").is_ok());
}

/*
 * 头像的代理候选**不能**按 raw 文件模式渲染。
 *
 * 真实事故：传 `is_raw_file = true` 时，`proxy_context` 会把目标 URL
 * 重写成 `raw.githubusercontent.com/{owner}/{repo}/{branch}/{path}`。
 * 头像地址是 `github.com/{owner}.png`，拆不出 repo，于是 owner 变成
 * `gua248.png`、repo 为空，最终渲染出
 * `https://raw.githubusercontent.com/gua248.png//main/` —— 所有代理
 * 一律 403/404，每个头像都要白试好几轮。
 *
 * 断言：非 raw 模式下，渲染结果里不得出现被改写成 raw 路径的形态。
 */
#[test]
fn avatar_candidates_are_not_rewritten_into_raw_paths() {
    let plan = plan_avatar_download(&Provider::Github, "cn", "gua248").unwrap();
    let urls = plan
        .candidates
        .into_iter()
        .map(|candidate| candidate.url)
        .collect::<Vec<_>>();
    assert_eq!(
        urls.first().map(String::as_str),
        Some("https://github.com/gua248.png")
    );
    assert!(
        urls.iter()
            .any(|url| url == "https://ghp.keleyaa.com/https://github.com/gua248.png")
    );
    assert!(
        urls.iter()
            .all(|url| !url.contains("raw.githubusercontent.com") && !url.contains("//main"))
    );
}

/*
 * 头像必须读 `avatar_proxies`，不能读 raw 组。
 *
 * 五类代理各有自己的列表（release / raw / avatar / github_api /
 * gitee_api）。头像 URL 是 `github.com/{owner}.png`，raw 组的模板都按
 * 仓库文件路径设计，实测全部取不到；混用会让每个头像白试整条 raw 列表。
 *
 * 头像代理的模板只需满足「能把整条 URL 或其路径转给上游」之一：
 *   `{url}` / `{url_no_scheme}` —— 纯包装型
 *   `{url_path}` —— 只转路径型（如 oc2gh，它按 Host 推断上游）
 * 其余占位符（owner/repo/branch/path）无法表达头像地址，会拼出空段。
 */
#[test]
fn bundled_avatar_proxies_exist_and_can_serve_any_url() {
    let bundled = crate::github_proxies::bundled_defaults();
    assert!(
        !bundled.avatar_proxies.is_empty(),
        "内置清单应当声明头像代理"
    );
    for proxy in &bundled.avatar_proxies {
        let wrappable = ["{url}", "{url_no_scheme}", "{url_path}"]
            .iter()
            .any(|placeholder| proxy.template.contains(placeholder));
        assert!(
            wrappable,
            "头像代理必须能服务任意 URL（含 {{url}}/{{url_no_scheme}}/{{url_path}}）：{} = {}",
            proxy.id, proxy.template
        );
        // 仓库路径类占位符对头像是无意义的：头像 URL 没有这些分段
        for forbidden in ["{owner}", "{repo}", "{branch}", "{path}", "{github_path}"] {
            assert!(
                !proxy.template.contains(forbidden),
                "头像代理不应依赖仓库路径占位符 {forbidden}：{} = {}",
                proxy.id,
                proxy.template
            );
        }
        assert!(proxy.builtin, "内置头像代理应标记 builtin：{}", proxy.id);
    }
    // 与另外几组分开维护：不应与 raw 组共用同一批 id
    let raw_ids: std::collections::HashSet<&str> = bundled
        .raw_proxies
        .iter()
        .map(|proxy| proxy.id.as_str())
        .collect();
    for proxy in &bundled.avatar_proxies {
        assert!(
            !raw_ids.contains(proxy.id.as_str()),
            "头像代理不应当与 raw 代理共用 id：{}",
            proxy.id
        );
    }
}

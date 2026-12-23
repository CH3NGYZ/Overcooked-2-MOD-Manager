//! 仓库 owner 头像：磁盘缓存 + 直连优先 + 同一 owner 单飞。
//!
//! 头像不是关键数据，但有几个约束必须守住：
//!
//! 1. **缓存优先，但有有效期**。头像几乎不变，每次都联网既慢又浪费流量；
//!    落盘后 12 小时内直接读文件、不发请求。超过 12 小时当作未命中重新
//!    下载（用户偶尔会换头像，永久缓存会让界面一直显示旧图）。
//! 2. **直连优先**。直连失败后按 `request_plans.avatars.max_parallelism`
//!    尝试备用代理，首张通过校验的图片胜出。
//! 3. **同一 owner 单飞**。一次刷新会同时刷出几十个仓库，其中很多属于
//!    同一个 owner（例如所有 BepInEx 插件）。若每个仓库各起一次下载，
//!    同一个人会被并发下载几十次。这里用进程内的 in-flight 表把同一
//!    owner 的请求合并成一次，其余调用者等同一个结果。
//! 4. **失败就回落到平台图标**（由前端处理），不要用占位图或旧图凑数。
//!
//! 缓存文件名用 `owner + provider` 的哈希，避免用户名里的特殊字符变成
//! 路径问题，也避免不同平台的同名 owner 互相覆盖。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use futures_util::{StreamExt, stream};

use crate::download::DownloadCandidate;
use crate::download::planning::{AvatarDownloadPlan, plan_avatar_download};
use crate::models::{AppConfig, Provider};

/// 单个头像的大小上限。
///
/// 头像是 60~128px 的小图，正常几十 KB。超过 512 KiB 说明拿到的不是头像
/// （错误页 HTML、被代理注入的页面），直接丢弃。
const MAX_AVATAR_BYTES: usize = 512 * 1024;

/// 头像下载超时：比源文档短，因为它是纯装饰性内容，不值得让界面等太久。
const AVATAR_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// 头像磁盘缓存有效期：12 小时。
///
/// 头像是「几乎不变但偶尔会变」的数据：永久缓存会让换了头像的用户一直看到
/// 旧图，完全不做缓存又每次启动都重下几十张。12 小时是这两者之间的折中 ——
/// 一天顶多多下一次，换头像当天也能恢复。
///
/// 过期**不删文件**：只当作未命中重新下载，成功后覆盖原文件。这样下载失败
/// 时文件还在（下次仍可尝试），也不会在缓存目录里留下一堆半删状态。
const AVATAR_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(12 * 60 * 60);

/// 缓存子目录名。
const AVATAR_DIR: &str = "avatars";

/// 进程内的「正在下载」表：同一 owner+provider 只跑一次。
///
/// 值为 `None` 表示后来者只需等锁；具体结果由先到的那个写进缓存文件，
/// 后来者拿到锁后直接命中缓存。
fn in_flight() -> &'static tokio::sync::Mutex<HashMap<String, ()>> {
    static TABLE: OnceLock<tokio::sync::Mutex<HashMap<String, ()>>> = OnceLock::new();
    TABLE.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

/// 缓存键：`{provider}-{owner}` 的稳定哈希。
///
/// 用哈希而不是原始用户名，是为了让任何字符都能安全落盘；
/// 前缀保留 provider，避免 GitHub/Gitee 同名 owner 撞车。
fn cache_key(provider: &Provider, owner: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    owner.trim().to_lowercase().hash(&mut hasher);
    let provider = match provider {
        Provider::Github => "gh",
        Provider::Gitee => "gt",
        Provider::Gitcode => "gc",
    };
    format!("{provider}-{:016x}", hasher.finish())
}

/// 批量命令返回给前端的键：`{provider}:{owner_lowercase}`。
///
/// **必须与前端 `avatars.ts::avatarKey()` 逐字一致**。两边各写一份是这次
/// bug 的来源：后端用了原样大小写的 owner，前端用小写，于是 `CH3NGY2`、
/// `QingyuQingxue` 这类含大写的 owner 明明下载成功却查不到，卡片回落成
/// 平台图标，而日志显示「可用=8/8」——现象是「只有这几个没有头像」。
pub fn response_key(provider: &Provider, owner: &str) -> String {
    let provider = match provider {
        Provider::Github => "github",
        Provider::Gitee => "gitee",
        Provider::Gitcode => "gitcode",
    };
    format!("{provider}:{}", owner.trim().to_lowercase())
}

/// 按文件头判断 MIME，供前端拼 data URL。
///
/// 不信任响应里的 `Content-Type`：代理经常返回 `text/html` 或
/// `application/octet-stream`，用真实字节判断更可靠。
pub fn sniff_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        "image/svg+xml"
    } else {
        // 校验通过的内容一定是图片之一，这里只是兜底
        "application/octet-stream"
    }
}

/// 头像缓存路径。
pub fn cache_path(cache_dir: &std::path::Path, provider: &Provider, owner: &str) -> PathBuf {
    cache_dir
        .join(AVATAR_DIR)
        .join(format!("{}.img", cache_key(provider, owner)))
}

/// 缓存文件是否仍在有效期内（按修改时间算）。
///
/// 取不到修改时间（文件刚被外部工具改写、文件系统不提供）时按**过期**处理：
/// 多下一次是可接受的代价，拿一份无法判定年龄的图当缓存更糟。
/// 时钟回拨（文件修改时间早于系统时间很多）同理 —— 此时「年龄」不可信。
fn cache_is_fresh(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    let Ok(age) = std::time::SystemTime::now().duration_since(modified) else {
        return false;
    };
    age < AVATAR_CACHE_TTL
}

/// 读缓存；不存在、为空或已过有效期时返回 `None`。
pub fn read_cached(
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
) -> Option<Vec<u8>> {
    let path = cache_path(cache_dir, provider, owner);
    if !cache_is_fresh(&path) {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(bytes)
}

/// 拿到一个 owner 的头像字节：缓存优先，未命中则按计划下载并落盘。
///
/// 同一 `(provider, owner)` 并发调用只会产生**一次**实际下载：先到的负责
/// 下载，其余等待后重新读缓存。这样一次刷新里几十个同 owner 的仓库
/// 不会各自发起下载。
pub async fn load(
    config: &AppConfig,
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
) -> Result<Vec<u8>, String> {
    let owner = owner.trim();
    if owner.is_empty() {
        return Err("avatar.ownerRequired".into());
    }
    if let Some(bytes) = read_cached(cache_dir, provider, owner) {
        log::debug!("头像命中缓存：provider={provider:?} owner={owner}");
        return Ok(bytes);
    }

    let key = cache_key(provider, owner);
    {
        // 单飞：拿到这张表项的独占权才继续；拿不到说明别的任务正在下载，
        // 等它结束后直接读缓存（下面的 read_cached 会命中）。
        let mut table = in_flight().lock().await;
        match table.entry(key.clone()) {
            std::collections::hash_map::Entry::Occupied(_) => {
                drop(table);
                log::debug!("头像已有下载在进行，等待结果：provider={provider:?} owner={owner}");
                return Ok(wait_for_cache(cache_dir, provider, owner).await?);
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(());
            }
        }
    }

    let result = download_and_store(config, cache_dir, provider, owner).await;
    // 无论成功失败都要释放表项，否则后续请求会永远等一个不会完成的任务
    in_flight().lock().await.remove(&key);
    result
}

/// 等另一个任务把缓存写出来；超时后按失败处理（回落到平台图标）。
async fn wait_for_cache(
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
) -> Result<Vec<u8>, String> {
    let deadline = std::time::Instant::now() + AVATAR_TIMEOUT;
    while std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        if let Some(bytes) = read_cached(cache_dir, provider, owner) {
            return Ok(bytes);
        }
    }
    Err("avatar.waitTimeout".into())
}

/// 按受信头像计划下载，成功后落盘。
async fn download_and_store(
    config: &AppConfig,
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
) -> Result<Vec<u8>, String> {
    let plan = plan_avatar_download(provider, &config.region, owner)?;
    log::info!(
        "开始下载头像：provider={provider:?} owner={owner} 候选数={} 备用并行数={}",
        plan.candidates.len(),
        plan.max_parallelism
    );

    let client = crate::releases::build_download_client(config.network.first_byte_timeout())
        .map_err(|error| error.to_string())?;
    fetch_and_store_candidates(&client, cache_dir, provider, owner, plan, &config.network).await
}

async fn fetch_and_store_candidates(
    client: &reqwest::Client,
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
    plan: AvatarDownloadPlan,
    network: &crate::models::NetworkConfig,
) -> Result<Vec<u8>, String> {
    let mut candidates = plan.candidates.into_iter();
    let direct = candidates.next().ok_or("avatar.noSource")?;
    let fetch = |candidate: DownloadCandidate| async move {
        fetch_avatar(client, &candidate.url, network).await
    };
    let bytes = {
        // The first validated route is direct. Do not start backups until it fails.
        let attempts = stream::once(fetch(direct))
            .chain(stream::iter(candidates.map(fetch)).buffer_unordered(plan.max_parallelism));
        tokio::pin!(attempts);
        let mut last_error = "avatar.noSource".to_owned();
        loop {
            match attempts.next().await {
                Some(Ok(bytes)) => break bytes,
                Some(Err(error)) => {
                    log::debug!("头像候选失败：owner={owner} 原因={error}");
                    last_error = error;
                }
                None => {
                    log::warn!(
                        "头像全部候选失败：provider={provider:?} owner={owner} 原因={last_error}"
                    );
                    return Err(last_error);
                }
            }
        }
    }; // Cancel unfinished requests before the synchronous cache write.
    if let Err(error) = store(cache_dir, provider, owner, &bytes) {
        // 落盘失败不影响本次显示，只是下次还要重新下载
        log::warn!("头像缓存写入失败：owner={owner} 原因={error}");
    }
    Ok(bytes)
}

/// 下载单个候选并做基本校验（状态码、大小、看起来像图片）。
async fn fetch_avatar(
    client: &reqwest::Client,
    url: &str,
    network: &crate::models::NetworkConfig,
) -> Result<Vec<u8>, String> {
    let deadline = Some(tokio::time::Instant::now() + network.first_byte_timeout());
    let response = crate::archive::send_before_first_byte_deadline(client.get(url), deadline)
        .await?
        .error_for_status()
        .map_err(|error| error.without_url().to_string())?;
    let mut stream = response.bytes_stream();
    let mut chunk = crate::archive::first_nonempty_chunk(&mut stream, deadline).await?;
    let mut bytes = Vec::new();
    while let Some(data) = chunk {
        bytes.extend_from_slice(&data);
        if bytes.len() > MAX_AVATAR_BYTES {
            validate(&bytes)?;
        }
        chunk = futures_util::StreamExt::next(&mut stream)
            .await
            .transpose()
            .map_err(|error| error.without_url().to_string())?;
    }
    validate(&bytes).map(|_| bytes)
}

/// 头像必须是图片，且不超过上限。
///
/// 代理失败时常见的是返回一页 HTML（200 状态码），若不校验就会把 HTML
/// 缓存成图片，界面上变成破图 —— 那比回落到平台图标更糟。
fn validate(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("avatar.emptyContent".into());
    }
    if bytes.len() > MAX_AVATAR_BYTES {
        return Err(crate::locale_tag::with_params(
            "avatar.tooLarge",
            &[("bytes", &bytes.len().to_string())],
        ));
    }
    let is_image = bytes.starts_with(&[0xFF, 0xD8]) // JPEG
        || bytes.starts_with(&[0x89, b'P', b'N', b'G']) // PNG
        || bytes.starts_with(b"GIF8")
        || (bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"<svg")
        || bytes.starts_with(b"<?xml");
    if !is_image {
        return Err("avatar.notImage".into());
    }
    Ok(())
}

/// 原子落盘：先写临时文件再改名，避免半截文件被当成有效缓存。
fn store(
    cache_dir: &std::path::Path,
    provider: &Provider,
    owner: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let path = cache_path(cache_dir, provider, owner);
    let dir = path.parent().ok_or("avatar.cachePathInvalid")?;
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&temp, &path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        error.to_string()
    })
}

/// 清空头像缓存（供设置页或排查使用）。
pub fn clear_cache(cache_dir: &std::path::Path) -> Result<usize, String> {
    let dir = cache_dir.join(AVATAR_DIR);
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in std::fs::read_dir(&dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.path().is_file() && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "avatars/tests.rs"]
mod tests;

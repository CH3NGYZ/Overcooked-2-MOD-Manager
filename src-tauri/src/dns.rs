//! Public DNS belongs to the desktop client, not to downloadable network plans.
use crate::config::REGION_CHINESE_MAINLAND;
use crate::github_proxy_runtime::ProxyRuntime;
use crate::models::NetworkConfig;
use hickory_resolver::TokioResolver;
use hickory_resolver::config::{NameServerConfig, ResolveHosts, ResolverConfig};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::watch;

const MAINLAND: [Ipv4Addr; 2] = [Ipv4Addr::new(223, 5, 5, 5), Ipv4Addr::new(119, 29, 29, 29)];
const INTERNATIONAL: [Ipv4Addr; 2] = [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(1, 1, 1, 1)];
// Leave time for the OS resolver and TLS even on the 10-second update route.
const SERVER_BUDGET: Duration = Duration::from_millis(900);

// Read the saved session selection at lookup time, including for long-lived clients.
static SESSION: OnceLock<Weak<ProxyRuntime>> = OnceLock::new();
static NETWORK_PROXY: LazyLock<watch::Sender<Option<url::Url>>> =
    LazyLock::new(|| watch::channel(None).0);
// WebView2's shared browser environment and WKWebView's shared data store both
// need one proxy choice for the lifetime of the main window.
static WEBVIEW_PROXY: OnceLock<Option<url::Url>> = OnceLock::new();

pub(crate) fn bind_region(runtime: &Arc<ProxyRuntime>, network: &NetworkConfig) {
    SESSION.get_or_init(|| Arc::downgrade(runtime));
    set_network_config(runtime, network);
    WEBVIEW_PROXY.get_or_init(|| network.configured_proxy_url());
}

// Separate resolvers keep the order deterministic even on NXDOMAIN and isolate TTL caches.
type Servers = [Option<TokioResolver>; 2];

fn resolver(server: NameServerConfig) -> Option<TokioResolver> {
    let config = ResolverConfig::from_parts(None, vec![], vec![server]);
    let mut builder = TokioResolver::builder_with_config(config, TokioRuntimeProvider::default());
    let options = builder.options_mut();
    options.use_hosts_file = ResolveHosts::Never;
    options.attempts = 0;
    options.timeout = Duration::from_millis(650);
    builder.build().ok()
}

fn servers(ips: [Ipv4Addr; 2]) -> Servers {
    ips.map(|ip| resolver(NameServerConfig::udp_and_tcp(ip.into())))
}

static CN: LazyLock<Servers> = LazyLock::new(|| servers(MAINLAND));
static GLOBAL: LazyLock<Servers> = LazyLock::new(|| servers(INTERNATIONAL));

fn regional_servers(session: Option<&ProxyRuntime>) -> &'static Servers {
    if session.is_some_and(|runtime| runtime.region() == REGION_CHINESE_MAINLAND) {
        &CN
    } else {
        &GLOBAL
    }
}

async fn lookup_with(
    servers: &Servers,
    host: &str,
    port: u16,
    system: impl Future<Output = io::Result<Vec<SocketAddr>>>,
) -> io::Result<Vec<SocketAddr>> {
    for resolver in servers.iter().flatten() {
        if let Ok(Ok(lookup)) = tokio::time::timeout(SERVER_BUDGET, resolver.lookup_ip(host)).await
        {
            let addresses: Vec<_> = lookup.iter().map(|ip| SocketAddr::new(ip, port)).collect();
            if !addresses.is_empty() {
                return Ok(addresses);
            }
        }
    }
    system.await
}

pub(crate) async fn lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let servers = regional_servers(SESSION.get().and_then(Weak::upgrade).as_deref());
    lookup_with(servers, host, port, async {
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    })
    .await
}

pub(crate) fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        std::net::IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

pub(crate) struct ManagerDns;

fn resolve_http(host: &str) -> Resolving {
    let host = host.to_owned();
    Box::pin(async move {
        let addresses = lookup(&host, 0).await?;
        Ok(Box::new(addresses.into_iter()) as Addrs)
    })
}

impl Resolve for ManagerDns {
    fn resolve(&self, name: Name) -> Resolving {
        resolve_http(name.as_str())
    }
}

#[cfg(any(target_os = "macos", test))]
impl updater_reqwest::dns::Resolve for ManagerDns {
    fn resolve(&self, name: updater_reqwest::dns::Name) -> Resolving {
        resolve_http(name.as_str())
    }
}

pub(crate) fn set_network_config(runtime: &Arc<ProxyRuntime>, network: &NetworkConfig) {
    if !SESSION
        .get()
        .is_some_and(|session| session.as_ptr() == Arc::as_ptr(runtime))
    {
        return;
    }
    let next = network.configured_proxy_url();
    NETWORK_PROXY.send_if_modified(|current| {
        if *current == next {
            return false;
        }
        *current = next;
        true
    });
}

pub(crate) fn with_webview_proxy<'a, R: tauri::Runtime, M: tauri::Manager<R>>(
    builder: tauri::WebviewWindowBuilder<'a, R, M>,
) -> tauri::WebviewWindowBuilder<'a, R, M> {
    let Some(url) = WEBVIEW_PROXY.get().and_then(Option::as_ref) else {
        return builder;
    };
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSOperatingSystemVersion, NSProcessInfo};
        let supported = NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(
            NSOperatingSystemVersion {
                majorVersion: 14,
                minorVersion: 0,
                patchVersion: 0,
            },
        );
        if !supported {
            return builder;
        }
    }
    // Tauri passes an empty port to the native runtime for URLs normalized to port 80.
    if url.port().is_some() {
        builder.proxy_url(url.clone())
    } else {
        builder
    }
}

pub(crate) fn network_proxy_changes() -> watch::Receiver<Option<url::Url>> {
    NETWORK_PROXY.subscribe()
}

pub(crate) fn has_configured_proxy() -> bool {
    NETWORK_PROXY.borrow().is_some()
}

// Keeps the manager's normal network path; does not override external proxy settings.
pub(crate) fn system_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().dns_resolver(Arc::new(ManagerDns))
}

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    let builder = system_client_builder();
    match NETWORK_PROXY.borrow().as_ref() {
        Some(url) => apply_http_proxy(builder, url),
        None => builder,
    }
}

fn apply_http_proxy(builder: reqwest::ClientBuilder, url: &url::Url) -> reqwest::ClientBuilder {
    builder.proxy(reqwest::Proxy::all(url.as_str()).expect("validated proxy URL"))
}

#[cfg(test)]
mod tests;

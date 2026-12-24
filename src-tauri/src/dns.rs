//! Public DNS belongs to the desktop client, not to downloadable network plans.
use crate::config::REGION_CHINESE_MAINLAND;
use crate::github_proxy_runtime::ProxyRuntime;
use hickory_resolver::TokioResolver;
use hickory_resolver::config::{NameServerConfig, ResolveHosts, ResolverConfig};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock, OnceLock, Weak};
use std::time::Duration;

const MAINLAND: [Ipv4Addr; 2] = [Ipv4Addr::new(223, 5, 5, 5), Ipv4Addr::new(119, 29, 29, 29)];
const INTERNATIONAL: [Ipv4Addr; 2] = [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(1, 1, 1, 1)];
// Leave time for the OS resolver and TLS even on the 10-second update route.
const SERVER_BUDGET: Duration = Duration::from_millis(900);

// Read the saved session selection at lookup time, including for long-lived clients.
static SESSION: OnceLock<Weak<ProxyRuntime>> = OnceLock::new();

pub(crate) fn bind_region(runtime: &Arc<ProxyRuntime>) {
    SESSION.get_or_init(|| Arc::downgrade(runtime));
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

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().dns_resolver(Arc::new(ManagerDns))
}

#[cfg(test)]
mod tests;

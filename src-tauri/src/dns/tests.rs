use super::*;
use crate::models::DataProvider;
use hickory_resolver::proto::op::{Message, ResponseCode};
use hickory_resolver::proto::rr::{RData, Record, RecordType, rdata};
use std::net::Ipv6Addr;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UdpSocket};
use tokio::time::timeout;

#[test]
fn region_not_provider_selects_an_isolated_ordered_pair() {
    assert_eq!(
        MAINLAND.map(|ip| ip.to_string()),
        ["223.5.5.5", "119.29.29.29"]
    );
    assert_eq!(
        INTERNATIONAL.map(|ip| ip.to_string()),
        ["8.8.8.8", "1.1.1.1"]
    );
    let session = ProxyRuntime::default();
    let global = regional_servers(Some(&session));
    session.select_provider(DataProvider::Github, Some("cn"));
    let cn = regional_servers(Some(&session));
    assert!(std::ptr::eq(cn, &*CN));
    assert!(std::ptr::eq(global, &*GLOBAL));
    session.select_provider(DataProvider::Builtin, None);
    assert!(std::ptr::eq(cn, regional_servers(Some(&session))));
    session.select_provider(DataProvider::Gitcode, Some("global"));
    assert!(std::ptr::eq(global, regional_servers(Some(&session))));
    for server in cn.iter().chain(global) {
        assert_eq!(
            server.as_ref().unwrap().options().use_hosts_file,
            ResolveHosts::Never
        );
    }
}

const HOST: &str = "dns-fixture.example.org";

async fn fixture() -> (Servers, UdpSocket, UdpSocket) {
    let first = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let second = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let servers = [&first, &second].map(|socket| {
        let address = socket.local_addr().unwrap();
        let mut server = NameServerConfig::udp_and_tcp(address.ip());
        for connection in &mut server.connections {
            connection.port = address.port();
        }
        resolver(server)
    });
    (servers, first, second)
}

enum Reply {
    Addresses,
    Empty(ResponseCode),
}

async fn answer(socket: &UdpSocket, reply_kind: Reply) {
    let mut packet = [0; 2048];
    for _ in 0..2 {
        let (length, peer) = timeout(Duration::from_secs(3), socket.recv_from(&mut packet))
            .await
            .expect("expected A and AAAA requests")
            .unwrap();
        let mut reply = Message::from_vec(&packet[..length])
            .unwrap()
            .into_response();
        let question = &reply.queries[0];
        assert_eq!(question.name.to_string(), format!("{HOST}."));
        reply.metadata.recursion_available = true;
        if let Reply::Empty(code) = reply_kind {
            reply.metadata.response_code = code;
        } else {
            let data = match question.query_type {
                RecordType::A => RData::A(rdata::A(Ipv4Addr::LOCALHOST)),
                RecordType::AAAA => RData::AAAA(rdata::AAAA(Ipv6Addr::LOCALHOST)),
                _ => panic!("unexpected DNS query"),
            };
            reply
                .answers
                .push(Record::from_rdata(question.name.clone(), 60, data));
        }
        socket
            .send_to(&reply.to_vec().unwrap(), peer)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn first_success_preserves_both_families_and_port_without_fallback() {
    let (servers, first, second) = fixture().await;
    let (result, ()) = tokio::join!(
        lookup_with(&servers, HOST, 8443, async { panic!("unexpected OS DNS") }),
        answer(&first, Reply::Addresses),
    );
    let addresses = result.unwrap();
    assert!(addresses.contains(&SocketAddr::from((Ipv4Addr::LOCALHOST, 8443))));
    assert!(addresses.contains(&SocketAddr::from((Ipv6Addr::LOCALHOST, 8443))));
    assert!(
        timeout(Duration::from_millis(30), second.readable())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn no_answer_or_timeout_tries_the_second_before_system_dns() {
    for code in [
        Some(ResponseCode::NoError),
        Some(ResponseCode::NXDomain),
        None,
    ] {
        let (servers, first, second) = fixture().await;
        let (result, ()) = tokio::join!(
            lookup_with(&servers, HOST, 0, async { panic!("unexpected OS DNS") }),
            async {
                if let Some(code) = code {
                    answer(&first, Reply::Empty(code)).await;
                } else {
                    timeout(Duration::from_secs(3), first.readable())
                        .await
                        .unwrap()
                        .unwrap();
                }
                answer(&second, Reply::Addresses).await;
            },
        );
        assert!(
            result
                .unwrap()
                .contains(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        );
    }
}

#[tokio::test]
async fn only_two_failed_servers_allow_system_resolution() {
    let (servers, first, second) = fixture().await;
    let finished = std::cell::Cell::new(false);
    let (result, ()) = tokio::join!(
        lookup_with(&servers, HOST, 443, async {
            assert!(finished.get());
            Ok(tokio::net::lookup_host(("localhost", 443)).await?.collect())
        }),
        async {
            answer(&first, Reply::Empty(ResponseCode::NXDomain)).await;
            answer(&second, Reply::Empty(ResponseCode::ServFail)).await;
            finished.set(true);
        },
    );
    let addresses = result.unwrap();
    assert!(!addresses.is_empty());
    assert!(
        addresses
            .iter()
            .all(|a| a.ip().is_loopback() && a.port() == 443)
    );
}

#[tokio::test]
async fn http_proxy_resolves_its_own_host_and_keeps_the_origin_name() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = reqwest::Proxy::http(format!("http://proxy.localhost:{port}")).unwrap();
    let client = client_builder().proxy(proxy).build().unwrap();
    timeout(Duration::from_secs(4), async {
        let (response, ()) = tokio::join!(client.get("http://origin.invalid/file").send(), async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut socket)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(line, "GET http://origin.invalid/file HTTP/1.1\r\n");
            socket
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        });
        assert_eq!(response.unwrap().status(), 204);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn system_transport_can_reach_origin_when_custom_proxy_is_unresponsive() {
    let silent_proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = NetworkConfig {
        proxy_enabled: true,
        proxy_url: silent_proxy.local_addr().unwrap().to_string(),
        ..Default::default()
    };
    let url = format!("http://{}/fixture", origin.local_addr().unwrap());
    let custom = apply_http_proxy(
        system_client_builder().timeout(Duration::from_millis(500)),
        &network.configured_proxy_url().unwrap(),
    )
    .build()
    .unwrap();
    assert!(custom.get(&url).send().await.unwrap_err().is_timeout());
    let (_proxied, _) = timeout(Duration::from_secs(3), silent_proxy.accept())
        .await
        .unwrap()
        .unwrap();

    // no_proxy isolates this fixture from the machine's real proxy settings.
    let system = system_client_builder().no_proxy().build().unwrap();
    timeout(Duration::from_secs(3), async {
        let (response, ()) = tokio::join!(system.get(url).send(), async {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(&mut socket)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(line, "GET /fixture HTTP/1.1\r\n");
            socket
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        });
        assert_eq!(response.unwrap().status(), 204);
    })
    .await
    .unwrap();
}

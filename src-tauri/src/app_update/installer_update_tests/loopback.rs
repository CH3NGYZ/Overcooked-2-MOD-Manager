use super::*;
use crate::http_diagnostics::HttpRequestExt;
use std::io::{Read, Write};
use std::net::TcpListener;

pub(super) type Reply = (u16, String, Vec<u8>, Duration, Duration);

pub(super) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
}

pub(super) fn assert_anonymous(request: &str) {
    let lower = request.to_ascii_lowercase();
    assert!(
        !lower.contains("authorization:")
            && !lower.contains("access_token")
            && !lower.contains("cookie:")
    );
    let agents = request
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("user-agent")
                .then_some(value.trim())
        })
        .collect::<Vec<_>>();
    assert_eq!(agents, [crate::http_user_agent::app_user_agent()]);
}

pub(super) fn response(status: u16, body: Vec<u8>) -> Reply {
    (
        status,
        format!("Content-Length: {}\r\n", body.len()),
        body,
        Duration::ZERO,
        Duration::ZERO,
    )
}

pub(super) fn delayed(status: u16, body: Vec<u8>, milliseconds: u64) -> Reply {
    let mut reply = response(status, body);
    reply.3 = Duration::from_millis(milliseconds);
    reply
}

pub(super) struct Server {
    pub(super) base: String,
    pub(super) requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub(super) fn new(responses: HashMap<String, Reply>) -> Self {
        Self::fail_once(responses, "")
    }

    pub(super) fn fail_once(responses: HashMap<String, Reply>, fail_once: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (captured, stopped) = (requests.clone(), stop.clone());
        let responses = Arc::new(responses);
        let fail = Arc::new(AtomicBool::new(!fail_once.is_empty()));
        let worker = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !stopped.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let (captured, responses, fail) =
                    (captured.clone(), responses.clone(), fail.clone());
                workers.push(std::thread::spawn(move || {
                    // Accepted sockets may inherit nonblocking mode. Read the complete header.
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    socket
                        .set_write_timeout(Some(Duration::from_millis(100)))
                        .unwrap();
                    let mut request = Vec::new();
                    let mut buffer = [0_u8; 4096];
                    while !request.windows(4).any(|value| value == b"\r\n\r\n")
                        && request.len() < 16384
                    {
                        match socket.read(&mut buffer) {
                            Ok(0) | Err(_) => return,
                            Ok(size) => request.extend_from_slice(&buffer[..size]),
                        }
                    }
                    let request = String::from_utf8_lossy(&request).into_owned();
                    let path = request
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                    captured.lock().unwrap().push(request);
                    if path == fail_once && fail.swap(false, Ordering::AcqRel) {
                        let _ = socket.write_all(
                            b"HTTP/1.1 503 Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    } else if let Some((status, headers, body, delay, body_delay)) =
                        responses.get(&path)
                    {
                        std::thread::sleep(*delay);
                        let response =
                            format!("HTTP/1.1 {status} Test\r\nConnection: close\r\n{headers}\r\n");
                        if socket.write_all(response.as_bytes()).is_ok() {
                            std::thread::sleep(*body_delay);
                            let _ = socket.write_all(body);
                        }
                    } else {
                        // Each worker reads one request. The next mirror must use a new
                        // connection even if it starts before this worker drops the socket.
                        let _ = socket.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            base,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    pub(super) fn route(&self, path: &str) -> InstallerChannel {
        let mut route = direct(Provider::Github);
        route.endpoint = format!("{}{path}", self.base);
        route.id = path.into();
        route
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.split_whitespace().nth(1).unwrap().to_string())
            .collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}

#[tokio::test]
async fn a_missing_mirror_does_not_offer_its_socket_for_reuse() {
    let server = Server::new(HashMap::new());
    let reply = client()
        .get(format!("{}/missing", server.base))
        .send_logged_metadata()
        .await
        .unwrap();
    assert_eq!(reply.status(), 404);
    assert_eq!(reply.headers()["connection"], "close");
}

#[tokio::test]
async fn manifest_test_server_reads_fragmented_request_headers() {
    let server = Server::new(HashMap::from([(
        "/fragmented".into(),
        response(200, b"manifest fixture".to_vec()),
    )]));
    let address = server.base.strip_prefix("http://").unwrap().to_string();
    let reply = tokio::task::spawn_blocking(move || {
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket.write_all(b"GET /frag").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        socket
            .write_all(b"mented HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        reply
    })
    .await
    .unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 Test\r\n"), "{reply}");
    assert!(reply.ends_with("manifest fixture"));
    assert_eq!(server.paths(), ["/fragmented"]);
}

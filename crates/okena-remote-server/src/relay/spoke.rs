//! The spoke side of the relay: this daemon shares itself through another
//! one by keeping a link to it (`GET /v1/relay/link`). Each stream the hub
//! opens on that link is either a client connection, served by this daemon's
//! own router as a [`PeerInfo::Relayed`] peer (TLS terminated here, with this
//! daemon's certificate), or a request for a pairing code.
//!
//! [`SpokeLinks::reconcile`] says which hubs to keep links to; the daemon
//! calls it from the saved connections marked `share_through`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use futures::{SinkExt, StreamExt};
use hyper::Request;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use parking_lot::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tower_service::Service;

use super::mux;
use super::{HEADER_CLIENT, HEADER_CONTROL, PAIR_CODE_REQUEST, PairCode};
use crate::auth::AuthStore;
use crate::routes::PeerInfo;
use okena_transport::RemoteConnectionConfig;

const TLS_HANDSHAKE_BYTE: u8 = 0x16;
/// A link that stayed up this long starts the backoff over.
const STEADY: Duration = Duration::from_secs(60);

/// A hub to keep a link to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    /// The saved connection's id.
    pub id: String,
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub pinned_cert_sha256: Option<String>,
    pub token: String,
}

impl LinkTarget {
    /// The hub of a saved connection marked `share_through` that has a token.
    pub fn from_config(config: &RemoteConnectionConfig) -> Option<Self> {
        if !config.share_through || config.local_endpoint.is_some() {
            return None;
        }
        Some(Self {
            id: config.id.clone(),
            host: config.host.clone(),
            port: config.port,
            tls: config.tls,
            pinned_cert_sha256: config.pinned_cert_sha256.clone(),
            token: config.saved_token.clone()?,
        })
    }
}

/// What serving a relayed stream needs from this daemon.
struct Spoke {
    name: String,
    auth: Arc<AuthStore>,
    app: OnceLock<Router>,
    /// Loaded on the first relayed TLS connection; `None` if it failed.
    tls: OnceLock<Option<TlsAcceptor>>,
    /// Where the certificate is kept; `None` is the config directory.
    tls_dir: Option<std::path::PathBuf>,
}

impl Spoke {
    fn tls(&self) -> Option<&TlsAcceptor> {
        self.tls
            .get_or_init(|| {
                let dir = self
                    .tls_dir
                    .clone()
                    .unwrap_or_else(okena_workspace::persistence::config_dir);
                match crate::tls::load_or_generate(&dir).and_then(|m| crate::tls::server_config(&m)) {
                    Ok(config) => Some(TlsAcceptor::from(config)),
                    Err(e) => {
                        log::warn!("[relay] no TLS certificate for relayed clients: {e}");
                        None
                    }
                }
            })
            .as_ref()
    }
}

/// The links this daemon keeps, by saved connection id.
pub struct SpokeLinks {
    runtime: tokio::runtime::Handle,
    spoke: Arc<Spoke>,
    links: Mutex<HashMap<String, (LinkTarget, JoinHandle<()>)>>,
}

impl SpokeLinks {
    /// Links that share this daemon as `name`, spawned on `runtime`.
    pub fn new(runtime: tokio::runtime::Handle, name: String, auth: Arc<AuthStore>) -> Self {
        Self {
            runtime,
            spoke: Arc::new(Spoke {
                name,
                auth,
                app: OnceLock::new(),
                tls: OnceLock::new(),
                tls_dir: None,
            }),
            links: Mutex::new(HashMap::new()),
        }
    }

    /// Keep the certificate relayed clients get in `dir`, not in the config
    /// directory. Before any link starts.
    pub fn with_tls_dir(mut self, dir: std::path::PathBuf) -> Self {
        if let Some(spoke) = Arc::get_mut(&mut self.spoke) {
            spoke.tls_dir = Some(dir);
        }
        self
    }

    /// The router relayed clients are served by. Until it is set, links wait.
    pub fn set_router(&self, app: Router) {
        let _ = self.spoke.app.set(app);
    }

    /// The name this daemon links as.
    pub fn name(&self) -> &str {
        &self.spoke.name
    }

    /// Keep links to exactly `targets`: start new ones, end the rest, and
    /// restart one whose target changed.
    pub fn reconcile(&self, targets: Vec<LinkTarget>) {
        let mut links = self.links.lock();
        links.retain(|id, (target, task)| {
            let keep = targets.iter().any(|t| t == target) && !task.is_finished();
            if !keep {
                log::info!("[relay] ending the link through {id}");
                task.abort();
            }
            keep
        });
        for target in targets {
            if links.contains_key(&target.id) {
                continue;
            }
            let task = self
                .runtime
                .spawn(keep_linked(self.spoke.clone(), target.clone()));
            links.insert(target.id.clone(), (target, task));
        }
    }

    /// The ids of the connections a link is kept to.
    pub fn linked(&self) -> Vec<String> {
        self.links.lock().keys().cloned().collect()
    }
}

/// Link to `target`, and link again whenever the link ends.
async fn keep_linked(spoke: Arc<Spoke>, target: LinkTarget) {
    let mut failures: u32 = 0;
    loop {
        let started = Instant::now();
        match link_once(&spoke, &target).await {
            Ok(()) => log::info!("[relay] the link to {}:{} ended", target.host, target.port),
            Err(e) => log::warn!("[relay] link to {}:{} failed: {e}", target.host, target.port),
        }
        if started.elapsed() >= STEADY {
            failures = 0;
        }
        let wait = backoff(failures);
        failures = failures.saturating_add(1);
        tokio::time::sleep(wait).await;
    }
}

/// 1 s doubling to a minute.
fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64.checked_shl(failures.min(6)).unwrap_or(60).min(60))
}

/// One link: connect, then serve the hub's streams until it ends.
async fn link_once(spoke: &Arc<Spoke>, target: &LinkTarget) -> Result<(), String> {
    // A connection saved without TLS tries TLS first, as the client does.
    let schemes: &[bool] = if target.tls { &[true] } else { &[true, false] };
    let mut last = String::new();
    let mut ws = None;
    for &tls in schemes {
        match connect(spoke, target, tls).await {
            Ok(socket) => {
                ws = Some(socket);
                break;
            }
            Err(e) => last = e,
        }
    }
    let ws = ws.ok_or(last)?;
    log::info!(
        "[relay] sharing this machine as {} through {}:{}",
        spoke.name,
        target.host,
        target.port
    );
    let (mut sink, mut source) = ws.split();
    let (in_tx, in_rx) = mpsc::channel(mux::LINK_QUEUE);
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(mux::LINK_QUEUE);
    let (_handle, mut accepted) = mux::spawn(in_rx, out_tx);
    let writer = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if sink.send(Message::Binary(frame)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let server = {
        let spoke = spoke.clone();
        tokio::spawn(async move {
            while let Some(stream) = accepted.recv().await {
                tokio::spawn(serve_stream(spoke.clone(), stream));
            }
        })
    };
    let mut result = Ok(());
    while let Some(message) = source.next().await {
        match message {
            Ok(Message::Binary(bytes)) => {
                if in_tx.send(bytes).await.is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(e) => {
                result = Err(e.to_string());
                break;
            }
        }
    }
    drop(in_tx);
    writer.abort();
    server.abort();
    result
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(spoke: &Spoke, target: &LinkTarget, tls: bool) -> Result<Ws, String> {
    let scheme = if tls { "wss" } else { "ws" };
    let url = format!(
        "{scheme}://{}:{}/v1/relay/link?name={}",
        target.host, target.port, spoke.name
    );
    let mut request = url
        .into_client_request()
        .map_err(|e| format!("bad relay URL: {e}"))?;
    let auth = format!("Bearer {}", target.token)
        .parse()
        .map_err(|_| "the saved token is not a valid header".to_string())?;
    request.headers_mut().insert("authorization", auth);
    let stream = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| "connecting timed out".to_string())?
    .map_err(|e| format!("could not connect: {e}"))?;
    let connector = okena_transport::tls::ws_connector(
        tls,
        target.pinned_cert_sha256.clone(),
        okena_transport::tls::new_observed(),
    );
    let (ws, _) = tokio_tungstenite::client_async_tls_with_config(request, stream, None, connector)
        .await
        .map_err(|e| format!("{scheme}: {e}"))?;
    Ok(ws)
}

/// Serve one stream the hub opened.
async fn serve_stream(spoke: Arc<Spoke>, mut stream: tokio::io::DuplexStream) {
    let mut header = [0u8; 1];
    if stream.read_exact(&mut header).await.is_err() {
        return;
    }
    match header[0] {
        HEADER_CLIENT => serve_client(&spoke, stream).await,
        HEADER_CONTROL => serve_control(&spoke, stream).await,
        other => log::debug!("[relay] unknown stream kind {other}"),
    }
}

/// Answer a control request: only [`PAIR_CODE_REQUEST`] exists.
async fn serve_control(spoke: &Spoke, stream: tokio::io::DuplexStream) {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = Vec::new();
    let mut reader = BufReader::new(read).take(64);
    if reader.read_until(b'\n', &mut line).await.is_err() || line != PAIR_CODE_REQUEST {
        return;
    }
    let code = spoke.auth.generate_fresh_code();
    let answer = PairCode {
        code,
        expires_in: spoke.auth.code_remaining_secs(),
    };
    if let Ok(mut text) = serde_json::to_vec(&answer) {
        text.push(b'\n');
        let _ = write.write_all(&text).await;
        let _ = write.shutdown().await;
    }
}

/// Serve a relayed client with this daemon's router, over TLS when it
/// starts with a TLS handshake.
async fn serve_client(spoke: &Spoke, mut stream: tokio::io::DuplexStream) {
    let Some(app) = spoke.app.get().cloned() else {
        return;
    };
    let mut first = [0u8; 1];
    if stream.read_exact(&mut first).await.is_err() {
        return;
    }
    let stream = Prefixed {
        first: Some(first[0]),
        inner: stream,
    };
    let peer = SocketAddr::from(([0, 0, 0, 0], 0));
    let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
        let mut app = app.clone();
        async move {
            let mut req = req.map(Body::new);
            req.extensions_mut().insert(ConnectInfo(peer));
            req.extensions_mut().insert(PeerInfo::Relayed);
            app.call(req).await
        }
    });
    let builder = Builder::new(TokioExecutor::new());
    if first[0] == TLS_HANDSHAKE_BYTE {
        let Some(acceptor) = spoke.tls() else { return };
        match acceptor.accept(stream).await {
            Ok(tls) => {
                if let Err(e) = builder
                    .serve_connection_with_upgrades(TokioIo::new(tls), svc)
                    .await
                {
                    log::debug!("[relay] relayed TLS connection ended: {e}");
                }
            }
            Err(e) => log::debug!("[relay] relayed TLS handshake failed: {e}"),
        }
    } else if let Err(e) = builder
        .serve_connection_with_upgrades(TokioIo::new(stream), svc)
        .await
    {
        log::debug!("[relay] relayed connection ended: {e}");
    }
}

/// A stream with one byte read ahead of it put back in front.
struct Prefixed<S> {
    first: Option<u8>,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Some(byte) = self.first.take() {
            if buf.remaining() == 0 {
                self.first = Some(byte);
                return Poll::Ready(Ok(()));
            }
            buf.put_slice(&[byte]);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// This machine's name for links: its host name, lowercased, cut at the
/// first dot, with anything but letters, digits, `-` and `_` dropped.
pub fn machine_name() -> String {
    let host = sysinfo::System::host_name().unwrap_or_default();
    sanitize_name(&host)
}

fn sanitize_name(host: &str) -> String {
    let short = host.split('.').next().unwrap_or("");
    let name: String = short
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    if name.is_empty() { "okena".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_a_minute() {
        let secs: Vec<u64> = (0..9).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(backoff(u32::MAX).as_secs(), 60);
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(sanitize_name("My-MacBook.local"), "my-macbook");
        assert_eq!(sanitize_name("büro box"), "brobox");
        assert_eq!(sanitize_name(""), "okena");
    }

    #[test]
    fn only_shared_connections_with_a_token_are_targets() {
        let mut config: RemoteConnectionConfig = serde_json::from_value(serde_json::json!({
            "id": "c1", "name": "hub", "host": "hub.example", "port": 44100,
        }))
        .unwrap();
        assert_eq!(LinkTarget::from_config(&config), None);
        config.share_through = true;
        assert_eq!(LinkTarget::from_config(&config), None);
        config.saved_token = Some("tok".into());
        let target = LinkTarget::from_config(&config).unwrap();
        assert_eq!((target.host.as_str(), target.port), ("hub.example", 44100));
    }

    #[tokio::test]
    async fn a_prefixed_stream_reads_the_byte_back_first() {
        let (mut a, b) = tokio::io::duplex(64);
        a.write_all(b"ello").await.unwrap();
        drop(a);
        let mut p = Prefixed {
            first: Some(b'h'),
            inner: b,
        };
        let mut out = String::new();
        p.read_to_string(&mut out).await.unwrap();
        assert_eq!(out, "hello");
    }

    #[tokio::test]
    async fn a_control_stream_answers_a_code_the_store_accepts() {
        let auth = Arc::new(AuthStore::with_secret(vec![7u8; 32]));
        let spoke = Arc::new(Spoke {
            name: "laptop".into(),
            auth: auth.clone(),
            app: OnceLock::new(),
            tls: OnceLock::new(),
            tls_dir: None,
        });
        let (mut near, far) = tokio::io::duplex(1024);
        tokio::spawn(serve_stream(spoke, far));
        near.write_all(&[HEADER_CONTROL]).await.unwrap();
        near.write_all(PAIR_CODE_REQUEST).await.unwrap();
        let mut line = String::new();
        BufReader::new(&mut near).read_line(&mut line).await.unwrap();
        let answer: PairCode = serde_json::from_str(line.trim()).unwrap();
        assert!(answer.expires_in > 0);
        assert!(
            auth.try_pair(&answer.code, "127.0.0.1".parse().unwrap())
                .is_ok()
        );
    }

    #[tokio::test]
    async fn an_unknown_stream_kind_is_closed() {
        let spoke = Arc::new(Spoke {
            name: "laptop".into(),
            auth: Arc::new(AuthStore::with_secret(vec![7u8; 32])),
            app: OnceLock::new(),
            tls: OnceLock::new(),
            tls_dir: None,
        });
        let (mut near, far) = tokio::io::duplex(64);
        let task = tokio::spawn(serve_stream(spoke, far));
        near.write_all(&[9]).await.unwrap();
        task.await.unwrap();
        let mut buf = Vec::new();
        assert_eq!(near.read_to_end(&mut buf).await.unwrap(), 0);
    }
}

#[cfg(test)]
mod end_to_end {
    use super::*;
    use crate::relay::RelayHub;
    use axum::response::IntoResponse;

    async fn free_port() -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_reaches_the_spoke_through_the_hub() {
        // The hub: only its relay routes, on a loopback port.
        let relay_port = free_port().await;
        let hub = Arc::new(RelayHub::new(
            None,
            relay_port..=relay_port,
            vec!["127.0.0.1".parse().unwrap()],
        ));
        let hub_app = Router::new()
            .route("/v1/relay/link", axum::routing::get(crate::relay::hub::link_route))
            .with_state(hub.clone());
        let hub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub_port = hub_listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(hub_listener, hub_app).await.unwrap() });

        // The spoke: a router that says how the peer reached it.
        let auth = Arc::new(AuthStore::with_secret(vec![9u8; 32]));
        let spoke = Arc::new(Spoke {
            name: "laptop".into(),
            auth: auth.clone(),
            app: OnceLock::new(),
            tls: OnceLock::new(),
            tls_dir: None,
        });
        let app = Router::new().route(
            "/health",
            axum::routing::get(|axum::Extension(peer): axum::Extension<PeerInfo>| async move {
                format!("relayed={} local={}", matches!(peer, PeerInfo::Relayed), peer.is_local_trusted())
            }),
        );
        let _ = spoke.app.set(app);
        let target = LinkTarget {
            id: "hub".into(),
            host: "127.0.0.1".into(),
            port: hub_port,
            tls: false,
            pinned_cert_sha256: None,
            token: "token".into(),
        };
        tokio::spawn(keep_linked(spoke, target));

        // Wait for the link.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !hub.machines().iter().any(|m| m.name == "laptop" && m.connected) {
            assert!(Instant::now() < deadline, "the spoke never linked");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(hub.machines()[0].port, relay_port);

        // A client on the relay port gets the spoke's answer.
        let mut body = String::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(mut tcp) = tokio::net::TcpStream::connect(("127.0.0.1", relay_port)).await {
                tcp.write_all(b"GET /health HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                body.clear();
                let _ = tcp.read_to_string(&mut body).await;
                if !body.is_empty() {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "the relay port never answered");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(body.starts_with("HTTP/1.1 200"), "{body}");
        assert!(body.ends_with("relayed=true local=false"), "{body}");

        // A pairing code asked through the hub pairs with the spoke.
        let code = hub.pair_code("laptop").await.unwrap();
        assert!(auth.try_pair(&code.code, "127.0.0.1".parse().unwrap()).is_ok());
        assert!(hub.pair_code("desk").await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_hub_pairs_back_through_the_relay_and_calls_the_spoke() {
        let relay_port = free_port().await;
        let hub = Arc::new(RelayHub::new(
            None,
            relay_port..=relay_port,
            vec!["0.0.0.0".parse().unwrap()],
        ));
        let hub_app = Router::new()
            .route("/v1/relay/link", axum::routing::get(crate::relay::hub::link_route))
            .with_state(hub.clone());
        let hub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub_port = hub_listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(hub_listener, hub_app).await.unwrap() });

        // The spoke: pairing, and one route that wants its token.
        let auth = Arc::new(AuthStore::with_secret(vec![5u8; 32]));
        let pair_auth = auth.clone();
        let check_auth = auth.clone();
        let app = Router::new()
            .route(
                "/v1/pair",
                axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                    let auth = pair_auth.clone();
                    async move {
                        let code = body["code"].as_str().unwrap_or_default();
                        match auth.try_pair(code, "0.0.0.0".parse().unwrap()) {
                            Ok(token) => axum::Json(serde_json::json!({ "token": token }))
                                .into_response(),
                            Err(_) => axum::http::StatusCode::UNAUTHORIZED.into_response(),
                        }
                    }
                }),
            )
            .route(
                "/v1/whoami",
                axum::routing::get(move |headers: axum::http::HeaderMap| {
                    let auth = check_auth.clone();
                    async move {
                        let token = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.strip_prefix("Bearer "))
                            .unwrap_or_default();
                        if auth.validate_token(token) {
                            "laptop".into_response()
                        } else {
                            axum::http::StatusCode::UNAUTHORIZED.into_response()
                        }
                    }
                }),
            );
        let tls_dir = tempfile::tempdir().unwrap();
        let links = SpokeLinks::new(tokio::runtime::Handle::current(), "laptop".into(), auth.clone())
            .with_tls_dir(tls_dir.path().to_path_buf());
        links.set_router(app);
        links.reconcile(vec![LinkTarget {
            id: "hub".into(),
            host: "127.0.0.1".into(),
            port: hub_port,
            tls: false,
            pinned_cert_sha256: None,
            token: "token".into(),
        }]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !hub.machines().iter().any(|m| m.name == "laptop" && m.connected) {
            assert!(Instant::now() < deadline, "the spoke never linked");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let back = hub.pair_through("laptop").await.unwrap();
        assert_eq!((back.host.as_str(), back.port), ("127.0.0.1", relay_port));
        assert!(back.paired.tls, "paired over plain HTTP");
        assert!(auth.validate_token(&back.paired.token));
        let pin = back.paired.fingerprint.clone().expect("no certificate pinned");

        // The saved connection reaches the spoke with that token and pin.
        let config = RemoteConnectionConfig::call_back(
            "laptop",
            back.host.clone(),
            back.port,
            back.paired.token.clone(),
            0,
            true,
            Some(pin.clone()),
        );
        let client = okena_transport::tls::build_reqwest_client(
            true,
            Some(pin),
            okena_transport::tls::new_observed(),
        )
        .unwrap();
        let answer = client
            .get(config.http_url("/v1/whoami"))
            .bearer_auth(&back.paired.token)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.text().await.unwrap(), "laptop");

        // A machine that is not linked cannot be paired with.
        assert!(hub.pair_through("desk").await.is_err());
    }
}

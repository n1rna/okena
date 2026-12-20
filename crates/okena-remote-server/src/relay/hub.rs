//! The hub side of the relay: machines that share themselves through this
//! daemon link in over `GET /v1/relay/link`, and each gets a port of its own
//! here. A connection to that port is a byte stream to the machine's own
//! server, TLS included, so this daemon never sees what passes through.
//!
//! A port is listened on only while its machine is linked; the port a name
//! got is kept in `<profile>/relay.json`, so a client's saved server stays
//! valid across links and restarts.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::mux::{self, MuxHandle};
use super::{HEADER_CLIENT, HEADER_CONTROL, PAIR_CODE_REQUEST, PairCode};

/// Ports to hand out, from `OKENA_RELAY_PORTS=<start>-<end>`.
pub const PORTS_ENV: &str = "OKENA_RELAY_PORTS";

/// How long a pairing-code request waits for the machine.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

/// A machine that shares itself through this daemon.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayedMachine {
    /// The name it linked with.
    pub name: String,
    /// The port on this daemon that reaches it.
    pub port: u16,
    /// Whether it is linked now.
    pub connected: bool,
}

/// What [`RelayHub::pair_through`] gave: where this daemon reaches the
/// machine, and the token and certificate pairing with it gave.
#[derive(Clone, Debug)]
pub struct CallBack {
    pub host: String,
    pub port: u16,
    pub paired: okena_transport::pair_code::PairedMachine,
}

#[derive(Default, Serialize, Deserialize)]
struct PortFile {
    #[serde(default)]
    ports: BTreeMap<String, u16>,
}

struct Link {
    handle: MuxHandle,
    generation: u64,
}

#[derive(Default)]
struct Inner {
    ports: BTreeMap<String, u16>,
    links: HashMap<String, Link>,
    listeners: HashMap<String, Vec<JoinHandle<()>>>,
    next_generation: u64,
}

/// The relay hub of one daemon.
pub struct RelayHub {
    /// `relay.json`; `None` keeps the ports in memory only.
    path: Option<PathBuf>,
    range: RangeInclusive<u16>,
    bind: Vec<IpAddr>,
    inner: Mutex<Inner>,
}

impl RelayHub {
    /// A hub that keeps its ports in `path`, hands out ports from `range` and
    /// listens on `bind`.
    pub fn new(path: Option<PathBuf>, range: RangeInclusive<u16>, bind: Vec<IpAddr>) -> Self {
        let ports = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str::<PortFile>(&text).ok())
            .map(|f| f.ports)
            .unwrap_or_default();
        Self {
            path,
            range,
            bind,
            inner: Mutex::new(Inner {
                ports,
                ..Inner::default()
            }),
        }
    }

    /// A hub nobody can link to a port of: for routers built without a
    /// server (tests).
    pub fn disabled() -> Self {
        #[allow(clippy::reversed_empty_ranges, reason = "an empty range hands out no port")]
        let none = 1..=0;
        Self::new(None, none, Vec::new())
    }

    /// The machines that linked here at some point, with their ports.
    pub fn machines(&self) -> Vec<RelayedMachine> {
        let inner = self.inner.lock();
        inner
            .ports
            .iter()
            .map(|(name, port)| RelayedMachine {
                name: name.clone(),
                port: *port,
                connected: inner.links.get(name).is_some_and(|l| l.handle.is_open()),
            })
            .collect()
    }

    /// A fresh pairing code from the machine `name`, and the seconds it is
    /// valid for. The machine must be linked.
    pub async fn pair_code(&self, name: &str) -> Result<PairCode, String> {
        let handle = self
            .inner
            .lock()
            .links
            .get(name)
            .map(|l| l.handle.clone())
            .ok_or_else(|| format!("{name} is not linked to this machine"))?;
        let ask = async {
            let stream = handle.open().await.map_err(|e| e.to_string())?;
            let (read, mut write) = tokio::io::split(stream);
            write
                .write_all(&[HEADER_CONTROL])
                .await
                .map_err(|e| e.to_string())?;
            write
                .write_all(PAIR_CODE_REQUEST)
                .await
                .map_err(|e| e.to_string())?;
            let mut line = String::new();
            BufReader::new(read)
                .read_line(&mut line)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::from_str::<PairCode>(line.trim())
                .map_err(|e| format!("{name} answered with no pairing code: {e}"))
        };
        tokio::time::timeout(CONTROL_TIMEOUT, ask)
            .await
            .map_err(|_| format!("{name} did not answer in time"))?
    }

    /// The host this daemon reaches its own relay ports at, as a URL host:
    /// loopback when it listens on every address or on loopback, else the
    /// first address it listens on. `None` when it listens on none.
    pub fn local_host(&self) -> Option<String> {
        let ip = if self.bind.iter().any(|a| a.is_unspecified() || a.is_loopback()) {
            if self.bind.iter().all(IpAddr::is_ipv6) {
                IpAddr::V6(Ipv6Addr::LOCALHOST)
            } else {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            }
        } else {
            *self.bind.first()?
        };
        Some(match ip {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => format!("[{v6}]"),
        })
    }

    /// Pair this daemon with the linked machine `name`, to call it back: a
    /// pairing code asked over the link, exchanged on the machine's relay
    /// port here. TLS runs end to end with the machine's own certificate,
    /// which comes back to be pinned. Answers where the machine is reached
    /// (`host`, `port`) and what the pairing gave.
    pub async fn pair_through(&self, name: &str) -> Result<CallBack, String> {
        let port = self
            .machines()
            .into_iter()
            .find(|m| m.name == name && m.connected)
            .map(|m| m.port)
            .ok_or_else(|| format!("{name} is not linked to this machine"))?;
        let host = self
            .local_host()
            .ok_or_else(|| "this daemon listens on no address".to_string())?;
        let code = self.pair_code(name).await?;
        let paired =
            okena_transport::pair_code::pair_with_code(&host, port, &code.code, None).await?;
        Ok(CallBack { host, port, paired })
    }

    /// The port `name` reaches this daemon on: the one it had, else the
    /// first free one in the range, saved.
    fn port_for(&self, inner: &mut Inner, name: &str) -> Result<u16, String> {
        if let Some(port) = inner.ports.get(name) {
            return Ok(*port);
        }
        let port = self
            .range
            .clone()
            .find(|p| !inner.ports.values().any(|taken| taken == p))
            .ok_or_else(|| {
                format!(
                    "no relay port is free in {}-{}",
                    self.range.start(),
                    self.range.end()
                )
            })?;
        inner.ports.insert(name.to_string(), port);
        if let Some(path) = &self.path {
            let file = PortFile {
                ports: inner.ports.clone(),
            };
            match serde_json::to_string_pretty(&file) {
                Ok(text) => {
                    if let Err(e) = std::fs::write(path, text) {
                        log::warn!("[relay] could not save {}: {e}", path.display());
                    }
                }
                Err(e) => log::warn!("[relay] could not save the relay ports: {e}"),
            }
        }
        Ok(port)
    }

    /// Take `handle` as the link of `name`, replacing any earlier one, and
    /// listen on its port. Returns the generation to [`Self::detach`] with.
    fn attach(self: &Arc<Self>, name: &str, handle: MuxHandle) -> Result<(u64, u16), String> {
        let mut inner = self.inner.lock();
        let port = self.port_for(&mut inner, name)?;
        inner.next_generation += 1;
        let generation = inner.next_generation;
        inner.links.insert(
            name.to_string(),
            Link {
                handle,
                generation,
            },
        );
        if !inner.listeners.contains_key(name) {
            let tasks = self
                .bind
                .iter()
                .map(|addr| tokio::spawn(listen(self.clone(), name.to_string(), *addr, port)))
                .collect();
            inner.listeners.insert(name.to_string(), tasks);
        }
        Ok((generation, port))
    }

    /// Drop the link of `name` if it is still the one of `generation`, and
    /// stop listening on its port.
    fn detach(&self, name: &str, generation: u64) {
        let mut inner = self.inner.lock();
        if inner.links.get(name).is_some_and(|l| l.generation == generation) {
            inner.links.remove(name);
            for task in inner.listeners.remove(name).unwrap_or_default() {
                task.abort();
            }
        }
    }

    fn link(&self, name: &str) -> Option<MuxHandle> {
        self.inner.lock().links.get(name).map(|l| l.handle.clone())
    }
}

/// Accept connections on `addr:port` and pass each to `name`.
async fn listen(hub: Arc<RelayHub>, name: String, addr: IpAddr, port: u16) {
    let listener = match TcpListener::bind(SocketAddr::new(addr, port)).await {
        Ok(l) => l,
        Err(e) => {
            log::warn!("[relay] could not listen on {addr}:{port} for {name}: {e}");
            return;
        }
    };
    log::info!("[relay] {name} is reachable on {addr}:{port}");
    loop {
        let (mut tcp, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                log::warn!("[relay] accept on {addr}:{port} failed: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Some(handle) = hub.link(&name) else {
            // Unlinked between the accept and now: refuse it.
            continue;
        };
        let name = name.clone();
        tokio::spawn(async move {
            let mut stream = match handle.open().await {
                Ok(s) => s,
                Err(e) => {
                    log::debug!("[relay] {peer} to {name}: {e}");
                    return;
                }
            };
            if stream.write_all(&[HEADER_CLIENT]).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
        });
    }
}

/// Whether `name` is a machine name a link may use.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[derive(Deserialize)]
pub struct LinkQuery {
    name: String,
}

/// `GET /v1/relay/link?name=<machine>`: the WebSocket a machine shares itself
/// over. Behind the bearer-token middleware.
pub async fn link_route(
    State(hub): State<Arc<RelayHub>>,
    Query(query): Query<LinkQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !valid_name(&query.name) {
        return (StatusCode::BAD_REQUEST, "invalid machine name").into_response();
    }
    if hub.range.is_empty() {
        return (StatusCode::SERVICE_UNAVAILABLE, "this daemon relays no machines").into_response();
    }
    ws.on_upgrade(move |socket| serve_link(hub, query.name, socket))
}

/// `GET /v1/relay/machines`: [`RelayHub::machines`].
pub async fn machines_route(State(hub): State<Arc<RelayHub>>) -> Response {
    axum::Json(hub.machines()).into_response()
}

/// Run one machine's link until its WebSocket ends.
async fn serve_link(hub: Arc<RelayHub>, name: String, socket: WebSocket) {
    let (mut sink, mut source) = socket.split();
    let (in_tx, in_rx) = mpsc::channel(mux::LINK_QUEUE);
    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(mux::LINK_QUEUE);
    let (handle, _accepted) = mux::spawn(in_rx, out_tx);
    let (generation, port) = match hub.attach(&name, handle) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("[relay] refused the link of {name}: {e}");
            let _ = sink.close().await;
            return;
        }
    };
    log::info!("[relay] {name} linked; port {port}");
    let writer = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if sink.send(Message::Binary(frame.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    while let Some(Ok(message)) = source.next().await {
        match message {
            Message::Binary(bytes) => {
                if in_tx.send(bytes.to_vec()).await.is_err() {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    drop(in_tx);
    writer.abort();
    hub.detach(&name, generation);
    log::info!("[relay] {name} unlinked");
}

/// The relay ports for a daemon on `main_port`: [`PORTS_ENV`] when set, else
/// the 99 ports after it.
pub fn ports_for(main_port: u16) -> RangeInclusive<u16> {
    if let Ok(value) = std::env::var(PORTS_ENV) {
        match parse_range(&value) {
            Some(range) => return range,
            None => log::warn!("[relay] ignoring {PORTS_ENV}={value:?}: expected <start>-<end>"),
        }
    }
    let start = main_port.saturating_add(1);
    start..=main_port.saturating_add(99).max(start)
}

fn parse_range(value: &str) -> Option<RangeInclusive<u16>> {
    let (start, end) = value.trim().split_once('-')?;
    let (start, end): (u16, u16) = (start.trim().parse().ok()?, end.trim().parse().ok()?);
    (start <= end && start > 0).then_some(start..=end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle() -> MuxHandle {
        let (_in_tx, in_rx) = mpsc::channel(1);
        let (out_tx, out_rx) = mpsc::channel(1);
        std::mem::forget(out_rx);
        std::mem::forget(_in_tx);
        mux::spawn(in_rx, out_tx).0
    }

    #[tokio::test]
    async fn ports_are_kept_per_name_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.json");
        let hub = Arc::new(RelayHub::new(Some(path.clone()), 47001..=47003, Vec::new()));
        let (_, laptop) = hub.attach("laptop", handle()).unwrap();
        let (_, desk) = hub.attach("desk", handle()).unwrap();
        assert_eq!((laptop, desk), (47001, 47002));
        // Linking again keeps the port.
        let (_, again) = hub.attach("laptop", handle()).unwrap();
        assert_eq!(again, 47001);

        let reloaded = RelayHub::new(Some(path), 47001..=47003, Vec::new());
        let ports: Vec<(String, u16)> = reloaded
            .machines()
            .into_iter()
            .map(|m| (m.name, m.port))
            .collect();
        assert_eq!(
            ports,
            [("desk".to_string(), 47002), ("laptop".to_string(), 47001)]
        );
        assert!(reloaded.machines().iter().all(|m| !m.connected));
    }

    #[tokio::test]
    async fn a_full_range_refuses_a_new_name() {
        let hub = Arc::new(RelayHub::new(None, 47010..=47010, Vec::new()));
        hub.attach("one", handle()).unwrap();
        assert!(hub.attach("two", handle()).is_err());
    }

    #[tokio::test]
    async fn an_old_link_ending_leaves_its_replacement() {
        let hub = Arc::new(RelayHub::new(None, 47020..=47021, Vec::new()));
        let (first, _) = hub.attach("laptop", handle()).unwrap();
        let (second, _) = hub.attach("laptop", handle()).unwrap();
        hub.detach("laptop", first);
        assert!(hub.link("laptop").is_some());
        hub.detach("laptop", second);
        assert!(hub.link("laptop").is_none());
    }

    #[test]
    fn its_own_ports_are_reached_on_loopback_when_it_listens_there() {
        let hub = |bind: &[&str]| {
            RelayHub::new(None, 47030..=47030, bind.iter().map(|a| a.parse().unwrap()).collect())
        };
        assert_eq!(hub(&["0.0.0.0"]).local_host().as_deref(), Some("127.0.0.1"));
        assert_eq!(hub(&["127.0.0.1", "::1"]).local_host().as_deref(), Some("127.0.0.1"));
        assert_eq!(hub(&["::"]).local_host().as_deref(), Some("[::1]"));
        assert_eq!(hub(&["100.64.0.7"]).local_host().as_deref(), Some("100.64.0.7"));
        assert_eq!(hub(&[]).local_host(), None);
    }

    #[test]
    fn names_and_ranges() {
        assert!(valid_name("my-laptop.local"));
        assert!(!valid_name(""));
        assert!(!valid_name("a b"));
        assert!(!valid_name("../x/y"));
        assert_eq!(parse_range("44101-44199"), Some(44101..=44199));
        assert_eq!(parse_range("5-4"), None);
        assert_eq!(parse_range("x"), None);
        assert_eq!(ports_for(19100), 19101..=19199);
    }
}

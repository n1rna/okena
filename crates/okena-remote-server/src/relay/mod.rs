//! Reaching a machine through another (`docs/reference/remote.md` § Reaching
//! a machine through another).
//!
//! A machine clients cannot reach (a laptop behind NAT or a tailnet rule)
//! keeps a link to a daemon they can reach (a devbox): the *spoke* links to
//! the *hub*. The hub gives the spoke a port of its own and passes every
//! connection to it through the link as a byte stream, so TLS runs end to
//! end with the spoke's certificate and the spoke's own tokens authorize.
//!
//! - [`mux`]: byte streams over one WebSocket.
//! - [`hub`]: `GET /v1/relay/link`, the ports, pairing codes from a spoke.
//! - [`spoke`]: the links this daemon keeps, and serving what comes in.
//!
//! Each stream starts with a kind byte: [`HEADER_CLIENT`] for a client
//! connection, [`HEADER_CONTROL`] for a control request.

pub mod hub;
pub mod mux;
pub mod spoke;

use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

pub use hub::{CallBack, RelayHub, RelayedMachine};
pub use spoke::{LinkTarget, SpokeLinks};

/// A stream that carries a client connection to the spoke's server.
pub const HEADER_CLIENT: u8 = 0x01;
/// A stream that carries one control request and its answer.
pub const HEADER_CONTROL: u8 = 0x02;
/// The control request for a fresh pairing code.
pub const PAIR_CODE_REQUEST: &[u8] = b"PAIRCODE\n";

/// A pairing code from a spoke, and the seconds it stays valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCode {
    pub code: String,
    pub expires_in: u64,
}

static HUB: Mutex<Option<Arc<RelayHub>>> = Mutex::new(None);
static SPOKE: Mutex<Option<Arc<SpokeLinks>>> = Mutex::new(None);

/// The running server's hub, once one started.
pub fn hub() -> Option<Arc<RelayHub>> {
    HUB.lock().clone()
}

/// The running server's links, once one started.
pub fn spoke_links() -> Option<Arc<SpokeLinks>> {
    SPOKE.lock().clone()
}

pub(crate) fn install(hub: Arc<RelayHub>, spoke: Arc<SpokeLinks>) {
    *HUB.lock() = Some(hub);
    *SPOKE.lock() = Some(spoke);
}

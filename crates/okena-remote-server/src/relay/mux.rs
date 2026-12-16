//! Byte streams multiplexed over one message link (a WebSocket).
//!
//! The opener (the hub) asks for a stream with [`MuxHandle::open`]; the other
//! side (the spoke) receives it from the accept channel [`spawn`] returns. A
//! stream is a [`DuplexStream`]: read and write it like a socket. Shutting
//! down the write half sends `Close`, which the peer reads as end of file.
//!
//! Each link message is one frame: a kind byte, a big-endian `u32` stream id,
//! then the payload (`Data` only). Ids come from the opener alone, so the two
//! sides never pick the same one.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;

const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;

/// Bytes buffered inside one stream's duplex pipe.
const PIPE_BYTES: usize = 256 * 1024;
/// Largest payload of one `Data` frame.
const CHUNK: usize = 32 * 1024;
/// Frames queued for one stream before the link reader waits for it.
const STREAM_QUEUE: usize = 64;
/// Frames queued for the link before stream writers wait.
pub const LINK_QUEUE: usize = 256;

/// One frame on the link.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Open(u32),
    Data(u32, Vec<u8>),
    Close(u32),
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let (kind, id, payload): (u8, u32, &[u8]) = match self {
            Frame::Open(id) => (OPEN, *id, &[]),
            Frame::Data(id, bytes) => (DATA, *id, bytes),
            Frame::Close(id) => (CLOSE, *id, &[]),
        };
        let mut out = Vec::with_capacity(5 + payload.len());
        out.push(kind);
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Frame> {
        let (&kind, rest) = bytes.split_first()?;
        let id = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
        let payload = &rest[4..];
        match kind {
            OPEN if payload.is_empty() => Some(Frame::Open(id)),
            DATA => Some(Frame::Data(id, payload.to_vec())),
            CLOSE if payload.is_empty() => Some(Frame::Close(id)),
            _ => None,
        }
    }
}

type Streams = Arc<Mutex<HashMap<u32, mpsc::Sender<Vec<u8>>>>>;

/// Opens streams on a link. Cheap to clone; every clone stops working once
/// the link ends.
#[derive(Clone)]
pub struct MuxHandle {
    out: mpsc::Sender<Vec<u8>>,
    streams: Streams,
    next_id: Arc<AtomicU32>,
}

impl MuxHandle {
    /// A new stream to the other side.
    pub async fn open(&self) -> std::io::Result<DuplexStream> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (user, pipe) = tokio::io::duplex(PIPE_BYTES);
        let (tx, rx) = mpsc::channel(STREAM_QUEUE);
        self.streams.lock().insert(id, tx);
        if self.out.send(Frame::Open(id).encode()).await.is_err() {
            self.streams.lock().remove(&id);
            return Err(link_gone());
        }
        pump(id, pipe, rx, self.out.clone(), self.streams.clone());
        Ok(user)
    }

    /// Whether the link is still up.
    pub fn is_open(&self) -> bool {
        !self.out.is_closed()
    }
}

fn link_gone() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the relay link is gone")
}

/// Run the multiplexer over a link: `incoming` carries the link's messages,
/// `outgoing` takes the ones to send. Returns the handle that opens streams
/// and the channel streams the peer opens arrive on. Needs a tokio runtime;
/// stops when `incoming` ends.
pub fn spawn(
    mut incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: mpsc::Sender<Vec<u8>>,
) -> (MuxHandle, mpsc::Receiver<DuplexStream>) {
    let streams: Streams = Arc::default();
    let (accept_tx, accept_rx) = mpsc::channel(16);
    let handle = MuxHandle {
        out: outgoing.clone(),
        streams: streams.clone(),
        next_id: Arc::new(AtomicU32::new(1)),
    };
    tokio::spawn(async move {
        while let Some(message) = incoming.recv().await {
            let Some(frame) = Frame::decode(&message) else {
                log::debug!("[relay] dropped a malformed frame");
                continue;
            };
            match frame {
                Frame::Open(id) => {
                    let (user, pipe) = tokio::io::duplex(PIPE_BYTES);
                    let (tx, rx) = mpsc::channel(STREAM_QUEUE);
                    streams.lock().insert(id, tx);
                    pump(id, pipe, rx, outgoing.clone(), streams.clone());
                    if accept_tx.send(user).await.is_err() {
                        // Nobody accepts streams on this side: refuse it.
                        streams.lock().remove(&id);
                    }
                }
                Frame::Data(id, bytes) => {
                    let tx = streams.lock().get(&id).cloned();
                    if let Some(tx) = tx
                        && tx.send(bytes).await.is_err()
                    {
                        streams.lock().remove(&id);
                    }
                }
                Frame::Close(id) => {
                    // Dropping the sender ends the writer: the user reads EOF.
                    streams.lock().remove(&id);
                }
            }
        }
        // The link ended: every stream reads EOF.
        streams.lock().clear();
    });
    (handle, accept_rx)
}

/// Move one stream's bytes between its pipe and the link.
fn pump(
    id: u32,
    pipe: DuplexStream,
    mut from_link: mpsc::Receiver<Vec<u8>>,
    to_link: mpsc::Sender<Vec<u8>>,
    streams: Streams,
) {
    let (mut read, mut write) = tokio::io::split(pipe);
    tokio::spawn(async move {
        while let Some(bytes) = from_link.recv().await {
            if write.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = write.shutdown().await;
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; CHUNK];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if to_link
                        .send(Frame::Data(id, buf[..n].to_vec()).encode())
                        .await
                        .is_err()
                    {
                        streams.lock().remove(&id);
                        return;
                    }
                }
            }
        }
        let _ = to_link.send(Frame::Close(id).encode()).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        for frame in [
            Frame::Open(7),
            Frame::Data(u32::MAX, b"hello".to_vec()),
            Frame::Data(1, Vec::new()),
            Frame::Close(3),
        ] {
            assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        }
        assert_eq!(Frame::decode(&[]), None);
        assert_eq!(Frame::decode(&[DATA, 0, 0]), None);
        assert_eq!(Frame::decode(&[9, 0, 0, 0, 1]), None);
        assert_eq!(Frame::decode(&[OPEN, 0, 0, 0, 1, 5]), None);
    }

    /// Two multiplexers wired back to back, as hub and spoke.
    fn pair() -> (MuxHandle, mpsc::Receiver<DuplexStream>) {
        let (a_out, b_in) = mpsc::channel(LINK_QUEUE);
        let (b_out, a_in) = mpsc::channel(LINK_QUEUE);
        let (hub, _) = spawn(a_in, a_out);
        let (_, accepted) = spawn(b_in, b_out);
        (hub, accepted)
    }

    #[tokio::test]
    async fn bytes_flow_both_ways_and_close_reads_as_eof() {
        let (hub, mut accepted) = pair();
        let mut near = hub.open().await.unwrap();
        let mut far = accepted.recv().await.unwrap();

        near.write_all(b"ping").await.unwrap();
        let mut buf = [0u8; 4];
        far.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");

        let big = vec![7u8; 1024 * 1024];
        let expected = big.clone();
        let writer = tokio::spawn(async move {
            far.write_all(&big).await.unwrap();
            far.shutdown().await.unwrap();
        });
        let mut got = Vec::new();
        near.read_to_end(&mut got).await.unwrap();
        writer.await.unwrap();
        assert_eq!(got, expected);
    }

    #[tokio::test]
    async fn streams_are_independent() {
        let (hub, mut accepted) = pair();
        let mut one = hub.open().await.unwrap();
        let mut two = hub.open().await.unwrap();
        let mut far_one = accepted.recv().await.unwrap();
        let mut far_two = accepted.recv().await.unwrap();
        two.write_all(b"2").await.unwrap();
        one.write_all(b"1").await.unwrap();
        let mut b = [0u8; 1];
        far_two.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"2");
        far_one.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"1");
    }

    #[tokio::test]
    async fn a_dropped_link_ends_every_stream() {
        let (a_out, b_in) = mpsc::channel(LINK_QUEUE);
        let (b_out, a_in) = mpsc::channel::<Vec<u8>>(LINK_QUEUE);
        let (hub, _) = spawn(a_in, a_out);
        let (_, mut accepted) = spawn(b_in, b_out.clone());
        let mut near = hub.open().await.unwrap();
        let _far = accepted.recv().await.unwrap();
        // The spoke side goes away: its outgoing senders drop.
        drop(accepted);
        drop(b_out);
        drop(_far);
        let mut buf = Vec::new();
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), near.read_to_end(&mut buf))
            .await
            .expect("EOF, not a hang")
            .unwrap();
        assert_eq!(n, 0);
    }
}

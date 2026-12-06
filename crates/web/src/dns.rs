// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The captive-portal name server of the hotspot.
//!
//! Every question for an IPv4 address (`A`, class `IN`) is answered with the device's own address,
//! so a phone that joined the hotspot sends its connectivity probe to the page, which redirects
//! it (`guard::Site::redirect`) and the phone opens the page by itself. Any other question gets
//! an answer with no records, which makes a client fall back to the `A` question. Nothing is
//! forwarded and nothing is cached.
//!
//! [`answer`] is the whole protocol (RFC 1035) on byte slices. [`serve`] runs it on one thread
//! through the same kind of spawn hook as the HTTP server; [`DnsHandle::stop`] wakes the blocked
//! `recv_from` with a datagram to the socket itself (no timer, no polling) and joins the thread.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::server::Job;

/// The name server's port.
pub const PORT: u16 = 53;
/// The largest question read; a longer datagram is cut (the question is at the start).
pub const MAX_QUERY: usize = 512;
/// The largest answer: header, a 255-byte name, type and class, one `A` record.
pub const MAX_REPLY: usize = 300;
/// How long a phone may keep the answer; short, because the hotspot is gone after the setup.
pub const TTL_SECS: u32 = 30;

/// Pause after a failed `recv_from`, so that the thread does not spin.
const RECV_BACKOFF: Duration = Duration::from_millis(100);

const HEADER: usize = 12;
const QR: u16 = 0x8000;
const OPCODE: u16 = 0x7800;
const AA: u16 = 0x0400;
const RD: u16 = 0x0100;
const RA: u16 = 0x0080;
const FORMERR: u16 = 1;
const NOTIMP: u16 = 4;
const TYPE_A: u16 = 1;
const CLASS_IN: u16 = 1;
/// A name is at most 255 bytes on the wire.
const NAME_MAX: usize = 255;

/// The answer to one datagram, written into `out`: its length, or `None` when nothing is sent
/// (shorter than a header, or itself an answer).
pub fn answer(query: &[u8], addr: Ipv4Addr, out: &mut [u8; MAX_REPLY]) -> Option<usize> {
    if query.len() < HEADER {
        return None;
    }
    let flags = u16::from_be_bytes([query[2], query[3]]);
    if flags & QR != 0 {
        return None;
    }
    out[..2].copy_from_slice(&query[..2]);
    let reply_flags = QR | AA | RA | (flags & RD);
    if flags & OPCODE != 0 {
        return Some(header_only(out, reply_flags | NOTIMP));
    }
    let questions = u16::from_be_bytes([query[4], query[5]]);
    let end = if questions == 1 {
        question_end(query)
    } else {
        None
    };
    let Some(end) = end else {
        return Some(header_only(out, reply_flags | FORMERR));
    };
    let kind = u16::from_be_bytes([query[end - 4], query[end - 3]]);
    let class = u16::from_be_bytes([query[end - 2], query[end - 1]]);
    let asks_address = kind == TYPE_A && class == CLASS_IN;

    out[2..4].copy_from_slice(&reply_flags.to_be_bytes());
    out[4..6].copy_from_slice(&1u16.to_be_bytes());
    out[6..8].copy_from_slice(&u16::from(asks_address).to_be_bytes());
    out[8..HEADER].fill(0);
    out[HEADER..end].copy_from_slice(&query[HEADER..end]);
    if !asks_address {
        return Some(end);
    }
    let record = &mut out[end..end + 16];
    // The name is the question's, by pointer to offset 12.
    record[..2].copy_from_slice(&0xC00Cu16.to_be_bytes());
    record[2..4].copy_from_slice(&TYPE_A.to_be_bytes());
    record[4..6].copy_from_slice(&CLASS_IN.to_be_bytes());
    record[6..10].copy_from_slice(&TTL_SECS.to_be_bytes());
    record[10..12].copy_from_slice(&4u16.to_be_bytes());
    record[12..].copy_from_slice(&addr.octets());
    Some(end + 16)
}

/// The header alone, with the flags and the code given and no question.
fn header_only(out: &mut [u8; MAX_REPLY], flags: u16) -> usize {
    out[2..4].copy_from_slice(&flags.to_be_bytes());
    out[4..HEADER].fill(0);
    HEADER
}

/// Where the question ends (after the name, the type and the class), if it is well formed: labels
/// only (a pointer cannot start a question), the name within bounds and the datagram long enough.
fn question_end(query: &[u8]) -> Option<usize> {
    let mut pos = HEADER;
    loop {
        let label = usize::from(*query.get(pos)?);
        if label & 0xC0 != 0 {
            return None;
        }
        pos += 1 + label;
        if pos - HEADER > NAME_MAX {
            return None;
        }
        if label == 0 {
            break;
        }
    }
    let end = pos + 4;
    (end <= query.len()).then_some(end)
}

/// What the name server did since it started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Datagrams answered.
    pub answered: u32,
    /// Datagrams dropped (too short, or answers themselves).
    pub ignored: u32,
    /// Answers the socket refused to send, and reads that failed.
    pub errors: u32,
}

#[derive(Default)]
struct Counters {
    answered: AtomicU32,
    ignored: AtomicU32,
    errors: AtomicU32,
}

impl Counters {
    fn snapshot(&self) -> Stats {
        Stats {
            answered: self.answered.load(Ordering::Relaxed),
            ignored: self.ignored.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }
}

fn bump(counter: &AtomicU32) {
    counter.fetch_add(1, Ordering::Relaxed);
}

struct Shared {
    stopping: AtomicBool,
    counters: Counters,
}

/// Why [`DnsHandle::stop`] could not end the thread cleanly.
#[derive(Debug)]
pub enum StopError {
    /// The datagram that wakes the thread could not be sent; the thread is left running.
    Wake(io::Error),
    Panicked,
}

impl fmt::Display for StopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopError::Wake(e) => write!(f, "the name server could not be woken: {e}"),
            StopError::Panicked => write!(f, "the name server thread panicked"),
        }
    }
}

impl std::error::Error for StopError {}

/// The running name server. Dropping it stops it too, without reporting errors.
pub struct DnsHandle {
    shared: Arc<Shared>,
    wake_addr: SocketAddr,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for DnsHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DnsHandle")
            .field("wake_addr", &self.wake_addr)
            .finish_non_exhaustive()
    }
}

impl DnsHandle {
    pub fn stats(&self) -> Stats {
        self.shared.counters.snapshot()
    }

    /// Ends the thread and joins it; the socket is closed when this returns `Ok`.
    pub fn stop(mut self) -> Result<Stats, StopError> {
        self.shutdown()?;
        Ok(self.stats())
    }

    fn shutdown(&mut self) -> Result<(), StopError> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        self.shared.stopping.store(true, Ordering::Release);
        if let Err(e) = wake(self.wake_addr) {
            self.thread = Some(thread);
            return Err(StopError::Wake(e));
        }
        thread.join().map_err(|_| StopError::Panicked)
    }
}

impl Drop for DnsHandle {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// An empty datagram from a socket of its own to the name server's.
fn wake(to: SocketAddr) -> io::Result<()> {
    let from = match to {
        SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    };
    UdpSocket::bind(from)?.send_to(&[], to).map(|_| ())
}

/// Where `stop` sends its datagram: the socket's own address, the loopback one if it listens on all.
fn wake_addr(local: SocketAddr) -> SocketAddr {
    let ip = match local.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, local.port())
}

/// Answers every `A` question on `socket` with `addr`, on one thread made by `spawn`.
pub fn serve<S>(socket: UdpSocket, addr: Ipv4Addr, spawn: S) -> io::Result<DnsHandle>
where
    S: FnOnce(Job) -> io::Result<JoinHandle<()>>,
{
    let wake_addr = wake_addr(socket.local_addr()?);
    let shared = Arc::new(Shared {
        stopping: AtomicBool::new(false),
        counters: Counters::default(),
    });
    let thread_shared = Arc::clone(&shared);
    let thread = spawn(Box::new(move || run(&socket, addr, &thread_shared)))?;
    Ok(DnsHandle {
        shared,
        wake_addr,
        thread: Some(thread),
    })
}

fn run(socket: &UdpSocket, addr: Ipv4Addr, shared: &Shared) {
    let counters = &shared.counters;
    let mut query = [0u8; MAX_QUERY];
    let mut reply = [0u8; MAX_REPLY];
    loop {
        let received = socket.recv_from(&mut query);
        if shared.stopping.load(Ordering::Acquire) {
            return;
        }
        let Ok((len, peer)) = received else {
            bump(&counters.errors);
            thread::sleep(RECV_BACKOFF);
            continue;
        };
        match answer(&query[..len], addr, &mut reply) {
            Some(n) => match socket.send_to(&reply[..n], peer) {
                Ok(_) => bump(&counters.answered),
                Err(_) => bump(&counters.errors),
            },
            None => bump(&counters.ignored),
        }
    }
}

#[cfg(test)]
mod tests;

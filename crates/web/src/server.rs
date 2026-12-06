// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The HTTP server skeleton on `std::net`.
//!
//! One acceptor thread hands each connection through a rendezvous channel to one of
//! [`WORKERS`] worker threads. While every worker is busy the acceptor holds the next connection
//! and later ones wait in the listen queue: the number of threads never grows. Threads are
//! created through a spawn hook, so the firmware chooses stack, core, priority and stack memory and
//! the host uses [`std_spawn`].
//!
//! A worker reads only the request line and the headers (at most [`HEAD_MAX`] bytes) and hands
//! them to the handler with the [`Connection`]; the body and the response are the handler's. Every
//! connection is closed after its response (`Connection: close`).
//!
//! [`ServerHandle::stop`] sets a flag, wakes the blocked `accept` with a connection to the server
//! itself (no polling) and joins every thread. A running transfer ends at its next read or write.
//!
//! `serve(listener, handler, spawn) -> ServerHandle` starts it. Tests over real sockets: `tests/server.rs`.

use std::ffi::CStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nota_core::params::{K_WEB_IO_TIMEOUT, K_WEB_WORKERS};

pub use crate::http::Head;
use crate::http::{find, END_OF_HEAD};

/// `K_WEB_WORKERS`: connections served at once.
pub const WORKERS: usize = K_WEB_WORKERS;
/// `K_WEB_HEAD_MAX`: request line and headers; a larger head is answered with 431.
pub const HEAD_MAX: usize = crate::http::HEAD_MAX;
/// `K_WEB_IO_TIMEOUT`: every socket read and write, and the whole head.
pub const IO_TIMEOUT: Duration = Duration::from_millis(K_WEB_IO_TIMEOUT.get());

/// The stack of each server thread on the device (measured on the board: at most 2 144 B used of
/// it; in PSRAM). The import parser needs more than the 6 KiB the page routes get by with: the
/// host's figure for `serde_json` over the data file's deepest record is 11 175 B, so it is 20 KiB
/// until the board run reads `stack_min_free`. The host's spawn hook keeps the default.
pub const STACK_SIZE: usize = 20 * 1024;

/// Pause after a failed `accept` (no sockets left, for example), so that the acceptor does not
/// spin; nothing waits like this while the server is healthy.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// After a rejection: how long and how much the server still reads before it closes.
const LINGER: Duration = Duration::from_secs(1);
const LINGER_BYTES: usize = 16 * 1024;

const WORKER_NAMES: [&CStr; WORKERS] = [c"web-w0", c"web-w1"];

/// A thread body handed to the spawn hook.
pub type Job = Box<dyn FnOnce() + Send + 'static>;

/// Which thread the spawn hook is asked to create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Acceptor,
    /// Worker `0..WORKERS`.
    Worker(usize),
}

impl Role {
    /// The thread name (FreeRTOS task names are at most 15 characters).
    pub fn thread_name(self) -> &'static CStr {
        match self {
            Role::Acceptor => c"web-acc",
            Role::Worker(i) => WORKER_NAMES.get(i).copied().unwrap_or(c"web-w"),
        }
    }
}

/// The spawn hook of the host: a named `std` thread with the default stack.
pub fn std_spawn(role: Role, job: Job) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name(role.thread_name().to_string_lossy().into_owned())
        .spawn(job)
}

/// Settings a test may shorten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub io_timeout: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            io_timeout: IO_TIMEOUT,
        }
    }
}

/// The socket of one request for the handler. Reads return the bytes that arrived with the head
/// first. Once the server stops, every read and write fails with `ConnectionAborted`.
pub struct Connection<'a> {
    stream: &'a TcpStream,
    early: &'a [u8],
    stopping: &'a AtomicBool,
    read: u64,
    /// The longest wait inside one read of the socket, in milliseconds.
    longest_wait_ms: u64,
    /// The reads of the socket and the milliseconds they waited in all.
    reads: u32,
    waited_ms: u64,
    io_timeout: Duration,
    on_slow: Option<Box<dyn FnMut(SlowWait)>>,
}

/// A wait of a read of the socket that took at least [`SLOW_WAIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlowWait {
    /// The bytes the handler had read when the wait began.
    pub at: u64,
    pub ms: u64,
}

/// The waits worth a line in the field log.
pub const SLOW_WAIT: Duration = Duration::from_secs(1);

impl Connection<'_> {
    fn check(&self) -> io::Result<()> {
        if self.stopping.load(Ordering::Acquire) {
            Err(io::Error::from(io::ErrorKind::ConnectionAborted))
        } else {
            Ok(())
        }
    }

    /// The bytes handed to the handler so far (the field log's size of an upload).
    pub fn bytes_read(&self) -> u64 {
        self.read
    }

    /// The longest time one read of the socket waited for the browser, in milliseconds: a slow
    /// link is many short waits, a stalled one a few long ones.
    pub fn longest_wait_ms(&self) -> u64 {
        self.longest_wait_ms
    }

    /// The reads of the socket so far and the milliseconds they waited in all: the rest of an
    /// upload's time is the device's own.
    pub fn reads(&self) -> (u32, u64) {
        (self.reads, self.waited_ms)
    }

    /// Calls `slow` after every wait of at least [`SLOW_WAIT`] (the field log's tap).
    pub fn on_slow_wait(&mut self, slow: impl FnMut(SlowWait) + 'static) {
        self.on_slow = Some(Box::new(slow));
    }

    /// The address of the browser.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.stream.peer_addr()
    }

    /// The address the browser reached (the interface it came in on, and the port).
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.stream.local_addr()
    }
}

impl Read for Connection<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.early.is_empty() {
            let n = self.early.len().min(buf.len());
            let (now, later) = self.early.split_at(n);
            buf[..n].copy_from_slice(now);
            self.early = later;
            self.read += n as u64;
            return Ok(n);
        }
        self.check()?;
        let mut stream = self.stream;
        let began = Instant::now();
        let n = stream.read(buf);
        let waited = began.elapsed();
        let ms = u64::try_from(waited.as_millis()).unwrap_or(u64::MAX);
        self.longest_wait_ms = self.longest_wait_ms.max(ms);
        self.reads = self.reads.saturating_add(1);
        self.waited_ms = self.waited_ms.saturating_add(ms);
        if waited >= SLOW_WAIT {
            let slow = SlowWait { at: self.read, ms };
            if let Some(on_slow) = self.on_slow.as_mut() {
                on_slow(slow);
            }
        }
        let n = n?;
        self.read += n as u64;
        Ok(n)
    }
}

impl crate::http::Waits for Connection<'_> {
    fn io_timeout(&self) -> Duration {
        self.io_timeout
    }

    fn wait_at_most(&mut self, wait: Duration) -> io::Result<()> {
        self.stream.set_read_timeout(Some(wait))
    }
}

impl Write for Connection<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        let mut stream = self.stream;
        stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut stream = self.stream;
        stream.flush()
    }
}

/// Counters since the server started.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub accepted: u32,
    /// The handler returned `Ok`.
    pub served: u32,
    /// The handler returned an error (the browser went away, a timeout, the server stopped).
    pub failed: u32,
    /// Answered 400 or 431 by the server.
    pub rejected: u32,
    /// Closed before a complete head arrived (timeout, or the browser closed).
    pub incomplete: u32,
    pub accept_errors: u32,
}

#[derive(Default)]
struct Counters {
    accepted: AtomicU32,
    served: AtomicU32,
    failed: AtomicU32,
    rejected: AtomicU32,
    incomplete: AtomicU32,
    accept_errors: AtomicU32,
}

impl Counters {
    fn snapshot(&self) -> Stats {
        let get = |c: &AtomicU32| c.load(Ordering::Relaxed);
        Stats {
            accepted: get(&self.accepted),
            served: get(&self.served),
            failed: get(&self.failed),
            rejected: get(&self.rejected),
            incomplete: get(&self.incomplete),
            accept_errors: get(&self.accept_errors),
        }
    }
}

fn bump(counter: &AtomicU32) {
    counter.fetch_add(1, Ordering::Relaxed);
}

struct Shared {
    stopping: AtomicBool,
    counters: Counters,
    options: Options,
}

/// Why [`ServerHandle::stop`] did not end cleanly.
#[derive(Debug)]
pub enum StopError {
    /// The connection that wakes the acceptor failed; the threads are still running.
    Wake(io::Error),
    /// This many threads ended with a panic (all were joined).
    Panicked(usize),
}

impl fmt::Display for StopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StopError::Wake(e) => write!(f, "the acceptor could not be woken: {e}"),
            StopError::Panicked(n) => write!(f, "{n} server thread(s) panicked"),
        }
    }
}

impl std::error::Error for StopError {}

/// The running server. Dropping it stops it too, without reporting errors.
pub struct ServerHandle {
    shared: Arc<Shared>,
    wake_addr: SocketAddr,
    local_addr: SocketAddr,
    threads: Vec<JoinHandle<()>>,
}

impl fmt::Debug for ServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerHandle")
            .field("local_addr", &self.local_addr)
            .field("threads", &self.threads.len())
            .finish_non_exhaustive()
    }
}

impl ServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn stats(&self) -> Stats {
        self.shared.counters.snapshot()
    }

    /// Stops accepting, ends running transfers at their next read or write and joins every
    /// thread; the listening socket is closed when this returns `Ok`. Takes at most about one
    /// `io_timeout` (a worker waiting for a silent browser).
    pub fn stop(mut self) -> Result<Stats, StopError> {
        self.shutdown()?;
        Ok(self.stats())
    }

    fn shutdown(&mut self) -> Result<(), StopError> {
        if self.threads.is_empty() {
            return Ok(());
        }
        self.shared.stopping.store(true, Ordering::Release);
        let wake = TcpStream::connect_timeout(&self.wake_addr, self.shared.options.io_timeout)
            .map_err(StopError::Wake)?;
        let panicked = self
            .threads
            .drain(..)
            .map(JoinHandle::join)
            .filter(Result::is_err)
            .count();
        drop(wake);
        if panicked == 0 {
            Ok(())
        } else {
            Err(StopError::Panicked(panicked))
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        // `stop` is the way to see the outcome; a dropped handle still releases its threads.
        let _ = self.shutdown();
    }
}

/// [`serve_with`] with the default [`Options`].
pub fn serve<H, S>(listener: TcpListener, handler: H, spawn: S) -> io::Result<ServerHandle>
where
    H: Fn(&Head<'_>, &mut Connection<'_>) -> io::Result<()> + Send + Sync + 'static,
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    serve_with(listener, Options::default(), handler, spawn)
}

/// Starts the workers, then the acceptor, all through `spawn`. If a thread cannot be created,
/// the ones already running are stopped and joined before the error is returned.
pub fn serve_with<H, S>(
    listener: TcpListener,
    options: Options,
    handler: H,
    mut spawn: S,
) -> io::Result<ServerHandle>
where
    H: Fn(&Head<'_>, &mut Connection<'_>) -> io::Result<()> + Send + Sync + 'static,
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    let local_addr = listener.local_addr()?;
    let shared = Arc::new(Shared {
        stopping: AtomicBool::new(false),
        counters: Counters::default(),
        options,
    });
    let handler = Arc::new(handler);
    let (rendezvous, queue) = mpsc::sync_channel::<TcpStream>(0);
    let queue = Arc::new(Mutex::new(queue));
    let mut threads = Vec::with_capacity(WORKERS + 1);
    for i in 0..WORKERS {
        let shared = Arc::clone(&shared);
        let queue = Arc::clone(&queue);
        let handler = Arc::clone(&handler);
        match spawn(
            Role::Worker(i),
            Box::new(move || work(&shared, &queue, &*handler)),
        ) {
            Ok(thread) => threads.push(thread),
            Err(e) => {
                drop(rendezvous);
                join_all(threads);
                return Err(e);
            }
        }
    }
    let acceptor_shared = Arc::clone(&shared);
    match spawn(
        Role::Acceptor,
        Box::new(move || accept(&listener, &rendezvous, &acceptor_shared)),
    ) {
        Ok(thread) => threads.push(thread),
        Err(e) => {
            // The job, and with it the sender, is gone: the workers see a closed channel.
            join_all(threads);
            return Err(e);
        }
    }
    Ok(ServerHandle {
        shared,
        wake_addr: wake_addr(local_addr),
        local_addr,
        threads,
    })
}

fn join_all(threads: Vec<JoinHandle<()>>) {
    for thread in threads {
        // Only reached on a failed start; the start error is the one reported.
        let _ = thread.join();
    }
}

/// Where `stop` connects to: the listening address, the loopback one if it listens on all.
fn wake_addr(local: SocketAddr) -> SocketAddr {
    let ip = match local.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, local.port())
}

fn accept(listener: &TcpListener, rendezvous: &SyncSender<TcpStream>, shared: &Shared) {
    loop {
        let accepted = listener.accept();
        if shared.stopping.load(Ordering::Acquire) {
            return;
        }
        match accepted {
            Ok((stream, _)) => {
                bump(&shared.counters.accepted);
                if rendezvous.send(stream).is_err() {
                    return;
                }
            }
            Err(_) => {
                bump(&shared.counters.accept_errors);
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
}

fn work<H>(shared: &Shared, queue: &Mutex<Receiver<TcpStream>>, handler: &H)
where
    H: Fn(&Head<'_>, &mut Connection<'_>) -> io::Result<()>,
{
    let mut buf = vec![0u8; HEAD_MAX];
    while let Some(stream) = next(queue) {
        if shared.stopping.load(Ordering::Acquire) {
            continue;
        }
        serve_one(shared, &stream, &mut buf, handler);
        // The response is complete; the browser sees the end of the stream.
        let _ = stream.shutdown(Shutdown::Write);
    }
}

/// The next connection; `None` once the acceptor is gone.
fn next(queue: &Mutex<Receiver<TcpStream>>) -> Option<TcpStream> {
    queue.lock().ok()?.recv().ok()
}

fn serve_one<H>(shared: &Shared, stream: &TcpStream, buf: &mut [u8], handler: &H)
where
    H: Fn(&Head<'_>, &mut Connection<'_>) -> io::Result<()>,
{
    let counters = &shared.counters;
    let timeout = shared.options.io_timeout;
    if stream.set_write_timeout(Some(timeout)).is_err() || stream.set_nodelay(true).is_err() {
        bump(&counters.failed);
        return;
    }
    let (head_len, filled) = match read_head(stream, buf, timeout) {
        Ok(lengths) => lengths,
        Err(HeadError::TooLarge) => {
            reject(stream, "431 Request Header Fields Too Large", counters);
            return;
        }
        Err(HeadError::Incomplete) => {
            bump(&counters.incomplete);
            return;
        }
    };
    let head = std::str::from_utf8(&buf[..head_len])
        .ok()
        .and_then(Head::parse);
    let Some(head) = head else {
        reject(stream, "400 Bad Request", counters);
        return;
    };
    if stream.set_read_timeout(Some(timeout)).is_err() {
        bump(&counters.failed);
        return;
    }
    let mut connection = Connection {
        stream,
        early: &buf[head_len + END_OF_HEAD.len()..filled],
        stopping: &shared.stopping,
        read: 0,
        longest_wait_ms: 0,
        reads: 0,
        waited_ms: 0,
        io_timeout: timeout,
        on_slow: None,
    };
    let outcome = handler(&head, &mut connection).and_then(|()| connection.flush());
    bump(if outcome.is_ok() {
        &counters.served
    } else {
        &counters.failed
    });
}

enum HeadError {
    TooLarge,
    /// Timed out, closed by the browser or a socket error.
    Incomplete,
}

/// Reads until the empty line that ends the head; returns the head's length (without the
/// empty line) and the bytes read so far. The whole head must arrive within `timeout`.
fn read_head(
    stream: &TcpStream,
    buf: &mut [u8],
    timeout: Duration,
) -> Result<(usize, usize), HeadError> {
    let deadline = Instant::now() + timeout;
    let mut filled = 0;
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(HeadError::Incomplete)?;
        stream
            .set_read_timeout(Some(left))
            .map_err(|_| HeadError::Incomplete)?;
        let mut reader = stream;
        let n = match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(HeadError::Incomplete),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(HeadError::Incomplete),
        };
        let from = filled.saturating_sub(END_OF_HEAD.len() - 1);
        filled += n;
        if let Some(at) = find(&buf[from..filled], END_OF_HEAD) {
            return Ok((from + at, filled));
        }
        if filled == buf.len() {
            return Err(HeadError::TooLarge);
        }
    }
}

/// Answers without a handler, then reads what the browser still sends: closing a socket with
/// unread data resets the connection, and the browser could lose the answer.
fn reject(stream: &TcpStream, status: &str, counters: &Counters) {
    bump(&counters.rejected);
    let mut socket = stream;
    // The browser may already be gone; there is nothing else to tell it.
    let _ = write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.shutdown(Shutdown::Write);
    if stream.set_read_timeout(Some(LINGER)).is_err() {
        return;
    }
    let mut scrap = [0u8; 256];
    let mut left = LINGER_BYTES;
    while left > 0 {
        match socket.read(&mut scrap) {
            Ok(0) | Err(_) => return,
            Ok(n) => left = left.saturating_sub(n),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_names_fit_freertos() {
        let roles = [Role::Acceptor, Role::Worker(0), Role::Worker(1)];
        for role in roles {
            assert!(role.thread_name().to_bytes().len() < 16, "{role:?}");
        }
        assert_eq!(Role::Worker(1).thread_name(), c"web-w1");
    }

    #[test]
    fn wakes_the_loopback_address_when_listening_on_all() {
        let all: SocketAddr = "0.0.0.0:80".parse().expect("address");
        let one: SocketAddr = "192.168.4.1:80".parse().expect("address");
        assert_eq!(wake_addr(all), "127.0.0.1:80".parse().expect("address"));
        assert_eq!(wake_addr(one), one);
    }
}

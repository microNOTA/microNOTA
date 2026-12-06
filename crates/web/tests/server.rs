// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The server skeleton over real sockets on the loopback interface.
#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nota_web::server::{self, Connection, Head, Job, Options, Role, ServerHandle, HEAD_MAX};

const WAIT: Duration = Duration::from_secs(5);

fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").expect("bind")
}

/// A spawn hook that counts the threads that are still running.
fn counting(live: &Arc<AtomicUsize>) -> impl FnMut(Role, Job) -> io::Result<JoinHandle<()>> {
    let live = Arc::clone(live);
    move |role, job| {
        live.fetch_add(1, Ordering::SeqCst);
        let live = Arc::clone(&live);
        server::std_spawn(
            role,
            Box::new(move || {
                job();
                live.fetch_sub(1, Ordering::SeqCst);
            }),
        )
    }
}

fn start<H>(options: Options, handler: H) -> (ServerHandle, Arc<AtomicUsize>)
where
    H: Fn(&Head<'_>, &mut Connection<'_>) -> io::Result<()> + Send + Sync + 'static,
{
    let live = Arc::new(AtomicUsize::new(0));
    let handle =
        server::serve_with(listener(), options, handler, counting(&live)).expect("server started");
    (handle, live)
}

fn ok(_: &Head<'_>, connection: &mut Connection<'_>) -> io::Result<()> {
    connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
}

fn send(addr: SocketAddr, request: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(WAIT)).expect("timeout");
    stream.write_all(request).expect("request sent");
    stream
}

fn answer(mut stream: TcpStream) -> String {
    let mut text = String::new();
    stream.read_to_string(&mut text).expect("answer read");
    text
}

fn get(addr: SocketAddr, request: &[u8]) -> String {
    answer(send(addr, request))
}

const GET: &[u8] = b"GET / HTTP/1.1\r\nHost: nota.local\r\n\r\n";

#[test]
fn serves_p_web_clients_at_once_and_one_more_waits() {
    let (entered_tx, entered) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let (handle, live) = start(Options::default(), move |head, connection| {
        entered_tx
            .send(head.target().to_string())
            .expect("test alive");
        released.lock().expect("lock").recv().expect("released");
        ok(head, connection)
    });
    let addr = handle.local_addr();
    let clients: Vec<TcpStream> = (0..=server::WORKERS).map(|_| send(addr, GET)).collect();

    for _ in 0..server::WORKERS {
        entered.recv_timeout(WAIT).expect("served at once");
    }
    assert_eq!(
        entered.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "one connection more than the workers must wait"
    );
    release.send(()).expect("release one");
    entered
        .recv_timeout(WAIT)
        .expect("it is served once a worker is free");
    for _ in 0..server::WORKERS {
        release.send(()).expect("release the rest");
    }
    for client in clients {
        assert!(answer(client).ends_with("\r\n\r\nok"));
    }
    assert_eq!(live.load(Ordering::SeqCst), server::WORKERS + 1);
    let stats = handle.stop().expect("stopped");
    let all = server::WORKERS as u32 + 1;
    assert_eq!((stats.accepted, stats.served), (all, all));
    assert_eq!(live.load(Ordering::SeqCst), 0);
}

#[test]
fn a_stalled_client_times_out_and_frees_its_worker() {
    let timeout = Duration::from_millis(300);
    let (handle, _live) = start(
        Options {
            io_timeout: timeout,
        },
        ok,
    );
    let addr = handle.local_addr();
    let stalled: Vec<TcpStream> = (0..3).map(|_| send(addr, b"")).collect();
    // Starts a head but sends the rest too slowly: the head has one deadline as a whole.
    let mut slow = send(addr, b"GET / HTTP/1.1\r\n");

    let asked = Instant::now();
    let fourth = thread::spawn(move || get(addr, GET));
    for _ in 0..5 {
        thread::sleep(Duration::from_millis(100));
        // The worker may have closed it already; only its timing matters here.
        let _ = slow.write_all(b"X");
    }
    let text = fourth.join().expect("client thread");
    assert!(text.ends_with("ok"), "{text:?}");
    assert!(
        asked.elapsed() >= timeout / 2,
        "served before a worker was free"
    );
    for client in stalled {
        assert_eq!(
            answer(client),
            "",
            "a stalled client is closed without an answer"
        );
    }
    // A byte that arrived after the close may reset the connection: an error is fine too.
    let mut rest = String::new();
    let _ = slow.read_to_string(&mut rest);
    assert_eq!(rest, "");
    let stats = handle.stop().expect("stopped");
    assert_eq!(stats.incomplete, 4);
    assert_eq!(stats.served, 1);
}

#[test]
fn stop_leaves_no_thread_and_no_listening_socket() {
    let (handle, live) = start(Options::default(), ok);
    let addr = handle.local_addr();
    assert!(get(addr, GET).starts_with("HTTP/1.1 200 OK"));
    let stats = handle.stop().expect("stopped");
    assert_eq!(stats.served, 1);
    assert_eq!(live.load(Ordering::SeqCst), 0);
    assert!(TcpStream::connect(addr).is_err(), "still listening");
}

#[test]
fn stop_ends_a_running_transfer() {
    let (handle, live) = start(Options::default(), |_, connection| {
        connection.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")?;
        loop {
            connection.write_all(&[b'x'; 1024])?;
        }
    });
    let mut client = send(handle.local_addr(), GET);
    let mut first = [0u8; 4096];
    client.read_exact(&mut first).expect("transfer running");
    let reader = thread::spawn(move || io::copy(&mut client, &mut io::sink()));

    let stopping = Instant::now();
    let stats = handle.stop().expect("stopped");
    assert!(stopping.elapsed() < WAIT);
    assert_eq!(stats.failed, 1);
    assert_eq!(live.load(Ordering::SeqCst), 0);
    reader.join().expect("reader").expect("the stream ends");
}

#[test]
fn the_handler_reads_the_body_after_the_head() {
    let (handle, _live) = start(Options::default(), |head, connection| {
        let len: usize = head
            .header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        connection.read_exact(&mut body)?;
        write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n"
        )?;
        connection.write_all(&body)
    });
    let addr = handle.local_addr();
    // Body in the same write as the head.
    let together = get(
        addr,
        b"POST /form HTTP/1.1\r\nContent-Length: 10\r\n\r\nnote=hello",
    );
    assert!(together.ends_with("\r\n\r\nnote=hello"), "{together:?}");
    // Body later, in two parts.
    let mut later = send(addr, b"POST /form HTTP/1.1\r\nContent-Length: 6\r\n\r\nab");
    thread::sleep(Duration::from_millis(50));
    later.write_all(b"cdef").expect("rest of the body");
    assert!(answer(later).ends_with("\r\n\r\nabcdef"));
    handle.stop().expect("stopped");
}

#[test]
fn bad_and_oversize_heads_are_rejected_by_the_server() {
    let (handle, _live) = start(Options::default(), ok);
    let addr = handle.local_addr();
    assert!(get(addr, b"HELLO\r\n\r\n").starts_with("HTTP/1.1 400 "));
    let mut huge = b"GET / HTTP/1.1\r\nX: ".to_vec();
    huge.resize(HEAD_MAX + 100, b'a');
    let mut client = TcpStream::connect(addr).expect("connect");
    client.set_read_timeout(Some(WAIT)).expect("timeout");
    // The server may close before everything is sent; the answer is what counts.
    let _ = client.write_all(&huge);
    let _ = client.shutdown(Shutdown::Write);
    let mut text = String::new();
    let _ = client.read_to_string(&mut text);
    assert!(text.starts_with("HTTP/1.1 431 "), "{text:?}");
    let stats = handle.stop().expect("stopped");
    assert_eq!((stats.rejected, stats.served), (2, 0));
}

#[test]
fn a_thread_that_cannot_be_created_stops_the_others() {
    let live = Arc::new(AtomicUsize::new(0));
    let mut spawn = counting(&live);
    let refused = server::serve(listener(), ok, move |role, job| {
        if role == Role::Acceptor {
            Err(io::Error::other("no memory"))
        } else {
            spawn(role, job)
        }
    });
    assert!(refused.is_err());
    assert_eq!(live.load(Ordering::SeqCst), 0);
}

/// A chunked answer of `pieces` pieces of 1000 bytes (the byte is the piece's number); the
/// producer fails instead of giving piece `fail_at`. `dropped` counts the producers that are gone.
struct Pieces {
    next: u32,
    pieces: u32,
    fail_at: Option<u32>,
    dropped: Arc<AtomicUsize>,
}

impl nota_web::Producer for Pieces {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.fail_at == Some(self.next) {
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        if self.next == self.pieces {
            return Ok(0);
        }
        let n = buf.len().min(1000);
        buf[..n].fill(self.next as u8);
        self.next += 1;
        Ok(n)
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

fn chunked_server(
    pieces: u32,
    fail_at: Option<u32>,
) -> (ServerHandle, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let dropped = Arc::new(AtomicUsize::new(0));
    let made = Arc::clone(&dropped);
    let (handle, live) = start(Options::default(), move |_, connection| {
        let producer = Pieces {
            next: 0,
            pieces,
            fail_at,
            dropped: Arc::clone(&made),
        };
        let mut chunk = [0u8; 1100];
        nota_web::Response::new(nota_web::StatusCode::OK)
            .body(nota_web::Body::Chunked(Box::new(producer)))
            .write_to(connection, &mut chunk, false)
    });
    (handle, live, dropped)
}

fn read_all(mut stream: TcpStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).expect("answer read");
    bytes
}

fn body_of(bytes: &[u8]) -> &[u8] {
    let at = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("head");
    &bytes[at + 4..]
}

/// The data of a chunked body; `None` unless it ends with the final chunk.
fn dechunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    loop {
        let at = body.windows(2).position(|w| w == b"\r\n")?;
        let size = usize::from_str_radix(std::str::from_utf8(&body[..at]).ok()?, 16).ok()?;
        body = &body[at + 2..];
        if size == 0 {
            return (body == b"\r\n").then_some(data);
        }
        if body.len() < size + 2 || &body[size..size + 2] != b"\r\n" {
            return None;
        }
        data.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

#[test]
fn a_chunked_answer_arrives_whole_and_the_connection_closes() {
    let (handle, live, dropped) = chunked_server(5, None);
    let bytes = read_all(send(handle.local_addr(), GET));
    let head = String::from_utf8_lossy(&bytes[..bytes.len() - body_of(&bytes).len()]).to_string();
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("Transfer-Encoding: chunked\r\n"), "{head}");
    assert!(head.contains("Connection: close\r\n"), "{head}");
    let data = dechunk(body_of(&bytes)).expect("the final chunk arrived");
    let expected: Vec<u8> = (0..5u8).flat_map(|n| vec![n; 1000]).collect();
    assert_eq!(data, expected);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    let stats = handle.stop().expect("stopped");
    assert_eq!((stats.served, stats.failed), (1, 0));
    assert_eq!(live.load(Ordering::SeqCst), 0);
}

#[test]
fn an_empty_chunked_answer_is_the_final_chunk_alone() {
    let (handle, _, _) = chunked_server(0, None);
    let bytes = read_all(send(handle.local_addr(), GET));
    assert_eq!(body_of(&bytes), b"0\r\n\r\n");
    handle.stop().expect("stopped");
}

#[test]
fn a_failing_producer_cuts_the_download_without_the_final_chunk() {
    let (handle, live, dropped) = chunked_server(5, Some(3));
    let bytes = read_all(send(handle.local_addr(), GET));
    let body = body_of(&bytes);
    assert!(!body.is_empty(), "three pieces went out first");
    assert_eq!(dechunk(body), None, "the browser sees a cut download");
    assert!(!body.ends_with(b"0\r\n\r\n"));
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    let stats = handle.stop().expect("stopped");
    assert_eq!((stats.served, stats.failed), (0, 1));
    assert_eq!(live.load(Ordering::SeqCst), 0);
}

#[test]
fn a_client_that_closes_early_frees_the_worker_and_the_producer() {
    // 20 MB are far more than the socket buffers hold, so the worker is writing when the client leaves.
    let (handle, _, dropped) = chunked_server(20_000, None);
    let mut client = send(handle.local_addr(), GET);
    let mut first = [0u8; 1024];
    client.read_exact(&mut first).expect("answer running");
    drop(client);
    let until = Instant::now() + WAIT;
    while dropped.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "the producer is never dropped");
        thread::sleep(Duration::from_millis(10));
    }
    let stats = handle.stop().expect("stopped");
    assert_eq!(stats.failed, 1);
}

/// The field log's taps. A read that waited a second or more is reported with the
/// bytes read before it, and the reads and their waits add up.
#[test]
fn slow_waits_are_reported_with_their_place_in_the_body() {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let (handle, _) = start(Options::default(), move |head, connection| {
        let tx = tx.lock().expect("sender").clone();
        connection.on_slow_wait(move |slow| {
            tx.send(slow).expect("reported");
        });
        let mut body = [0u8; 8];
        connection.read_exact(&mut body)?;
        let (reads, waited_ms) = connection.reads();
        assert_eq!(reads, 1, "the first 4 bytes came with the head");
        assert!(waited_ms >= 1_000, "{waited_ms}");
        ok(head, connection)
    });
    let mut stream = send(
        handle.local_addr(),
        b"POST / HTTP/1.1\r\nHost: nota.local\r\n\r\n1234",
    );
    thread::sleep(Duration::from_millis(1_200));
    stream.write_all(b"5678").expect("the rest");
    assert!(answer(stream).starts_with("HTTP/1.1 200"));
    let slow = rx.recv_timeout(WAIT).expect("a slow wait");
    assert_eq!(slow.at, 4);
    assert!(slow.ms >= 1_000, "{}", slow.ms);
    assert!(rx.try_recv().is_err(), "one wait only");
}

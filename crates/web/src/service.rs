// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page as the server runs it: what a worker does with each connection.
//!
//! Every request counts as activity; then the body is read with the parser (400,
//! 413, 415 come from there; the server itself answers 400 and 431 for the head), the `Host` is
//! checked against the address the browser reached and the device's names (anything else is sent
//! to the address), the gate decides who may go on (password, login, API token: `gate`), and the
//! routes answer. A recording or a chunked answer is sent through a
//! `K_WEB_CHUNK` buffer the worker asks for per transfer (the device's comes from internal RAM):
//! without one the answer is 503 and nothing else is affected. While one is sent it
//! counts as a visitor. An error ends only its own connection.

use std::io;
use std::net::{SocketAddr, TcpListener};
use std::ops::DerefMut;
use std::sync::Arc;
use std::thread::JoinHandle;

use nota_core::params::K_WEB_CHUNK;
use nota_core::time::Millis;

use crate::activity::Activity;
use crate::backend::WebBackend;
use crate::gate::Gate;
use crate::guard::Site;
use crate::http::{is_upload, Request, Response};
use crate::routes::{import, rejected, respond, unavailable};
use crate::server::{serve_with, Connection, Head, Job, Options, Role, ServerHandle};

/// The buffer a recording is sent through.
pub trait Chunk: DerefMut<Target = [u8]> + Send {}

impl<T: DerefMut<Target = [u8]> + Send> Chunk for T {}

/// Gives out a [`Chunk`] for one transfer; `None` when there is no memory for it.
pub type Chunks = Arc<dyn Fn() -> Option<Box<dyn Chunk>> + Send + Sync>;

/// The page over one device.
#[derive(Clone)]
pub struct Service {
    backend: Arc<dyn WebBackend>,
    activity: Arc<Activity>,
    names: Vec<String>,
    chunks: Chunks,
    gate: Arc<Gate>,
}

impl Service {
    /// Chunks from the heap until [`Service::with_chunks`] says otherwise.
    pub fn new(backend: Arc<dyn WebBackend>, activity: Arc<Activity>) -> Service {
        Service {
            backend,
            activity,
            names: Vec::new(),
            chunks: Arc::new(|| Some(Box::new(vec![0u8; K_WEB_CHUNK.get() as usize]))),
            gate: Arc::new(Gate::new()),
        }
    }

    /// Another host name that leads to the page (the dev server's `localhost`). The device's
    /// name on the home network (`Status::host`) is always accepted.
    pub fn with_name(mut self, name: &str) -> Service {
        self.names.push(name.to_string());
        self
    }

    pub fn with_chunks(
        mut self,
        chunks: impl Fn() -> Option<Box<dyn Chunk>> + Send + Sync + 'static,
    ) -> Service {
        self.chunks = Arc::new(chunks);
        self
    }

    /// The gate's clock (monotonic milliseconds) instead of the process's; a test moves it.
    pub fn with_clock(mut self, clock: impl Fn() -> Millis + Send + Sync + 'static) -> Service {
        self.gate = Arc::new(Gate::with_clock(clock));
        self
    }

    /// The first run's password step is not asked (the dev server's and the desk's fake device);
    /// only with the `fake` feature.
    #[cfg(any(test, feature = "fake"))]
    pub fn with_open_gate(mut self) -> Service {
        self.gate = Arc::new(Gate::new().open());
        self
    }

    pub fn activity(&self) -> &Arc<Activity> {
        &self.activity
    }

    /// One request on one connection (the server's handler).
    pub fn handle(&self, head: &Head<'_>, connection: &mut Connection<'_>) -> io::Result<()> {
        self.activity.request();
        let head_only = head.method() == "HEAD";
        let read = if is_upload(head) {
            Request::read_upload(*head, connection).map(|(request, upload)| (request, Some(upload)))
        } else {
            Request::read(*head, connection).map(|request| (request, None))
        };
        let (request, mut upload) = match read {
            Ok(read) => read,
            Err(reject) => return rejected(reject).write_to(connection, &mut [], head_only),
        };
        let site = self.site(connection.local_addr()?);
        let answer = if !site.is_host(request.header("host")) {
            site.redirect()
        } else if let Some(answer) = self.gate.check(&request, &*self.backend) {
            answer
        } else if let Some(upload) = upload.as_mut() {
            import(&request, &mut upload.reader(connection), &*self.backend)
        } else {
            respond(&request, &*self.backend)
        };
        // A browser reads the answer to an upload once it has sent all of it, whoever answers:
        // what the route did not read (a refusal, a fault half way) is read and dropped. A body
        // that ends early is still answered (the browser may have only closed its sending side).
        let drained = upload.as_mut().map_or(Ok(()), |u| u.drain(connection));
        let sent = self.send(answer, head_only, connection);
        drained.and(sent)
    }

    /// Writes `response`; a body that needs the transfer buffer takes one for as long as it is
    /// sent and counts as a visitor meanwhile.
    fn send<W: io::Write>(
        &self,
        response: Response,
        head_only: bool,
        out: &mut W,
    ) -> io::Result<()> {
        if head_only || !response.body_ref().needs_buffer() {
            return response.write_to(out, &mut [], head_only);
        }
        let Some(mut chunk) = (self.chunks)() else {
            // The body's reader or producer closes with the response.
            drop(response);
            return unavailable().write_to(out, &mut [], false);
        };
        let _transfer = self.activity.transfer();
        response.write_to(out, &mut chunk, false)
    }

    /// The address the browser reached and every name of the device.
    fn site(&self, local: SocketAddr) -> Site {
        let mut site = Site::new(local.ip(), local.port());
        if let Some(host) = self.backend.host() {
            site = site.with_name(&format!("{host}.local"));
        }
        self.names
            .iter()
            .fold(site, |site, name| site.with_name(name))
    }
}

/// Starts the server for `service`; the spawn hook sets the threads' stack,
/// core and priority.
pub fn start<S>(listener: TcpListener, service: Service, spawn: S) -> io::Result<ServerHandle>
where
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    start_with(listener, Options::default(), service, spawn)
}

pub fn start_with<S>(
    listener: TcpListener,
    options: Options,
    service: Service,
    spawn: S,
) -> io::Result<ServerHandle>
where
    S: FnMut(Role, Job) -> io::Result<JoinHandle<()>>,
{
    serve_with(
        listener,
        options,
        move |head, connection| service.handle(head, connection),
        spawn,
    )
}

#[cfg(test)]
pub(crate) mod tests;

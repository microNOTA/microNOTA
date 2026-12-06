// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `net` thread: the radio, the name announcement and the clock
//! sync, for the boot sync, for web mode and for transcription sessions.
//!
//! The thread also owns the web server: it starts when the hotspot or the home network
//! is up, before the application hears of it, and it stops before the name and the radio do. On
//! the hotspot a name server (the captive portal) runs next to it and ends with the
//! hotspot, also when only the hotspot closes after a setup join. The
//! thread exists only while the radio runs. [`Net::send`] starts it for the first command and
//! it ends after the command that left the radio down (a stop, a finished boot sync, a hotspot
//! that could not start); the radio then goes back into the shared slot. A command is sent, and
//! the thread decides to end, under the slot's lock, so a command is never lost between the two.
//! It waits on one channel for commands and for the radio's own link events
//! ([`Radio::set_notifier`]): no timer, no polling. Every answer is an
//! `Event::Net`. Nothing here logs the network name, the password or the hotspot password.

use std::net::Ipv4Addr;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nota_core::params::{P_JOIN_TIMEOUT, P_TIMESYNC_TIMEOUT};
use nota_core::settings::{NetworkInput, Networks};
use nota_core::web::{JoinError, NetCmd, NetEvent};
use nota_core::{Clock, Event, Millis, TimeSyncError, UnixSecs};
use nota_platform::clock::UptimeClock;
use nota_platform::i2c::Bus;
use nota_platform::mdns::Mdns;
use nota_platform::rtc::PlatformRtc;
use nota_platform::sysinfo;
use nota_platform::timesync::{self, TEARDOWN_RESERVE};
use nota_platform::wifi::{self, JoinReport, Radio};

use crate::runtime::spawn_thread;
use crate::web::{self, Dns, Server, Web};

const THREAD_NAME: &std::ffi::CStr = c"net";
const THREAD_PRIORITY: u8 = 7;
/// An early sync thread came within 2.4 KB of 8 KiB, and a stand-in for `net` within 828 B of
/// 10 KiB. `net` logs its margin when it ends.
const THREAD_STACK: usize = 10 * 1024;

/// What the thread is told.
pub enum Msg {
    Cmd(NetCmd),
    /// The boot sync (`NetCmd::SyncClock` with the saved networks, which the application's thread
    /// reads from the settings).
    Sync(Networks),
    /// The Improv reader's join: the answer is the station's address, or
    /// why it failed; the application hears nothing of it but the clock being set.
    Provision {
        network: NetworkInput,
        reply: Sender<Result<Ipv4Addr, JoinError>>,
    },
    /// The radio reported a link change.
    Link,
}

/// How long the Improv reader waits beyond the join and the clock query for the thread's answer.
const PROVISION_SLACK: Duration = Duration::from_secs(10);

enum Slot {
    /// No thread; the radio waits here.
    Idle(Box<Radio>),
    Running(Sender<Msg>),
    /// The radio went into a thread that could not be started.
    Lost,
}

/// The application thread's handle: starts the thread on demand and hands it commands.
#[derive(Clone)]
pub struct Net {
    slot: Arc<Mutex<Slot>>,
    events: SyncSender<Event>,
    bus: Arc<Bus>,
    servers: Vec<String>,
    web: Web,
}

impl Net {
    pub fn new(
        radio: Radio,
        events: SyncSender<Event>,
        bus: Arc<Bus>,
        servers: Vec<String>,
        web: Web,
    ) -> Net {
        Net {
            slot: Arc::new(Mutex::new(Slot::Idle(Box::new(radio)))),
            events,
            bus,
            servers,
            web,
        }
    }

    /// The Improv join: joins `network` beside a running hotspot, or with a radio of
    /// its own that goes down again when it is done, sets the clock, and gives the station's
    /// address. A radio that serves a session or the page is not shared: that is `Failed`. Blocks
    /// the caller for the join and the clock query, never longer than the thread's own limits.
    pub fn provision(&self, network: NetworkInput) -> Result<Ipv4Addr, JoinError> {
        let (reply, answer) = mpsc::channel();
        self.send(Msg::Provision { network, reply });
        let wait = Duration::from_millis(P_JOIN_TIMEOUT.get() + P_TIMESYNC_TIMEOUT.get())
            + PROVISION_SLACK;
        answer.recv_timeout(wait).unwrap_or(Err(JoinError::Timeout))
    }

    pub fn send(&self, msg: Msg) {
        let mut slot = lock(&self.slot);
        match &*slot {
            Slot::Running(tx) => {
                if let Err(mpsc::SendError(msg)) = tx.send(msg) {
                    log::error!("net: thread gone, command not delivered");
                    self.refuse(&msg);
                }
            }
            Slot::Idle(_) => self.start(&mut slot, msg),
            Slot::Lost => self.refuse(&msg),
        }
    }

    fn start(&self, slot: &mut MutexGuard<'_, Slot>, msg: Msg) {
        match &msg {
            // Nothing runs: the answer is the state.
            Msg::Cmd(NetCmd::Stop) => return self.answer(NetEvent::Stopped),
            Msg::Cmd(NetCmd::CloseHotspot) | Msg::Link => return,
            _ => {}
        }
        let Slot::Idle(radio) = std::mem::replace(&mut **slot, Slot::Lost) else {
            return;
        };
        let mut radio = *radio;
        let (tx, rx) = mpsc::channel();
        let link = tx.clone();
        radio.set_notifier(Arc::new(move || {
            let _ = link.send(Msg::Link);
        }));
        let _ = tx.send(msg);
        **slot = Slot::Running(tx);
        let worker = Worker {
            slot: Arc::clone(&self.slot),
            events: self.events.clone(),
            bus: Arc::clone(&self.bus),
            servers: self.servers.clone(),
            web: self.web.clone(),
        };
        // The radio is moved into the thread; a failed start loses it (the slot says so).
        let spawned = spawn_thread(THREAD_NAME, THREAD_PRIORITY, THREAD_STACK, move || {
            worker.run(radio, &rx);
        });
        if let Err(e) = spawned {
            log::error!("{e}");
            **slot = Slot::Lost;
            self.answer(NetEvent::Stopped);
        }
    }

    /// The answer of a radio that cannot start.
    fn refuse(&self, msg: &Msg) {
        let answer = match msg {
            Msg::Cmd(
                NetCmd::StartHome { .. } | NetCmd::StartSync { .. } | NetCmd::JoinFromSetup { .. },
            ) => NetEvent::JoinFailed(JoinError::Failed),
            Msg::Cmd(NetCmd::StartHotspot { .. } | NetCmd::Stop) => NetEvent::Stopped,
            Msg::Cmd(NetCmd::SyncClock) | Msg::Sync(_) => NetEvent::Sync(Err(TimeSyncError::Wifi)),
            Msg::Provision { reply, .. } => {
                let _ = reply.send(Err(JoinError::Failed));
                return;
            }
            Msg::Cmd(NetCmd::CloseHotspot | NetCmd::OpenWeb | NetCmd::CloseWeb) | Msg::Link => {
                return
            }
        };
        self.answer(answer);
    }

    fn answer(&self, event: NetEvent) {
        if self.events.send(Event::Net(event)).is_err() {
            log::error!("net: answer not delivered");
        }
    }
}

struct Worker {
    slot: Arc<Mutex<Slot>>,
    events: SyncSender<Event>,
    bus: Arc<Bus>,
    servers: Vec<String>,
    web: Web,
}

/// What the thread knows about the link.
struct Session {
    radio: Radio,
    server: Option<Server>,
    /// The captive portal's name server; runs only while the hotspot is open.
    dns: Option<Dns>,
    mdns: Option<Mdns>,
    /// The station is joined to the home network.
    home: bool,
    /// The home network was lost and is being rejoined.
    lost: bool,
    /// Devices on the hotspot, as last reported.
    stations: u8,
}

impl Worker {
    fn run(self, radio: Radio, rx: &Receiver<Msg>) {
        let before = sysinfo::memory();
        let tasks = sysinfo::task_count();
        log::info!(
            "net: thread started, internal heap free {} B, tasks {tasks}",
            before.internal_free
        );
        #[cfg(feature = "fieldlog")]
        let mut life = field::Life::new();
        let mut session = Session {
            radio,
            server: None,
            dns: None,
            mdns: None,
            home: false,
            lost: false,
            stations: 0,
        };
        while let Ok(msg) = rx.recv() {
            #[cfg(feature = "fieldlog")]
            life.message(&msg);
            self.handle(&mut session, msg);
            while !session.radio.is_running() {
                let mut slot = lock(&self.slot);
                match rx.try_recv() {
                    Ok(msg) => {
                        drop(slot);
                        #[cfg(feature = "fieldlog")]
                        life.message(&msg);
                        self.handle(&mut session, msg);
                    }
                    Err(_) => {
                        #[cfg(feature = "fieldlog")]
                        life.end();
                        let after = sysinfo::memory();
                        log::info!(
                            "net: thread ends, internal heap free {} B (left behind {} B), tasks {} (before {tasks}), stack never below {} B free",
                            after.internal_free,
                            before.internal_free as i64 - after.internal_free as i64,
                            sysinfo::task_count(),
                            sysinfo::current_task().stack_min_free
                        );
                        *slot = Slot::Idle(Box::new(session.radio));
                        return;
                    }
                }
            }
        }
    }

    fn handle(&self, s: &mut Session, msg: Msg) {
        match msg {
            Msg::Cmd(NetCmd::StartHome { networks }) => {
                s.reset();
                let limit = Instant::now() + Duration::from_millis(P_JOIN_TIMEOUT.get());
                let outcome = s.radio.station(&networks, limit);
                #[cfg(feature = "fieldlog")]
                field::station_outcome(&networks, &outcome);
                self.joined(s, "home", outcome);
            }
            Msg::Cmd(NetCmd::StartHotspot { reason }) => {
                #[cfg(feature = "fieldlog")]
                field::hotspot_chosen(reason);
                #[cfg(not(feature = "fieldlog"))]
                let _ = reason;
                s.reset();
                match s.radio.hotspot() {
                    Ok(ap) => {
                        self.start_server(s);
                        self.start_dns(s);
                        self.answer(NetEvent::HotspotUp { ap });
                    }
                    Err(e) => {
                        log::error!("net: hotspot not started: {e}");
                        self.stop(s);
                    }
                }
            }
            Msg::Cmd(NetCmd::JoinFromSetup { network }) => {
                let mut networks = Networks::new();
                let saved = NetworkInput::parse(network.ssid.as_str(), network.pass.expose())
                    .map_err(|_| ())
                    .and_then(|input| networks.save(input).map_err(|_| ()));
                if saved.is_err() {
                    return self.answer(NetEvent::JoinFailed(JoinError::Failed));
                }
                let limit = Instant::now() + Duration::from_millis(P_JOIN_TIMEOUT.get());
                let outcome = s.radio.both(&networks, limit);
                self.joined(s, "setup join", outcome);
            }
            Msg::Provision { network, reply } => self.provision(s, network, &reply),
            Msg::Cmd(NetCmd::SyncClock) => self.sync(s, &Networks::new()),
            Msg::Sync(networks) => self.sync(s, &networks),
            Msg::Cmd(NetCmd::CloseHotspot) => {
                if let Some(dns) = s.dns.take() {
                    dns.stop();
                }
                match s.radio.close_hotspot() {
                    Ok(()) => log::info!("net: hotspot closed, the station stays"),
                    Err(e) => log::warn!("net: hotspot not closed: {e}"),
                }
                s.stations = 0;
            }
            Msg::Cmd(NetCmd::Stop) => self.stop(s),
            Msg::Cmd(NetCmd::StartSync { networks }) => {
                s.reset();
                let limit = Instant::now() + Duration::from_millis(P_JOIN_TIMEOUT.get());
                let outcome = s.radio.station(&networks, limit);
                self.joined_quietly(s, "sync", outcome);
            }
            Msg::Cmd(NetCmd::OpenWeb) => self.open_web(s),
            Msg::Cmd(NetCmd::CloseWeb) => {
                self.close_web(s);
                self.answer(NetEvent::WebDown);
            }
            Msg::Link => self.link_changed(s),
        }
    }

    fn joined(
        &self,
        s: &mut Session,
        what: &str,
        outcome: Result<wifi::Joined, wifi::JoinFailure>,
    ) {
        match outcome {
            Ok(joined) => {
                log_join(what, &joined.report);
                s.home = true;
                self.start_server(s);
                self.answer(NetEvent::Joined {
                    ip: joined.ip,
                    ssid: joined.ssid,
                });
                self.announce(s);
            }
            Err(failure) => {
                log_join(what, &failure.report);
                log::warn!(
                    "net: {what} failed: {} ({})",
                    failure.error,
                    failure.detail.as_deref().unwrap_or("no radio error")
                );
                self.answer(NetEvent::JoinFailed(failure.error));
            }
        }
    }

    /// The Improv reader's join. Beside the setup hotspot it is the
    /// setup join without the application's part (the page already runs on the hotspot's server
    /// and answers on the station's address too); with no radio running the station is this
    /// run's own and goes down after the answer. A station that serves a session or the page is
    /// not touched. The application is told only that the clock was set; the network is saved by
    /// the caller after this answer, so a failed join keeps nothing.
    fn provision(
        &self,
        s: &mut Session,
        network: NetworkInput,
        reply: &Sender<Result<Ipv4Addr, JoinError>>,
    ) {
        let mut networks = Networks::new();
        if s.home || networks.save(network).is_err() {
            let _ = reply.send(Err(JoinError::Failed));
            return;
        }
        let beside_hotspot = s.radio.hotspot_open();
        let limit = Instant::now() + Duration::from_millis(P_JOIN_TIMEOUT.get());
        let outcome = if beside_hotspot {
            s.radio.both(&networks, limit)
        } else {
            s.radio.station(&networks, limit)
        };
        match outcome {
            Ok(joined) => {
                log_join("improv join", &joined.report);
                s.home = true;
                self.set_clock();
                let _ = reply.send(Ok(joined.ip));
                if beside_hotspot {
                    self.announce(s);
                } else {
                    self.teardown(s);
                }
            }
            Err(failure) => {
                log_join("improv join", &failure.report);
                log::warn!(
                    "net: improv join failed: {} ({})",
                    failure.error,
                    failure.detail.as_deref().unwrap_or("no radio error")
                );
                if !beside_hotspot {
                    self.teardown(s);
                }
                let _ = reply.send(Err(failure.error));
            }
        }
    }

    /// One time-server query on a joined station; the application stamps its time when it worked.
    /// A failure is only logged: the page's zone step takes the browser's clock.
    fn set_clock(&self) {
        let deadline = UptimeClock.now().saturating_add(P_TIMESYNC_TIMEOUT);
        match self.query(deadline) {
            Ok(()) => self.answer(NetEvent::Sync(Ok(()))),
            Err(e) => log::warn!("net: improv clock not set: {e:?}"),
        }
    }

    /// A transcription session's station: joined like the home network but with
    /// no server and no name announcement; `OpenWeb` adds them later.
    fn joined_quietly(
        &self,
        s: &mut Session,
        what: &str,
        outcome: Result<wifi::Joined, wifi::JoinFailure>,
    ) {
        match outcome {
            Ok(joined) => {
                log_join(what, &joined.report);
                s.home = true;
                self.answer(NetEvent::Joined {
                    ip: joined.ip,
                    ssid: joined.ssid,
                });
            }
            Err(failure) => {
                log_join(what, &failure.report);
                log::warn!(
                    "net: {what} join failed: {} ({})",
                    failure.error,
                    failure.detail.as_deref().unwrap_or("no radio error")
                );
                self.answer(NetEvent::JoinFailed(failure.error));
            }
        }
    }

    /// Web mode takes the station of a session: the server and the name come up on it.
    /// Without a station there is nothing to serve on, and web mode hears `WebDown`.
    fn open_web(&self, s: &mut Session) {
        if !s.home {
            log::warn!("net: OpenWeb without a station");
            return self.answer(NetEvent::WebDown);
        }
        self.start_server(s);
        if s.server.is_none() {
            return self.answer(NetEvent::WebDown);
        }
        self.answer(NetEvent::WebUp);
        self.announce(s);
    }

    /// The server and the name stop, the station stays.
    fn close_web(&self, s: &mut Session) {
        if let Some(server) = s.server.take() {
            server.stop();
        }
        s.mdns = None;
    }

    /// The page, once there is a network to reach it on; a second call finds it running (the
    /// setup join keeps the hotspot's server).
    fn start_server(&self, s: &mut Session) {
        if s.server.is_some() {
            return;
        }
        match Server::start(&self.web) {
            Ok(server) => s.server = Some(server),
            Err(e) => log::error!("net: web server not started: {e}"),
        }
    }

    /// The captive portal; the page works without it, so a failure is only logged.
    fn start_dns(&self, s: &mut Session) {
        match Dns::start() {
            Ok(dns) => s.dns = Some(dns),
            Err(e) => log::warn!("net: name server not started: {e}"),
        }
    }

    /// `nota.local`; a taken name is reported once the probe is over.
    fn announce(&self, s: &mut Session) {
        let mac = match wifi::station_mac() {
            Ok(mac) => mac,
            Err(e) => return log::warn!("net: MAC address not read, no name announced: {e}"),
        };
        match Mdns::start(mac, web::PORT) {
            Ok(mut mdns) => {
                match mdns.settle() {
                    Ok(Some(name)) => {
                        log::info!("net: host name taken, using {name}.local");
                        self.answer(NetEvent::MdnsName(name));
                    }
                    Ok(None) => log::info!("net: announcing nota.local"),
                    Err(e) => log::warn!("net: name probe failed: {e}"),
                }
                s.mdns = Some(mdns);
            }
            Err(e) => log::warn!("net: name not announced: {e}"),
        }
    }

    /// The boot sync joins and tears down by itself; in web mode (joined already) it is one query
    /// that leaves the radio up and does not end web mode when it fails.
    fn sync(&self, s: &mut Session, saved: &Networks) {
        let started = Instant::now();
        let deadline = UptimeClock.now().saturating_add(P_TIMESYNC_TIMEOUT);
        let outcome = if s.home {
            self.query(deadline)
        } else if saved.is_empty() {
            log::info!("net: no network saved, no time sync");
            Err(TimeSyncError::NoCredentials)
        } else {
            let limit = started
                + Duration::from_millis(P_TIMESYNC_TIMEOUT.get()).saturating_sub(TEARDOWN_RESERVE);
            let outcome = match s.radio.station(saved, limit) {
                Ok(joined) => {
                    log_join("time sync", &joined.report);
                    self.query(deadline)
                }
                Err(failure) => {
                    log_join("time sync", &failure.report);
                    Err(match failure.error {
                        JoinError::Timeout => TimeSyncError::Timeout,
                        _ => TimeSyncError::Wifi,
                    })
                }
            };
            self.teardown(s);
            outcome
        };
        log::info!(
            "net: time sync {outcome:?} after {} ms",
            started.elapsed().as_millis()
        );
        self.answer(NetEvent::Sync(outcome));
    }

    /// One time-server query, then the chip write (spec rev 2.5: a chip that refuses it is `Rtc`).
    fn query(&self, deadline: Millis) -> Result<(), TimeSyncError> {
        let utc = timesync::query(&self.servers, deadline)?;
        write_chip(&self.bus, utc)
    }

    /// Reports the hotspot's visitors and, on the home network, the loss and the return of the
    /// link; a lost link is rejoined whenever the driver reports another change.
    fn link_changed(&self, s: &mut Session) {
        if s.radio.hotspot_open() {
            let stations = s.radio.ap_stations();
            if stations != s.stations {
                s.stations = stations;
                self.answer(NetEvent::ApStations(stations));
            }
        }
        if !s.home {
            return;
        }
        match (s.radio.station_ip().is_some(), s.lost) {
            (false, false) => {
                log::warn!("net: home network lost");
                s.lost = true;
                self.answer(NetEvent::Lost);
                s.radio.reconnect();
            }
            (false, true) => {
                if !s.radio.station_connected() {
                    s.radio.reconnect();
                }
            }
            (true, true) => {
                log::info!("net: home network rejoined");
                s.lost = false;
                self.answer(NetEvent::Rejoined);
            }
            (true, false) => {}
        }
    }

    fn stop(&self, s: &mut Session) {
        self.teardown(s);
        self.answer(NetEvent::Stopped);
    }

    /// The name stops before the radio does; everything is checked to be down.
    fn teardown(&self, s: &mut Session) {
        s.reset();
        #[cfg(feature = "fieldlog")]
        {
            let open = nota_platform::fieldlog::tls_open();
            if open > 0 {
                // the app waits for the `org` thread before it stops the radio: never seen
                log::warn!("net: radio stopped under {open} open TLS connection(s)");
            }
        }
        let down = s.radio.stop();
        log::info!(
            "net: radio stopped in {} ms, wifi_initialized={}, netifs={}, internal heap free {} B, notes {:?}",
            down.took_ms,
            down.wifi_initialized,
            down.netifs,
            sysinfo::memory().internal_free,
            down.notes
        );
    }

    fn answer(&self, event: NetEvent) {
        if self.events.send(Event::Net(event)).is_err() {
            log::error!("net: answer not delivered");
        }
    }
}

impl Session {
    /// A new run: the server, the name and the link state of the last one are gone.
    fn reset(&mut self) {
        if let Some(dns) = self.dns.take() {
            dns.stop();
        }
        if let Some(server) = self.server.take() {
            server.stop();
        }
        self.mdns = None;
        self.home = false;
        self.lost = false;
        self.stations = 0;
    }
}

fn log_join(what: &str, report: &JoinReport) {
    #[cfg(feature = "fieldlog")]
    field::join(report);
    log::info!(
        "net: {what}: driver {} ms, scan {} ms ({} access points, {} saved found), {} attempt(s), total {} ms",
        report.driver_ms,
        report.scan_ms,
        report.scanned,
        report.saved_found,
        report.attempts.len(),
        report.total_ms
    );
}

fn write_chip(bus: &Bus, utc: UnixSecs) -> Result<(), TimeSyncError> {
    use nota_core::Rtc;
    let mut rtc = PlatformRtc::new(bus).map_err(|e| {
        log::error!("clock chip not opened: {e}");
        TimeSyncError::Rtc
    })?;
    #[cfg(feature = "fieldlog")]
    let before = field::chip_reading(&mut rtc);
    rtc.write_utc(utc).map_err(|e| {
        log::error!("clock chip not written: {e}");
        TimeSyncError::Rtc
    })?;
    #[cfg(feature = "fieldlog")]
    field::synced(before, utc);
    Ok(())
}

/// The field log's reads of the radio thread: one record per run of the thread with
/// its reason, the first join's numbers, the time the radio was on and how it ended; and the
/// offset of the clock chip at a clock sync. Numbers and enumerated words only: the network name
/// never gets here (the join report holds none).
#[cfg(feature = "fieldlog")]
mod field {
    use std::sync::Mutex;
    use std::time::Instant;

    use nota_core::fieldlog::{HeapAt, HotspotWhy, Join, Record, Thread};
    use nota_core::settings::Networks;
    use nota_core::web::{HotspotReason, JoinError};
    use nota_core::{Rtc, UnixSecs};
    use nota_platform::fieldlog;
    use nota_platform::rtc::PlatformRtc;
    use nota_platform::wifi::{self, AttemptEnd, JoinFailure, JoinReport, Joined};

    use super::{Msg, NetCmd};

    /// How the last home-network join failed: what the hotspot line says if the fallback follows.
    static FAILED_JOIN: Mutex<Option<FailedJoin>> = Mutex::new(None);

    struct FailedJoin {
        nets: u8,
        error: JoinError,
        joins: Vec<Join>,
    }

    /// The word of a join error (the radio's `Failed` is a refusal that is not a password).
    fn why(error: JoinError) -> HotspotWhy {
        match error {
            JoinError::NotFound => HotspotWhy::NoneFound,
            JoinError::WrongPassword => HotspotWhy::WrongPassword,
            JoinError::Timeout => HotspotWhy::Timeout,
            JoinError::NoAddress => HotspotWhy::NoAddress,
            JoinError::Failed => HotspotWhy::Refused,
        }
    }

    /// A home-network join ended: a failure is kept for the hotspot line, a success clears it.
    /// Networks appear by their position among the saved ones, never by name.
    pub fn station_outcome(networks: &Networks, outcome: &Result<Joined, JoinFailure>) {
        let failed = outcome.as_ref().err().map(|failure| FailedJoin {
            nets: u8::try_from(networks.iter().count()).unwrap_or(u8::MAX),
            error: failure.error,
            joins: failure
                .report
                .attempts
                .iter()
                .map(|a| Join {
                    index: a.network,
                    ms: u32::try_from(a.took_ms).unwrap_or(u32::MAX),
                    fail: why(wifi::join_error(a.end)),
                })
                .collect(),
        });
        *FAILED_JOIN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = failed;
    }

    /// The hotspot is started because the home network could not be joined.
    pub fn hotspot_chosen(reason: HotspotReason) {
        if reason != HotspotReason::Fallback {
            return;
        }
        let failed = FAILED_JOIN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(failed) = failed {
            fieldlog::record(Record::Hotspot {
                why: why(failed.error),
                nets: failed.nets,
                joins: failed.joins,
                up_ms: fieldlog::up_ms(),
            });
        }
    }

    /// The first join of the thread's run: milliseconds, signal, attempts, how it ended.
    static JOIN: Mutex<Option<FirstJoin>> = Mutex::new(None);

    #[derive(Clone, Copy)]
    struct FirstJoin {
        ms: u32,
        rssi: Option<i8>,
        tries: u8,
        fail: &'static str,
    }

    pub struct Life {
        began: Instant,
        reason: Option<&'static str>,
    }

    impl Life {
        pub fn new() -> Life {
            *JOIN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            Life {
                began: Instant::now(),
                reason: None,
            }
        }

        /// Why the radio runs: the first message that starts it.
        pub fn message(&mut self, msg: &Msg) {
            if self.reason.is_some() {
                return;
            }
            self.reason = match msg {
                Msg::Sync(_) | Msg::Cmd(NetCmd::SyncClock) => Some("clock"),
                Msg::Cmd(NetCmd::StartHome { .. }) => Some("web"),
                Msg::Cmd(NetCmd::StartHotspot { .. }) => Some("hotspot"),
                Msg::Cmd(NetCmd::StartSync { .. }) => Some("session"),
                _ => None,
            };
        }

        /// The radio is down and the thread ends.
        pub fn end(&mut self) {
            fieldlog::own_stack(Thread::Net);
            fieldlog::heap_step(HeapAt::SessionEnd, None);
            let join = JOIN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            let (join_ms, rssi, tries, fail) = join.map_or((None, None, 0, "ok"), |j| {
                (Some(j.ms), j.rssi, j.tries, j.fail)
            });
            fieldlog::record(Record::Radio {
                reason: self.reason.unwrap_or("other"),
                join_ms,
                rssi,
                tries,
                on_s: u32::try_from(self.began.elapsed().as_secs()).unwrap_or(u32::MAX),
                fail,
                up_ms: fieldlog::up_ms(),
            });
        }
    }

    /// A station run ended: its time, the signal of the attempt that counted, how it ended.
    pub fn join(report: &JoinReport) {
        fieldlog::heap_step(HeapAt::SessionJoin, None);
        let last = report.attempts.last();
        let fail = match last.map(|a| a.end) {
            Some(AttemptEnd::Joined) => "ok",
            Some(AttemptEnd::Refused {
                wrong_password: true,
                ..
            }) => "wrong_password",
            Some(AttemptEnd::Refused { .. }) => "refused",
            Some(AttemptEnd::NoAddress) => "no_address",
            Some(AttemptEnd::Timeout) => "timeout",
            None => "not_found",
        };
        let note = FirstJoin {
            ms: u32::try_from(report.total_ms).unwrap_or(u32::MAX),
            rssi: last.map(|a| a.rssi),
            tries: u8::try_from(report.attempts.len()).unwrap_or(u8::MAX),
            fail,
        };
        let mut slot = JOIN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(note);
        }
    }

    /// The clock chip's time before a sync writes the network's (`None` while it is stopped or
    /// implausible).
    pub fn chip_reading(rtc: &mut PlatformRtc) -> Option<UnixSecs> {
        match rtc.read() {
            Ok(nota_core::RtcReading::Valid(t)) => Some(t),
            _ => None,
        }
    }

    /// The chip was set from the network: its offset, to the second.
    pub fn synced(before: Option<UnixSecs>, utc: UnixSecs) {
        fieldlog::record(Record::ClockSync {
            offset_ms: before.map(|t| (t.get() - utc.get()) * 1000),
            up_ms: fieldlog::up_ms(),
        });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

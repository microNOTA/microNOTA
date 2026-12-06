// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop runner's engine: a `nota-sim` `World` started
//! from a named fixture (`empty`, `sample` with its agenda, `memos`), its newest `ViewModel` drawn
//! by the real `Renderer`, the frame as a 1-bit BMP of our own writer, the keys (the browser's time
//! becomes virtual time, the app's own classifier makes short, long and chord), a std-only HTTP
//! server that answers on the loopback address only and, on a second loopback port, the device's
//! page over `nota-web`'s `FakeBackend` as `dev_server` serves it. `src/bin/desk.rs` is its command
//! line; host only, no product crate knows it.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use nota_core::agenda::index::Index;
use nota_core::app::{BootInfo, Event, Wake};
use nota_core::frame::{Color, Frame, HEIGHT, WIDTH};
use nota_core::settings::UiSettings;
use nota_core::tz::{unix_from_civil, UTC};
use nota_core::{Button, ClockState, Level, LocalTime, UnixSecs, VolumeLevel};
use nota_sim::{agenda, card_with, ms, network, saved, Persistence, World};
use nota_ui::draw::Renderer;
use nota_web::server::ServerHandle;
use nota_web::{start, std_spawn, Activity, FakeBackend, Service};

use crate::{desk_agenda, HOME};

/// The port of the runner; the address is always the loopback one.
pub const PORT: u16 = 8090;

/// How much one panel pixel is enlarged in the picture the page shows.
pub const SCALE: usize = 3;

/// The port of the device's page beside the panel (the key `p` opens it); loopback as well.
pub const PAGE_PORT: u16 = 8091;

/// The names `world_for` knows.
pub const FIXTURES: [&str; 3] = ["empty", "sample", "memos"];

/// What `world_for` puts on the card: how many recordings and whether the sample agenda.
fn card_of(name: &str) -> Option<(u32, bool)> {
    Some(match name {
        "empty" => (0, false),
        "memos" => (MEMOS, false),
        "sample" => (MEMOS, true),
        _ => return None,
    })
}

/// The password of the home network (the name is the snapshot sheets', so a joining screen is theirs).
const PASSWORD: &str = "12345678";

/// The recordings of a card with memos.
const MEMOS: u32 = 47;

/// A device that has just booted and sits on Home: clock set to Thursday 22 October 2026, 14:32
/// (UTC), the sheets' home network (`FRITZ!Box 7590 XY`) in range, the zone `UTC`, the battery at 3.966 V (82 %, the level of the home goldens) and
/// a card that holds, by `name`: `empty` nothing, `memos` 47 recordings of 30 s, `sample` the same
/// with the sample agenda (`desk_agenda`: Home's stat band, the Menu's counts, a reminder for the
/// next day at 14:00). `None` for a name that is not a fixture.
pub fn world_for(name: &str) -> Option<World> {
    let (memos, with_agenda) = card_of(name)?;
    let boot = BootInfo {
        clock: ClockState::Set,
        sync_allowed: false,
        networks: saved(&[(HOME, PASSWORD)]).ok()?,
        wake: Wake::PowerOn,
        tz: UTC,
        volume: VolumeLevel::DEFAULT,
        ui_settings: UiSettings {
            tutorial_seen: true,
            ..UiSettings::DEFAULT
        },
        wake_press: Vec::new(),
        supported: true,
    };
    let recordings: Vec<(u32, u64)> = (1..=memos).map(|n| (n, 30 * 16_000 * 2)).collect();
    let mut card = card_with(&recordings);
    let now = unix_from_civil(&LocalTime::new(2026, 10, 22, 14, 32, 0)?);
    if with_agenda {
        // a write to the in-memory card does not fail; a fixture that cannot be built is none
        for record in desk_agenda::records(memos) {
            agenda::append(&mut card, &record).ok()?;
        }
        // Home's first frame comes from the index a device wrote on an earlier wake (a card with
        // only the journal draws Home without the stat band and corrects it at the next wake)
        let (folded, _) = agenda::load_folded(&mut card).ok()?;
        let index = Index::build(&folded.agenda, now, &UTC)?;
        agenda::write_index(&mut card, &index.encode().ok()?).ok()?;
    }
    let mut world = World::new(boot, Some(card));
    world.net.in_range = vec![network(HOME, PASSWORD).ok()?];
    world.utc_at_boot = Some(now);
    world.battery.set_pin_mv(1_983);
    // the settings share their state between clones: this names the zone the way the page does
    let _ = world.settings.clone().with_zone_text("UTC");
    world.start();
    world.run_for(ms(1_000));
    Some(world)
}

/// How long a device that the clock chip's alarm woke runs before its picture is taken (the
/// first frame, the tone, the screen the wake chose).
const WOKEN_FOR: u64 = 1_500;

/// What the key `n` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// The virtual clock moved forward by this many milliseconds, to the app's next deadline.
    Moved(u64),
    /// The device had slept and the clock chip's alarm woke it: a new boot, its clock at the alarm.
    Woke,
    /// No deadline and no alarm: nothing to wait for.
    Nothing,
}

/// What a key edge did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyed {
    /// The device got the edge.
    Delivered,
    /// The device was asleep and A woke it: the press is consumed, as at a wake from deep sleep.
    Woke,
    /// An edge that changes nothing: auto-repeat of a held key, a release of a key that is up, B
    /// while the device sleeps (only A is a wake source).
    Ignored,
}

/// The simulated device, the picture of its newest frame and the browser's last time.
pub struct Desk {
    world: World,
    frame: Frame,
    /// The browser time (ms, `performance.now()`) the virtual clock has been brought to; the
    /// difference to the next key edge or tick is how far it runs. `n` clears it: the wait it
    /// skipped is not added.
    browser: Option<f64>,
    held: [bool; 2],
    /// How many frames were drawn into `frame` (the page fetches the picture when it grows).
    drawn: u64,
    /// The port the key `p` opens: the device's page (`serve_device_page`).
    page_port: u16,
}

impl Desk {
    pub fn new(world: World) -> Desk {
        let mut desk = Desk {
            world,
            frame: Frame::white(),
            browser: None,
            held: [false; 2],
            drawn: 0,
            page_port: PAGE_PORT,
        };
        desk.refresh();
        desk
    }

    /// The device's page is served on this port (a test binds port 0).
    pub fn with_page_port(mut self, port: u16) -> Desk {
        self.page_port = port;
        self
    }

    /// The virtual time of the device in milliseconds.
    pub fn now(&self) -> u64 {
        self.world.now().get()
    }

    /// How many frames were drawn so far.
    pub fn drawn(&self) -> u64 {
        self.drawn
    }

    /// Runs the virtual clock by the browser time since the last call (the first call only sets
    /// the reference), so deadlines pass as they would in real time: a hold reaches the long-press time
    /// while the key is down, the debounce of a release ends.
    pub fn tick(&mut self, browser_ms: f64) {
        self.advance(browser_ms);
        self.refresh();
    }

    fn advance(&mut self, browser_ms: f64) {
        let last = self.browser.unwrap_or(browser_ms);
        self.browser = Some(last.max(browser_ms));
        self.world
            .run_for(ms((browser_ms - last).max(0.0).round() as u64));
    }

    /// A key edge at the browser time `browser_ms`: the clock runs to that time, the edge is
    /// delivered at once (the app's own classifier makes short, long and chord of the times) and
    /// the frame is drawn. A press of A on a device that has slept wakes it instead.
    pub fn key(&mut self, button: Button, level: Level, browser_ms: f64) -> Keyed {
        let slot = usize::from(button == Button::B);
        if self.held[slot] == level.is_pressed() {
            return Keyed::Ignored;
        }
        let asleep = !self.world.sleeps.is_empty();
        if asleep && !(button == Button::A && level.is_pressed()) {
            return Keyed::Ignored;
        }
        self.held[slot] = level.is_pressed();
        self.advance(browser_ms);
        let keyed = if asleep {
            self.world = self.world.wake(Persistence::Synced);
            self.world.start();
            Keyed::Woke
        } else {
            self.world
                .schedule(self.world.now(), Event::Level(button, level));
            self.world.run_for(ms(0));
            Keyed::Delivered
        };
        self.refresh();
        keyed
    }

    /// Moves the virtual clock to the app's next deadline (a reminder's alert, the idle sleep, a
    /// toast's end). A device that has slept is woken by the clock chip's alarm instead, as
    /// `World::wake_alarm` does it (the app still names a deadline for the reminder it is waiting
    /// for, but a sleeping device does not run it): with no alarm there is nothing to wait for.
    pub fn to_next_deadline(&mut self) -> Next {
        self.browser = None;
        let result = if !self.world.sleeps.is_empty() {
            match self.world.alarm {
                Some(alarm) => {
                    self.wake_by_alarm(alarm);
                    Next::Woke
                }
                None => Next::Nothing,
            }
        } else if let Some(at) = self.world.app.next_deadline() {
            let from = self.world.now();
            self.world.run_until(at);
            Next::Moved(self.world.now().get().saturating_sub(from.get()))
        } else {
            Next::Nothing
        };
        self.refresh();
        result
    }

    fn wake_by_alarm(&mut self, alarm: UnixSecs) {
        let at = UnixSecs::new(alarm.get() + 1);
        self.world = self.world.wake_alarm(Persistence::Synced, at);
        self.held = [false; 2];
        self.world.start();
        self.world.run_for(ms(WOKEN_FOR));
    }

    /// Draws the newest `ViewModel` the world has drawn since the last call as the executor does
    /// (`nota_ui::view`, the app's theme); with nothing new, or a scene that does not render, the
    /// frame stays.
    pub fn refresh(&mut self) {
        let Some(shown) = self.world.frames.take().pop() else {
            return;
        };
        let view = shown.item;
        let scene = nota_ui::view(&view);
        let renderer = Renderer::new(self.world.app.theme());
        match renderer.render_into(&scene, &mut self.frame) {
            Ok(()) => self.drawn += 1,
            Err(error) => eprintln!("desk: scene not rendered: {error}"),
        }
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// The simulated device, for checks on what it did.
    pub fn world(&self) -> &World {
        &self.world
    }
}

/// `frame` enlarged `scale` times as a 1-bit BMP (bottom-up rows padded to four bytes, palette
/// black then white, a set bit is white as in the frame): the browser needs no image library.
pub fn bmp(frame: &Frame, scale: usize) -> Vec<u8> {
    let scale = scale.max(1);
    let (width, height) = (WIDTH * scale, HEIGHT * scale);
    let stride = width.div_ceil(32) * 4;
    let offset = 14 + 40 + 8;
    let size = offset + stride * height;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&((stride * height) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0]);
    for y in (0..height).rev() {
        let mut row = vec![0u8; stride];
        for x in 0..width {
            if frame.get(x / scale, y / scale) == Color::White {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

const PAGE: &str = r##"<!doctype html><html><head><meta charset="utf-8"><title>microNOTA desk</title>
<style>body{margin:2em;background:#ddd;font:14px monospace}img{display:block;image-rendering:pixelated;border:1px solid #000}</style>
</head><body><img id="panel" src="/panel.bmp" width="600" height="600" alt="the panel">
<p>keys: <b>a</b> and <b>b</b> are the buttons (hold for a long press, both for a chord; a press of <b>a</b> wakes a sleeping device), <b>n</b> moves the clock to the next deadline, <b>p</b> opens the device's page (its own fake device, not this one) in another tab.</p>
<p id="status">ready</p>
<script>
// The browser's time is the device's time: key edges and a tick every 100 ms carry performance.now().
const panel = document.getElementById("panel"), status = document.getElementById("status");
const down = new Set();
let queue = Promise.resolve(), drawn = 0;
function post(url) {
  // one request after the other: the edges of a chord must arrive in the order they happened
  queue = queue.then(async () => {
    try {
      const text = (await (await fetch(url, { method: "POST" })).text()).trim();
      status.textContent = text;
      const frame = Number((/frame (\d+)/.exec(text) || [])[1]);
      if (frame !== drawn) { drawn = frame; panel.src = "/panel.bmp?t=" + frame; }
    } catch (error) {
      status.textContent = String(error);
    }
  });
}
function edge(key, which, at) { post("/key/" + key + "/" + which + "?t=" + at); }
addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === "a" || e.key === "b") {
    e.preventDefault();
    if (!e.repeat && !down.has(e.key)) { down.add(e.key); edge(e.key, "down", e.timeStamp); }
  } else if (e.key === "n") {
    e.preventDefault();
    if (!e.repeat) post("/next");
  } else if (e.key === "p") {
    e.preventDefault();
    if (!e.repeat) window.open("http://127.0.0.1:@PAGE_PORT@/", "_blank");
  }
});
addEventListener("keyup", (e) => {
  if (down.delete(e.key)) edge(e.key, "up", e.timeStamp);
});
addEventListener("blur", () => {
  for (const key of down) edge(key, "up", performance.now());
  down.clear();
});
setInterval(() => post("/tick?t=" + performance.now()), 100);
</script></body></html>"##;

/// Which request a path names.
enum Route {
    Page,
    Panel,
    Key(Button, Level),
    Tick,
    Next,
}

fn route(path: &str) -> Option<Route> {
    Some(match path {
        "/" => Route::Page,
        "/panel.bmp" => Route::Panel,
        "/next" => Route::Next,
        "/tick" => Route::Tick,
        "/key/a/down" => Route::Key(Button::A, Level::Pressed),
        "/key/a/up" => Route::Key(Button::A, Level::Released),
        "/key/b/down" => Route::Key(Button::B, Level::Pressed),
        "/key/b/up" => Route::Key(Button::B, Level::Released),
        _ => return None,
    })
}

/// The value of `name` in a query string.
fn query<'a>(target: &'a str, name: &str) -> Option<&'a str> {
    target
        .split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// Binds the loopback address; port 0 picks a free one (the tests).
pub fn bind(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

/// The device's page (the real server and pages of `nota-web`) over a `FakeBackend` with the
/// fixture's recordings, on the loopback port `port`, as `dev_server` serves it: the page's own fake
/// device, not the one the panel shows. The server stops when the handle is dropped.
pub fn serve_device_page(port: u16, fixture: &str) -> io::Result<(SocketAddr, ServerHandle)> {
    let (memos, _) =
        card_of(fixture).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let listener = bind(port)?;
    let addr = listener.local_addr()?;
    let service = Service::new(Arc::new(FakeBackend::new(memos)), Arc::new(Activity::new()))
        .with_name("localhost")
        .with_open_gate();
    Ok((addr, start(listener, service, std_spawn)?))
}

/// Answers on `listener` until the process ends, one thread per connection.
pub fn serve(listener: TcpListener, desk: Arc<Mutex<Desk>>) {
    for stream in listener.incoming().flatten() {
        let desk = Arc::clone(&desk);
        thread::spawn(move || {
            if let Err(error) = answer(stream, &desk) {
                eprintln!("desk: connection ended: {error}");
            }
        });
    }
}

fn answer(mut stream: TcpStream, desk: &Mutex<Desk>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let head = read_head(&mut stream)?;
    let mut parts = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let path = target.split('?').next().unwrap_or_default();
    let Some(route) = route(path) else {
        return respond(&mut stream, "404 Not Found", "text/plain", b"not found\n");
    };
    let wanted = match route {
        Route::Page | Route::Panel => "GET",
        Route::Key(..) | Route::Tick | Route::Next => "POST",
    };
    if method != wanted {
        let allow = format!("{wanted} only\n");
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            allow.as_bytes(),
        );
    }
    let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
    match route {
        Route::Page => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            PAGE.replace("@PAGE_PORT@", &desk.page_port.to_string())
                .as_bytes(),
        ),
        Route::Panel => respond(
            &mut stream,
            "200 OK",
            "image/bmp",
            &bmp(desk.frame(), SCALE),
        ),
        Route::Key(button, level) => {
            let Some(at) = browser_time(target) else {
                return respond(&mut stream, "400 Bad Request", "text/plain", b"t=<ms>\n");
            };
            let note = match desk.key(button, level, at) {
                Keyed::Delivered => "",
                Keyed::Woke => ", woken",
                Keyed::Ignored => ", ignored",
            };
            respond_status(&mut stream, &desk, note)
        }
        Route::Tick => {
            let Some(at) = browser_time(target) else {
                return respond(&mut stream, "400 Bad Request", "text/plain", b"t=<ms>\n");
            };
            desk.tick(at);
            respond_status(&mut stream, &desk, "")
        }
        Route::Next => {
            let note = match desk.to_next_deadline() {
                Next::Moved(by) => format!(", moved {by} ms"),
                Next::Woke => ", woken by the alarm".to_string(),
                Next::Nothing => ", nothing to wait for".to_string(),
            };
            respond_status(&mut stream, &desk, &note)
        }
    }
}

/// `t=<ms>`: a finite, non-negative browser time.
fn browser_time(target: &str) -> Option<f64> {
    query(target, "t")?
        .parse::<f64>()
        .ok()
        .filter(|t| t.is_finite() && *t >= 0.0)
}

/// The answer of a POST: the virtual time, the number of frames drawn so far, what happened.
fn respond_status(stream: &mut TcpStream, desk: &Desk, note: &str) -> io::Result<()> {
    let text = format!("virtual {} ms, frame {}{note}\n", desk.now(), desk.drawn());
    respond(stream, "200 OK", "text/plain", text.as_bytes())
}

/// The request line and headers, up to the blank line (at most 8 KiB).
fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 8 * 1024 {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        head.extend_from_slice(&chunk[..n]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

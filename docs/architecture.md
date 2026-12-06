# Architecture

How microNOTA is put together: the crates, the threads, the sleep cycle, the way data moves, and the two firmware images,
A (the application) and B (the updater). It is a map, not a reference: each module starts with a `//!` comment that says what
it holds (`rg -m1 -N '^//!' crates/ui/src` lists them), and each crate's `AGENTS.md` collects the rules and the measured
facts that code cannot say. The board is described in [hardware.md](hardware.md), building and testing in
[building.md](building.md), releases and installing in [release.md](release.md).

The device is, at its core, a simple and very energy-efficient voice recorder: two buttons, an e-ink screen, a microSD
card, and deep sleep in between. Everything else (transcription, organising, the web page, the update) is built around that
loop and runs only in short, bounded windows. Three ideas shape the code:

- **Rules are pure, effects are thin.** Every decision lives in a portable crate that has no I/O and is tested on the host
  with virtual time. The firmware only carries out what those rules ask for.
- **Energy is a design input.** Nothing polls while the device is idle, no timer wakes it (the one exception is the
  reminder alarm), peripherals are powered only while used, and the radio exists only inside a few named windows.
- **The card is the database.** Recordings, transcripts, the agenda and the queues are plain files on FAT, written so that a
  power loss at any moment leaves something readable.

## 1. Crates

```text
                          nota-core                  domain types and every rule; no I/O, no ESP code
        ┌────────┬────────┬────┴────┬─────────┐
   nota-storage  nota-audio  nota-ui  nota-web          card and files · audio pipeline · renderer and screens · web page
        │            │         │         │
        └─────┬──────┴───┬─────┘         │               host only:  nota-sim (fake ports, World)
              │          │               │                           nota-ui-snapshots (goldens, desktop runner)
         nota-platform (ESP-IDF adapters, the only crate with unsafe)
              │
           firmware  (A: the application, B: the updater)
```

| Crate | What it holds |
|-------|---------------|
| `nota-core` | Domain types and **every rule**: the application state machine (`App`), the agenda and its journal, transcription and organising sessions, the outlet and the connectors' models, the sleep and wake policy, the update's rules, the web page's password and token logic, parameters. Depends on nothing but a few pure hashing crates; `#![forbid(unsafe_code)]`. |
| `nota-storage` | The only file API (`Vfs`) and what is built on it: the recording `Library`, capture files, header repair, the agenda's, outbox's, connections', statistics' and update's files, the run log. An in-memory `Vfs` that can lose power on command is what the tests use. |
| `nota-audio` | The block pool between the audio thread and the card thread, capture and playback sessions, tones, fades, the pre-roll ring. No hardware: the codec is a trait. |
| `nota-ui` | The scene model, the own 1-bit renderer, fonts, icons, QR codes, the shell (header, rail, content box), components, every screen, the strings, and the latest-wins mailbox to the display thread. |
| `nota-web` | The device's web page: a small HTTP/1.1 server on `std::net`, the pages, the device API and the MCP server. The same code runs on the board and, over a fake device, on the host. |
| `nota-sim` | Host-only simulation: a virtual clock, scripted buttons, fake ports, and `World`, which drives the real `App`, library and capture code over an in-memory card. Fake services stand in for the transcription service, the language model, the outlet, the calendar providers and the release host. |
| `nota-ui-snapshots` | Named screens drawn through the real renderer and compared pixel for pixel with golden PNGs; a desktop runner that shows the simulator's screen in a browser. |
| `nota-platform` | The ESP-IDF adapters that implement the ports of the portable crates: panel, buttons, codec, card (plain and encrypted), clock chip, battery, encrypted settings, Wi-Fi, HTTPS, mDNS, USB drive, OTA slots, power and deep sleep. The only crate with `unsafe`, each block with a `// SAFETY:` comment. Builds with the `esp` toolchain only. |
| `firmware` | The binaries: A (`firmware`) and B (`updater`), the threads, the boot, the executor that runs the application's effects. |

The split is enforced rather than hoped for: the portable crates build and test on any machine with a stable Rust toolchain,
`nota-core` has no ESP dependency, and a test in `nota-ui-snapshots` holds the list of crates it may depend on.

### The application is a function

`nota_core::app::App` is one pure type: `App::handle(time, event)` returns the **effects** the executor must run, in order.
Nothing in it reads a clock, a pin or the card. Buttons arrive as edges, a classifier turns them into short, long and chord
gestures, and the screen on show decides what a gesture means; screens are plain data (`nota_core::view`) that `nota-ui`
turns into a scene. Because of this, a scenario such as "record, wait for the sync, delete from the page, lose power in the
middle" is a test on the host that finishes in milliseconds.

The ports are the traits through which the executor talks to the hardware (`nota_core::ports`, plus the storage and audio
ports in their crates). `nota-platform` implements them on ESP-IDF; `nota-sim` implements them with fakes.

### The renderer

The screen is 200 × 200 pixels, one bit each. A screen is a pure function from application state to a `Scene`, a list of
primitives in pixel coordinates. `nota_ui::draw::Renderer` rasterizes the scene into a `Frame` (25 bytes per row, no
allocation while drawing), applies the theme (`INVERT` swaps ink and paper) as the last step, and the panel driver uploads
the frame. The same renderer code runs on the host, which is what makes the snapshot tests meaningful: the golden PNGs
([building.md](building.md#5-snapshot-tests)) are the pixels the panel gets. The core decides, from the frames and what changed,
whether the next update is a full refresh (clean, slow) or a partial or fast one.

## 2. Threads

The firmware is a handful of `std` threads with fixed priorities, connected by channels. The application runs on one of them;
**no other thread decides anything**.

```text
 GPIO ─► input ──Event::Level──┐
 store ──Event::Store──────────┤► event channel ► app ──Render──► ui mailbox (latest wins) ► ui ─► panel
 ui ────Event::Display─────────┤                   │ ├─StoreCmd──► store ─► card
 stream ─Event::Audio──────────┤                   │ ├─AudioCmd──► audio (core 1) ◄── block pool ──► stream ─► card
 audio ──Event::Audio──────────┤                   │ └─StartCapture/StartPlayback─► stream
 net ───────Event::Net─────────┤                   └──Net(…)─► net  (only while the radio runs)
 web workers ─Event::Web───────┤                                     └─ web server (acceptor, workers)
 tx, org, upd, probe… ─────────┘                    Tx / Org / Update / … ─► short-lived or per-session threads
```

| Thread | Role | Notes |
|--------|------|-------|
| `app` | `App` and the effect executor | Priority 6. Sleeps on the event channel until an event arrives or the application's next deadline passes: one `recv_timeout`, no other timer. Never touches the card, the radio or the display. |
| `ui` | Renderer, panel driver, the previous frame | Priority 3, stack in PSRAM, never writes flash. Takes scenes from a latest-wins mailbox, skips a scene equal to the last one shown, blocks on the panel's BUSY interrupt (no polling). |
| `store` | The card and the recording library | Priority 5, stack in PSRAM. Answers the application's card commands and the web page's queries, keeps the open readers, mounts the card, runs the agenda's card work, the USB drive and the card encryption jobs. Never reads or writes NVS or flash itself. |
| `audio` | The codec: capture reads, playback writes, tones | Priority 18, core 1. Touches only RAM and the codec; **no logging, formatting or allocation in its loop**. A stop request is found within 20 ms. |
| `stream` | The card side of a capture or a playback | Priority 8. Owns the block pool (five blocks of 16 KiB in internal DMA-capable RAM, allocated at the first capture or playback and kept for the rest of the boot), writes full blocks with checkpoints, finishes the file. |
| `input` | The two buttons | GPIO interrupt to a task notification; sends edges with `try_send` and counts what it could not deliver, because it must never wait. |
| `net` | Wi-Fi, the name announcement, the clock sync, the web server | Priority 7. Exists only while the radio runs; waits on one channel for commands and the radio's link events, no timer. Stops the web server before the radio. |
| web server | Acceptor and two workers | Core 0, stacks in PSRAM. Each transfer takes one chunk buffer from internal RAM; none is held while web mode is idle. |
| `tx` | The HTTPS connection of a sync session: transcription, the outlet, the calendar and task connectors | Core 1, stack in PSRAM, priority 4. Started for a session, ends with it. One TLS client at a time. |
| `org` | The organising requests of a session | Core 1, stack in PSRAM. Started at the first request of a session with a key, ends after the last. Never touches the card. |
| short-lived | The update's look, the card-file check, the install, the CalDAV look, the lock's compare, the card key access | Each runs one job on a stack chosen for it and ends with one event. |
| `improv`, `usbwatch` | The Improv Wi-Fi setup on the USB console, the USB drive's host watch | Low priority; only while they have something to wait for. |

A few rules explain the shape of this table:

- **Never block `app`, `ui` or `audio` with the card, flash or anything long.** Card writes have been measured to stall up
  to 56 ms. The card belongs to `store` and `stream`; the application asks, and the answer comes back as an event.
- **A thread whose stack is in PSRAM must never write flash or NVS**, because the flash cache is off during the write. Those
  accesses run on short threads with internal stacks.
- **Core 1 for streaming work.** A radio-heavy thread on core 0 starved the display thread into a watchdog reset; the same work
  on core 1 ran clean. Floating point is soft on this target, so per-sample maths uses integers.
- **The audio thread has the highest priority and owns no I/O but the codec.** The block pool is the only channel between it
  and the card thread, so a slow card write shows up as pool pressure that is counted and reported, not as a missed sample.

The channels carry typed events and commands; each sender's blocking rule is written at the top of `firmware/src/runtime.rs`.
`firmware/AGENTS.md` has the stack sizes, the heap margins and the pitfalls measured on the board.

## 3. The sleep cycle

The device is asleep almost all of the time. A cycle is: wake, decide, work, sleep. Deep sleep on this chip is a **full
reboot**: nothing is kept in RAM except a few values in RTC memory (the battery level on show, a crash record, the end of a
sync join), so every wake starts at the top of `main`.

```text
 deep sleep ──button A──► wake gate ──A held ≥ hold time──────────► boot + capture straight away
      ▲        (or the        │       ──B also down (a chord)────► boot to Home
      │         clock's       │       ──a lone short press───────► back to deep sleep (nothing else started)
      │         alarm)        └─ alarm wake ──────────────────────► boot, find the due reminder
      │
 sleep sequence ◄── idle time (10 to 60 s, default 20 s; 60 s on a paused memo) ◄── awake: events ► app ► effects
```

**Wake sources.** Button A is the one button that wakes the device; B alone does not. The only other source is the clock
chip's alarm line, armed while a reminder is pending. A debug build can add a timer for field tests; a release build has
neither a periodic timer nor polling.

**The wake gate.** `main` first asserts the battery latch (within the key-press time, or the board would lose power again),
installs the crash capture and then runs the wake gate: it reads both pins and decides from them alone.

- *A lone short press* is a pocket press: the device goes back to sleep without mounting the card, drawing anything or
  starting a thread.
- *A held to the hold time* (500 ms by default, a setting) means "record now": the audio thread has already been started at
  the gate's first reading and fills a pre-roll ring, so the first words are not lost, and the capture starts as soon as
  the card and file are ready. There is no warm-up and the start tone plays at the decision.
- *A and B together* (the chord) boots normally to Home.
- *The alarm* boots normally; the application's agenda load then finds the reminder that is due.

**Boot.** After the gate, the boot reads the clock chip, decides whether the clock needs a sync (the application runs it
later, after a "setting the clock" screen), sets the system time and zone, and `runtime::start` creates the channels and the
threads: `ui`, `store`, `input`, `audio` and `stream` first, the handles of the on-demand threads (`net`, `tx`, `org`, the
web server) and `improv` or the USB drive watch next, and `app` last. A requested reset, which erases the device's data, runs before any thread exists.

**Awake.** The application handles events until the idle time passes. It never sleeps during a capture, a playback, a dialog,
a sync session, an update trial, or while web mode runs.

**The sleep sequence** runs when the application asks for deep sleep and the work step is over. Its steps are fixed
(`nota_core::sleep::SEQUENCE`):

1. read the wake button (while it is held the device stays awake and tries again shortly);
2. draw the **Standby** frame with a full refresh (the e-paper keeps the image with no power, so the screen says the
   device is asleep);
3. unmount the card, flushing it;
4. check that the audio is closed and the amplifier is off;
5. park the pins and hold the rails the way the board needs across sleep;
6. arm the wake sources, and, when a reminder is pending, write the alarm to the clock chip as the last step before sleeping;
7. read the button once more: a press that came late cancels the sleep;
8. enter deep sleep.

Events that arrive during the sequence still reach the application, so a press cancels it. The wake-up timings measured on
the board (about 2 s from a chord to Home on the panel, about half a second from the press of a held A to the first
kept sample) are in [hardware.md](hardware.md).

## 4. How data moves

### Recording

```text
 A held ► input ► app ─StartCapture─► stream ◄── block pool ──► audio ◄─ codec (mic)
                   │                    │ writes full blocks, checkpoints
                   │                    ▼
                   │                  card: NOTA/R0000123.WAV  (header rewritten at checkpoints)
                   └─ Render ─► ui ─► panel (recording screen)
 stop ► audio closes the pool ► stream finalises the file (final header, sync, stamp) ► AudioEvent::CaptureFinished ► app
```

The `store` thread creates the file and hands it over; `stream` writes blocks as the audio thread fills them, with
checkpoints every few blocks so a power loss never destroys a completed recording, and it counts the pool's low-water mark and
any overrun, which are logged after the answer has gone out. A recording whose header length is wrong after a power cut is
repaired when the library next sees it. Playback is the mirror image: `store` opens the recording, `stream` fills the pool
from the file, the audio thread plays one 20 ms chunk at a time and looks at its order channel between chunks.

### Sync sessions

After a recording, at a wake with work, in web mode, or when the owner asks, the device may open a **sync session**: the radio
comes up, and inside this one window (and nowhere else) it does what is queued, in a fixed order:

1. the clock sync, if the clock needs it;
2. **transcription and organising**: each queued memo goes to the speech-to-text service in parts (a long memo is cut at quiet
   frames); its transcript goes to the language model, which answers in rounds with a title, a summary, tasks, events,
   projects, tags and changes; the answer is checked and clamped against the device's own rules before it touches the
   agenda, and committed as a single journal record;
3. the **connectors**: calendars and task lists on CalDAV are read and pushed (Google and Microsoft too in a build with their connector features, which the product build leaves out);
4. the **outlet**: the events the user's own n8n workflow has asked for are delivered from an outbox on the card (with the
   audio, if asked), and the workflow's commands are pulled back and applied (the published format is in
   [outlet/README.md](outlet/README.md));
5. the **update look**: one look at the release list, at most once per interval.

The session machine that orders these phases is a pure type in `nota-core`; the executor starts the `tx` and `org` threads for
it and ends them with it. Each memo carries its own state on the card (a `.TXS` state line), so a session that is cut short, by
a lost network or a power loss, resumes where it was; tries and the per-memo budget are counted, and a memo that keeps failing
is set aside and can be put back by hand. When the session ends, the radio, the server and the name announcement are fully
shut down. Nothing runs periodically. Secrets (the transcription key, connection secrets, the card key, the page
password's hash and the API tokens' hashes) live in the encrypted NVS and are never logged.

### The agenda

Tasks, events, projects, tags and questions are kept as **a master copy on the card**: a snapshot plus an append-only
journal, one line per change with a checksum. A wake loads a small derived index (what Home, Standby and the Menu need) and
loads the agenda itself when a screen asks. Every edit, whether from a voice change the model proposed, a button press or the
web page, becomes a journal record applied by the same code, so undo, the outlet's events and the connectors' mapping all read
the same records. The agenda lives in RAM in the `app` thread, in an arena with typed list pools; the `store` thread does its
card work (append, compaction that yields to a waiting capture, the index and the result files). The card's files are listed in [hardware.md](hardware.md) and described in [card.md](card.md).

### The web page and the API

Web mode is started from the device (A and B together on Home) and ends after an idle period. The `net` thread joins the home
network (or starts a protected hotspot with a random password) and runs the server, which answers the page, the device API and
the MCP server only while web mode is up. A request goes through the same gate and checks (host, cross-site, password or
token, lockout) before a route acts. Reads of recordings go through the `store` thread's reader registry; reads and edits of
the agenda are closures that the executor runs on the `app` thread, answered by ticket; deletes and settings changes are events
that the application handles like a button press. The page is described in [web.md](web.md), the API and MCP server in [api.md](api.md).

### The USB drive

A product build presents the card to a computer as a USB mass-storage drive when it sees a computer's first start-of-frame
(the `usbwatch` thread). The `store` thread unmounts the card, hands the sectors to the USB stack, and mounts it again when
the bus ends (an eject or a pulled cable). While the drive runs, the card is not available to the application.

## 5. A and B: the two images

The flash holds two application images and no spare copy of either.

| Partition | Offset | Size | Holds |
|-----------|--------|------|-------|
| `nvs` | 0x11000 | 64 KiB | The encrypted settings (the HMAC key that protects them is burned into an eFuse). |
| `otadata` | 0x21000 | 8 KiB | Which image the bootloader starts. |
| `app0` (`ota_0`) | 0x30000 | 6.75 MiB | **A**, the application. |
| `updater` (`ota_1`) | 0x6F0000 | 1 MiB | **B**, the updater. |
| `coredump` | 0x7F0000 | 64 KiB | A crash's core dump (absent on a locked device). |

**A** is everything described above. **B** is a second, tiny binary of the same crate (`firmware/src/bin/updater.rs`, built
with the `updater` feature) whose only job is to replace A. It links no Wi-Fi, audio, web or USB code (a symbol check in the
build holds that), it is the only code that writes `ota_0`, and it draws one small screen of its own. It runs only when A has
handed over, so a running A never overwrites itself.

An update, whether downloaded or taken from a file the owner put on the card, goes the same way:

1. **A fetches or adopts the image** into `NOTA/UPD/` on the card (a download resumes after a cut) and runs the **image
   check**: the manifest's size and SHA-256 when there is one, the ESP image header, the app descriptor (version, board,
   kind A, data generation not older than the device's, a minimum B version), the signature sector, and an RSA signature by a
   key whose digest is built in or the owner's own. Nothing is erased before the check passes.
2. A keeps the running image as `OLD.BIN`, reads it back, writes the plan line (`PLAN.TXT`: the step, both versions and
   SHA-256 hashes, the number of tries) and makes B the boot target.
3. **B** reads the plan, re-checks the image, copies it into `ota_0` in 4 KiB pieces, reads it back against the plan's hash and
   makes the new A the boot target as a trial. B writes each plan line *before* it acts, so a power cut repeats at most one
   step.
4. The new A is on **trial**: it may not sleep or take other buttons until it reaches a healthy start (Home drawn, card
   mounted, settings read), then marks itself valid, deletes the new image from the card and records "updated". A restart
   timer and the bootloader's app rollback are the net under it.
5. When the image cannot go in, or the trial fails, B puts `OLD.BIN` back and the next A start says "update to X failed, back
   on Y". If even that fails, B shows a last-resort screen.

Two install kinds exist (see [release.md](release.md)): **open**, with the open bootloader and rollback, and **locked**, with
secure boot v2 and flash encryption. A and B are signed in both. A locked device's bootloader accepts only images signed by the project's key or its backup
key; on an open device the owner may also add their own public key, which the update check then trusts.

## 6. Where to look next

| For | Read |
|-----|------|
| Pins, chips, memory, timings | [hardware.md](hardware.md) |
| Building, tests, snapshots, the simulator, board runs | [building.md](building.md) |
| Installing, updating, cutting a release | [release.md](release.md) |
| The outlet's published format | [outlet/README.md](outlet/README.md) |
| The card's files and formats, the page, the API and MCP server | [card.md](card.md), [web.md](web.md), [api.md](api.md) |
| Rules and measured facts per crate | `crates/*/AGENTS.md`, `firmware/AGENTS.md` |

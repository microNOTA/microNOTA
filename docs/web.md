# The device's web page

microNOTA serves a web page from the device itself. It is the comfortable way to read what the device made of your memos,
edit the tasks and calendar, and change the settings that are tedious on two buttons: the home network, the time zone, the
transcription key, the connections. It runs **only while web mode is on**, on your home network or on the device's own
hotspot, and nothing about it is reachable from the internet.

This page describes what the page does, how it is protected and how it is built. The device API and the MCP server that share
its server are in [api.md](api.md); the files the page reads and writes are in [card.md](card.md); the formats of the data file
that the page exports and imports are in [outlet/README.md](outlet/README.md#the-data-file-the-archive-and-the-restore).

- [Web mode](#web-mode)
- [First run](#first-run)
- [The sections](#the-sections)
- [Settings](#settings)
- [Using it](#using-it)
- [Protection](#protection)
- [How it is built](#how-it-is-built)
- [Limits](#limits)

## Web mode

The radio exists only in short windows, and web mode is one of them. The device is in web mode from the moment you start it
until it ends; it does not sleep meanwhile, so the battery pays for every minute.

**Starting it:** on Home, press both buttons together briefly (a short chord). It can also be started from the `WEB UI` row of
the device's Settings, or from a button that you set as a shortcut to it. **Stopping it:** the same chord or row again, or let it
end by itself.

**It ends by itself** after 5 minutes without a visitor (a request on the home network; a joined device or a request on the
hotspot). A long transfer, such as a recording playing in the browser or a download, counts as a visitor until it ends, and so
does every API request. **The battery floor:** web mode does not start below 15 % and ends when the level falls below it, so
enough charge is left to record. When it ends, Wi-Fi, the server and the name announcement are stopped completely.

**Where it is reachable:**

| Situation | What the device does | Address |
|-----------|----------------------|---------|
| Home network saved and found | Joins it, sets the clock, serves the page. | `http://nota.local/` (or `nota-xxxx.local` when `nota` is taken, with the last four hex digits of the board's address), and the numeric address shown on the device's web-ready screen. |
| No home network saved (setup mode) | Opens its own hotspot and serves the page there. | Shown on the setup screen (a QR code to join, a QR code for the page, and the text). |
| Home network saved but not found | Falls back to the hotspot and says so. | As above. |

The **hotspot** is always protected: its name is `NOTA-` and four characters from the board's address, its password is ten random
characters drawn **anew at every start**, and it is shown only on the device's own screen. At most two devices join it. While it
runs, a small name server answers every name with the device's address, so a phone's "sign in to the network" prompt lands on the
page. The device API and the MCP server are **off** on the hotspot and in setup mode (they answer 404).

The page is plain `http`, not `https`: see [Protection](#protection).

## First run

A device that has not been set up asks, in this order, on the page (`Step n of 4`):

1. **Choose a page password** (at least 8 characters). Nothing else is served until it exists. The first visitor to set it is
   logged in with it, so the next step does not ask again.
2. **Choose your time zone.** The page offers the browser's zone first. The clock is set from the network when the device joins
   it; if no clock is set, the page offers to set it from the browser.
3. **Home networks:** name and password; the device then joins the network and reports the result on the page (which reloads
   itself) and on its screen. Up to five networks are kept.
4. **Transcription key** (optional, can be skipped): the key of the transcription service. The key is stored encrypted and is
   never shown again.

A device updated from a version that had no page password asks for one first, whatever else is set.

## The sections

The page has a rail with seven numbered sections. Every list is a list of plain links and forms, so the page works without
JavaScript; the script only adds comfort (see [Using it](#using-it)).

| # | Section | Address | What it does |
|---|---------|---------|--------------|
| 1 | memos | `/` | Memos newest first, 50 to a page, with the title Nota made (or `Memo 048`), the date in the device's zone, the length and the transcription or organising state. Filters by tag and project (`?tag=`, `?project=`); newer and older links page the list. Offers **Transcribe all** and **Organise all** when memos wait, and **Set the clock** when it is not set. |
| | memo detail | `/r/{n}` | The browser's player (`/r/{n}.wav`, with ranges, so it can seek), a download, the transcript (`/r/{n}.txt` as a file), the result Nota made (title, summary, tags, people, the tasks and events it created, the changes it applied with an **undo**, its questions), **process again** and **delete** behind a confirmation page. |
| 2 | projects | `/projects`, `/p/{id}` | Cards with progress and counts; a project's detail with its tasks and memos; new, rename, archive, merge, delete, other names (aliases) and sub-projects. |
| 3 | tasks | `/tasks`, `/tasks/new`, `/t/{id}` | The list grouped as the device groups it (today, upcoming, no date, overdue, done), with filters; the form of a task (title, notes, date and time, project, tags, reminders, repeating series); done and delete. |
| 4 | calendar | `/calendar`, `/events/new`, `/e/{id}` | The week as day columns (an all-day band, timed events placed by the hour, a now-line, a band of due tasks, undated events below) and the month as a grid. Events and tasks can be **dragged** to a new day or time in the week, with an undo bar. `/e/{id}.ics` downloads one event, `/calendar.ics?week=YYYY-Www` or `?month=YYYY-MM` a whole span, as iCalendar files. |
| 5 | tags | `/tags`, `/tag/{key}` | The tags with counts, a tag's tasks and memos, rename, merge, delete. |
| 6 | questions | `/questions`, `/q/{id}` | The questions Nota is waiting on, with the memo they came from and the change they would make: **yes**, pick a candidate, or **drop**; the answer recording can be played. |
| 7 | settings | `/settings` | See below. |

Beside the rail:

| Address | What |
|---------|------|
| `/status` | Battery, card space, memo count, the clock and the last syncs, the network and the page's address, the firmware version; transcription and organising: switches, the key's state, memos per state, the last session and failure, the waiting questions. Links to the crash records. |
| `/stats` | Usage and estimated cost per month and in total (transcribing, organising), the memos made, the minutes recorded and the tasks made and done. Money is an estimate from the counts and the prices in force. |
| `/data` | Export and import (see [Data](#data)). |
| `/crashes`, `/crashes.txt` | The crash records the device kept (time, version, reason in words, the panic's file and line, return addresses), and a text download of them. The core dump itself is never offered: it can hold keys. |
| `/login`, `/logout` | The login form and the end of a session. |
| `/setup/…` | The first-run steps. |

### Editing and conflicts

Every edit of a task, event, project, tag or question is carried out by **the same code that handles the buttons**: the page
sends a request, the application judges it, and the same rules, limits and journal record result as for an edit on the device.
Every form of an item carries the stamp of the item as the page showed it (`changed`); if the item changed since (an edit on the
device, a connection, the pull), nothing is saved and the page shows **Changed since** with the current values, so a stale edit
never overwrites a newer one. The server keeps no undo state: the page after a move carries the old values and the new stamp in
its link, and the undo posts them back.

## Settings

Settings are shown one section at a time at `/settings/<key>`, with a menu of the sections beside them (above them on a narrow
screen) and a status line for each.

| Section | Key | What it holds |
|---------|-----|---------------|
| Device | `device` | The rows of the device's own Settings screen (volume, the hold time, sleep, display, button shortcuts, defaults, reminders, …), each stepping to its next value like a press. |
| Wi-Fi and time | `wifi` | The saved home networks (names only: a password is never shown back; removal behind a confirmation) and the time zone. |
| Transcription and organising | `transcription` | The switches, when recordings go online, the service key (write-only; check and remove), and the vocabulary: your own words and names that help the transcription. |
| Connections | `connections` | The calendar and task-list connections (CalDAV; Microsoft and Google only in a build with the `microsoft-connector` or `google-connector` feature, which the product build does not have: connect, disconnect, reminders, the first-sync choice, **Sync now**) and, below them, the outlet: its switch, address, token (write-only), the event kinds, transcripts and audio, the pull, its status, **Send test**, **Send existing data**, **Clear**, and the list of changes made by commands with an undo. Connections can be changed only on the home network. |
| Access | `access` | The page password and the API tokens (see [api.md](api.md)). |
| Data and costs | `data` | Export and import, a link to the statistics, and the three prices the cost estimates use (with a reset to the reference prices). |
| Card encryption | `card` | The state of the card's encryption, the switch (with what the erase costs and the USB drive first), the recovery code shown once, and a form to open a card another device encrypted. See [card.md](card.md#the-encrypted-card). |
| Updates | `update` | The running A and B versions, the channel, **Check now**, the release on offer, the file on the card, the newest releases of the channel with an install link each (a downgrade says so), and the signing keys: on an open device the owner may add their own public key. See [release.md](release.md). |
| Advanced | `advanced` | The draw mode and the link to the reset. |

A save that the device refuses shows the section again with the reason and what you typed (never a password or a key). Secrets
are write-only: no section, notice or later page repeats them.

### Data

**Export data** downloads one JSON file (`NOTA <date>.json`) of the settings (no secrets), the agenda, every memo with its whole
transcript and the usage; **Export everything** downloads a tar archive of that file and every recording. **Import data** reads
a data file, **checks all of it first**, and shows a preview of what a merge would add, update and leave out (and a box for the
file's settings, only when the file holds some); nothing changes until you apply it, and the preview expires after five minutes.
Memos and recordings are not imported over the page (put the recordings back on the card, then import). The formats and the exact
rules are in [outlet/README.md](outlet/README.md#the-data-file-the-archive-and-the-restore).

## Using it

**Keyboard.** The page answers the keys the buttons stand for: `↓` or `j` moves the cursor to the next row, `↑` or `k` to the
previous, `Enter` acts on the row, `Esc` or `Backspace` goes back, `1` to `7` open the rail's sections, `Space` plays or pauses
the memo, `i` inverts the colours. Keys are left alone in a text field.

**Looks.** The page is dark by default (and stays dark without the script); `i` switches to light and back, and the browser
remembers the choice. On a narrow screen the settings menu moves above the section.

**Edit cards.** An item opens as a card over its list; a click on the dimmed page, `Esc` or the close button asks first when a
field differs from what was saved. Without the script the card is a page of its own.

**Without a script** every action still works: lists are links, actions are forms, deletes have their own confirmation page.

## Protection

The page is **plain HTTP**, served on your home network (or the device's hotspot) without TLS. The password, the session cookie
and the API tokens therefore cross the network unencrypted, and anyone who can read the network's traffic can read them. The
password keeps out other people on the network who do not listen to it; it does not protect against someone who reads the traffic
or who holds the device (the device's own reset clears the password).

What the server checks on every request, in this order:

1. **`Host`.** A request for a name that is not the device's address or one of its names is answered with a redirect to the
   page's address (this is also how the hotspot's sign-in prompt lands on the page), which keeps another site from reaching the
   device by pointing its own name at it (DNS rebinding).
2. **The gate.**
   - *No password yet:* every page goes to the setup; the API and MCP answer 403 (404 off the home network).
   - *The steps after the password* are held until the time zone, networks and key steps are passed.
   - *On the home network, with a password:* a page needs the session cookie `nota_s` (random, `HttpOnly`, `SameSite=Strict`);
     without it the login form is shown. Up to eight sessions are open at once; the oldest goes. Changing the password ends every
     session. Removing the password also revokes every API token.
   - *The login lockout:* after five failed logins in a row, the login waits five minutes, for every browser, and again after each
     further failure. The password is hashed with salted PBKDF2-HMAC-SHA-256 and kept only as the hash; a stored password that
     cannot be read closes the page (it fails closed, it never means "no password").
   - *API and MCP:* a bearer token, never the cookie, see [api.md](api.md). **No token reaches a page route**, so no token can read
     the settings or change a secret.
3. **The cross-site rule** for every `POST`: `Sec-Fetch-Site` decides when the browser sends it (`same-origin` or `none` pass;
   `same-site` and `cross-site` are refused); otherwise an `Origin` must name the device, otherwise a `Referer` must be on it. A
   request with none of these, from a local tool, passes.
4. **Validation.** Recording ids are 1 to 7 digits with no leading zero; item numbers are digits; **a request's text is never part
   of a file path**, so there is no path traversal (a recording is reached only as a number). A body is at most 8 KiB (the data
   file's upload is the one exception, at most 8 MiB and only as `application/json`).

Every value the page shows is escaped, so a title or a network name can never run as script or markup. **Secrets are never
shown**: not a Wi-Fi password (the hotspot's appears only on the device's screen), not the transcription key, not the outlet's
address or token, not a connection's password or secret, not the page password or a token (a new token appears once). A test walks
every page and answer for the key and a transcript and fails the build if one shows up.

## How it is built

The crate is `nota-web` ([`crates/web`](../crates/web/AGENTS.md)); it depends on `nota-core` only. The same code serves the
board and, over a fake device, the host, so the pages are tested and screenshotted without a board.

- **The server** (`server.rs`) is a small HTTP/1.1 server on `std::net`: one acceptor thread and two workers (a spawn hook lets
  the firmware choose stack, core and priority). Every connection is closed after its answer. A worker reads the request line and
  headers only (at most 4 KiB); the body is the handler's. Big answers are written in pieces from one transfer buffer of 8 KiB per
  transfer, so a recording or an export never sits in memory.
- **The pages** (`pages/`) are server-rendered HTML built from one string table (`pages/strings`), with every value passing
  through one escaping type. A test refuses a literal word outside the table. The page's own files (a stylesheet, a script, a
  second pair for the later sections, a logo, two subsetted fonts) are served from the firmware image with the build's identity as
  the `ETag`; the fonts' licence texts sit beside them.
- **The routes** (`routes/`) are one table: the API first, then the MCP server, the page's own files, the agenda's areas (memos'
  actions, tasks, calendar, moves, projects, tags, questions), the connections, and the rest.
- **The device contract.** The page never touches the card or the application directly. It asks a `WebBackend` trait:
  reads are closures that run on the application's thread, answered by ticket; deletes and changes are events that the application
  handles like a button press. The firmware implements the trait over the real device; the host implements it over a fake. The
  contract types are built from the agenda by pure functions, so the firmware's reads and the host's tests are one code.
- **Developer tools.** A host server with a fake device lets you browse every page without a board
  (`cargo run -p nota-web --example dev_server --features fake -- 127.0.0.1:8080`; its options, such as a setup or hotspot mode or
  a password, are described in `crates/web/AGENTS.md`). See [building.md](building.md) for the rest of the host tooling.

## Limits

| What | Value |
|------|-------|
| Idle before web mode ends | 5 minutes |
| Battery floor | 15 % |
| Browsers served at once with good speed | 2 (the server has two workers; a third connection waits) |
| Devices on the hotspot | 2 |
| Memos per page | 50 |
| Saved home networks | 5 |
| Sessions open at once | 8 |
| Failed logins before the wait | 5, for 5 minutes |
| Page password | at least 8 characters |
| A form body | 8 KiB |
| A data file to import | 8 MiB |
| An import's preview is kept | 5 minutes |
| API tokens | 3 |

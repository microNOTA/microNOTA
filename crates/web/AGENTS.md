# crates/web (package `nota-web`)

The device's web page (feature 002), device API and MCP server: host and device, `#![forbid(unsafe_code)]`, depends on
`nota-core` only (`dependency_rule`; this crate has no serde of its own: JSON comes from `nota_core::outlet::wire::json`).
What a module holds is in its `//!` line: `rg -m1 -N '^//!' crates/web/src`. This file keeps the rules, measured facts and pitfalls.
Never log or render a Wi-Fi password (AGENTS.md §5).

## Server and HTTP
- `server`: our own HTTP server on `std::net`: one acceptor and `K_WEB_WORKERS` workers made through a spawn hook
  (the firmware sets stack, core, priority and stack memory); `stop()` joins every thread. **The worker stack is 20 KiB**
  (`server::STACK_SIZE`; the import's parser needs 11 175 B on the host). Tests over real sockets: `tests/server.rs`.
- `chunks`: one transfer buffer per transfer, at most `K_WEB_WORKERS` alive, freed when it ends. `Service::send` takes the
  `K_WEB_CHUNK` buffer for `Body::Chunked` (503 without one).
- `http::Body::Chunked(Box<dyn Producer>)`: `fill(&mut [u8])` returns 0 to end; an error ends the stream without the final chunk.
  `Body::Sized { len, source }` has a known length: a short or failing producer is an error, so the connection closes short of the
  `Content-Length`.
- **A request whose body is not in a `Vec`:** `POST /data/import` only (`http::is_upload`, `Request::read_upload`: 400 for no length,
  413 above `K_IMP_MAX`, 415 unless `application/json`, the `100 Continue`). The route gets `upload.reader(connection)` after the `Host`
  check and the gate, and **what it did not read is read and dropped before the answer** (`Upload::drain`; a short body is answered,
  then the connection ends), so a browser that sends all of a 1 MiB body sees the 303, 401 or 403 rather than a reset. A body up to
  8 MiB without a session is therefore read in full, then sent to the login (bounded by the size and `K_WEB_WORKERS`). A new route that
  reads a big body copies this path, never raises `BODY_MAX`.
- **The upload's wait:** one deadline: the first byte has `K_WEB_IO_TIMEOUT`, then each read waits for what is left of
  `K_WEB_IO_TIMEOUT` + length ÷ `K_IMP_RATE` (8 KiB/s), set per read through `http::Waits` (`Upload::reader`, `UploadReader` and `drain` need
  `C: Read + Waits`; a test reader needs an impl; `Connection` has one); past it a read fails with `TimedOut`, `ImportError::Stalled` ("The upload
  stopped.", 400), while a body that ends short is `Cut`. `Options.io_timeout` is the tests' knob (`service::tests::run_with`).
  **`probe` feature** (the code is `cfg(any(test, feature = "probe"))`, so plain `cargo test -p nota-web` compiles it; `fake` turns it on, the firmware's `fieldlog` too; a product image has none: no `upload_wait` string in the release ELF; `cargo +esp fw-check --locked --features fieldlog` type-checks the field build): `POST /data/import?probe=sink[&ps=none|min|max]`
  reads and drops the body and answers its reads, waits and the Wi-Fi power-save mode, behind the same cross-site rule, gate and
  deadline; the laptop side is a board-run script kept outside the public tree.
- `dns`: the captive portal's name server (UDP 53, hotspot only).

## The gate, the API and MCP
- `gate.rs` runs after the `Host` check, by `SettingsView` (`setup` / `joined` / hotspot fallback): `/api` and `/mcp` are 404 off
  the home network before any token, a bearer token on it (401 `WWW-Authenticate: Bearer`, 429 `Retry-After`), also with no password;
  the page needs a `nota_s` cookie (`HttpOnly; SameSite=Strict; Path=/`) when a password is set, else `/login` (assets pass);
  `POST /login` and `/logout` go through `guard::may_change`. Two `Lockout`s live in the gate; sessions, the password and
  `password_unreadable` (the page is 503 when `pwh` cannot be read) live in `AuthCell`, which ends all sessions on a password change.
  `pages/login.rs` is a bare page (`layout_bare`, `.bare` in `more.css`). **An API route never checks tokens itself:** the gate puts the matched token's scope on the request (`Request::scope`, a `Cell` set in `Gate::bearer`) and a route reads that scope, never the token. A token reaches only `/api/v1/*` and `/mcp`; every page route needs the cookie, so no token can touch settings, secrets or the other tokens.
  Tests: `gate/tests.rs` over real sockets.
- **No password, no page:** `gate/first_run.rs`: until a password exists every page path answers 303 `/setup` (the step,
  `routes/first_run.rs`), `/api` and `/mcp` 403 `setup required` (404 off the home network); `POST /setup/password` is answered by the gate
  (it holds the clock for the session it opens) under `Gate.first`. An unreadable password is never "no password". A test that wants pages
  through the gate sets a password and logs in, or uses `service::tests::run_open`; the dev server and desk use `Service::with_open_gate()`.
- **The steps after the password:** `Gate::steps` (`gate/first_run.rs`) runs after the login and holds every page but the step's own
  at 303 `/setup` until `nota_core::setup::step` is `Finished`; `Gate.walk` (begun at the first page load, before the password) is the `Walk`; a post
  of `/setup/{zone,networks,key}` is served only while its step is the current one (`routes/first_run.rs`), otherwise 303 `/setup`; `/setup/join`
  passes. **`tx_status()` is a card query: `routes::first_run::current` asks it only when the key step is next.** `setup.done`:
  `WebBackend::setup_done` and `SettingsChange::SetupDone`, written as soon as `setup::to_store` says so; an open gate and an unreadable password skip the layer.
- **The API's reads:** `routes/api.rs` is asked first by `routes::respond`, only after the gate; everything unknown under
  `/api` is a JSON 404, any method but GET a JSON 405 with `Allow: GET` (the body is never read), errors are `{"error":"<word>"}`.
  The agenda reads are `WebBackend::api_*` (default `None` = 503) over pure `device/api.rs`; `FakeBackend::set_api_agenda(Some(agenda), now)`
  puts in a real `Agenda`. Records are held to `docs/outlet/schema/` (`routes/api/tests/schema.rs`).
- **API writes (`routes/api/write.rs`):** only for a write token, `POST` with the verb in the path (the HTTP layer parses only `GET`, `HEAD`, `POST`); a read token on a write path is 403 before the body is parsed, `Fail` is the write's error (`invalid`, `refused`, `stale` with the current record, `forbidden`). Tasks and events are the pull's command (`outlet::command::judge_one` and `plan_one`, run on the `app` thread by `WebBackend::api_write_item`, then the edit queue; the reply `WebReply::SavedAs(id)` carries a new item's number); projects, tags, questions and memos use the page's own backend calls. REST and MCP tools call the same `*_write` functions (`WRITES` in `mcp.rs`, listed only for a write token). A project's or tag's `seen` is optional (the records show no stamp).
- **MCP:** `POST /mcp` only. **A new API read is added as a `*_read` function first** (`Read = Result<Body, Failure>`), then
  as a route (`respond_with`) and, if it is a tool, a `Tool` in `TOOLS`; `Arg.query` is the API's query name (`text` → `q`). The older
  protocol has no `resultType`, `ttlMs` or `Mcp-*` check, the new one asks for all of them (`mode_of`, `stateless_headers`); a tool's JSON
  is held once (`Arc`) and written twice by the `Answer` producer. The `2026-07-28` details were only run against a script.
- `MemoFilter.text` is `q` (title, summary, tags: `device::memos::matching`, the fake's `OrgFake::matches`, `MemoFilter::has_text`). A memo
  is "held" when `memo_result` says so (an answer recording is not).

## The device contract (`WebBackend`)
- Every method added after the page's first version has a default body (empty or `None`), so a backend implements only what it has. **A new method needs its firmware
  body (`firmware/src/web.rs`) and the fake's**; tests build one with `device::tests::world()`. Types of an area are in `backend/<area>.rs`
  (`organise`, `edit`, `tasks`, `calendar`, `questions`, `projects`, `drag`, `outlet`, `api`, `export`, `import`, `stats`, `auth`).
- `device/*.rs` builds every contract type from `&Agenda` as pure functions of `device::Read { agenda, org, rule, now, answers }`
  (the firmware's bodies and the host tests are one code); `WeekView::build` and `EventDetail::of` stay in `backend/calendar.rs`.
  `ProjectEdit`, `TagEdit` and `SeriesRule` are core's, re-exported by `backend`. No type holds a key or token.
- `WebBackend::{new_series, change_series}` default to `edit(Edit::NewSeries/ChangeSeries)`. **The fake plans series with the
  application's own `plan_edit`** on a copy of the agenda built from its tasks and puts the rows back: do not word the rules again there.
- `FakeBackend` (feature `fake`, always in tests) has one file per area (`fake/<area>.rs`); `fake/calendar.rs` keeps a real `Agenda`
  (edits go through `plan_edit` and the journal's `apply`). It starts no setup join without a zone.
- The firmware runs `device::*` reads on the `app` thread (`Web::app_read`); an `ExportSource` that fails ends a stream with an error,
  never as a short file. Usage for the export is `export_usage()` (the `store` thread's `WebQuery::Stats`; the fake's `set_usage`).

## Routes and pages
- `routes::respond(&Request, &dyn WebBackend)` is the URL table; `routes/agenda.rs` is the entry of the agenda's routes (`HANDLERS`, one
  handler per area, `None` = not my path); `/notes` is unknown; `pages::calendar` is real in both builds. `guard::parse_number` parses an
  item number of a URL, `guard::parse_id` a memo id.
- **Every POST of an item carries `changed=<stamp>`** and sits behind the cross-site rule; `Changed since` shows the current values.
  `Values` is the form as typed, the application judges the fields, the page checks the series and its caps. The field names `F_*` and
  attribute names `A_*` are consts in `pages/strings/<area>.rs` (a literal test refuses a bare attribute name in `pages/*.rs`).
- **Routes that do not exist:** `/q/{id}/answer` (the typed answer) is not routed: no core event. The tag route
  cuts `/tag/{key}` from the raw request target before it is decoded, so a `/` in a name stays in its key. `?month=` is checked
  before `?week=`; a month's grid exists only for months whose whole grid is in 1970 … 9999.
- **Settings:** `routes/settings.rs` validates `POST /settings/device` one field against its step list. In setup mode the network form
  carries the zone select (`ID_ZONE_SETUP`, `data-browser`: `app.js` pre-selects the browser's zone); `save_network` takes the form's
  `zone`, else the saved one, else `Invalid::UnknownZone` = 400 and nothing saved, saves it with `SetZone` when it differs, then
  `SaveNetwork`. Without a saved zone the zone card shows `ZONE_NONE` as an `error`.
- **The Outlet group:** a changed address with events waiting asks first (`empty=1` is the yes: `outlet_clear()` before the save).
  A text of the group that contains `https:` fails `every_page_loads_only_from_the_device` (reword it). Dev server: `--outlet`, `--outlet-problem`.
- **The week and moves:** the move endpoints build the application's `Edit::Event`/`Edit::Task` from the item as it is, so checks,
  `Changed since` and the write are the application's, and a series instance moves alone; they answer 303 to the week with a notice, 400 for missing
  fields, 403 cross-site. **The server keeps no undo state:** the redirect carries the old values and the new stamp in its query
  (`pages/undo.rs`, read strictly); the undo's post is the same endpoint with `undo=1`. A browser try of the drag: the dev server with
  `--organised --calendar` and Playwright.
- **Files and downloads:** `GET /e/{id}.ics` is 404 for a gone or undated event, 405 `Allow: GET, HEAD`; `/calendar.ics` is 404 for a
  span with no dated event (a calendar needs a component) and the pages show its link only for a span with events. `GET /data/export`
  and `/api/v1/export` are one `Body::Chunked` producer; it outlives the route, so the backend gives an **owned** handle
  (`WebBackend::export()` is `Export::open(self)` for a `Clone` backend) and the firmware reads memos in batches of 8. A new
  `WebBackend` method of the export needs its firmware body and the fake's. `/data/export.tar` measures `DATA.JSON` in a first pass
  (`json_len`), then `restart()`s; a `DATA.JSON` shorter than measured is padded with spaces, longer or a changed recording ends the stream.
  The download's length is exact, `/data`'s `ArchiveSize` an estimate. Tests unpack the archive with `python3 -I` (script and output apart, under `/tmp/opencode`).
- **Crash records:** `GET /crashes` (linked from `/status`) and `GET /crashes.txt` read `WebBackend::crash_blob()` (the NVS key `crash.rec`) through `CrashLog::read`: a missing or unreadable blob is no records, never a page error; `core_dump_kept()` only says an open device has a dump, which the page never offers (it can hold keys). A new page of this kind joins `gate/first_run_tests.rs`'s `PATHS` and the secrecy sweeps' `PAGES`.
- **Updates:** the `update` Settings section reads `WebBackend::update_view()` only when it is shown (the other sections never wait for it); the page lists with core's `manifest::page_list` and never writes an asset address; a start is `update_pick` (the manifest's `fit` and `can_start`, said in words) then `update_start`, and a downgrade or the previous version starts only with `confirm=1`. New paths join `PATHS` and the sweeps' `PAGES` (`set_update_sample`).
- **The import:** the upload's route plans the checked file (`WebBackend::import_preview`) and keeps the plan in an
  `ImportHold` (one plan, a number never reused, `K_IMP_HOLD`, an injectable clock); `more.js` goes to `next`. The preview and apply are
  server-rendered HTML, so only the upload needs the script. **A preview is a read, an apply an event:** the firmware plans in
  `Web::app_read` and asks again every 250 ms for `K_WEB_IO_TIMEOUT` while the agenda loads (else 503), and sends `WebEvent::Import`
  through `request_within` (a megabyte record may take longer than `K_WEB_REPLY`). `ChangedSince`, an unknown or
  missing `plan` and an expired hold are one answer, 409 "The list changed. Preview again."; a refused card keeps the plan (503). The
  settings box exists only when the file holds settings, ticked only for `Mode::Restore`. **The file's words are `Html::text` only**;
  the checked file and the plan are `Packed` (core): a route never reads a record list into a `Vec` of records.
- **Secrecy sweeps:** `routes/tx/tests.rs` searches every page and answer for the transcription key and a transcript; a new page that shows a plan, a file's words or a calendar item adds its path to both sweeps' `PAGES`
  (`gate/secrecy_tests.rs`, `routes/outlet/secrecy_tests.rs`); the made token on its own page and the cookie in the login's
  `Set-Cookie` are the only places a secret may appear. `GET /data/import` is 405 `Allow: POST`. **The connections' sweep:** `routes/conn/secrecy_tests.rs` walks the group in every state (each pair of kinds, each failure word), the CalDAV set-up stages, the choose step, the back page with a code in its query, the finish and paste answers, and searches every head and body for the marked app password, client secret, code, a made state, the tokens, the verifier and an ICS key; the Connect `303`'s `Location` is the one place a state may be. A new page or post of the group is added to `Walk::pages`.

## Pages and assets
- `pages/strings.rs` holds every text of the page. **The literal test (`pages/mod.rs`):** a literal with letters outside a tag fails,
  so table entries carry their whole tag piece, `"<a href=\"/notes\">"`, never a bare path; comment and `#[…]` lines are skipped;
  `pages/strings/<area>.rs` is a directory the test does not scan, one file per area, re-exported by `strings.rs`.
- `pages/layout.rs` is the shell around every page: header with the section's A labels, the `BACK` link `data-back`, `Readouts` from
  `Status`, the rail `01 memos` … `07 settings` with `data-n` for the keys, the key legend
  `layout::LEGEND`, the battery readout linking `/status` (the only readout besides the clock and `INVERT` kept below `P_WEB_NARROW`).
  Dark by `data-theme="dark"`, the script turns it light. The keyboard rows are the elements with class `row` inside `main`
  (a link or a form); the script's cursor is the `cur` class; the legend test keeps the script's keys equal to `LEGEND`.
- **The edit card:** `card::over(page, body, close)` puts the card before the page's `</main>`; an entry's link is
  `<section>?<view>&edit=<id>` and each list route reads `edit` (`card_id`/`card_of`: 400 for no number, the section plus its `…Gone`
  notice for a missing entry); the page function of an entry is `layout(body)`, so the card renders the entry's `…_body`. The old
  `/e/{id}`, `/t/{id}`, `/p/{id}`, `/tag/{key}`, `/q/{id}` and their POSTs are unchanged. **Markup contract for `app.js`:**
  `div.cardwrap[data-card][data-close][data-unsaved]` holding `a.backdrop`, `dialog.editcard[open]` (`div.editbody`, `a[data-close-card]`);
  `assets/tests.rs` keeps the script's selectors equal to it; while a card is open the keyboard handler is off (`if (card) return`).
- **Drag in the week:** the grid carries `data-monday`/`data-step`/`data-hour-px`/`data-start-px`/`data-hold-ms`; the script
  finds a day's cell by its place among its band's cells (`.ad`, `.day`, `.due`, without the `.k` label) and the date from
  `data-monday`; **it posts a hidden form, never `fetch`** (the assets test bans it in `app.js`). `State::due_in` in `fake/tasks.rs`
  fills `due`: the fake keeps its own tasks.
- **Assets and budgets:** `assets` serves the page's files as `&[u8]` with `BuildId` as `ETag`, fonts immutable at `/assets/fonts/`; no
  icon sprite (the page is type and hairlines); `logo.svg` is a mask in the rail (both svgs are generated offline with the icon grids).
  `app.js` holds no text (a toast's text comes from the page). **Budgets (`assets/tests.rs`): `app.js` under 16 KiB, the
  text files 40 KiB, `more.js` `K_WEB_MORE_JS` (12 KiB), `more.css` `K_WEB_MORE_CSS` (6 KiB).** `app.js` and `style.css` are full:
  every later script or rule goes into `more.js` / `more.css` (linked by `layout_more`; a page that needs them uses it). Run the budget
  tests, never trust a remembered byte count.
- **The label font (`--mono`) has no tabular figures** (its `1` is narrower, no `tnum`; `tabular-nums` does nothing): a column
  beside changing digits needs a fixed box, as the memo row's `.len`.
- Host dev server: `cargo run -p nota-web --example dev_server --features fake -- 127.0.0.1:8080 [recordings] [--setup|--hotspot|--no-clock|--password|…]`.
  Screenshots: Playwright for Python through `uvx --from playwright python -I shots.py` with `executable_path` set to the cached
  headless shell (`~/.cache/ms-playwright/chromium_headless_shell-*/…/chrome-headless-shell`); the light theme by
  `add_init_script("localStorage.setItem('invert','1')")`.
- **Sub-projects:** `ProjectCard.parent`; the list is `backend::tree(cards)` (a parent's tile counts its live sub-projects' tasks, theirs stand below it in a `.fam` block, `.sub` tiles; an archived card is listed flat after the others) and links `more.css` (`layout_more`: add the page to the assets test's list when another page needs it); `POST /p/{id}/parent` (`parent` = a project number, empty = out) checks `parent_problem` against the cards first (self, `Inbox`, a sub-project, an archived parent, a project that has sub-projects) and the device again; a merge or delete of a parent lifts its sub-projects and says so; `FakeBackend::add_sub_project` sets one up.
- **Connections group:** `pages/conn.rs` (the group, in the Connections section above the outlet's; no CSS of its own), `routes/conn.rs` (`respond` before the table; `Action` also takes `caldav` and `choose`), `backend/conn.rs` (`ConnRow`, `FirstSync`; `WebBackend::{conn_rows, conn_remind, conn_first, conn_disconnect}`), `fake/conn.rs`. Every change is refused off the home network before the device is asked; a new form of the page needs a handler (the section test posts every form).
- **CalDAV set-up and choose:** `pages/conn_caldav.rs` (form + CalDAV note, progress page that reloads itself, causes, another host, the choice), `routes/conn.rs` (`Action::{Caldav, Choose}`), `WebBackend::{conn_setup, conn_setup_ask}` (`SetupAsk`/`SetupView` of `nota_core::connect`); the password is in the form's POST once and in no answer (the form comes back with address and user, never the password; `Debug` prints sizes). Fake: `script_conn_look`, `set_conn_setup`, `ConnOp::Probe` keeps the password as `Secret` (`***`).
- **Card section:** `/settings/card` (`SettingsSection::Card`), `pages/settings/card_crypt.rs` (section, the two questions, the code page, the mismatch and refusal pages), `routes/card_crypt.rs`, `backend/card_crypt.rs`, `fake/card_crypt.rs`; `WebBackend::{card_view, card_ask}` (core's `CardAsk`/`CardReply`). **The recovery code is in the one answer of `POST /settings/card/on` and in no other, and a typed tail is never echoed** (a mismatch page has no code: the page keeps none); new card paths join `PATHS` and the sweeps' `PAGES`.

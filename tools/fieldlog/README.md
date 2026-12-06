# Field log: file format and analyser

A `fieldlog` firmware build (debug class, never in a product image) writes two plain-text files to the SD card,
once per session (wake to sleep), from the `store` thread:

- `NOTA/TELEM.TXT`: one `T,` line per session (the old telemetry line, new fields appended).
- `NOTA/LOG/FLD_0001.LOG` (then `FLD_0002.LOG`): one block per session: optional `CRASH|` and `CRUMBS|` lines, an
  `S,` header, then `E,` event lines.

`python3 -I tools/fieldlog/analyse.py TELEM.TXT FLD_0001.LOG [FLD_0002.LOG ...] -o /tmp/fieldlog-report.md`
reads them (standard library; numpy is optional; `--timer-wake-s N` if the build armed another period than 1 800 s; `--build-id ID` names the commit the image carries as `build=`). Fixtures of a simulated day: `tools/fieldlog/tests/day/`
(written by `UPDATE_FIELDLOG=1 cargo test -p nota-sim --test field_day`; do not edit by hand) and of the `fl=4` day, `tools/fieldlog/tests/day4/`
(`UPDATE_FIELDLOG=1 cargo test -p nota-sim --features fieldlog --test field_day_v4`), and of the `fl=5` day, `tools/fieldlog/tests/day5/` (`day5content/` from a build with `fieldlog-content`:
`UPDATE_FIELDLOG=1 cargo test -p nota-sim --features fieldlog --test field_day_v5`, then the same with `--features fieldlog-content`). The analyser
reads `fl=2` to `fl=5` by the keys present; there is no version branch. **A session's lines may lie in two places** (`fl=5`, `flush=`): the
lines the `app` thread handed to the card before the session ended are `E,` lines only, in the newest file and **before** the session's
`S,` block (also in the file before it, when the block opened a new one); the analyser gives a group of `E,` lines to the `S,` block that
follows it with the same `boot=` (`merge_flushed`). A group with no such block (a crash, a card taken out) stays a block of its own.

## Grammar

One record per line, ASCII, fields `key=value` separated by commas; no value holds a comma, a space (except in the
`CRUMBS|` line and the `m=` text of a `warn` event, where `,` was replaced by `;`) or a newline. `na` means unknown.
A torn last line (power cut while writing) must be tolerated: skip a line that does not parse. Numbers are decimal.
Units are in the key: `_ms`, `_us`, `_s`, `_b` (bytes), `_mib`; `mv`/`vmin`/`vbat_*` are millivolts at the cell.

Two clocks: `utc` is Unix seconds (`na` while the clock is not set); `up` / `awake_ms` / `frame_ms` are the chip's
uptime in ms since the start of that session (the log clock). **The `utc` of a `T,` or `S,` line is the end of the
session**; the start is `utc - awake_ms/1000`. A session is identified by `(boot, utc)`; `boot` counts starts since the
last power-up (it restarts at 1 after a power-up or a reset to the product, and repeats then), so pair a `T,` line with
the `S,` header that has the same `boot` and `utc` (both files are written in the same moment; if `utc=na` pair them in
file order).

## `T,` line (TELEM.TXT)

The first 16 fields are the old telemetry line and keep their place: `boot, wake` (`power_on|button_a|timer|alarm|reset`),
`utc, awake_ms, vbat_start, vbat_end, rec_s, play_s, web_home_s, web_ap_s, req, net` (radio starts), `tx` (transcription
threads begun), `wake_short` (short wake cycles since the previous line), `frame_ms` (first frame on the panel,
chip uptime), `cap_ms` (first capture kept samples). Lines written by older builds stop there (no `fl`): the analyser
must read them too. The timer-wake line (`wake=timer`, about 0.2 s) has the old fields only, plus `rst`, `unexp` and `fl` (and from `fl=5` `drift`, `alm`, `for`, `uncov`, `build`, `fc`: the table below).

Then, in this order, for `fl=3` (the last field, the format version; `fl=2` lines of an older build have no `vf_`, `hp_n`, `hp_drop`; `fl=4` adds one row, below, and nothing else changes):

| Key | Meaning |
|-----|---------|
| `rst` | chip reset reason of this start: `power_on, deep_sleep, sw, panic, int_wdt, task_wdt, wdt, brownout, ext, unknown` |
| `end` | why the session ended: `idle, battery_low, unsupported, rearm`, or `none` (no sleep sequence ran) |
| `sw_ms` | ms from the sleep request to the end of the session (the sequence's waits); `na` without a sleep |
| `refused` | refused sleeps in this session; `restarts`: restarts after a refused sleep since the previous line |
| `alarm_plan` | UTC of the alarm the previous sleep armed (`na`); `alarm_next`: UTC the sleep of this session armed, `none`, or `na` |
| `alarm_off_s` | alarm wake only: UTC at the start minus `alarm_plan` in seconds |
| `unexp` | 1 = an unexpected wake (alarm wake with no armed alarm, or more than 120 s from it) |
| `vmin` | lowest cell voltage measured in the session; `pct`: percent the screen showed at the end (rounded to ten) |
| `heap0, heap1, heapmin, psram1` | internal heap free at the start and at the end, lowest ever (a lower bound, not a true minimum), PSRAM free at the end, bytes |
| `stk_<thread>` | smallest free stack seen, bytes; threads `main ui app store input audio stream net tx org web dns` (only those reported) |
| `v_<screen>` | per screen: `frames/render_max_us/render_sum_us/present_max_ms/present_sum_ms/full/partial`; screen names like `Home`, `Toast/Home`, `MemoDetail` |
| `vf_<screen>` | (`fl=3`) right after each `v_<screen>`: the render time in us of the **first** frame of that screen in the session, so the cold frame is apart from the steady ones |
| `g_rel_a, g_rel_b, g_hold` | press-to-picture time `count/p50_ms/max_ms` from the arrival of a button release (A, B) or of the tick that fires a long press, to the panel's `Done`; p50 is of the first 48 samples |
| `rec_lat` | recording start latency `count/p50_ms/max_ms`: from the press to the capture keeping samples |
| `ag_ms, ag_snap_b, ag_jrnl_b` | the agenda's load in ms, and the sizes of its snapshot and journal files |
| `slow` | slowest `store` command of the session `name:ms` (`na`) |
| `cap_n, cap_over, pool_low, wr_max_ms, stall, under` | captures, overruns, lowest free blocks of the pool, longest card write ms, card writes by duration `<=5/<=10/<=20/<=30/<=50/>50 ms`, playback underruns |
| `mount_n, mount_ms, mount_fail, card_out, card_in, free_mib, wr_b, rd_err, wr_err, io_err` | card mounts, longest mount ms, mount failures, removals, insertions, free MiB at the end, bytes written by captures, read / write / other errors |
| `radio_n, radio_s, radio_fail, tx_n, tx_fail, org_n, org_fail, tok_in, tok_out` | radio sessions, radio-on seconds, failed ones; transcription requests and failures; organising rounds and failures; tokens in and out (numbers the service reports) |
| `rec_n, play_n, del_n, web_n` | memos recorded (kept), playbacks, deletes, web-mode starts |
| `alerts, alert_later, alert_done, alert_dismissed, alert_none` | reminder alerts shown and how they were answered |
| `scr_<screen>`, `toast_<kind>`, `dlg_<kind>` | times each screen came on show, each toast kind and dialog kind appeared |
| `warn_n, warn_drop` | allow-listed warnings kept as `warn` events; dropped beyond the cap |
| `fl_ev, fl_drop, fl_ram, fl_b, fl_ms, fl_lost` | the logger's own cost: event lines kept and dropped, its RAM in bytes (the heap-step table included), the bytes and ms of the **previous** session's card write, blocks the previous writes could not keep |
| `hp_n, hp_drop` | (`fl=3`) heap-step lines kept in the block and readings dropped beyond the cap (48 ordinary and 16 new lows) |
| `tl_n, tl_drop, mark_n, poll_n, stk_n` | (`fl=4`, before `fl_ev`; `poll_n` was `hpp_n` in older builds) timeline entries kept and dropped beyond 256, markers set, poll lines written (`poll_n`, `fl=4`: the `hp` lines, apart from the `hp_n` of the step lines), stack-low lines kept |
| `drop, flush` | (`fl=5`, after `fl_lost`, before `fl`) `drop=<kind>:<n>;<kind>:<n>` what the session had no room for, by the `k=` of the line (event buffer) or record (`tx`, `radio`, …), **absent when nothing was dropped**; `;` and not the spec's comma, which would split the line; `flush=<n>` blocks of lines the `app` thread handed to the `store` before the end (every 256 lines or at three quarters of the 24 KiB buffer), 0 for none. A flushed block is lines only (`E,…`) in the newest `FLD_nnnn.LOG`, **before** the session's `S,` block: group by `boot=`. The files: 16 of 4 MiB, at the 17th the lowest-numbered goes and the numbering runs on |
| `fl` | format version: `3`; `5` (`fl=5`) in a build with the v4 and v5 lines (the `fieldlog` feature: the timeline, reminder, hotspot, PM, heap-cadence, marker and stack-low lines and the attempt and queue lines); `fl=5` is the last field of a session's `T,` line, but **not of a timer wake's**: that line is `…,rst,unexp,fl=5,drift,alm,for[,uncov],build,fc` (below) |
| `drift, alm, for, uncov` | (`fl=5`; **timer wakes only**, after `fl`) `drift` the clock chip's time (whole seconds) times 1000 minus the system time in ms, taken in `main` before anything set the clock (`na` when either is unknown; **under 1 000 ms in either direction is truncation**), `alm=0\|1` an alarm was armed in the chip, `for` its moment (`none`), and `uncov=1` only when the next pending reminder is more than 60 s in the past and no alarm wake took it. An older `fieldlog` build wrote `fl=4` (the same fields) |

## FLD log

`S,boot=<n>,utc=<end utc>,wake=<reason>,awake_ms=<n>` heads a session. A start after a crash puts these two lines
before its `S,`:

- `CRASH|boot=<n of the start that found the crash; the crashed start's own number is lost with its RTC memory>,rst=<reason>,ring=<valid|torn|absent>,total=<crumbs pushed>` and, when the core
  dump was read, `,task=,cause=,pc=<hex>,bt=<hex:hex:...>,dump=<ok|corrupted>` (`dump=none` otherwise).
- `CRUMBS|<up_ms>:<name> <up_ms>:<name> ...` the last (up to 32) events and effects of the crashed start, oldest first.

`E,boot=<n>,up=<ms>,k=<kind>,...` event lines, in this order of writing (not sorted by `up`):

| `k` | fields |
|-----|--------|
| `bat` | `what=rec|radio|rest`, `mv`: a battery point after a recording / a radio session, and the first reading of a session taken at rest (the radio, speaker and microphone off for a short rest; the reading the shown level can use, the frame's or the sleep entry's); a wake with no `rest` line had no rest reading |
| `card` | `what=out|in`: the card was lost / came back |
| `refuse` | `n`: a refused sleep (running count) |
| `alert` | `outcome=later|done|dismissed`, `press_ms`: reminder answered, time from the alert to the first press |
| `thr` | `what=render|heap|stack|awake`, `name`, `v`, `limit`: a threshold crossing (render over its limit, `limit` in us: 20 ms for every frame but the first frame of a session that begins with Home, which has 65 ms (a session's first view is the first one drawn); heap under 40 960 B, a stack under 512 B free, awake over 15 min with nothing busy) |
| `radio` | `reason=clock|web|hotspot|session|other` (the first message that started the radio thread: the boot clock sync, web mode on the home network, the hotspot or setup mode, a transcription/organising session), `join_ms`, `rssi` (of the last attempt), `tries`, `on_s` (the thread's life), `fail=ok|not_found|wrong_password|refused|no_address|timeout` |
| `sync` | `off_ms`: clock chip minus network time at a clock sync |
| `tx` | `bytes, ms, class`: a transcription request; `class` is `text` or `no-speech` (success), `transient`, `memo`, `service`, or a network class `net-*`, `source`, `cancelled` |
| `upload` | `bytes, of, ms, gap_ms, class`: the data file's upload to the page (`POST /data/import`): `bytes` the handler read from the connection, `of` the `Content-Length` the browser promised (0 when none), `ms` from the request's head to the end of the answer, `gap_ms` the longest wait of one read of the socket (many short waits are a slow link, a few of about the socket's read timeout a stall), `class` `ok` or `io` (the connection or the handler failed; the answer's status is not kept). The heap is read at its start and end (`heap` points `upload_begin`, `upload_end`). `reads` and `wait_ms`: the reads of the socket and the milliseconds they waited in all, so `ms - wait_ms` is the device's own time (parser, packing, the answer) and `wait_ms` the browser's or the link's; `ps`: the station's Wi-Fi power-save mode at the end (`none`, `min`, `max`, `n/a`); `rssi`: the access point's signal in dBm (`na` when not joined) |
| `upload_wait` | `at, ms`: one read of an upload's socket that waited a second or more: `at` the bytes the handler had read when the wait began, `ms` the wait. At most 8 an upload; each is followed by a `heap` step `upload_wait` (the internal heap when it ended) |
| `org` | `round, ms, class, ti, to`: an organising round; `class` is `answer` (success), `transient`, `incomplete` (cut at the output limit), `memo`, `schema`, `service` or a network class; `ti`/`to` the tokens the service reported |
| `tx`, `org` (`fl=5`) | **one line per attempt**, the failed ones too, made by the application's own events beside the platform's wire line above (which has `bytes`, `ms`, `class`): `m` memo number, `r` the part of the memo, 1-based (`tx`) or the round (`org`), `cl` outcome class (`text`, `no-speech`, `answer`, `transient`, `incomplete` (an organising answer cut at `max_output_tokens`; no `st`, `nk`, `rc`), `memo`, `schema`, `service`, `cancelled`), `st` the HTTP status (`0`: no answer came; `na`: the class carries none), `nk` the net kind of a failure that got no answer (`dns`, `connect`, `tls`, `cert-time`, `cert-verify`, `timeout`, `lost`, `no-memory`, `source`; `na` for an HTTP answer), `rc` its reach (`unreached`, `timed-out`, `answered`; `na` for no failure), `ms` from the sending effect to the answer on the executor's clock, `tx` the request's bytes where the application knows them (the organiser's body; `na` for an upload), `rx` the transcript's bytes of a `text` answer (else `na`), `n` the attempt's number in the session for the thread, `fs` the failed sessions in a row the memo's state line held when the request left (`na` when the application did not say; both steps say, the organiser at each request, `Note::Fails`); a `tx` attempt also has `hp`, `hv`, `hj`, `ha`: how many spelling hints of each kind the `tx` thread held when the request left (kept, after the duplicates and the cut of the total hint limit), `hp` the product's own names (2 once a session began the thread; 0 in older builds and for a thread that got none), `hv` the user's vocabulary, `hj` the project names, `ha` the projects' aliases (listed after every project name, so the cut takes them first; 0 when no project has one; no names, only counts; a line of an older build has no `hv` and none has `ha`). Two more shapes of the same kinds: `m=<memo\|na>,cl=ended,n=` a thread that ended under a session (its `Ended` came with a request in flight or without an `End` ordered), and `m,cl=commit,n=` (`org` only) the organiser's commit of that memo refused or too late |
| `tx`, `org` content (`fieldlog-content` builds only) | **last field of an attempt line:** `ttl="<title>"` (the memo's title as round 1 gave it this session, cut at 40 characters; `ttl=""` while this session knows none, as at every `tx` attempt of a memo not organised yet; also on the `cl=ended` and `cl=commit` lines). **Last field of the platform's wire line** (`bytes ms class`, `round ms class ti to`): `err="<message>"`, the service's `error.message` of a failed answer, cut at 120 characters, words with `sk-` replaced by `<key>`. In both values CR, LF and other control characters become `;`, a comma `;` and a quote `'`, so a line still splits at commas; `session fc=1` says the build has the switch. Never a transcript, a summary, a key, a password or a network name (the sweep of `field_day_v5.rs` runs both ways) |
| `q` | (`fl=5`) **a queue change**: `s=tx\|org`, `m` memo number, `ev=queued\|taken\|skipped\|aside\|back\|done\|failed`: put in the queue, started (*working*), left *working* for *queued* without an answer (passed over for the session; a retry follows), set aside (`aside`: for transcription, written when a memo's failed sessions reach the set-aside limit) and put back by hand (`back`: `RETRY` on the memo, or process again on the page; the memo is *queued* with a count of 0), *done* (transcribed; no speech; organised), failed for good |
| `alm` | (`fl=5`) **a reminder alarm**: `ev=planned\|fired\|missed`, `for` the moment the line is about (unix seconds; `none` for a planned alarm that clears the chip), `at` the clock's time when the line was made (`na` when the clock is not known yet). `planned`: the moment handed to the clock chip (once per boot when it is known, after every change and before every sleep); `fired`: a reminder came due and its alert is queued (at the alarm wake or while awake; the extra detail of the alert is the `rem` line); `missed`: found late at the agenda's look and marked without a tone |
| `off` | (`fl=5`) **a trigger that stayed offline**: `why=off\|nokey\|problem\|nonet\|battery\|saver\|nothing\|cooldown\|hotspot\|ending\|join`: the transcription's conditions in the order the session asks them (`TRANSCRIBE` off, no key, a service problem pending, no saved network, battery under the transcription minimum, battery saver, nothing queued for any work, the join cooldown, the hotspot, a session just ending) and `join` when a session started and its join failed |
| `date` | (`fl=5`) **one line per item the organiser made** (task due date, event start), from the checked answer: `m` memo number, `kind=explicit\|rel\|tomorrow\|day_after\|daypart\|weekend\|time\|dropped\|none` (a full date as said, a date worked out from a relative word, from "tomorrow" (`tomorrow`) or "the day after tomorrow" (`day_after`), a part of the day or a time with no date (its next occurrence), "the weekend", said but dropped by the check, nothing said), `off` the days from the recording's day to the resulting date (`na` without a date or a recording time; the moved day's when `sh=1`). `sh=1` (only when true) says the small hours moved the item one day back; `q=1` (only when true) says the item is a candidate of the small hours' question the check drafted (the commit can still decline it: a full memo, an item already on the list); items the small hours moved without it (`sh=1` and no `q=1`) are those of another word, beyond the question's candidate limit or of a memo with no room. No words of the memo |
| `conn` | (`fl=5`) **one line per connector turn**, written when the turn closes: `s` the row (1 Calendar, 2 Tasks), `kd=caldav\|microsoft\|google`, `rq` the requests the `tx` thread reported (`ConnReply::Wire`), `fl` those that did not end `ok`, `ms` their time added up, `b` the bytes on the wire, `n` the items read or changes sent, `tls` the internal heap a new TLS client took (`na` when the turn reused one). Numbers and words only; the run log's `Conn s=… op=… st=… cls=…` lines are the same requests one by one. No analyser value yet. |
| `warn` | `lvl=w|e`, `t=<log target>`, `m=<message cut at 120 characters>` |
| `wake` | (`fl=3`, one per full session, written after the other events; `up` is the awake time) the stages of the wake path in ms on the **log clock** (it starts at the chip's reset): `main` (reached `main`: the reset and the second-stage boot), `gate` (the wake gate decided), `nvs` (settings opened, reset request read), `bootrun` (`boot::run` returned), `card` (first successful mount), `list` (the card's list and the agenda's index read), `agenda` (the full agenda load ended), `ui` (the `ui` thread is up), `prepared` (panel rail and init done), `scene` (first scene built), `handed` (first present began), `done` (the panel finished the first frame); `na` for a stage the start did not pass; then the first frame's `render_us`, `present_ms` (the whole present) and `wave_ms` (the controller's own update inside it) |
| `heap` | (`fl=3`) `at=<point>`, `free`, `largest`, `min` (internal heap in bytes: free now, the largest free block, the allocator's lowest ever, a lower bound), `conn` (open page connections, only at `conn_open`), `live` (only on a step whose `min` is a new low under 40 960 B: what was running, `web`, `tx`, `org`, `cap`, `play`, `tls` joined by `+`, or `none`); `up` is the log clock. Points: `web_open`, `web_close`, `conn_open` (the server serves one request per connection, so this is a request in a worker), `upload_begin`/`upload_end` (the data file's upload, with `conn`), `upload_wait` (the end of a wait of a second or more inside it), `sess_join` (a station run ended), `sess_end` (the radio thread ends), `tx_begin`, `tx_end`, `org_begin`, `org_end`, `cap_start` (asked for, before the audio side starts), `cap_stop`, `play_start`. At most 48 ordinary lines and 16 new lows a session (`hp_n`, `hp_drop` in the session line), written after the `wake` line in the order taken. The low can fall between two points: `min` shows it at the next one |
| `tl` | (`fl=4`) the **timeline**: `i=<index of the first entry>`, `s=<dt>:<code>;…`: up to 32 entries a line, `up` is the time of the line's first entry, `dt` the ms since the entry before it in the line (0 for the first), so an entry's time is `up` plus the `dt` of the entries up to it; codes `v.<view>` (a screen came on show; names beyond 64 distinct ones are `other`) and `g.<A\|B\|C><S\|L>` (a gesture: button A, button B or the chord C, short or long). Then one closing line `end=1,n=<entries kept>,drop=<dropped beyond 256>`. Written after the event lines, in order; none for a session with no entry |
| `rem` | (`fl=4`) a reminder alert: `plan=<utc planned\|na>`, `shown_up=<up when the alert came on show>`, `off_ms=<shown minus planned, ms, signed\|na>`, `woke=alarm\|awake`, `outcome=<later\|done\|dismissed\|none>`. Only the first alert of an alarm wake has a plan (`woke=alarm`); an alert shown while awake is `plan=na,off_ms=na,woke=awake` (its planned moment is not kept). `off_ms` has the resolution of the wake's `utc` (one second) plus the ms since the executor's clock zero. The line waits for the answer: written at it, at the next alert, or with `outcome=none` at the end of the session; `up` is the time it was written |
| `hot` | (`fl=4`) the hotspot chosen as the fallback of web mode: `why=<no_saved\|none_found\|wrong_password\|refused\|timeout\|no_address>`, `nets=<saved networks>`, `j=<index>:<ms>:<word>;…` (one join tried per saved network, by index, never by name; `-` when none was tried). The words are the radio line's `fail=` words |
| `pm` | (`fl=4`) once a session at the first frame: `mhz` the CPU clock, `max`, `min` the power-management configuration's MHz, `ls=0\|1` light sleep, `cpu`, `apb`, `nols` the power-management locks held (CPU at maximum, APB at maximum, no light sleep); `cpu=?,apb=?,nols=?` when the dump could not be read |
| `hp` | (`fl=4`) the periodic heap line, while awake, never a wake of its own: `free`, `largest`, `min` as in `heap`; `up` on the log clock's grid of 30 s, at most 120 a session (`hpp_n`); `fl=5` writes `poll` instead |
| `poll` | (`fl=5`) the **poll** while awake, every 5 s from the `app` thread, never a wake of its own and none of the product build: `free`, `largest`, `min` as in `heap` (sampled by the timer), `mv` the cell in millivolts from one sample (`na` when the sensor failed), `mhz` the CPU clock, `st=<thread>:<free>/…` each thread's lowest free stack so far (the threads that reported; `na` before any did); `us=<n>` (only when measured) what taking the reading cost the `app` thread, in microseconds; `up` is the timer's moment; `poll_n` counts them. A poll that finds the `app` thread busy is one line for the missed periods, not several |
| `mark` | (`fl=4`) the user set marker `n` (1 to 99) from the `MARK` row of `ADVANCED ›` (this build only); the toast shows `MARK n` |
| `stk` | (`fl=4`) a new low of a thread's free stack under 4 096 B: `thr=app`, `free=<bytes>`, `ev=<the last event handled>`, `v=<the screen last drawn>`; at most 16 lines (`stk_n`) |
| `crash` | (every build) a crash record saved at this start, one line per record, `up` the start's: `utc` (unix seconds, `na` before the clock was set), `ver` the image's version, `reason` (`panic`, `exception:<EXCCAUSE>`, `int_wdt`, `task_wdt`, `wdt`, `brownout`), `at` (`file:line` of the Rust panic, `na` without one; the file is a source path ending in `.rs`, else `?`), `pcs` (up to 16 return addresses in hexadecimal joined by `:`, `na` without any; only addresses inside the chip's code; decode them with `tools/stack/` and the release's ELF). No message, no memory |
| `hw` | (`fl=4`) once a session, only the measures taken in it, `up` is the awake time: `codec_n`/`codec_ms` codec opens and the slowest (rail on to microphone gain set), `rf_full_n`/`rf_full_ms`, `rf_part_n`/`rf_part_ms`, `rf_fast_n`/`rf_fast_ms` panel refreshes by the waveform the panel used and the slowest whole present (rail on to rail off; a first frame is a full one), `tls_n`/`tls_b` new HTTPS clients and the most internal heap one took from its creation to its first request sent (bytes; a lower bound of the use: what other threads allocated meanwhile is in it) |

## What the analyser reports (`/tmp/fieldlog-report.md`)

Wakes per hour and by reason, with the activity totals (recordings, requests, rounds); the awake-time distribution; the
battery curve and the **standby figure**, which comes only from runs of timer wakes that follow each other directly
(consecutive boot numbers, nothing else ran, so the cell rests): `vbat_end` of the run's first line minus `vbat_start` of
its last, in mV/h and in mA by the slope of the battery curve at that voltage, with the 1 mV resolution as its +/-. There is no
awake slope and no gap table: a loaded reading sits 12 to 14 mV under the resting one, so a gap that ends in
a button wake mixes two states.

Screens: the verdict against the render limit (20 ms) uses the **mean** of all frames and the **median of the per-session
maximum**; the largest frame is shown as information (it is mostly the cold first frame of a wake). Views a session showed
in exactly two frames get a table of the larger and the smaller frame (derived from count, max and sum); lines of `fl=3`
add the table **first against later frames** from `vf_<view>` (first frame p50 and max, later frames' mean judged against
the render limit, how often a later frame was the largest, and the median first frame against its **first limit**: Home 65 ms,
every other view 20 ms; a Home that came after another screen is warm and far under it). With those
columns the verdict of the screens table is the median first frame against the first limit and the mean of the later
frames against the render limit; a log without `vf_` keeps the mean and the median of the maxima. The press-to-picture goals follow.

Wakes: per kind of wake the **stage table** of the `wake` event (each stage's time, its step since the stage
before it in the same session and its share of the first picture, `done`, with the first picture against its 2 s limit), then the first frame's render, present and waveform times.

Heap: sessions are grouped by their `heapmin` into **the radio floor** (the value most sessions share, reported once with its
count; the higher value on a tie), sessions near it or above it (within 1 KiB below), and sessions **more than 1 KiB below
it**. Only the last group is a finding (category `heap`, ranked first after crashes and unexpected wakes), each line quoted
with what the session did (`web_n`, `web_home_s`, `web_ap_s`, `rec_s`, `tx_n`, `org_n`, `req`); the limit 40 960 B still decides
the UNDER/above word, and a floor that is itself under the limit is one separate `low-margin` finding. `heap0` is one line
(its value, or where it differs); `heap0` minus `heap1` only for sessions awake 300 s or more. Then, from the `heap`
events, the steps in time order of the session with the lowest `heapmin` that has steps, the five largest falls of `free`
between two steps and the new lows by what was running. Stack minima follow.

Field log v4 (the part exists only when a file holds an `fl=4` session line or a v4 line, so the report of
an `fl=2` or `fl=3` log is unchanged): per session the **timeline** (every screen and gesture in order, seconds on the log clock,
with the entries read against the entries kept and dropped); the **reminders' table** (one row per `rem` line: the planned time,
the time shown, the difference the device logged (`off_ms`) and, as a cross-check, the difference of the two clocks, which has
the one second of the session line's `utc`; a session with no reminder has no row, and the part says `none` when no session has
one); the **fallback reasons** (one row per `hot` line with its joins, then a count by reason); the **heap over time** (per
session the `hp` lines' count, span, lowest, median and highest `free`, the lowest `min` and a sparkline of `free`); the
**markers** (each with the screen and the press the timeline had at that moment); the **stack lows** (each `stk` line, then the
lowest); and the CPU clock and locks at each first frame (a note when the sessions differ). A part with no line says `none`.

Field log v5 (the part exists only when a file holds an `fl=5` session line or a v5 line, so the report of an
older log is unchanged). One table or paragraph each: the **attempts per memo** (one row per step and memo with an attempt line, memos with a failed
attempt first: the outcomes in order `transient:503/answered > text`, the boots, the milliseconds on the application's clock; a `ttl` column when
the build had the content switch; the lines naming no memo, `cl=ended`, below; **the platform's wire lines (`bytes`, `class`, `round`, `ti`, `to`) and
the attempt lines are told apart by the key `cl` and never counted together**: the transcription table of section 10 reads the wire lines only); the
**queue history** (the path of each memo through each queue, memos with the same path in one row, **open at the end** where the last change is not
`done`, `failed` or `aside`); the **alarms** (one row per reminder moment: planned lines, then `fired`, **missed** or `open`, with the seconds
between the moment and the line, and the timer wakes with `uncov=1`); **why a trigger stayed offline** (`off` lines by `why`); the **date
resolutions** (`date` lines by kind); the **polls** (per session the `poll` lines read against `poll_n`, the lowest free heap and `min`, the first and
last `mv`, the CPU clocks seen, and the lowest free stack of each thread from the `st=` pairs); the **battery over the day and the night** (**a table of nights** made of the runs of
timer wakes in a row between 22:00 and 06:00 **UTC**, from the end of the first to the start of the last, with the cell at both ends, the
change and mV/h, or a sentence when the log has no night; then each
stretch of an hour or more between a session's end and the next start with the cell at both ends and mV/h, called *night* when its middle falls
between 22:00 and 06:00 **UTC**, as the log has no time zone; the awake sessions' first and last poll `mv`, taken under load and 12 to 14 mV under the
resting cell); **the clock's drift** (every timer wake's `drift`, `noise` under one second, and the change over the hours); and **the log's own
room** (`flush` blocks and `drop` by kind per session). Findings it adds (category `other`, except the first): a thread that ended under a session or a
refused commit (`failed-request`), reminders found missed, timer wakes with `uncov=1`, a drift of a second or more, `drift=na` at every timer wake, and
any `drop=`. `--values` also gives `alm_fired.count`, `alm_missed.count`, `uncov.count`, `clock_drift_abs_ms.max`, `tx_attempts.count`,
`org_attempts.count`, `fld_dropped.sum` and `fld_flush.sum`, none of them in a log without an `fl=5` session.

Capture: captures, `cap_over`, `under`, the pool low-water (wanted 3 of 5 or more), the longest card write, the write
histogram and the sessions that shared a wake with a radio session. Timer wakes: each against the armed period (1 800 s, or
`--timer-wake-s`) from the previous line's end, flagged `EARLY`/`LATE` over 5 %. The rest: resets and crashes; warnings by
target; radio sessions (join ms, RSSI, failures); transcription and organising timings (p50, p90, max) and the tokens;
reminders (planned against actual); card free space and errors; unexpected wakes; then a **ranked list of findings, each
quoting the lines that prove it**. Energy numbers are an **upper bound**: the field build keeps the RTC slow memory powered
in deep sleep and the logger has a cost of its own (`fl_*`); say so in the report.

## Values, `--values` and `--assert`

`analyse.py` keeps a registry (`REGISTRY`: name → `Value(name, unit, kind, source, extract)`) of named numbers read from the
logs; `devrun` takes its checks and its before/after table from it. `--values` writes `values.json` beside the report
(`-o`): every value the logs give with `unit`, `kind` (the tolerance: `time`, `heap`, `stack`, `size`, `awake`,
`none` = must be equal), `file` and `line` (the record that holds a min or max, the first that adds something to a sum;
`null` for a count of nothing or a supplied value) and `n`, the records that fed it. A value the logs lack is absent, never 0.
`--assert RUNFILE.toml` reads the run file's `[[check]]` tables (`value`, `op` one of `< <= == >= >`, `limit` a number) and
also writes `checks.md`: one row per check with the value found, `PASS`, `FAIL` or `FAIL no data` and the file:line, then the
verdict (PASS only when every check is PASS). Exit status 0 = PASS, 1 = FAIL, 2 = refused before anything is written (a value
outside the registry, an unknown op, key or limit, no `[[check]]` at all, an unreadable run file). `--extra NAME=VALUE[@SOURCE]`
supplies a value no log carries (`image_bytes`, from the size record); an unsupplied one is `FAIL no data`. The report is the
same with or without these options.

**A run log.** A file named `<TAG>_nnnn.LOG` (1 to 3 of `A-Z0-9`, not `FLD_`) is not read as
field-log lines: its `RESULT key=value` lines give the values `run.<key>` (a number; `true`/`false` count as 1/0; a key written twice keeps the
later line), kind `none`, no unit. With several such logs the last by name is used, and with `--build-id` only one whose `# build=` header names
that build (else the values are absent: `FAIL no data`). A run file may check any `run.<key>` (lowercase, digits, `_`); the report lists the
run logs read.

| Value | Read from | Kind |
|-------|-----------|------|
| `stk_<thread>.min` (the 12 threads) | `T,` `stk_<thread>`, lowest | stack |
| `heap_boot.min`, `heapmin.min` | `T,` `heap0`, `heapmin`, lowest (`heap_boot` is the heap free when the session started) | heap |
| `heap_session.min`, `heap_web.min` | `heap` steps from `sess_join` to `sess_end`, from `web_open` to `web_close` (to the session's end without a close): the lowest `free`, and a step's `min` only where it fell below the step before it; for `heap_web.min` the periodic `hp` lines (`fl=4`) between the same two steps count as steps (a session with no `web_open` step has no window, so its `hp` lines give no value) | heap |
| `tls_heap.max` | `heap` step `conn_open`: `free` of the step before minus its own, largest (a page connection, not the sync session's client) | heapuse |
| `first_frame_ms.max` | `wake` event `done`, every wake | time |
| `wake_to_home_ms.max` | `wake` event `done` of `wake=button_a` sessions | time |
| `join_ms.max` | `radio` event `join_ms` | time |
| `alarm_off_s.max` | `T,` `alarm_off_s`, signed | time |
| `awake_ms.<wake>.sum` (`power_on button_a timer alarm reset`) | `T,` `awake_ms` summed per kind of wake | awake |
| `idle_to_sleep_ms.max` | `T,` `sw_ms` | awake |
| `crash.count` | `CRASH|` blocks; unknown (no data) unless an FLD file was read | none |
| `refused.count`, `unexp.count`, `fld_lost.sum` | `T,` `refused`, `unexp`, `fl_lost`, summed | none |
| `image_bytes` | supplied with `--extra` | size |
| `alarm_off_abs_s.max` | `T,` `alarm_off_s` as a size: the alarm wake furthest from its plan, early or late (the signed `alarm_off_s.max` hides an early one) | time |
| `alert_shown_off_ms.max` | `rem` event `off_ms` (shown minus planned, signed, so an early alert is below zero and does not raise the maximum; only the first alert of an alarm wake has one) | time |
| `alert_shown_off_abs_ms.max` | `rem` event `off_ms` as a size, likewise | time |
| `cpu_mhz.first_frame` | `pm` event `mhz` of the **first** `pm` line in session order (`n` in `values.json` is the lines read); `checks.md` cites it; the report's PM table lists every session's | none |
| `pm_locks.first_frame` | the same line's `cpu` + `apb` + `nols`; no data when the dump was unreadable (`cpu=?`) | none |
| `pm_locks_cpu.first_frame`, `pm_locks_apb.first_frame`, `pm_locks_nols.first_frame` | the same line's three locks apart, so a lock that moves from one type to another is not hidden by the sum | none |
| `ls` | the same line's `ls` (1 = light sleep on) | none |
| `codec_start_ms.max` | `hw` event `codec_ms`, largest over the run | time |
| `refresh_ms.full.max`, `refresh_ms.partial.max`, `refresh_ms.fast.max` | `hw` event `rf_full_ms`, `rf_part_ms`, `rf_fast_ms`, largest over the run | time |
| `alm_fired.count`, `alm_missed.count` | (`fl=5`) `alm` lines with `ev=fired` / `ev=missed`; no data without an `fl=5` session | none |
| `uncov.count` | (`fl=5`) timer-wake `T,` lines with `uncov=1` | none |
| `clock_drift_abs_ms.max` | (`fl=5`) timer-wake `T,` `drift` as a size, `na` left out; under 1 000 ms is truncation | time |
| `tx_attempts.count`, `org_attempts.count` | (`fl=5`) `k=tx` / `k=org` lines with `cl=` (attempt lines; the platform's wire lines are not counted) | none |
| `fld_dropped.sum`, `fld_flush.sum` | (`fl=5`) session line `drop=` (all kinds) and `flush=`, summed | none |
| `q_lines.count`, `off_lines.count`, `date_lines.count`, `poll_lines.count` | (`fl=5`) the `q`, `off`, `date` and `poll` lines; no data without an `fl=5` session | none |
| `alm_planned.count` | (`fl=5`) `alm` lines with `ev=planned` | none |
| `poll_us.max` | (`fl=5`) `poll` `us`, largest: what the `app` thread spent taking one reading (the battery sample and the stack marks) | time |
| `timer_wakes.count`, `timer_drift.count`, `timer_alm.count` | (`fl=5`) timer-wake `T,` lines; those with a number in `drift`; those with `alm` | none |
| `awake_ms.timer.max` | `T,` `awake_ms` of the longest `wake=timer` session | awake |
| `build_mismatch.count` | (`fl=5`) `T,` lines whose `build=` is not `--build-id` (`devrun` passes the run's short commit); no data without the option | none |
| `tls_client_b.max` | `hw` event `tls_b`, largest over the run: the internal heap a new HTTPS client took (the sync session's) | heapuse |
| `scr_Workbench.sum`, `scr_Event.sum`, `scr_Dialog.sum`, `scr_MemoDetail.sum` | `T,` `scr_<screen>`, summed: how often the screen came on show | none |
| `play_n.sum`, `toast_cannot_play.sum` | `T,` `play_n` (playbacks) and `toast_cannot_play`, summed (a counter the line leaves out is 0, so the check `== 0` has data whenever a `T,` line exists) | none |
| `bench_partial.max`, `bench_partial.sum` | `T,` `v_Workbench`, the 7th number (partial refreshes of the screen): a scroll step is one, so is a bar step of the player and a press; the largest session and the total | none |
| `bench_present_ms.max` | `v_Workbench`, the 4th number: the slowest present of the screen in a session, in ms (a step's time to the panel, or a press's) | time |
| `press_a_ms.max`, `press_b_ms.max` | `T,` `g_rel_a` / `g_rel_b`, the 3rd number: the slowest press to picture of a session; the largest over the run | time |
| `bench_idle_to_standby_ms.min`, `bench_idle_to_standby_ms.max` | the timeline: per `v.Standby` entry that follows `v.Workbench` the ms since the last gesture entry before it, over the sessions: the screen's idle time to sleep as the user saw it (a scroll step is no gesture and no timeline entry); no data without a timeline | time |
| `q_aside_org.count`, `q_aside_tx.count`, `q_back_org.count`, `q_done_org.count` | `k=q` lines by `s=` and `ev=`: a memo set aside in organising (or in transcription), put back by hand, organised | none |
| `org_timed_out.count` | `k=org` attempt lines with `rc=timed-out` (the request ran into the request timeout) | none |
| `org_fs.max` | `k=org` attempt lines, the largest `fs`: the failed sessions in a row a memo's line held when a request left | none |
| `org_newer_in_timeout.count` | sessions in which an organising attempt timed out and a memo with a larger number was answered | none |
| `aside_back_done.count` | memos whose organising queue lines went `aside`, then `back`, then `done`, in log order | none |
| `awake_ms.all.max` | `T,` `awake_ms` of the longest session of any wake (a sync session is bounded) | awake |
| `toast_queued.sum` | `T,` `toast_queued`, summed: the toast `RETRY` shows (a counter the line leaves out is 0) | none |

A later feature's value is one `register(...)` call. `heapuse` is the kind of a heap a thing **takes** (the TLS heaps): it may be
2 KiB higher after the move, where `heap` (a floor) may be that much lower.

`--since-power-on` leaves out what an earlier image wrote before the run: every `T,` line and FLD block before the last
session of `boot=1` with `wake=power_on` (the first start of a flashed image: the counters in the RTC memory begin again), and the
crashes of those blocks; the report says how many. `devrun` always passes it (the board is woken to flash it, and that
session lands in `TELEM.TXT`, where its stack and awake time would stand in the before/after table). Without a power-on session
nothing is left out, so a run file that wants the start checks `awake_ms.power_on.sum`.

## The field day (about 24 hours of use, 15 minutes of work at the computer)

The build is the **field build** from `main`, not a release build: it keeps the RTC slow memory powered in deep sleep (the
standby current is an upper bound), wakes every 2 hours only to log the battery voltage (`telemetry-timer-wake`), and
writes the files above. It spends no API credits of its own, but the board holds your real key and `TRANSCRIBE` /
`ORGANISE` bill as in the product (about $0.0045 per minute of memo for the transcription): leave them on only if you
want that day's cost in the log, else switch them off on the page.

Before you start
  1. Card in the board with at least 1 GiB free. Copy the old logs off and clear them: in the terminal
     `udisksctl mount -b /dev/mmcblk0p1` then `set d (findmnt -n -o TARGET /dev/mmcblk0p1)` then
     `mkdir -p ~/fieldday-old; cp -r $d/NOTA/LOG ~/fieldday-old/; rm -f $d/NOTA/LOG/FLD_0001.LOG $d/NOTA/LOG/FLD_0002.LOG $d/NOTA/TELEM.TXT`
     then `udisksctl unmount -b /dev/mmcblk0p1`. (The recordings and the agenda stay.)
  2. Charge the board fully (USB), and note the battery percent on Home and the time.
  3. The board sleeps after 20 s: press A to wake it before flashing.
Run
  4. Terminal (the main checkout, on `main`): `cd <the repository checkout>; and . ~/export-esp.sh; and env NOTA_TELEMETRY_WAKE_S=7200 cargo +esp fw-run --features fieldlog,telemetry-timer-wake --locked`
     (about 5 minutes). Wait for `Flashing has completed`; the boot line says `microNOTA … (build <id>)`: the id must be the
     output of `git -C <the repository checkout> rev-parse --short=10 HEAD`, with no `+dirty`. CTRL+C ends the monitor.
  5. On the device or the page, enter what the reset left empty: the home network, the time zone and, if you want
     them, the transcription key; let the clock sync (Home shows the date). Do this once, then do nothing special.
  6. **Unplug USB** (USB hides the sleep path and the battery) and use the device as you would, for about a day: record
     memos at different times, play some, browse Tasks, Calendar and Questions, set a few reminders, use web mode once if
     you would, let it sleep between uses. **Do not flash it until step 8.**
  7. Write down, on paper, the clock time of anything odd: a slow screen, a missed press, a wake that should not have
     happened, a hang (end a hang with the reset button and note the time).
Afterwards
  8. Next morning: card out, into the computer, and one command block (fish):
     `udisksctl mount -b /dev/mmcblk0p1 -o ro; and set d (findmnt -n -o TARGET /dev/mmcblk0p1); and mkdir -p /tmp/field; and cp $d/NOTA/TELEM.TXT /tmp/field/; and cp $d/NOTA/LOG/FLD_0001.LOG /tmp/field/; and ls -l $d/NOTA/DATA > /tmp/field/data-listing.txt; and ls -l $d/NOTA/LOG >> /tmp/field/data-listing.txt; and udisksctl unmount -b /dev/mmcblk0p1`
     (a second file `FLD_0002.LOG` exists only after 4 MiB of events: copy it too if the listing shows it.)
  9. Only if the analysis finds a `CRASH|` line (the analysis tells you): press A, then
     `espflash read-flash 0x7F0000 0x10000 /tmp/field/coredump.bin` (`0x730000` before the app slot grew, `0x620000` on the first layout).
  10. Pass on: the percent and time at the start and at the end, and the notes of step 7.
If something differs: no `TELEM.TXT` after a day means the card was out of room (the log never writes below 4 MiB free)
or the build was not the field build (check the boot line's build id and that `fl=2` ends a line); a board that does not
sleep after step 6 shows nothing on the screen after 20 s: press A and report it.

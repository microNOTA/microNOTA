# tools/fakeservice: the LAN fake of the transcription service

A stand-in for `api.openai.com` on the local network so device runs never spend credits. Python 3 standard library and `openssl` only; no dependency is installed.

| File | What |
|------|------|
| `make_ca.sh` | writes a test CA and a server certificate with your LAN IP as SAN |
| `fakeservice.py` | the server: `POST /v1/audio/transcriptions`, `GET /v1/models`, `POST /v1/responses` |
| `orgfake.py` | the answers of `POST /v1/responses`: finds the memo's case in the evaluation set and builds the scripted answers |
| `schemacheck.py` | the stdlib JSON Schema subset checker both fakes use (a port of `validate.rs`): `check(schema, value)` returns the errors with their paths |
| `tests/` | unit tests of the checker, of `orgfake.py` and of `--timeout-memo` (`tools/check.sh --py`) |
| `outletfake.py` | `POST /outlet`, the user's n8n webhook: checks and records every outlet request, answers by script, compares audio with a WAV |
| `releasefake.py` | the release stand-in: GitHub's release list, the downloads with a 302 to a second port and certificate, `Range`, faults; see "The release stand-in" |
| `connfake.py` | Microsoft's sign-in and Graph: authorize, token and refresh, `calendars`, `calendarView/delta`, events, To Do lists and tasks, the LAN copy of the forwarding page, scripted failures, a request log; see "Microsoft's sign-in and Graph". Google's sign-in, token, refresh, revoke, `calendarList`, events and Tasks: see "Google's sign-in, Calendar and Tasks" |
| `make_releases.py`, `releases/` | builds the fixture releases into `releases/<tag>/` (not committed) from `releases/catalog.json` |
| `selftest.sh` | starts the server on `127.0.0.1` with a throwaway CA and checks every scenario with `curl --cacert` |
| `*.local.*` | the generated keys and certificates (git-ignored by the `*.local.*` line of `.gitignore`; never commit them) |

## Commands (fish-safe)

```fish
# 1. once per LAN address: the CA and the server certificate (your computer's IP on the home network)
ip -4 -br addr
tools/fakeservice/make_ca.sh 192.168.1.5

# 2. run the fake (port 8443, TLS; any non-empty bearer key is accepted unless --api-key / FAKESERVICE_KEY is set)
#    A firewall that drops 8443 makes the board's connect fail after 18.5 s: this computer's firewalld zone allows
#    8080, so device runs use --port 8080 and https://<LAN IP>:8080
python3 tools/fakeservice/fakeservice.py
python3 tools/fakeservice/fakeservice.py --port 8080 --api-key fake-key
python3 tools/fakeservice/fakeservice.py --scenario err_429_slow_down
python3 tools/fakeservice/fakeservice.py --map R0000123=err_500 --map R0000124=empty --api-key fake-key
python3 tools/fakeservice/fakeservice.py --control /tmp/opencode/fake.scn   # then: echo stall > /tmp/opencode/fake.scn
python3 tools/fakeservice/fakeservice.py --port 8080 --timeout-memo 2   # the 2nd memo runs into the client's timeout

# 3. the self-test (no files written here; prints one PASS/FAIL line per check)
tools/fakeservice/selftest.sh
```

Try it by hand (`ca.local.pem` is the test CA):

```fish
curl --cacert tools/fakeservice/ca.local.pem -H 'Authorization: Bearer fake-key' https://192.168.1.5:8443/v1/models
curl --cacert tools/fakeservice/ca.local.pem -H 'Authorization: Bearer fake-key' -F model=gpt-transcribe -F file=@memo.wav https://192.168.1.5:8443/v1/audio/transcriptions
```

## Which answer a transcription request gets

First match wins:

1. the request header `X-Fake-Scenario: NAME` (a test hook; the device never sends it)
2. `--map STEM=NAME`: the uploaded file name without its extension (`R0000123`), case-insensitive; repeat the flag. `--map nN=NAME`
   is the N-th transcription request in arrival order, a retry counted again (`n1=err_400_invalid_request`: the first
   upload is refused for good, the same memo's next upload goes on down this list); a stem's entry wins over it
3. the file name's stem when it is itself a scenario name (`err_500.wav`, as the self-test does)
4. `--seq a,b,c`: the n-th file name stem that uploads gets the n-th entry and keeps it on a retry, so a run of several memos
   needs no control file and no memo number (a memo already waiting on the card takes an entry too)
5. the first word of the `--control FILE`, read at every request: change the answer while the fake runs (`echo stall > FILE`);
   a missing file, an empty one or an unknown name changes nothing. It applies to every memo then queued, not to one file
6. `--scenario NAME` (default `text`)

A scenario is a **fixture** of `crates/core/src/transcribe/tests/fixtures/` (`NAME.http`; the list and what each covers is
in that directory's `README.md`; they are the same bodies `transcribe::answer` is tested with), a short alias, or a stall:

| Alias | Fixture |
|-------|---------|
| `text` / `empty` | `ok_text_fr` / `ok_empty_text` |
| `401` / `403` / `413` / `500` / `503` | `err_401_incorrect_key` / `err_403_region` / `err_413_too_large` / `err_500` / `err_503_overloaded` (with `Retry-After`) |
| `429-rate` / `429-slow-down` | `err_429_rate_limit` / `err_429_slow_down` (transient, `Retry-After`) |
| `429-quota` / `429-credit` / `429-org-spend` / `429-project-spend` / `429-org-usage` | the five no-credit 429s |
| `stall` | read the whole upload, then never answer (`--stall-secs`, default 600): the client's own timeout must end it |
| `stall-read` | read the first 4 KiB and stop; a small upload still fits the sockets' buffers, so the client finishes sending and the fake's own 60 s idle limit closes the connection (the client sees `Lost` after about 65 s, not its stall timeout) |
| `cut` | read the first `--cut-kib` KiB (default 256) of the upload, then close the connection with no answer: the client sees `Lost`, as on the field days for every request over 11 MB; `--map nN=cut` loses the N-th request only |
| `slow` | read the upload at `--slow-kbps` (default 16 KB/s: a 20 s memo takes 40 s), then answer `text`: a window to delete a memo in |
| `digest` | answer 200 with `{"text": "audio=<bytes> sha=<12 hex>"}`: the bytes and the SHA-256 of the file part after its 44-byte header, to check the parts of a long memo and their order in the stored transcript |
| `case-NNN` | answer 200 with `{"text": <the transcript of the evaluation set's case NNN>}`: the memo reaches the organiser with that text, see below |

**`--timeout-memo N`.** The N-th memo (from 1, repeatable: `--timeout-memo 2 --timeout-memo 4`) gets no answer,
to its transcription upload and to its organising requests alike, so the client's own timeout (300 s for
transcription and organising) ends every attempt; every other memo is answered as before. It beats all the rules above, `--map` and the header included, and
a retry of the memo times out again (a set-aside test needs that). The fake reads the whole request, then sleeps `--stall-secs`
(default 600, so it must stay above the client's timeout); the `request` line shows `timeout_memo=N`.
Memos are counted apart by the two endpoints: an **upload** is numbered by its file name stem in the order the stems first arrive
(the memo number `R0000123` is the file name); an **organising request** has neither file name nor memo number, so it is numbered
by its round-1 text in the order those first arrive (a retry sends the same text), and a follow-up or an answer belongs to the
latest round-1 memo. The 2nd upload and the 2nd round-1 memo are the same memo when the organiser's queue holds the memos in the
order they were transcribed (a run from an empty card); count the memos already waiting on the card, as for `--seq`.

`GET /v1/models` answers `--models-scenario` (default `models_200`) for a valid key and `models_401` otherwise.

## `POST /v1/responses`: the language model of the organiser

The organiser's three requests (round 1, the follow-up, an answer) get a scripted answer. Nothing is sent anywhere and no
credit is spent; the evaluation set (`tools/evalset/`) is read, never changed.

```fish
python3 tools/fakeservice/fakeservice.py --port 8080 --api-key fake-key \
    --map R0000123=case-001 --map R0000124=case-023 --org-map 023.follow_up=429-slow-down
python3 tools/fakeservice/fakeservice.py --org-scenario refusal             # every organising request is refused
python3 tools/fakeservice/fakeservice.py --org-control /tmp/opencode/org.scn   # then: echo stall > /tmp/opencode/org.scn
```

**Which memo a request is.** A request has no file name, so the fake finds the memo's case from the request: round 1 by its
transcript (and the recording time and the names, when two cases share a transcript), a follow-up by the phrases of its numbered
changes (when several cases have the same, the one whose round 1 came last). For a board run, give the memo a case's text
through the transcription: `--map R0000123=case-001` (the file name stem, as above) makes the memo's transcript the text of
case 001, and the organiser then gets case 001's recorded answer. A request that is no case (a memo of your own) gets a
valid answer that finds nothing, so a run never fails for want of a script.

**Which answer a request gets** (first match wins):

1. the request header `X-Fake-Scenario: NAME` (a test hook)
2. `--org-map KEY=NAME`, repeatable. `KEY` is a case id (`023`), `nN` (the N-th organising request since the start, counted
   from 1) or a round (`round1`, `follow_up`, `answer`); `KEY.ROUND` limits it to one round (`023.follow_up=429-rate`). Looked up
   in this order: `case.round`, `case`, `nN.round`, `nN`, `round`
3. the first word of `--org-control FILE`, read at every request (an unknown name or no file changes nothing)
4. `--org-scenario NAME` (default `recorded`)

| Script | Answer |
|--------|--------|
| `recorded` | the case's stored answer, byte for byte (`tools/evalset/answers/gpt-6-luna-none/NNN.round1.json`, `NNN.follow_up.json`), else `generic` |
| `generic` | 200, a valid answer that finds nothing: round 1 empty, a follow-up with an unmatched verdict per change, an answer round `drop` |
| `incomplete` | 200, status `incomplete` (`max_output_tokens`), the text cut in half |
| `refusal` | 200, completed, a `refusal` part instead of text |
| `bad-json` | 200, completed, the text is not JSON |
| `wrong-shape` | 200, completed, JSON of another shape (`{"result": ...}`) |
| `schema-400` | 400, `error.code` `invalid_json_schema` |
| `answer-resolve` / `answer-drop` / `answer-unclear` | an answer round's verdict: resolve (candidate 1), never mind, ask again (on another round the shape is wrong) |
| `delay` | `recorded` after `--org-delay-secs` (default 5) |
| `stall` | read the whole request, then never answer (`--stall-secs`): the client's deadline must end it |
| any fixture or alias | the transcription fixtures' errors, so every code the organiser classifies: `429-rate`, `429-slow-down`, `429-quota`, `429-credit`, `429-org-spend`, `429-project-spend`, `429-org-usage`, `500`, `503`, `401`, ... |

**`--org-shift-dates`.** The stored answers carry the dates of the day they were recorded (the cases are
2026-10-19 to 22). A board run on another day gets tasks in the past and "tomorrow" behind it. With the flag the fake moves
every date of a recorded **round-1** answer (`due_date`, `start_date`, `end_date`, `at_date`, `until_date`, `new_date`) by
**whole weeks**, the fewest that bring the case's recording day onto or after the day the request says it was recorded (its
`Recorded:` line): the weekdays stay right ("Friday" is still a Friday), nothing is in the past, and a case with no clock or
a request with none is served as stored. Follow-ups and answer rounds hold no dates. The log line gets `shift_days=N`. Off by
default: without it every answer is byte for byte the stored one. Explicit dates (case 013) move too: the flag is for board runs.

**A set of its own.** `--evalset-cases DIR --evalset-answers DIR` replace the evaluation set, so a board run can script memos that no case of the set covers (picked with `echo case-901 > FILE`). Two holes in such an answer are filled when it is served: `{{rec+6m:time}}`,
`{{rec+1h:date}}` (the request's own `Recorded:` time moved by that much, local; no hole without a clock) so a reminder "in six
minutes" is right at any hour, and `{{pick:milk}}` (the 1-based positions of the follow-up's candidates whose title holds the
word: the device offers the nearest items of the whole agenda, so no position is known beforehand). `answer-both` is an answer
round that resolves candidates 1 and 2 (`--org-map answer=answer-both`).

The organising requests are numbered in arrival order and the queue works the oldest memo first, so `--seq case-981 --scenario case-982 --org-map n1=stall --org-map n2=stall --org-map n4=stall` hangs the first memo's organising request in three sessions and answers the rest; `--map n1=err_400_invalid_request --scenario case-991` makes a memo's first upload fail for good, and processing it again gets the case.

There is no `stall-read` for this endpoint: a request is 2 to 13 KiB and fits the sockets' buffers, so the client has sent it
all before the fake could stop reading.

**What it checks.** `Authorization: Bearer` (and `--api-key`), `Content-Type: application/json`, a JSON object with `model` equal
to `--org-model` (`gpt-6-luna`), `store: false`, a developer and a user message, a strict `json_schema` format named
`memo_round1`, `memo_follow_up` or `memo_answer`, a reasoning effort and `max_output_tokens`; otherwise 400
`err_400_invalid_request` with the reason in the log.

**The answer is checked against the request's schema.** The request carries the strict `json_schema`
the device built; before an answer is served the fake checks it against that schema (`schemacheck.py`, the checker the outlet
uses). The scripts that are meant to fit are judged: `recorded` (and `delay`), `generic` and `answer-*`; `incomplete`, `refusal`,
`bad-json` and `wrong-shape` are broken on purpose, so the device's handling of them is the test, and are not judged. A mismatch
is logged once as `org-schema round=… case=… scenario=… at=$.tasks[0].title errors=N action=served|rejected` (`at` is the first
failing path, in the schema's own terms: never a value of the answer) and the `request` line gets `schema=ok|mismatch|unsupported`
(`unsupported`: the schema has a keyword outside the checker's subset, so nothing is said), `schema_at`, `schema_errors` and
`schema_action`. `--org-schema serve|reject` (default `serve`) says what a mismatch does: `serve` answers it anyway (the device's
own check is under test), `reject` answers the 400 `invalid_json_schema` of `schema-400`. Use `reject` to find a recorded answer
that a changed schema no longer fits; the stored answers of `tools/evalset/` all fit today's schemas (a unit test).

**The fallback.** A round-1 request is a case when its transcript, recording time and names are the case's; when
the transcript alone matches (other projects, another recording time: every board run on another day), it is the first case with
that transcript, and gets that case's answer instead of the generic empty one. `selftest.sh` sends such a request for case 032 and
fails when `Organiser.identify` loses that fallback; `tests/test_orgfake.py` covers it without a server.

**What it logs.** An `org-start round=… case=… len=… scenario=…` line when a request has been read, then one `request` line: the
request's `len` and `recv`, `round`, `case` (the id or `none`), `n` (its number), `scenario`, `input_bytes` (the user message),
`schema_bytes`, `model`, `effort`, `max_out`, `projects` and `tags` (how many names the request carries), `status`, `total_ms`.
**Never** the transcript, a title, a phrase or an answer. The transcription uploads gain `keywords=N kw=a,b` for their
`keywords[]` fields (the product's names, the vocabulary and the project names), and a `keywords[]` value with `<`, `>`, CR or LF, or more than
`--max-keywords` (50, the device's limit on the hints of one upload) gets 400 as the real service rejects it.

## `POST /outlet`: the user's n8n webhook

The outlet's requests (a delivery of events, a pull, a Send test, an audio upload) go to `https://<LAN IP>:<port>/outlet` on the
same port and certificate as the rest, so the `fake-service` build needs no new trust. Nothing leaves the
computer. The fake plays n8n: it checks what the device sent, writes a record, and answers the way a script says.

```fish
python3 tools/fakeservice/fakeservice.py --port 8080 --outlet-token fake-outlet-token \
    --outlet-commands docs/outlet/examples/pull_answer.every-op.json --outlet-script commands \
    --outlet-wav R0000123=/tmp/opencode/R0000123.WAV
python3 tools/fakeservice/fakeservice.py --outlet-control /tmp/opencode/out.scn    # then: echo 429 > /tmp/opencode/out.scn
```

| Option | Meaning |
|--------|---------|
| `--outlet-script NAME` | the answer when nothing more specific matches (default `ok`); the scripts are below |
| `--outlet-map KEY=NAME` | per request, repeatable: `KEY` is a kind (`delivery`, `pull`, `test`, `audio`), `nN` (the N-th outlet request since the start, from 1) or `kind.nN` (the N-th of that kind): `audio=500`, `n2=429`, `delivery.n3=drop`. Looked up in the order `kind.nN`, `nN`, `kind` |
| `--outlet-control FILE` | the first word is the script, read at every request (below `--outlet-map`; a missing file or an unknown name changes nothing) |
| `--outlet-token TOKEN` | the bearer token the device must send (or `$FAKEOUTLET_TOKEN`); without it any non-empty bearer passes. A request without the right token is answered 401 whatever the script says |
| `--outlet-commands FILE` | the answer body of the `commands` scripts (a `pull_answer.json` shape), read at every request, sent as it is |
| `--outlet-wav [MEMO=]FILE` | the bytes the `audio` part must have, for the memo `R0000123` (the `meta.memo`) or, without `MEMO=`, for any memo; repeatable. A memo without an entry is not compared (`audio_match: null`) |
| `--outlet-record FILE` | the record (default `tools/fakeservice/outlet.local.jsonl`, git-ignored by `*.local.*`); **emptied at start** so the request numbers begin at 1 |
| `--outlet-bodies` | also keep each JSON request body in the record (events hold the user's own text; off by default) |
| `--outlet-schemas DIR` | the format's schema files (default `docs/outlet/schema`) |
| `--outlet-retry-after N` / `--outlet-delay-secs S` / `--outlet-oversize-bytes B` | the `Retry-After` of the `429` script (1), the wait of `delay` (5), the size of `oversized` (100 000) |
| header `X-Fake-Scenario: NAME` | a test hook for curl; first in the order: header, `--outlet-map`, `--outlet-control`, `--outlet-script` |
| `--max-bytes`, `--stall-secs` | as above: a larger request gets 413 (recorded), the `stall` script holds this long |

| Script | Answer |
|--------|--------|
| `ok` | 200 `{"format":1}`: delivered, no commands |
| `no-content` | 204 without a body: delivered |
| `commands` | 200 with the `--outlet-commands` file, to a delivery or a pull; the batch **once**: when the request's `pull.after` already names the file's batch id the answer is plain `ok` (what n8n does when the device has applied it); anything else gets `ok` |
| `commands-again` | the same file whatever `pull.after` says (to see a batch applied twice) |
| `bad-commands` | 200 JSON whose `commands` fails the batch shape: an unreadable answer |
| `not-json` | 200 `text/plain`: delivered, the body is not read |
| `oversized` | 200, a valid batch longer than the answer limit (65 536 B): an unreadable answer by size |
| `408`, `429`, `500`, `503` | try again (`429` with `Retry-After`) |
| `429-long` | 429 with `Retry-After: 3600`, beyond any session |
| `401`, `403`, `404`, `410`, `413` | outlet problems |
| `drop` | the request is read and recorded, then the connection closes without an answer |
| `stall` | read and recorded, then never answered (`--stall-secs`): the device's stall timeout must end it |
| `delay` | `ok` after `--outlet-delay-secs` |

**What it checks.** A request that fails any of this is **recorded as failed (`valid: false` and the errors) and still answered**
by the script, so a device bug shows in the record and the exchange goes on. Headers: `X-Nota-Format: 1`, `X-Nota-Kind` one of the
four, `User-Agent` starting with `microNOTA/`, `Content-Type` `application/json` (audio: `multipart/form-data`). A JSON body: the
envelope against `docs/outlet/schema/request.json` (events apart), every event against `event.json`, `gap.json` or
`command_results.json` by its `kind`, `type` equal to `X-Nota-Kind`, no event id twice in a request, at most the body limit
(320 KiB). Audio: exactly the parts `meta` (against `audio_meta.json`) and `audio`, the file name equal to `meta.memo`, content type
`audio/wav`, and the bytes equal to the given WAV. The schema checker is a Python port of `crates/core/src/outlet/tests/validate.rs`
(the JSON Schema subset the files use); a keyword outside it stops the fake at start-up. The answer a `commands`-type script
sends is checked against `pull_answer.json` too (`answer_schema`).

**The record (`outlet.local.jsonl`).** One JSON line per request, written before the answer (a `drop` or `stall` is in it):

```json
{"n":1,"at":"2026-11-01T14:02:11Z","kind":"delivery","len":3213,"token":"match","type":"delivery","device":"nota-1a2b",
 "pull":true,"pull_after":"b-18","events":[{"id":"3f9a1c22-120","kind":"memo.recorded","source":"voice"},
 {"kind":"command.result","batch":"b-18","outcomes":["applied","stale"]}],"valid":true,"errors":[],"script":"ok",
 "status":200,"action":"send","answer_bytes":12}
```

`n` the request's number; `kind` the `X-Nota-Kind`; `token` `match`, `any` (no `--outlet-token`), `wrong` or `missing` (**never the token**);
`events` one entry per event (`id`, `kind`, `source`, `command`, `change`, `op`, a gap's `dropped`, a result's `batch` and `outcomes`;
never a title or a text); `valid` and `errors` (at most 20); `script` (`token` when the token decided, `too-large` over `--max-bytes`);
`status` (`null` for `drop` and `stall`) and `action` (`send`, `drop`, `stall`, `delay`); `answer_bytes`; for a batch answer
`answer_schema` (`ok`, `failed`, `not-json`) and `answer_errors`; `notes`. An audio request adds `memo`, `event`, `length_s`, `file`,
`parts`, `audio_bytes`, `audio_sha` (12 hex of the SHA-256) and `audio_match` (`true`, `false`, or `null` when no WAV was given for it).
The log line (stdout) has `kind n events token valid errors script status`, `audio_bytes` and `audio_match`, and never the token,
an event or a body.

## What it checks and logs

- **Authorization:** `Authorization: Bearer <key>`; with `--api-key` (or `$FAKESERVICE_KEY`) the key must be equal, else 401.
- **The upload:** a well-formed `multipart/form-data` with the closing boundary, a `model` field equal to `--model`
  (`gpt-transcribe`) and a `file` part; otherwise 400 `err_400_invalid_request` (the reason is in the log). More than
  `--max-bytes` (25 000 000 B) gets 413 without reading the rest.
- **TLS:** 1.2 or 1.3 with the server certificate signed by the test CA. Keep-alive is supported (HTTP/1.1; the device's
  `Connection: close` ends the connection after its answer).
- **Log (stdout), an `upload-start file=… len=…` line when an upload begins (so a power cut can be timed inside it), then one line per request:** time, method, path, scenario, status, `Content-Length`, bytes received, file name,
  model, parts, WAV header summary of the file part (`16000Hz/1ch/16bit/data=N`), `audio_bytes` and `audio_sha` (12 hex of the SHA-256 of the audio after the header), upload time and rate, total time, and per
  connection the TLS version, cipher and handshake time. **Never** the key, a request body or a transcript.

## The device side (built by later tasks)

The `fake-service` build of the firmware adds `ca.local.pem` to the IDF root bundle at build time;
it is built with the overlay that keeps the image inside the app slot:
`cargo +esp fw-run --config "$(tools/fake-sdkconfig.sh)" --features fake-service,dev-prefill,trace` (fish: `--config (tools/fake-sdkconfig.sh)`);
`dev-prefill` points `tx_service_url` at `https://<LAN IP>:8443`. The CA's subject is
`microNOTA fake service test CA`: that string must be absent from the release image (`tools/check.sh --grep-image absent`).
A server certificate is valid for 365 days and the CA for 825: run `make_ca.sh` again when they expire (the device build
picks up the new CA the next time it is built).

## The release stand-in

`releasefake.py` is GitHub's two hosts on the LAN, for the device's update look and download (standard library and `openssl`). The API port
(default 8444) answers `GET /repos/microNOTA/microNOTA/releases?per_page=N&page=M` in GitHub's shape (newest first, `Link: rel="next"`, a
request without `User-Agent` refused with 403) and `GET /microNOTA/microNOTA/releases/download/<tag>/<file>` with a 302 to the files port
(default 8445, its own certificate from the same test CA, CN `microNOTA release files`), a Location of about 500 bytes whose query token
the files port insists on. The files port answers `GET` and `HEAD` with `Range` (206, 416). The stand-in reads `--dir` (default `releases/`)
at every request, so a release folder can be added or removed while it runs.

```fish
python3 tools/fakeservice/make_releases.py                 # all six fixture releases (about 15 s; the development key and the IDF python env)
python3 tools/fakeservice/make_releases.py --only v0.2.0 --force --a-size 4400000
tools/fakeservice/make_ca.sh 192.168.1.5                   # once per LAN address (the same CA as the other fakes)
python3 tools/fakeservice/releasefake.py --files-host 192.168.1.5
python3 tools/fakeservice/releasefake.py --only v0.1.0,v0.2.0 --cut-at 1000000 --slow 100
```

| Fixture | Tag | What it is |
|---------|-----|------------|
| older preview | `v0.1.0-rc.0` | older than the 0.1.0-rc.1 of the development builds: the preview channel's downgrade (set `older`) |
| older | `v0.1.0` | the page's downgrade for a device on 0.2.0 or above |
| stable | `v0.2.0` | offered to a device on 0.1.0 |
| wrong board | `v0.2.1` | `manifest.json` names `other-board-v9` (edited after `make`, which refuses such an A) |
| old generation | `v0.2.2` | `data_generation` 0, below the device's 1 |
| crashes | `v0.2.3` | the synthetic A holds the word `CRASH-BEFORE-HEALTHY`; a real one that stops before its healthy start is given with `--app-image v0.2.3=FILE` |
| pre-release | `v0.3.0-rc.1` | the preview channel's |

Faults, for the downloads of `--fault-file` (default `FIRMWARE.BIN`, `*` = all): `--cut-at N` (the first `--cut-count` responses, default 1, stop
after N body bytes: resume with `Range`), `--slow KBPS`, `--bad-hash` (the byte at size/2 flipped, same size), `--ignore-range` (200 with the
whole body). `--only TAGS` lists some releases. Every release is a real `manifest.py make` result (`--signer test`, signed by the
development key, verified before the manifest edit), but the synthetic images do not boot: a run that installs one needs real builds
(`--app-image`, `--updater-image`; `tools/devrun/relimages.py` makes them). The redirect names the host the API request used (or `--files-host`), so a board needs the LAN IP in both
the certificate and the redirect: pass `--files-host <LAN IP>` (devrun passes the host of `fake.local.toml`). Not done: a different DNS name for the files host (the board resolves only IPs
here). `devrun` starts this server for a run file's `[fakes] release`. The tags `v0.1.0-rc.0`, `v0.2.0` and `v0.3.0-rc.1` are what a device on 0.1.0-rc.1, the development builds' version, is offered: the preview channel lists `v0.1.0-rc.0` as the older release the page installs after the downgrade confirmation.

## Microsoft's sign-in and Graph (`connfake.py`)

`fakeservice.py` serves Microsoft's endpoints on its own TLS port (one origin for both hosts: `/{tenant}/oauth2/v2.0/token` and
`/v1.0/me/…` are told apart by path) and, with `--conn-http-port N`, the browser's two pages on a plain-`http` port, because a browser
does not trust the test CA. The shapes are the reference pages' reading, provisional until the recordings of M7, and match
`crates/sim/src/connect/graph.rs` (`FakeGraph`). The module's docstring lists every path, option and failure.

```fish
python3 tools/fakeservice/fakeservice.py --port 8080 --conn-http-port 8081 --ms-redirect http://192.168.1.5:8081/connect/
python3 tools/fakeservice/fakeservice.py --port 8080 --conn-http-port 8081 --conn-auto allow --conn-fault refresh=invalid_grant*1
python3 tools/fakeservice/fakeservice.py --conn-control /tmp/opencode/conn.ctl   # then: echo 'view=410' > /tmp/opencode/conn.ctl
```

**What the `fake-service` build of the firmware must use** (the plain `http` address is the
browser's only contact with the stand-in and carries no device secret):

| Setting | Value |
|---------|-------|
| token and Graph base (both Microsoft hosts) | `https://<LAN IP>:8080` (the TLS port; the test CA verifies it) |
| authorize address | `http://<LAN IP>:8081/{tenant}/oauth2/v2.0/authorize` (the browser's port) |
| `redirect_uri` | `http://<LAN IP>:8081/connect/` (the LAN copy of the forwarding page; pass the same to `--ms-redirect` to have the stand-in refuse any other) |
| client id | any text, unless `--ms-client` names one; no client secret (a public client refuses one; `--ms-secret` makes it confidential) |

The LAN copy of the forwarding page applies this rule: the `state`'s address (after the first `.`) must be a `.local` name of
at most 63 characters or an RFC 1918 IPv4 literal, else it explains and goes nowhere; it then `location.replace`s
`http://<address>/connect/back?<query unchanged>`. The device's own rule (a `nota*.local` name or a private literal) is stricter on
what it puts into the `state`. A user who wants to see that case closes the step by hand: the page's address bar is what is pasted.

**Sign-in.** Without `--conn-auto` the authorize address shows a page (the account, the scopes asked, four links: *Allow*, *Deny*,
*Admin consent required*, *Sign-in required*); `--conn-auto allow|deny|admin|login` answers at once. A request that is no valid code
flow (no S256, `response_type` other than `code`, a fragment, an unregistered client or redirect) is a `400` page and never a redirect;
a scope outside `openid profile email offline_access Calendars.ReadWrite Tasks.ReadWrite` comes back as `invalid_scope`, so a sign-in
that asks for more than the calendar and the tasks is caught. Tokens: a code is good once for its `redirect_uri` and PKCE verifier;
`--ms-rotation strict` (default), `lenient` or `absent` says what a refresh does to the refresh token.

**Scripted failures** (`--conn-fault TARGET=NAME[*COUNT]`, the control file, the `X-Fake-Conn` header; first match wins): `ok`,
`invalid_grant`, `invalid_client`, `consent`, `admin`, `401`, `403`, `404`, `410`, `412`, `413`, `429`, `500`, `502`, `503`, `504`,
`oversized` (valid, over the body limit), `garbage`, `redirect`, `cut`, `lost` (applied, no answer), `fail` (nothing done). Targets:
`any`, `api`, `token`, `redeem`, `refresh`, or a route (`view`, `create`, `patch`, `tasksdelta`, …). The control file also takes
`revoke-grants` (every refresh is `invalid_grant` while the line is there).

**The request log** `--conn-record` (default `connfake.local.jsonl`, emptied at start, git-ignored): one line per request with the
route, the path without its query, the query's parameter names, the status, the fault and whether a bearer was sent: never a code, a
state, a verifier, a token or a body. `tests/test_connfake.py` (the `py` step) starts it for real and checks every endpoint, every
failure with its control, the forwarding page's script under `node`, and that the log holds no secret; one test takes the PKCE check out
of the stand-in and demands that the verifier test then fails.

## Google's sign-in, Calendar and Tasks (`connfake.py`)

The same module and the same two ports as Microsoft's part (the sign-in on `--conn-http-port`, everything else on the TLS port), the same request
log, the same failure scripts and the same `--conn-seed` (the default seed holds a primary calendar with two events, a read-only holiday calendar
and a task list with a task). The shapes are `FakeGoogle`'s (`crates/sim/src/connect/google.rs`): the reference pages' reading of
Google's endpoints, provisional until M7; the `py` step's tests pin them. The module's docstring lists every path.
One origin serves oauth2.googleapis.com, www.googleapis.com and tasks.googleapis.com, so the stand-in has no answer to "which host serves Tasks": both Calendar and Tasks answer under the same base.

```fish
python3 tools/fakeservice/fakeservice.py --port 8080 --conn-http-port 8081 --g-redirect http://192.168.1.5:8081/connect/
python3 tools/fakeservice/fakeservice.py --port 8080 --conn-http-port 8081 --conn-auto calendar     # the user grants Calendar only
python3 tools/fakeservice/fakeservice.py --conn-fault g-events=fullsync*1 --conn-fault g-refresh=invalid_grant*1
python3 tools/fakeservice/fakeservice.py --conn-control /tmp/opencode/conn.ctl   # then: echo 'google-revoke-grants' > /tmp/opencode/conn.ctl
```

**What the `fake-service` build of the firmware must use for Google** (not wired yet: Google's arms are still to be added to the endpoints table):

| Setting | Value |
|---------|-------|
| token endpoint (instead of `https://oauth2.googleapis.com/token`) | `POST https://<LAN IP>:8080/token` |
| revoke endpoint (instead of `https://oauth2.googleapis.com/revoke`) | `POST https://<LAN IP>:8080/revoke` |
| Calendar base (instead of `https://www.googleapis.com/calendar/v3`) | `https://<LAN IP>:8080/calendar/v3` |
| Tasks base (instead of the Tasks host) | `https://<LAN IP>:8080/tasks/v1` |
| authorize address (instead of `https://accounts.google.com/o/oauth2/v2/auth`) | `http://<LAN IP>:8081/o/oauth2/v2/auth` (the browser's port) |
| `redirect_uri` | `http://<LAN IP>:8081/connect/` (the LAN copy of the forwarding page; `--g-redirect` makes the stand-in refuse any other) |
| client id and secret | any client id unless `--g-client` names one; a `client_secret` only when one is stored (`--g-secret` makes redeem and refresh need it; without it one that is sent is accepted and its field name is in the log) |

The authorize request needs `access_type=offline` to get a refresh token (the device sends it with `prompt=consent`). Differences from Microsoft's
part that a client meets: a **refresh never answers a new refresh token** (`--g-rotation strict|lenient` model a server that does); a revoke is `200`
with an **empty body**; the redirect carries `scope`, the scopes the user left ticked (`--conn-auto calendar|tasks`, or the page's links: a row
signed in for one service meets `403 insufficientPermissions` on the other); an event is made with the **client's own id** (5 to 1 024 characters of
`0-9a-v`, `409 duplicate` also for a cancelled event) while a task has **no client id**; `timeMin`/`timeMax`/`updatedMin` need an RFC 3339 offset;
`updatedMin` is inclusive and always tells cancelled events; a list asks `singleEvents=true` when the calendar holds a series; a task's `due` keeps
its date and drops the time; a task done in Google's own app is `hidden`; an unmodelled query name is `400`.

**Scripted failures** are Microsoft's list plus `409`, and three names for Google only (`rate`: `403 rateLimitExceeded` without `Retry-After`,
`userrate`, `fullsync`: `410 fullSyncRequired`); `429` and `503` carry `Retry-After` (`--conn-retry-after`). Targets: `google` (every Google
request), `g-api`, `g-token` (redeem, refresh and revoke), or a route: `g-redeem`, `g-refresh`, `g-revoke`, `g-calendars`, `g-calendar`,
`g-events`, `g-create`, `g-event`, `g-patch`, `g-delete`, `g-lists`, `g-list`, `g-tasks`, `g-addtask`, `g-task`, `g-taskpatch`, `g-taskdelete`.
The user taking the access back in their account is the control file's `google-revoke-grants` (a refresh is `invalid_grant` "Token has been
expired or revoked.", the API `401`, for as long as the line is there). Options: `--g-client`, `--g-secret`, `--g-redirect`, `--g-rotation`,
`--g-account`, `--g-fields honour|ignore|refuse` (a `fields` mask), `--g-empty-pages N` (every list starts with N empty pages that carry a
`nextPageToken`). The log's token and revoke lines also name the form fields, never their values. `tests/test_connfake_google.py` has four
must-fail cases: a stand-in without the PKCE check, without `If-Match`, whose revoke ends nothing, and that rotates when it should not.

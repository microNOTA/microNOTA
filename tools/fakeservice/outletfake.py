# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The outlet of the LAN fake: `POST /outlet`.

Stands in for the user's n8n webhook so a board run never needs a real one. Pure functions and
one small stateful class; `fakeservice.py` owns the sockets, the TLS context and the log. Python 3 standard
library only.

What a request is checked against (a request that fails is recorded as `valid: false` with the errors; the
exchange itself is never failed for it, so a device bug shows up in the record and not as a mystery 400):

  headers   `X-Nota-Format: 1`, `X-Nota-Kind` (delivery, pull, test, audio), `User-Agent: microNOTA/…`, the
            `Content-Type` of the kind
  JSON      the envelope against `docs/outlet/schema/request.json`, every event against `event.json`, `gap.json`
            or `command_results.json` by its `kind`, `type` equal to `X-Nota-Kind`
  audio     a multipart body of a `meta` part (`audio_meta.json`) and an `audio` part (`R0000123.WAV`,
            `audio/wav`) that is byte for byte a WAV given with `--outlet-wav`

The checker is `schemacheck.py`, a port of `crates/core/src/outlet/tests/validate.rs` (the JSON Schema subset the files
use); a keyword outside that subset stops the fake at start-up, so it never ignores one silently.

The answer comes from a script; the token is checked first and a request without
the right one is answered 401 whatever the script says. Nothing here puts the token in the record or the log.
"""

import datetime
import hashlib
import hmac
import json
import re
import threading
from pathlib import Path

from schemacheck import SchemaError, check, lint, type_of

HERE = Path(__file__).resolve().parent
SCHEMA_DIR = HERE / "../../docs/outlet/schema"

PATH_OUTLET = "/outlet"
FORMAT = 1
KINDS = ("delivery", "pull", "test", "audio")
BODY_JSON_MAX = 320 * 1024  # the device's limit on a body
ANSWER_MAX = 64 * 1024  # the device's limit on an answer
ERRORS_MAX = 20
FILES = ("request", "event", "gap", "command_results", "audio_meta", "pull_answer")

# The answers: a status, a header, or what the connection does. Any other name is refused at start-up.
SCRIPTS = (
    "ok",  # 200 {"format":1}: delivered, no commands
    "no-content",  # 204 without a body
    "commands",  # 200 with --outlet-commands (a delivery or a pull); the batch once: not after `pull.after` names it
    "commands-again",  # the same, whatever `pull.after` says
    "bad-commands",  # 200 JSON whose `commands` fails the batch's shape: an unreadable answer
    "not-json",  # 200 text/plain: delivered, the body is not read
    "oversized",  # 200 a valid batch longer than the answer limit (--outlet-oversize-bytes)
    "408",
    "429",  # with Retry-After --outlet-retry-after
    "429-long",  # Retry-After 3600: beyond any session
    "500",
    "503",
    "401",
    "403",
    "404",
    "410",
    "413",
    "drop",  # read the whole request, record it, then close without an answer
    "stall",  # read the whole request, then never answer (--stall-secs)
    "delay",  # `ok` after --outlet-delay-secs
)
STATUS_SCRIPTS = {
    "408": (408, "request timeout"),
    "429": (429, "too many requests"),
    "429-long": (429, "too many requests"),
    "500": (500, "internal error"),
    "503": (503, "unavailable"),
    "401": (401, "unauthorized"),
    "403": (403, "forbidden"),
    "404": (404, "not found"),
    "410": (410, "gone"),
    "413": (413, "payload too large"),
}
COMMAND_SCRIPTS = ("commands", "commands-again")


def load_schemas(directory):
    """`{name: schema}` for the files the fake checks; SchemaError (or OSError) when one cannot be used."""
    schemas = {}
    for name in FILES:
        path = Path(directory) / f"{name}.json"
        try:
            schemas[name] = json.loads(path.read_text(encoding="utf-8"))
        except ValueError as error:
            raise SchemaError(f"{path}: {error}") from error
        try:
            lint(schemas[name])
        except SchemaError as error:
            raise SchemaError(f"{path}: {error}") from error
    return schemas


# --- A request ---------------------------------------------------------------------------------------


def summary(event):
    """What the record keeps of one event: its id and kind and the few keys that say what happened."""
    if not isinstance(event, dict):
        return {"bad": type_of(event)}
    keep = {
        k: event[k]
        for k in ("id", "kind", "source", "command", "change", "batch", "dropped")
        if k in event
    }
    data = event.get("data")
    if isinstance(data, dict) and isinstance(data.get("op"), str):
        keep["op"] = data["op"]
    if "op" in event:
        keep["op"] = event["op"]
    results = event.get("results")
    if isinstance(results, list):
        keep["outcomes"] = [r.get("outcome") for r in results if isinstance(r, dict)]
    return keep


def event_schema(event):
    kind = event.get("kind") if isinstance(event, dict) else None
    return {"gap": "gap", "command.result": "command_results"}.get(kind, "event")


def inspect_json(schemas, body, kind, info, errors):
    try:
        data = json.loads(body)
    except ValueError as error:
        errors.append(f"body is not JSON: {error}")
        return
    if not isinstance(data, dict):
        errors.append(f"body is {type_of(data)} where object")
        return
    events = data.get("events")
    envelope = dict(data, events=[]) if isinstance(events, list) else data
    errors.extend(check(schemas["request"], envelope))
    if data.get("type") != kind:
        errors.append(
            f"$.type {json.dumps(data.get('type'))} differs from X-Nota-Kind {kind}"
        )
    info["type"] = data.get("type")
    info["device"] = data.get("device")
    pull = data.get("pull")
    info["pull"] = isinstance(pull, dict)
    info["pull_after"] = pull.get("after") if isinstance(pull, dict) else None
    info["events"] = []
    seen = set()
    for i, event in enumerate(events if isinstance(events, list) else []):
        info["events"].append(summary(event))
        errors.extend(
            f"events[{i}]: {e}" for e in check(schemas[event_schema(event)], event)
        )
        ident = event.get("id") if isinstance(event, dict) else None
        if isinstance(ident, str):
            if ident in seen:
                errors.append(f"events[{i}]: id {ident} twice in one request")
            seen.add(ident)


def inspect_audio(schemas, body, content_type, parse_multipart, wavs, info, errors):
    match = re.search(r"boundary=(?:\"([^\"]+)\"|([^;\s]+))", content_type)
    if not match:
        errors.append("audio without a multipart boundary")
        return
    try:
        parts = parse_multipart(
            body, (match.group(1) or match.group(2)).encode("ascii", "replace")
        )
    except ValueError as error:
        errors.append(f"malformed multipart: {error}")
        return
    names = [p["name"] for p in parts]
    info["parts"] = names
    if names != ["meta", "audio"]:
        errors.append(f"parts {names} where ['meta', 'audio']")
    meta = next((p for p in parts if p["name"] == "meta"), None)
    audio = next((p for p in parts if p["name"] == "audio"), None)
    memo = None
    if meta is not None:
        try:
            data = json.loads(body[meta["start"] : meta["start"] + meta["size"]])
        except ValueError as error:
            errors.append(f"meta is not JSON: {error}")
        else:
            errors.extend(f"meta: {e}" for e in check(schemas["audio_meta"], data))
            if isinstance(data, dict):
                memo = data.get("memo")
                info.update(
                    {k: data.get(k) for k in ("memo", "event", "length_s", "device")}
                )
    if audio is None:
        return
    blob = body[audio["start"] : audio["start"] + audio["size"]]
    info["audio_bytes"] = len(blob)
    info["audio_sha"] = hashlib.sha256(blob).hexdigest()[:12]
    info["file"] = audio["filename"]
    if audio["type"] != "audio/wav":
        errors.append(f"audio part is {audio['type']} where audio/wav")
    stem = Path(audio["filename"] or "").stem
    if isinstance(memo, str) and stem != memo:
        errors.append(
            f"audio file name {audio['filename']} differs from meta.memo {memo}"
        )
    expected = wavs.get(memo if isinstance(memo, str) else None, wavs.get(""))
    info["audio_match"] = None if expected is None else expected == blob
    if expected is not None and expected != blob:
        errors.append(
            f"audio differs from the given WAV ({len(blob)} B against {len(expected)} B)"
        )


def inspect(schemas, headers, body, parse_multipart, wavs):
    """What the request is: `info` for the record, `errors` for what the format forbids."""
    errors = []
    kind = headers.get("X-Nota-Kind", "")
    if kind not in KINDS:
        errors.append(f"X-Nota-Kind {kind!r} is none of {', '.join(KINDS)}")
    if headers.get("X-Nota-Format") != str(FORMAT):
        errors.append(
            f"X-Nota-Format {headers.get('X-Nota-Format')!r} where '{FORMAT}'"
        )
    if not headers.get("User-Agent", "").startswith("microNOTA/"):
        errors.append("User-Agent does not start with microNOTA/")
    content_type = headers.get("Content-Type", "")
    info = {"kind": kind if kind in KINDS else "?"}
    if kind == "audio":
        if not content_type.startswith("multipart/form-data"):
            errors.append("audio is not multipart/form-data")
        inspect_audio(schemas, body, content_type, parse_multipart, wavs, info, errors)
    else:
        if not content_type.startswith("application/json"):
            errors.append("Content-Type is not application/json")
        if len(body) > BODY_JSON_MAX:
            errors.append(f"body of {len(body)} B over the body limit {BODY_JSON_MAX}")
        inspect_json(schemas, body, kind, info, errors)
    return info, errors


# --- An answer -------------------------------------------------------------------------------------------


class Answer:
    """What to send: a status with headers and body, or an action (`drop`, `stall`) with none."""

    def __init__(
        self,
        status=None,
        body=b"",
        headers=(),
        action="send",
        content_type="application/json",
    ):
        self.status = status
        self.body = body
        self.headers = list(headers)
        self.action = action
        self.content_type = content_type
        self.schema = None  # for a JSON body that should be a command batch: ok, failed or not-json
        self.errors = []


def json_answer(status, data):
    return Answer(status, json.dumps(data, separators=(",", ":")).encode())


def ok_answer():
    return json_answer(200, {"format": FORMAT})


def judge_batch(schemas, answer):
    """Marks `answer` with how its body fits the command batch's shape (`pull_answer.json`)."""
    try:
        data = json.loads(answer.body)
    except ValueError:
        answer.schema = "not-json"
        return answer
    answer.errors = check(schemas["pull_answer"], data)[:ERRORS_MAX]
    answer.schema = "failed" if answer.errors else "ok"
    return answer


def oversized_answer(schemas, size):
    head = b'{"format":1,"commands":{"batch":"b-big","items":[{"id":"a","op":"create","item":"task","fields":{"title":"'
    tail = b'"}}]}}'
    pad = max(size - len(head) - len(tail), 0)
    return judge_batch(schemas, Answer(200, head + b"x" * pad + tail))


def build(script, kind, pull_after, schemas, args, notes):
    """The answer of `script` to a request of `kind`; `notes` collects what the record should say about it."""
    if script in STATUS_SCRIPTS:
        status, text = STATUS_SCRIPTS[script]
        answer = json_answer(status, {"error": text})
        if status == 429:
            seconds = 3600 if script == "429-long" else args.outlet_retry_after
            answer.headers.append(("Retry-After", str(seconds)))
        return answer
    if script == "no-content":
        return Answer(204, b"")
    if script == "not-json":
        return Answer(200, b"accepted\n", content_type="text/plain")
    if script == "bad-commands":
        return judge_batch(
            schemas,
            json_answer(
                200, {"format": FORMAT, "commands": {"batch": "b-bad", "items": "none"}}
            ),
        )
    if script == "oversized":
        return oversized_answer(schemas, args.outlet_oversize_bytes)
    if script in ("drop", "stall"):
        return Answer(action=script)
    if script == "delay":
        return Answer(200, ok_answer().body, action="delay")
    if script in COMMAND_SCRIPTS and kind in ("delivery", "pull"):
        return commands_answer(script, pull_after, schemas, args, notes)
    return ok_answer()


def commands_answer(script, pull_after, schemas, args, notes):
    try:
        raw = Path(args.outlet_commands).read_bytes() if args.outlet_commands else None
    except OSError as error:
        raw = None
        notes.append(f"--outlet-commands unreadable: {type(error).__name__}")
    if raw is None:
        notes.append("script needs --outlet-commands")
        return ok_answer()
    answer = judge_batch(schemas, Answer(200, raw))
    try:
        batch = json.loads(raw)["commands"]["batch"]
    except (ValueError, KeyError, TypeError):
        batch = None
    if script == "commands" and batch is not None and batch == pull_after:
        notes.append(f"batch {batch} is done: plain ok")
        return ok_answer()
    return answer


# --- The server's side ----------------------------------------------------------------------------------


def pick_script(args, header, control, kind, n, k, known):
    """First match wins: the header, `--outlet-map`, the control file, `--outlet-script`."""
    mapped = [
        args.outlet_map[key]
        for key in (f"{kind}.n{k}", f"n{n}", kind)
        if key in args.outlet_map
    ]
    for candidate in (header, *mapped[:1], control):
        found = known(candidate) if candidate else None
        if found:
            return found
    return args.outlet_script


def parse_map(items):
    pairs = {}
    for item in items:
        key, sep, name = item.partition("=")
        if not sep or not key:
            raise ValueError(f"--outlet-map {item!r}: expected KEY=NAME")
        pairs[key.lower()] = name
    return pairs


def parse_wavs(items):
    """`--outlet-wav [MEMO=]FILE`: the bytes each memo's audio must have (`""` is any memo's)."""
    wavs = {}
    for item in items:
        memo, sep, path = item.partition("=")
        if not sep:
            memo, path = "", item
        wavs[memo] = Path(path).read_bytes()
    return wavs


def token_state(header, expected):
    """`missing`, `wrong`, `match`, or `any` (no token set: any non-empty bearer passes)."""
    if not header.startswith("Bearer ") or not header[7:].strip():
        return "missing"
    if expected is None:
        return "any"
    return "match" if hmac.compare_digest(header[7:].strip(), expected) else "wrong"


class Outlet:
    """The counters and the record file of one running fake."""

    def __init__(self, args, schemas):
        self.args = args
        self.schemas = schemas
        self.lock = threading.Lock()
        self.count = 0
        self.per_kind = {}

    def numbers(self, kind):
        """`(n, k)`: this request's number, and its number among the requests of its kind."""
        with self.lock:
            self.count += 1
            self.per_kind[kind] = self.per_kind.get(kind, 0) + 1
            return self.count, self.per_kind[kind]

    def record(self, entry):
        line = json.dumps(entry, separators=(",", ":"), ensure_ascii=False)
        with self.lock, open(self.args.outlet_record, "a", encoding="utf-8") as out:
            out.write(line + "\n")


def body_of(body):
    """A request body for the record under `--outlet-bodies`: its JSON, else its text."""
    try:
        return json.loads(body)
    except ValueError:
        return body.decode("utf-8", "replace")


def now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

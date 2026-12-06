#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The LAN fake of the transcription service.

Answers the two requests of the device on the local network, over TLS with a certificate signed by
the local test CA (make_ca.sh), so device runs never spend credits:

  POST /v1/audio/transcriptions   parses the multipart upload, checks `model`, answers by scenario
  GET  /v1/models                 200 or 401 by the expected key
  POST /v1/responses              the language model of the organiser, scripted: see orgfake.py
  POST /outlet                    the user's n8n webhook: the outlet's deliveries, pulls, tests and audio,
                                  recorded to `outlet.local.jsonl` and answered by script: see outletfake.py

Python 3 standard library only. Logs sizes and timings, never a body, a transcript or the key.

Which answer a transcription request gets (first match wins):
  1. the request header `X-Fake-Scenario: NAME` (a test hook for curl)
  2. `--map STEM=NAME` for the uploaded file name without its extension (`R0000123=err_500`), or `--map nN=NAME` for the
     N-th transcription request in arrival order, a retry counted again (`n1=err_400_invalid_request`)
     (`--seq a,b,c`: the n-th file name seen gets the n-th entry)
  3. the file name's stem, when it is itself a scenario name (`err_429_slow_down.wav`)
  4. the first line of the `--control FILE`, read at every request (change the answer while it runs)
  5. `--scenario NAME` (default `text`)
  `--timeout-memo N` overrides all of these for the N-th memo: it gets `stall`, in the organising requests too
A scenario is a fixture of crates/core/src/transcribe/tests/fixtures/ (`NAME.http`: status line,
headers, blank line, body), a short alias (`text`, `empty`, `401`, `429-rate`, ...), or one of
  stall        read the whole upload, then never answer (the client's timeout must end it)
  stall-read   read the first 4 KiB, then stop reading (the upload itself stalls)
  slow         read the upload at `--slow-kbps` (a long window to delete a memo in), then answer `text`
  cut          read the first `--cut-kib` KiB of the upload, then close the connection without an answer (the client
               sees `lost`: the field days' loss of every request over 11 MB); `--map nN=cut` loses the
               N-th request only, so a part of a long memo is lost once and its retry is answered
  digest       answer 200 with a text that names the audio of the part: `audio=<bytes> sha=<12 hex>`
               (SHA-256 of the file part after its 44-byte header), so the parts of a long memo and their
               order can be checked in the stored transcript
  case-NNN     answer 200 with the transcript of the evaluation set's case NNN: the memo then
               reaches the organiser with a text that `POST /v1/responses` answers with the case's
               recorded answer
The organising requests choose their answer the same way, with `--org-scenario`, `--org-map`, `--org-control`
and the header (orgfake.py has the scripts; `--org-schema serve|reject` says what an answer that breaks the request's
own schema does), and so do the outlet's, with `--outlet-script`, `--outlet-map`,
`--outlet-control` and the header (outletfake.py has the scripts).
Microsoft's sign-in and Graph are served on the same port by connfake.py (its docstring has the paths, the scripted
failures and the `--conn-*` and `--ms-*` options), and the browser's two pages on `--conn-http-port` without TLS; Google's sign-in, token,
revoke, Calendar and Tasks are served the same way (`--g-*` options).
"""

import argparse
import hashlib
import hmac
import json
import os
import re
import ssl
import sys
import threading
import time
from email.parser import BytesHeaderParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import connfake
import orgfake
import outletfake

HERE = Path(__file__).resolve().parent
FIXTURES = HERE / "../../crates/core/src/transcribe/tests/fixtures"
PATH_TRANSCRIBE = "/v1/audio/transcriptions"
PATH_MODELS = "/v1/models"
PATH_RESPONSES = orgfake.PATH_RESPONSES
KEYWORD_BAD = ("<", ">", "\r", "\n")
HEAD_PROBE = 4096
READ_CHUNK = 64 * 1024
HANDSHAKE_TIMEOUT = 10.0
DRAIN_MAX = 32 * 1024 * 1024

ALIASES = {
    "text": "ok_text_fr",
    "empty": "ok_empty_text",
    "401": "err_401_incorrect_key",
    "403": "err_403_region",
    "413": "err_413_too_large",
    "500": "err_500",
    "503": "err_503_overloaded",
    "429-rate": "err_429_rate_limit",
    "429-slow-down": "err_429_slow_down",
    "429-quota": "err_429_insufficient_quota",
    "429-credit": "err_429_credit_balance_exhausted",
    "429-org-spend": "err_429_org_spend_limit",
    "429-project-spend": "err_429_project_spend_limit",
    "429-org-usage": "err_429_org_usage_limit",
}
SPECIAL = ("stall", "stall-read", "slow", "digest", "cut")
SLOW_PIECE = 4096

_log_lock = threading.Lock()


def log(event, **fields):
    line = " ".join(
        [time.strftime("%H:%M:%S"), event] + [f"{k}={v}" for k, v in fields.items()]
    )
    with _log_lock:
        print(line, flush=True)


class Fixture:
    def __init__(self, status, headers, body):
        self.status = status
        self.headers = headers
        self.body = body


def load_fixtures(directory):
    fixtures = {}
    for path in sorted(Path(directory).glob("*.http")):
        raw = path.read_bytes()
        head, _, body = raw.partition(b"\n\n")
        lines = head.decode("utf-8").split("\n")
        match = re.fullmatch(r"HTTP/1\.1 (\d{3})", lines[0])
        if not match:
            raise ValueError(f"{path.name}: bad status line {lines[0]!r}")
        headers = []
        for line in lines[1:]:
            name, _, value = line.partition(":")
            headers.append((name.strip(), value.strip()))
        if body.endswith(b"\n"):
            body = body[:-1]
        fixtures[path.stem] = Fixture(int(match.group(1)), headers, body)
    if not fixtures:
        raise ValueError(f"no fixtures in {directory}")
    return fixtures


def parse_multipart(body, boundary):
    """The parts of a multipart/form-data body as dicts; ValueError describes a malformed one."""
    delim = b"--" + boundary
    if not body.startswith(delim + b"\r\n"):
        raise ValueError("body does not start with the boundary")
    parts = []
    pos = len(delim) + 2
    while True:
        head_end = body.find(b"\r\n\r\n", pos)
        if head_end < 0:
            raise ValueError("part without a header end")
        message = BytesHeaderParser().parsebytes(body[pos:head_end])
        content_start = head_end + 4
        next_delim = body.find(b"\r\n" + delim, content_start)
        if next_delim < 0:
            raise ValueError("part without a closing boundary")
        parts.append(
            {
                "name": message.get_param("name", header="content-disposition"),
                "filename": message.get_param("filename", header="content-disposition"),
                "type": message.get_content_type()
                if "content-type" in message
                else None,
                "start": content_start,
                "size": next_delim - content_start,
            }
        )
        after = next_delim + 2 + len(delim)
        tail = body[after : after + 2]
        if tail == b"--":
            if body[after + 2 :] != b"\r\n":
                raise ValueError("data after the closing boundary")
            return parts
        if tail != b"\r\n":
            raise ValueError("bad boundary line")
        pos = after + 2


def describe_wav(blob):
    """`16000Hz/1ch/16bit/data=N` for a canonical 44-byte WAV header, else `bad`."""
    if (
        len(blob) < 44
        or blob[0:4] != b"RIFF"
        or blob[8:12] != b"WAVE"
        or blob[36:40] != b"data"
    ):
        return "bad"
    channels = int.from_bytes(blob[22:24], "little")
    rate = int.from_bytes(blob[24:28], "little")
    bits = int.from_bytes(blob[34:36], "little")
    data = int.from_bytes(blob[40:44], "little")
    return f"{rate}Hz/{channels}ch/{bits}bit/data={data}"


def read_control(path):
    """The first word of a control file, or "" when there is none or it is unreadable."""
    if not path:
        return ""
    try:
        words = Path(path).read_text().split()
    except OSError:
        return ""
    return words[0] if words else ""


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 8

    def __init__(self, address, args, fixtures, tls, evalset, outlet, conn=None):
        super().__init__(address, Handler)
        self.conn = conn
        self.args = args
        self.fixtures = fixtures
        self.tls = tls
        self.evalset = evalset
        self.organiser = orgfake.Organiser(evalset)
        self.outlet = outlet
        self.stopping = threading.Event()
        self.seq_names = list(args.seq)
        self.seq_given = {}  # file name stem -> the sequence entry its first request took
        self.seq_lock = threading.Lock()
        self.upload_order = orgfake.MemoOrder(args.timeout_memo)
        self.org_order = orgfake.MemoOrder(args.timeout_memo)
        self.uploads = (
            0  # transcription requests so far: `--map nN=NAME` answers the N-th
        )
        self.uploads_lock = threading.Lock()

    def next_upload(self):
        """The number of this transcription request in arrival order (1 for the first; a retry counts again)."""
        with self.uploads_lock:
            self.uploads += 1
            return self.uploads

    def seq_scenario(self, stem):
        """The `--seq` entry of this stem: the n-th stem seen gets the n-th entry, a retry gets the same one."""
        with self.seq_lock:
            if stem not in self.seq_given and self.seq_names:
                self.seq_given[stem] = self.seq_names.pop(0)
            return self.seq_given.get(stem, "")

    def finish_request(self, request, client_address):
        peer = client_address[0]
        wrapped = None
        if self.tls is not None:
            started = time.monotonic()
            try:
                request.settimeout(HANDSHAKE_TIMEOUT)
                wrapped = self.tls.wrap_socket(request, server_side=True)
            except (ssl.SSLError, OSError) as error:
                reason = getattr(error, "reason", None) or type(error).__name__
                log("tls-failed", peer=peer, reason=reason)
                return
            log(
                "tls",
                peer=peer,
                version=wrapped.version(),
                cipher=wrapped.cipher()[0],
                handshake_ms=round((time.monotonic() - started) * 1000),
            )
        try:
            Handler(wrapped or request, client_address, self)
        finally:
            if wrapped is not None:
                wrapped.close()

    def handle_error(self, request, client_address):
        error = sys.exc_info()[1]
        log("connection-error", peer=client_address[0], error=type(error).__name__)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 60

    def log_message(self, format, *args):  # noqa: A002 (the stdlib's name)
        pass

    # --- plumbing -------------------------------------------------------------------------

    def send_fixture(self, name, close=False):
        fixture = self.server.fixtures[name]
        self.send_response(fixture.status)
        for header, value in fixture.headers:
            self.send_header(header, value)
        self.send_header("Content-Length", str(len(fixture.body)))
        if close:
            self.send_header("Connection", "close")
            self.close_connection = True
        self.end_headers()
        self.wfile.write(fixture.body)
        return fixture.status

    def send_plain(self, status, text):
        body = (text + "\n").encode("ascii")
        self.send_response(status)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.close_connection = True
        self.end_headers()
        self.wfile.write(body)
        return status

    def known(self, name):
        name = ALIASES.get(name, name)
        if name in self.server.fixtures or name in SPECIAL:
            return name
        return name if self.server.evalset.has_case(name) else None

    def org_known(self, name):
        name = ALIASES.get(name, name)
        return name if name in self.server.fixtures or name in orgfake.SCRIPTS else None

    def authorized(self):
        header = self.headers.get("Authorization", "")
        if not header.startswith("Bearer ") or not header[7:].strip():
            return False
        expected = self.server.args.api_key
        return expected is None or hmac.compare_digest(header[7:].strip(), expected)

    def cut_upload(self, probe, length):
        """Reads the upload up to `--cut-kib` KiB and drops the connection with no answer (`cut`)."""
        limit = min(length, self.server.args.cut_kib * 1024)
        received = len(probe)
        while received < limit:
            chunk = self.rfile.read(min(READ_CHUNK, limit - received))
            if not chunk:
                break
            received += len(chunk)
        log("upload-cut", recv=received, len=length)
        self.close_connection = True

    def sleep_stall(self):
        deadline = time.monotonic() + self.server.args.stall_secs
        while time.monotonic() < deadline and not self.server.stopping.is_set():
            time.sleep(0.5)
        self.close_connection = True

    # --- GET /v1/models ---------------------------------------------------------------------

    def do_GET(self):
        started = time.monotonic()
        path = self.path.split("?", 1)[0]
        if connfake.owns(path):
            return self.microsoft()
        fields = {"method": "GET", "path": path}
        if path != PATH_MODELS:
            fields["status"] = self.send_plain(404, "not found")
        elif not self.authorized():
            fields["scenario"] = "models_401"
            fields["status"] = self.send_fixture("models_401")
        else:
            override = self.known(self.headers.get("X-Fake-Scenario", ""))
            fields["scenario"] = override or self.server.args.models_scenario
            if fields["scenario"] == "stall":
                self.sleep_stall()
            else:
                fields["status"] = self.send_fixture(fields["scenario"])
        fields["total_ms"] = round((time.monotonic() - started) * 1000)
        log("request", **fields)

    # --- POST /v1/audio/transcriptions ------------------------------------------------------

    def microsoft(self):
        """Microsoft's sign-in and Graph (connfake.py), on this port with the test CA."""
        connfake.serve(self, self.server.conn)

    do_PATCH = do_DELETE = microsoft

    def do_POST(self):
        started = time.monotonic()
        if connfake.owns(self.path):
            return self.microsoft()
        fields = {"method": "POST", "path": self.path.split("?", 1)[0]}
        try:
            if fields["path"] == PATH_RESPONSES:
                self.organise(fields)
            elif fields["path"] == outletfake.PATH_OUTLET:
                self.deliver(fields)
            else:
                self.transcribe(started, fields)
        finally:
            fields["total_ms"] = round((time.monotonic() - started) * 1000)
            log("request", **fields)

    def reject(self, fields, scenario, reason=None):
        """Answer without reading the rest of the upload."""
        fields["scenario"] = scenario
        if reason:
            fields["reason"] = reason.replace(" ", "_")
        fields["status"] = self.send_fixture(scenario, close=True)
        self.drain(fields.get("len", 0))

    def drain(self, length):
        """Discard the unread upload (up to DRAIN_MAX): closing on unread data makes the kernel
        reset the connection, and the client may then never see the answer."""
        left = min(length, DRAIN_MAX)
        while left > 0:
            chunk = self.rfile.read(min(READ_CHUNK, left))
            if not chunk:
                break
            left -= len(chunk)

    def transcribe(self, started, fields):
        args = self.server.args
        if fields["path"] != PATH_TRANSCRIBE:
            fields["status"] = self.send_plain(404, "not found")
            return
        length = self.headers.get("Content-Length")
        if length is None or not length.isdigit():
            fields["status"] = self.send_plain(411, "Content-Length required")
            return
        length = int(length)
        fields["len"] = length
        if not self.authorized():
            return self.reject(fields, "err_401_incorrect_key")
        if length > args.max_bytes:
            return self.reject(fields, "err_413_too_large", f"over {args.max_bytes} B")
        match = re.search(
            r"boundary=(?:\"([^\"]+)\"|([^;\s]+))", self.headers.get("Content-Type", "")
        )
        if not match or not self.headers.get("Content-Type", "").startswith(
            "multipart/form-data"
        ):
            return self.reject(
                fields, "err_400_invalid_request", "not multipart/form-data"
            )
        boundary = (match.group(1) or match.group(2)).encode("ascii", "replace")

        probe = self.rfile.read(min(length, HEAD_PROBE))
        name = re.search(rb'filename="([^"]*)"', probe)
        filename = name.group(1).decode("utf-8", "replace") if name else ""
        fields["file"] = filename or "-"
        scenario = self.pick_scenario(filename)
        memo, times_out = self.server.upload_order.upload(Path(filename).stem.lower())
        if times_out:
            scenario = "stall"
            fields["timeout_memo"] = memo
        fields["scenario"] = scenario
        log("upload-start", file=fields["file"], len=length, scenario=scenario)
        if scenario == "stall-read":
            self.sleep_stall()
            return
        if scenario == "cut":
            self.cut_upload(probe, length)
            return

        received = bytearray(probe)
        upload_started = time.monotonic()
        piece = SLOW_PIECE if scenario == "slow" else READ_CHUNK
        while len(received) < length:
            chunk = self.rfile.read(min(piece, length - len(received)))
            if not chunk:
                break
            received += chunk
            if scenario == "slow":
                time.sleep(len(chunk) / (args.slow_kbps * 1000))
        upload_s = max(time.monotonic() - upload_started, 1e-6)
        fields["recv"] = len(received)
        fields["upload_ms"] = round((time.monotonic() - started) * 1000)
        fields["rate_KBps"] = round((len(received) - len(probe)) / upload_s / 1000)
        if len(received) < length:
            self.close_connection = True
            fields["reason"] = "short_body"
            return

        problem = self.check_upload(bytes(received), boundary, fields)
        if scenario == "stall":
            self.sleep_stall()
            return
        if problem:
            fields["reason"] = problem.replace(" ", "_")
            scenario = "err_400_invalid_request"
            fields["scenario"] = scenario
        elif scenario == "slow":
            scenario = "ok_text_fr"
        if scenario == "digest":
            text = f"audio={fields['audio_bytes']} sha={fields['audio_sha']}"
            fields["status"] = self.send_json(200, json.dumps({"text": text}).encode())
        elif self.server.evalset.has_case(scenario):
            text = self.server.evalset.transcript(scenario)
            body = json.dumps({"text": text}, ensure_ascii=False).encode()
            fields["status"] = self.send_json(200, body)
        else:
            fields["status"] = self.send_fixture(scenario)

    def send_json(self, status, body):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        return status

    # --- POST /v1/responses -----------------------------------------------------

    def answer_fixture(self, fields, scenario, reason=None):
        """Answer a request whose body was read whole."""
        fields["scenario"] = scenario
        if reason:
            fields["reason"] = reason.replace(" ", "_")
        fields["status"] = self.send_fixture(scenario)

    def read_body(self, length):
        body = bytearray()
        while len(body) < length:
            chunk = self.rfile.read(min(READ_CHUNK, length - len(body)))
            if not chunk:
                break
            body += chunk
        return bytes(body)

    def organise(self, fields):
        """The language model of the organiser: log sizes and the memo's case, never the request's text."""
        args = self.server.args
        length = self.headers.get("Content-Length")
        if length is None or not length.isdigit():
            fields["status"] = self.send_plain(411, "Content-Length required")
            return
        fields["len"] = length = int(length)
        if not self.authorized():
            return self.reject(fields, "err_401_incorrect_key")
        if length > orgfake.BODY_MAX:
            return self.reject(
                fields, "err_413_too_large", f"over {orgfake.BODY_MAX} B"
            )
        if not self.headers.get("Content-Type", "").startswith("application/json"):
            return self.reject(
                fields, "err_400_invalid_request", "not application/json"
            )
        raw = self.read_body(length)
        fields["recv"] = len(raw)
        if len(raw) < length:
            self.close_connection = True
            fields["reason"] = "short_body"
            return
        info, problem = orgfake.parse_request(raw, args.org_model)
        if problem:
            return self.answer_fixture(fields, "err_400_invalid_request", problem)
        case, ordinal = self.server.organiser.identify(info)
        scenario = orgfake.pick_scenario(
            args,
            self.headers.get("X-Fake-Scenario", ""),
            read_control(args.org_control),
            case,
            ordinal,
            info["round"],
            self.org_known,
        )
        fields.update(
            round=info["round"],
            case=case or "none",
            n=ordinal,
            scenario=scenario,
            input_bytes=info["input_bytes"],
            schema_bytes=info["schema_bytes"],
            model=info["model"],
            effort=info["effort"],
            max_out=info["max_out"],
            projects=info["projects"],
            tags=info["tags"],
        )
        memo, times_out = self.server.org_order.request(info)
        if times_out:
            scenario = fields["scenario"] = "stall"
            fields["timeout_memo"] = memo
        log(
            "org-start",
            round=info["round"],
            case=fields["case"],
            len=length,
            scenario=scenario,
        )
        if scenario == "stall":
            return self.sleep_stall()
        if scenario == "delay":
            time.sleep(args.org_delay_secs)
        days = (
            orgfake.shift_days(self.server.evalset, info, case)
            if args.org_shift_dates
            else 0
        )
        if days:
            fields["shift_days"] = days
        built = orgfake.build(scenario, info, case, self.server.evalset, days)
        if built is None:
            return self.answer_fixture(fields, scenario)
        built = self.judged(fields, scenario, info, built)
        fields["status"] = self.send_json(*built)

    def judged(self, fields, scenario, info, built):
        """`built`, or the 400 of `schema-400` when its answer breaks the request's schema and `--org-schema reject`."""
        state, at, count = orgfake.judge(scenario, info, built[1])
        if state is None:
            return built
        fields["schema"] = state
        if state != "mismatch":
            return built
        action = "rejected" if self.server.args.org_schema == "reject" else "served"
        fields.update(schema_at=at, schema_errors=count, schema_action=action)
        log(
            "org-schema",
            round=info["round"],
            case=fields["case"],
            scenario=scenario,
            at=at,
            errors=count,
            action=action,
        )
        if action == "served":
            return built
        return orgfake.build("schema-400", info, None, self.server.evalset)

    # --- POST /outlet -----------------------------------------------------------

    def outlet_known(self, name):
        return name if name in outletfake.SCRIPTS else None

    def deliver(self, fields):
        """The user's webhook: check the request, record it, answer by script. Never the token or a body in the log."""
        args = self.server.args
        outlet = self.server.outlet
        length = self.headers.get("Content-Length")
        if length is None or not length.isdigit():
            fields["status"] = self.send_plain(411, "Content-Length required")
            return
        fields["len"] = length = int(length)
        kind = self.headers.get("X-Nota-Kind", "")
        kind = kind if kind in outletfake.KINDS else "?"
        n, k = outlet.numbers(kind)
        token = outletfake.token_state(
            self.headers.get("Authorization", ""), args.outlet_token
        )
        entry = {
            "n": n,
            "at": outletfake.now(),
            "kind": kind,
            "len": length,
            "token": token,
        }
        notes = []
        script = ""
        body = b""
        if length > args.max_bytes:
            self.drain(length)
            self.close_connection = True
            errors = [f"body over --max-bytes {args.max_bytes}"]
            script, answer = (
                "too-large",
                outletfake.build("413", kind, None, None, args, notes),
            )
        else:
            body = self.read_body(length)
            fields["recv"] = len(body)
            if len(body) < length:
                self.close_connection = True
                fields["reason"] = "short_body"
                entry.update(valid=False, errors=["short body"], recv=len(body))
                return outlet.record(entry)
            info, errors = outletfake.inspect(
                outlet.schemas,
                self.headers,
                body,
                parse_multipart,
                args.outlet_wavs,
            )
            entry.update(info)
            script = outletfake.pick_script(
                args,
                self.headers.get("X-Fake-Scenario", ""),
                read_control(args.outlet_control),
                kind,
                n,
                k,
                self.outlet_known,
            )
            answer = outletfake.build(
                script, kind, info.get("pull_after"), outlet.schemas, args, notes
            )
        if token in ("missing", "wrong"):
            script = "token"
            answer = outletfake.build("401", kind, None, None, args, notes)
        entry.update(
            valid=not errors, errors=errors[: outletfake.ERRORS_MAX], script=script
        )
        entry.update(
            status=answer.status, action=answer.action, answer_bytes=len(answer.body)
        )
        if answer.schema:
            entry.update(answer_schema=answer.schema, answer_errors=answer.errors)
        if notes:
            entry["notes"] = notes
        if args.outlet_bodies and kind != "audio":
            entry["body"] = outletfake.body_of(body)
        outlet.record(entry)
        fields.update(
            kind=kind,
            n=n,
            events=len(entry.get("events", [])),
            token=token,
            valid=str(not errors).lower(),
            errors=len(errors),
            script=script,
        )
        for key in ("audio_bytes", "audio_match"):
            if key in entry:
                fields[key] = entry[key]
        self.send_outlet(answer, fields)

    def send_outlet(self, answer, fields):
        if answer.action == "stall":
            return self.sleep_stall()
        if answer.action == "drop":
            self.close_connection = True
            return
        if answer.action == "delay":
            time.sleep(self.server.args.outlet_delay_secs)
        self.send_response(answer.status)
        if answer.status != 204:
            self.send_header("Content-Type", answer.content_type)
            self.send_header("Content-Length", str(len(answer.body)))
        for name, value in answer.headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(answer.body)
        fields["status"] = answer.status

    def pick_scenario(self, filename):
        args = self.server.args
        stem = Path(filename).stem.lower()
        ordinal = self.server.next_upload()
        for candidate in (
            self.headers.get("X-Fake-Scenario", ""),
            args.map.get(stem, ""),
            args.map.get(f"n{ordinal}", ""),
            self.server.seq_scenario(stem),
            stem,
            read_control(args.control),
        ):
            found = self.known(candidate)
            if found:
                return found
        return args.scenario

    def check_upload(self, body, boundary, fields):
        """None when the upload is a well-formed transcription request; else why it is not."""
        try:
            parts = parse_multipart(body, boundary)
        except ValueError as error:
            return f"malformed multipart: {error}"
        model = next(
            (
                body[p["start"] : p["start"] + p["size"]]
                for p in parts
                if p["name"] == "model"
            ),
            None,
        )
        file_part = next((p for p in parts if p["name"] == "file"), None)
        fields["parts"] = len(parts)
        if file_part is not None:
            blob = body[file_part["start"] : file_part["start"] + 44]
            fields["file_bytes"] = file_part["size"]
            fields["wav"] = describe_wav(blob)
            audio = memoryview(body)[
                file_part["start"] + 44 : file_part["start"] + file_part["size"]
            ]
            fields["audio_bytes"] = len(audio)
            fields["audio_sha"] = hashlib.sha256(audio).hexdigest()[:12]
        keywords = [
            body[p["start"] : p["start"] + p["size"]].decode("utf-8", "replace")
            for p in parts
            if p["name"] == "keywords[]"
        ]
        if keywords:
            fields["keywords"] = len(keywords)
            fields["kw"] = ",".join(
                "".join(c if c.isprintable() and c != " " else "_" for c in k)[:40]
                for k in keywords
            )
        if model is None:
            return "no model field"
        fields["model"] = model.decode("utf-8", "replace")
        if model.decode("utf-8", "replace") != self.server.args.model:
            return "wrong model"
        if len(keywords) > self.server.args.max_keywords:
            return "too many keywords"
        if any(ch in k for k in keywords for ch in KEYWORD_BAD):
            return "keyword with a forbidden character"
        if file_part is None:
            return "no file part"
        return None


def build_tls(args):
    if args.no_tls:
        return None
    for path in (args.tls_cert, args.tls_key):
        if not Path(path).is_file():
            sys.exit(
                f"{path}: missing; run make_ca.sh <LAN-IP> first (or use --no-tls)"
            )
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(args.tls_cert, args.tls_key)
    return context


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="LAN fake of the transcription service."
    )
    parser.add_argument(
        "--listen", default="0.0.0.0", help="address to bind (default: all)"
    )
    parser.add_argument(
        "--port", type=int, default=8443, help="port; 0 picks a free one (default 8443)"
    )
    parser.add_argument("--tls-cert", default=str(HERE / "server.local.pem"))
    parser.add_argument("--tls-key", default=str(HERE / "server.local.key"))
    parser.add_argument(
        "--no-tls", action="store_true", help="plain HTTP (host tests only)"
    )
    parser.add_argument(
        "--fixtures", default=str(FIXTURES), help="directory of NAME.http answers"
    )
    parser.add_argument(
        "--scenario", default="text", help="answer when nothing more specific matches"
    )
    parser.add_argument(
        "--map",
        action="append",
        default=[],
        metavar="STEM=NAME",
        help="per file name stem, or nN for the N-th transcription request (a retry counts again)",
    )
    parser.add_argument(
        "--seq",
        default="",
        metavar="NAME,NAME,...",
        help="scenarios for the memos in the order they first upload (a stem keeps its entry on a retry; below --map)",
    )
    parser.add_argument(
        "--control",
        metavar="FILE",
        help="file whose first word is the scenario, read at every request (below --map)",
    )
    parser.add_argument(
        "--cut-kib",
        type=int,
        default=256,
        help="KiB the `cut` scenario reads of an upload before it drops the connection (default 256)",
    )
    parser.add_argument(
        "--slow-kbps",
        type=float,
        default=16.0,
        help="read rate of the `slow` scenario in KB/s (default 16: a 20 s memo takes 40 s)",
    )
    parser.add_argument(
        "--models-scenario", default="models_200", help="answer of GET /v1/models"
    )
    parser.add_argument(
        "--model",
        default="gpt-transcribe",
        help="the `model` field the upload must carry",
    )
    parser.add_argument(
        "--api-key",
        default=os.environ.get("FAKESERVICE_KEY"),
        help="expected key (or $FAKESERVICE_KEY); default: any non-empty bearer",
    )
    parser.add_argument(
        "--max-bytes", type=int, default=25_000_000, help="larger uploads get 413"
    )
    parser.add_argument(
        "--stall-secs",
        type=float,
        default=600.0,
        help="how long `stall` scenarios hold",
    )
    parser.add_argument(
        "--timeout-memo",
        type=int,
        action="append",
        default=[],
        metavar="N",
        help="the N-th memo (from 1; repeatable) never gets an answer to its transcription upload or its organising "
        "requests, so the client's timeout ends them; every other memo is answered as usual. Uploads are counted by "
        "file name stem in the order they first arrive, organising memos by their round-1 request; needs --stall-secs "
        "longer than the client's timeout",
    )
    parser.add_argument(
        "--max-keywords",
        type=int,
        default=50,
        help="more `keywords[]` fields in an upload get 400 (the device's limit on the hints of one upload)",
    )
    parser.add_argument(
        "--org-scenario",
        default="recorded",
        help="answer of POST /v1/responses when nothing more specific matches: "
        + ", ".join(orgfake.SCRIPTS)
        + ", or a fixture or alias",
    )
    parser.add_argument(
        "--org-map",
        action="append",
        default=[],
        metavar="KEY=NAME",
        help="per memo: KEY is a case id of the evaluation set (023), nN (the Nth organising request) "
        "or a round (round1, follow_up, answer); append .ROUND to limit it (023.follow_up=429-rate)",
    )
    parser.add_argument(
        "--org-control",
        metavar="FILE",
        help="file whose first word is the organising scenario, read at every request (below --org-map)",
    )
    parser.add_argument(
        "--org-shift-dates",
        action="store_true",
        help="move the dates of a recorded round-1 answer by whole weeks so that the case's recording day lands "
        "on or after the day the request was recorded (a board run on another day than the case's: tomorrow "
        "is still ahead, weekdays stay right)",
    )
    parser.add_argument(
        "--org-model",
        default=orgfake.ORG_MODEL,
        help="the `model` the organising request must carry",
    )
    parser.add_argument(
        "--org-schema",
        choices=orgfake.SCHEMA_MODES,
        default="serve",
        help="what an answer that breaks the request's own json_schema does (it is logged either way): serve it, to "
        "test the device's check, or answer the 400 of schema-400",
    )
    parser.add_argument(
        "--org-delay-secs",
        type=float,
        default=5.0,
        help="how long the `delay` script waits before it answers",
    )
    parser.add_argument(
        "--outlet-script",
        default="ok",
        help="answer of POST /outlet when nothing more specific matches: "
        + ", ".join(outletfake.SCRIPTS),
    )
    parser.add_argument(
        "--outlet-map",
        action="append",
        default=[],
        metavar="KEY=NAME",
        help="per request: KEY is a kind (delivery, pull, test, audio), nN (the Nth outlet request since the "
        "start, from 1) or kind.nN (the Nth of that kind): audio=500, n2=429, delivery.n3=drop",
    )
    parser.add_argument(
        "--outlet-control",
        metavar="FILE",
        help="file whose first word is the outlet script, read at every request (below --outlet-map)",
    )
    parser.add_argument(
        "--outlet-token",
        default=os.environ.get("FAKEOUTLET_TOKEN"),
        help="expected bearer token (or $FAKEOUTLET_TOKEN); default: any non-empty bearer",
    )
    parser.add_argument(
        "--outlet-commands",
        metavar="FILE",
        help="the answer body of the `commands` scripts (a pull_answer.json shape), read at every request",
    )
    parser.add_argument(
        "--outlet-wav",
        action="append",
        default=[],
        metavar="[MEMO=]FILE",
        help="the bytes an audio request's `audio` part must have, for MEMO (R0000123) or any memo",
    )
    parser.add_argument(
        "--outlet-record",
        default=str(HERE / "outlet.local.jsonl"),
        help="one JSON line per outlet request (emptied at start)",
    )
    parser.add_argument(
        "--outlet-bodies",
        action="store_true",
        help="also keep each JSON request body in the record (events hold the user's own text)",
    )
    parser.add_argument(
        "--outlet-schemas",
        default=str(outletfake.SCHEMA_DIR),
        help="the format's schema files (docs/outlet/schema)",
    )
    parser.add_argument(
        "--outlet-retry-after",
        type=int,
        default=1,
        help="Retry-After seconds of the `429` script (default 1)",
    )
    parser.add_argument(
        "--outlet-delay-secs",
        type=float,
        default=5.0,
        help="how long the `delay` script waits before it answers",
    )
    parser.add_argument(
        "--outlet-oversize-bytes",
        type=int,
        default=100_000,
        help="size of the `oversized` answer (the device's cap is 65 536)",
    )
    parser.add_argument(
        "--evalset-cases",
        default=str(orgfake.EVALSET / "cases"),
        help="the evaluation set's cases (their transcripts name the memo)",
    )
    parser.add_argument(
        "--evalset-answers",
        default=str(orgfake.ANSWERS_DIR),
        help="the recorded answers (NNN.round1.json, NNN.follow_up.json)",
    )
    connfake.add_arguments(parser)
    connfake.add_google_arguments(parser)
    return parser.parse_args(argv)


def setup_outlet(args):
    """Checks the `--outlet-*` options, empties the record and loads the format's schemas."""
    try:
        args.outlet_map = outletfake.parse_map(args.outlet_map)
        args.outlet_wavs = outletfake.parse_wavs(args.outlet_wav)
        schemas = outletfake.load_schemas(args.outlet_schemas)
        Path(args.outlet_record).write_text("")
    except (ValueError, OSError, outletfake.SchemaError) as error:
        sys.exit(f"outlet: {error}")
    names = [args.outlet_script, *args.outlet_map.values()]
    for name in names:
        if name not in outletfake.SCRIPTS:
            sys.exit(
                f"unknown outlet script {name!r}; scripts: {', '.join(outletfake.SCRIPTS)}"
            )
    if not args.outlet_commands and any(n in outletfake.COMMAND_SCRIPTS for n in names):
        sys.exit("outlet: the commands scripts need --outlet-commands FILE")
    return outletfake.Outlet(args, schemas)


def make_server(argv):
    """The configured, not yet serving `Server` of a command line (`main` serves it; the tests start it on port 0)."""
    args = parse_args(argv)
    if any(n < 1 for n in args.timeout_memo):
        sys.exit("--timeout-memo: memos are numbered from 1")
    fixtures = load_fixtures(args.fixtures)
    pairs = {}  # `--map` entries: file name stem (lower case) -> scenario
    for item in args.map:
        stem, sep, name = item.partition("=")
        if not sep or not stem:
            sys.exit(f"--map {item!r}: expected STEM=NAME")
        pairs[stem.lower()] = name
    args.map = pairs
    args.seq = [name for name in args.seq.split(",") if name]

    evalset = orgfake.Evalset(args.evalset_cases, args.evalset_answers)

    def valid(name):
        name = ALIASES.get(name, name)
        return name in fixtures or name in SPECIAL or evalset.has_case(name)

    for name in [args.scenario, args.models_scenario, *pairs.values(), *args.seq]:
        if not valid(name):
            sys.exit(
                f"unknown scenario {name!r}; fixtures: {', '.join(sorted(fixtures))}"
            )
    args.scenario = ALIASES.get(args.scenario, args.scenario)
    args.models_scenario = ALIASES.get(args.models_scenario, args.models_scenario)
    args.map = {stem: ALIASES.get(name, name) for stem, name in pairs.items()}

    org_pairs = {}
    for item in args.org_map:
        key, sep, name = item.partition("=")
        if not sep or not key:
            sys.exit(f"--org-map {item!r}: expected KEY=NAME")
        org_pairs[key.lower()] = name
    for name in [args.org_scenario, *org_pairs.values()]:
        if ALIASES.get(name, name) not in fixtures and name not in orgfake.SCRIPTS:
            sys.exit(
                f"unknown organising scenario {name!r}; scripts: {', '.join(orgfake.SCRIPTS)}; "
                f"or a fixture: {', '.join(sorted(fixtures))}"
            )
    args.org_scenario = ALIASES.get(args.org_scenario, args.org_scenario)
    args.org_map = {k: ALIASES.get(n, n) for k, n in org_pairs.items()}

    outlet = setup_outlet(args)
    conn = connfake.from_args(args, log)
    return Server(
        (args.listen, args.port), args, fixtures, build_tls(args), evalset, outlet, conn
    )


def main(argv):
    server = make_server(argv)
    args = server.args
    evalset = server.evalset
    host, port = server.server_address[:2]
    log(
        "listening",
        host=host,
        port=port,
        tls="off" if args.no_tls else "on",
        scenario=args.scenario,
        timeout_memo=",".join(map(str, args.timeout_memo)) or "none",
        org_scenario=args.org_scenario,
        org_schema=args.org_schema,
        outlet_script=args.outlet_script,
        outlet_token="set" if args.outlet_token else "any",
        cases=len(evalset.texts),
        key="set" if args.api_key else "any",
    )
    if args.conn_http_port:
        browser = connfake.browser_server(server.conn, args.listen, args.conn_http_port)
        threading.Thread(target=browser.serve_forever, daemon=True).start()
        log("listening-browser", port=args.conn_http_port, auto=args.conn_auto)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.stopping.set()
        server.server_close()


if __name__ == "__main__":
    main(sys.argv[1:])

#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The LAN stand-in of GitHub's release files.

    python3 tools/fakeservice/releasefake.py [--dir tools/fakeservice/releases] [--port 8444] [--files-port 8445]
        [--files-host 192.168.1.5] [--only v0.2.0,v0.1.0] [--cut-at N] [--slow KBPS] [--bad-hash] [--ignore-range]

Two TLS listeners, as GitHub has two hosts: the API port answers `GET /repos/<owner>/<repo>/releases?per_page=N&page=M` (GitHub's
list shape: newest first, `per_page` 1 to 100, default 30, a `Link` header when a next page exists; a request without a
`User-Agent` is refused with 403 as GitHub does) and `GET /<owner>/<repo>/releases/download/<tag>/<file>`, which answers `302` to the
files port (another port, another certificate made from the same test CA, a Location of about 500 bytes with a token in its query,
as GitHub's asset host sends: a client that drops the query gets 403). The files port serves `HEAD` and `GET` with `Range`
(`bytes=a-b`, `a-`, `-n`; 206 and `Content-Range`, 416 past the end). The release folders are `--dir`/<tag>/ as
`make_releases.py` (or `manifest.py make`) wrote them: `manifest.json` and the other files, and an optional `release.json`
(`name`, `body`, `published_at`, `draft`). They are read at every request. `--only` lists some of the tags.

Faults (apply to the downloads of `--fault-file`, default `FIRMWARE.BIN`; `*` is every file):
    --cut-at N       the first `--cut-count` responses (default 1; 0 = all) stop after N body bytes and close: a body that breaks off
    --slow KBPS      the body is paced at KBPS KiB/s
    --bad-hash       the byte at size/2 is flipped (same size: the manifest's SHA-256 does not match)
    --ignore-range   a `Range` request is answered 200 with the whole body

Certificates: `--tls-cert/--tls-key` for the API port (default `server.local.*` of `make_ca.sh`); the files port gets its own, made at
start with `openssl` from the test CA (`--ca-cert/--ca-key`, default `ca.local.*`; the key lives in a temporary folder) for the names
127.0.0.1, localhost, `--files-host` and `--listen`; `--files-cert/--files-key` name one instead. `--no-tls` serves plain HTTP (host
tests). The redirect goes to the host the API request named (or `--files-host`) and the files port. Standard library and `openssl`.
"""

import argparse
import hashlib
import ipaddress
import json
import os
import re
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, urlsplit

HERE = Path(__file__).resolve().parent
NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
LIST_RE = re.compile(r"^/repos/([^/]+)/([^/]+)/releases$")
DOWNLOAD_RE = re.compile(r"^/([^/]+)/([^/]+)/releases/download/([^/]+)/([^/]+)$")
FILES_RE = re.compile(r"^/files/([^/]+)/([^/]+)/([^/]+)/([^/]+)$")
RANGE_RE = re.compile(r"^bytes=(\d*)-(\d*)$")
HANDSHAKE_TIMEOUT = 10.0
PIECE = 4096
QUERY_LEN = 480
DEFAULT_PER_PAGE, MAX_PER_PAGE = 30, 100
DEFAULT_DATE = "2026-11-01T00:00:00Z"
_log_lock = threading.Lock()


def log(event, **fields):
    line = " ".join(
        [time.strftime("%H:%M:%S"), event] + [f"{k}={v}" for k, v in fields.items()]
    )
    with _log_lock:
        print(line, flush=True)


def token(owner, repo, tag, name):
    """The query token of a redirect: long (QUERY_LEN bytes) and fixed by the file, so the files port can check it."""
    seed = f"{owner}/{repo}/{tag}/{name}".encode()
    text = ""
    while len(text) < QUERY_LEN:
        seed = hashlib.sha256(seed).digest()
        text += seed.hex()
    return text[:QUERY_LEN]


def parse_range(header, size):
    """`None` (no usable Range: the whole body), `(start, end)` inclusive, or `"unsatisfiable"`."""
    match = RANGE_RE.match((header or "").strip())
    if not match or match.group(1) == match.group(2) == "":
        return None
    first, last = match.groups()
    if first == "":
        count = int(last)
        if count == 0:
            return "unsatisfiable"
        return (max(size - count, 0), size - 1) if size else "unsatisfiable"
    start = int(first)
    end = size - 1 if last == "" else min(int(last), size - 1)
    if start >= size:
        return "unsatisfiable"
    if end < start:
        return None
    return (start, end)


def bounded(query, key, default, high):
    """A query number in 1..high, else `default` (GitHub ignores a bad `per_page` or `page` the same way)."""
    value = (query.get(key) or [""])[0]
    return int(value) if value.isdigit() and 1 <= int(value) <= high else default


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            value = json.load(f)
    except (OSError, ValueError):
        return None
    return value if isinstance(value, dict) else None


def load_releases(directory, only):
    """The releases of `directory`: [{tag, manifest, meta, files}] newest first (published_at, then tag)."""
    found = []
    try:
        names = sorted(os.listdir(directory))
    except OSError:
        return []
    for tag in names:
        folder = Path(directory) / tag
        manifest = read_json(folder / "manifest.json")
        if not NAME_RE.match(tag) or manifest is None or (only and tag not in only):
            continue
        meta = read_json(folder / "release.json") or {}
        files = {
            f.name: f.stat().st_size
            for f in sorted(folder.iterdir())
            if f.is_file() and f.name != "release.json"
        }
        found.append({"tag": tag, "manifest": manifest, "meta": meta, "files": files})
    found.sort(
        key=lambda r: (r["meta"].get("published_at", DEFAULT_DATE), r["tag"]),
        reverse=True,
    )
    return found


def release_object(rel, owner, repo, base, index):
    """GitHub's release object, with the fields the device's reader and the page use."""
    tag, meta = rel["tag"], rel["meta"]
    version = rel["manifest"].get("version", tag.lstrip("v"))
    when = meta.get("published_at", DEFAULT_DATE)
    api = f"{base}/repos/{owner}/{repo}"
    assets = []
    for number, (name, size) in enumerate(rel["files"].items(), 1):
        assets.append(
            {
                "url": f"{api}/releases/assets/{index * 100 + number}",
                "id": index * 100 + number,
                "name": name,
                "label": None,
                "content_type": "application/octet-stream",
                "state": "uploaded",
                "size": size,
                "download_count": 0,
                "created_at": when,
                "updated_at": when,
                "browser_download_url": f"{base}/{owner}/{repo}/releases/download/{tag}/{quote(name)}",
            }
        )
    return {
        "url": f"{api}/releases/{index}",
        "html_url": f"{base}/{owner}/{repo}/releases/tag/{tag}",
        "assets_url": f"{api}/releases/{index}/assets",
        "id": index,
        "tag_name": tag,
        "target_commitish": "main",
        "name": meta.get("name", f"microNOTA {version}"),
        "body": meta.get("body", f"Notes for {tag}."),
        "draft": bool(meta.get("draft", False)),
        "prerelease": bool(rel["manifest"].get("prerelease", False)),
        "created_at": when,
        "published_at": when,
        "assets": assets,
    }


class State:
    """What both listeners share: the options, the files port and the cut counter."""

    def __init__(self, args):
        self.args = args
        self.files_port = 0
        self.api_port = 0
        self.scheme = "http" if args.no_tls else "https"
        self.cuts = 0
        self.lock = threading.Lock()

    def releases(self):
        return load_releases(self.args.dir, set(self.args.only))

    def faulty(self, name):
        return self.args.fault_file in ("*", name)

    def next_cut(self):
        """True when this response is one of the first `--cut-count` and `--cut-at` is set."""
        if self.args.cut_at is None:
            return False
        with self.lock:
            self.cuts += 1
            return self.args.cut_count == 0 or self.cuts <= self.args.cut_count


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 8

    def __init__(self, address, role, state, tls):
        super().__init__(address, Handler)
        self.role = role
        self.state = state
        self.tls = tls

    def finish_request(self, request, client_address):
        wrapped = None
        if self.tls is not None:
            try:
                request.settimeout(HANDSHAKE_TIMEOUT)
                wrapped = self.tls.wrap_socket(request, server_side=True)
            except (ssl.SSLError, OSError) as error:
                reason = getattr(error, "reason", None) or type(error).__name__
                log("tls-failed", role=self.role, peer=client_address[0], reason=reason)
                return
        try:
            Handler(wrapped or request, client_address, self)
        finally:
            if wrapped is not None:
                wrapped.close()

    def handle_error(self, request, client_address):
        error = sys.exc_info()[1]
        log("connection-error", role=self.role, error=type(error).__name__)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "releasefake"

    def log_message(self, *args):
        pass

    @property
    def state(self):
        return self.server.state

    def host(self):
        """The host name (no port) the request named."""
        host = self.headers.get("Host", "")
        if host.startswith("["):
            return host.split("]")[0] + "]"
        return host.rsplit(":", 1)[0] if ":" in host else host

    def do_HEAD(self):
        self.handle_request(head=True)

    def do_GET(self):
        self.handle_request(head=False)

    def handle_request(self, head):
        split = urlsplit(self.path)
        started = time.monotonic()
        self.logged = {"host": self.headers.get("Host") or "-"}
        if self.server.role == "api":
            status = self.api(split, head)
        else:
            status = self.files(split, head)
        log(
            "request",
            role=self.server.role,
            method=self.command,
            path=split.path,
            range=self.headers.get("Range") or "-",
            status=status,
            ms=round((time.monotonic() - started) * 1000),
            **self.logged,
        )

    # --- replies -------------------------------------------------------------------------

    def reply(self, status, body=b"", head=False, headers=()):
        self.send_response(status)
        sent = {"content-length"}
        for key, value in headers:
            self.send_header(key, value)
            sent.add(key.lower())
        if "content-type" not in sent:
            self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        if not head:
            self.wfile.write(body)
        self.close_connection = True
        return status

    def error(self, status, message, head=False, headers=()):
        body = json.dumps({"message": message}).encode()
        return self.reply(status, body, head, headers)

    # --- the API port ---------------------------------------------------------------------

    def base(self):
        """The API's own address as the list's asset links write it: with `--files-host` the host and the listening port are the
        stand-in's, whatever `Host` the client sent (a client that leaves the port out would be sent to 443)."""
        if self.state.args.files_host:
            return f"{self.state.scheme}://{self.state.args.files_host}:{self.state.api_port}"
        return f"{self.state.scheme}://{self.headers.get('Host', '')}"

    def api(self, split, head):
        args = self.state.args
        if not self.headers.get("User-Agent"):
            return self.error(
                403,
                "Request forbidden by administrative rules. Please make sure your request has a User-Agent header.",
                head,
            )
        self.logged["accept"] = self.headers.get("Accept") or "-"
        match = LIST_RE.match(split.path)
        if match:
            if match.groups() != (args.owner, args.repo):
                return self.error(404, "Not Found", head)
            return self.release_list(parse_qs(split.query), head)
        match = DOWNLOAD_RE.match(split.path)
        if match:
            return self.redirect(*match.groups(), head)
        return self.error(404, "Not Found", head)

    def release_list(self, query, head):
        args = self.state.args
        per_page, page = DEFAULT_PER_PAGE, 1
        for key, low, high in (("per_page", 1, MAX_PER_PAGE), ("page", 1, 10**6)):
            value = (query.get(key) or [""])[0]
            if value.isdigit() and low <= int(value) <= high:
                per_page, page = (
                    (int(value), page) if key == "per_page" else (per_page, int(value))
                )
        releases = self.state.releases()
        base = self.base()
        window = releases[(page - 1) * per_page : page * per_page]
        objects = [
            release_object(
                rel, args.owner, args.repo, base, len(releases) - releases.index(rel)
            )
            for rel in window
        ]
        headers = []
        if page * per_page < len(releases):
            url = f"{base}/repos/{args.owner}/{args.repo}/releases?per_page={per_page}&page={page + 1}"
            headers.append(("Link", f'<{url}>; rel="next"'))
        self.logged.update(per_page=per_page, page=page, count=len(objects))
        return self.reply(200, json.dumps(objects, indent=2).encode(), head, headers)

    def redirect(self, owner, repo, tag, name, head):
        args = self.state.args
        if (owner, repo) != (args.owner, args.repo) or not self.release_file(tag, name):
            return self.error(404, "Not Found", head)
        host = args.files_host or self.host()
        port = self.state.files_port
        where = f"{self.state.scheme}://{host}:{port}/files/{owner}/{repo}/{tag}/{name}?X-Fake-Token={token(owner, repo, tag, name)}"
        self.logged["to"] = f"{host}:{port}"
        return self.reply(
            302,
            b"",
            head,
            [("Location", where), ("Content-Type", "text/html; charset=utf-8")],
        )

    def release_file(self, tag, name):
        """The path of a file of a listed release, or None."""
        if not NAME_RE.match(tag) or not NAME_RE.match(name):
            return None
        for rel in self.state.releases():
            if rel["tag"] == tag and name in rel["files"] and name != "release.json":
                return Path(self.state.args.dir) / tag / name
        return None

    # --- the files port -------------------------------------------------------------------

    def files(self, split, head):
        args = self.state.args
        match = FILES_RE.match(split.path)
        if not match:
            return self.error(404, "Not Found", head)
        owner, repo, tag, name = match.groups()
        path = (
            self.release_file(tag, name)
            if (owner, repo) == (args.owner, args.repo)
            else None
        )
        if path is None:
            return self.error(404, "Not Found", head)
        if (parse_qs(split.query).get("X-Fake-Token") or [""])[0] != token(
            owner, repo, tag, name
        ):
            return self.error(403, "Forbidden", head)
        data = path.read_bytes()
        faulty = self.state.faulty(name)
        if faulty and args.bad_hash and data:
            flipped = bytearray(data)
            flipped[len(data) // 2] ^= 0xFF
            data = bytes(flipped)
            self.logged["fault"] = "bad-hash"
        return self.body(data, head, faulty)

    def body(self, data, head, faulty):
        args = self.state.args
        size = len(data)
        wanted = (
            None
            if (faulty and args.ignore_range)
            else parse_range(self.headers.get("Range"), size)
        )
        if faulty and args.ignore_range and self.headers.get("Range"):
            self.logged["fault"] = "ignore-range"
        headers = [
            ("Content-Type", "application/octet-stream"),
            ("Accept-Ranges", "bytes"),
        ]
        if wanted == "unsatisfiable":
            return self.error(
                416,
                "Range Not Satisfiable",
                head,
                headers + [("Content-Range", f"bytes */{size}")],
            )
        status, start, end = 200, 0, size - 1
        if wanted:
            status, (start, end) = 206, wanted
            headers.append(("Content-Range", f"bytes {start}-{end}/{size}"))
        chunk = data[start : end + 1]
        if head:
            return self.reply(status, chunk, True, headers)
        cut = faulty and self.state.next_cut()
        self.send_response(status)
        for key, value in headers:
            self.send_header(key, value)
        self.send_header("Content-Length", str(len(chunk)))
        self.send_header("Connection", "close")
        self.end_headers()
        limit = min(args.cut_at, len(chunk)) if cut else len(chunk)
        sent = self.pace(chunk[:limit], args.slow if faulty else None)
        self.logged.update(
            sent=sent, **({"fault": "cut"} if cut and limit < len(chunk) else {})
        )
        if faulty and args.slow:
            self.logged["slow"] = args.slow
        self.close_connection = True
        return status

    def pace(self, chunk, kbps):
        sent = 0
        try:
            for at in range(0, len(chunk), PIECE):
                piece = chunk[at : at + PIECE]
                self.wfile.write(piece)
                self.wfile.flush()
                sent += len(piece)
                if kbps:
                    time.sleep(len(piece) / (kbps * 1024))
        except (BrokenPipeError, ConnectionError, ssl.SSLError):
            pass
        return sent


# ---------------------------------------------------------------- certificates and start


def run_openssl(*argv):
    result = subprocess.run(
        ["openssl", *argv], capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        sys.exit(f"openssl {argv[0]}: {result.stderr.strip()[:300]}")


def alt_names(names):
    out = []
    for name in names:
        try:
            ipaddress.ip_address(name)
            out.append(f"IP:{name}")
        except ValueError:
            out.append(f"DNS:{name}")
    return ",".join(dict.fromkeys(out))


def make_files_cert(args, folder):
    """The files port's certificate: another key and subject than the API port's, from the same test CA."""
    names = ["127.0.0.1", "localhost"]
    names += [n for n in (args.files_host, args.listen) if n and n != "0.0.0.0"]
    key, csr, cert = (
        str(Path(folder) / n) for n in ("files.key", "files.csr", "files.pem")
    )
    run_openssl("ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", key)
    run_openssl(
        "req", "-new", "-key", key, "-subj", "/CN=microNOTA release files", "-out", csr
    )
    ext = Path(folder) / "files.ext"
    ext.write_text(
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n"
        f"subjectAltName={alt_names(names)}\nauthorityKeyIdentifier=keyid\n"
    )
    run_openssl(
        "x509", "-req", "-in", csr, "-CA", args.ca_cert, "-CAkey", args.ca_key, "-CAcreateserial",
        "-CAserial", str(Path(folder) / "ca.srl"), "-sha256", "-days", "30", "-extfile", str(ext), "-out", cert,
    )  # fmt: skip
    return cert, key


def tls_context(cert, key):
    for path in (cert, key):
        if not Path(path).is_file():
            sys.exit(
                f"{path}: missing; run make_ca.sh <LAN-IP> first (or use --no-tls)"
            )
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(cert, key)
    return context


def parse_args(argv):
    p = argparse.ArgumentParser(
        description="LAN stand-in of GitHub's release files."
    )
    p.add_argument(
        "--dir",
        default=str(HERE / "releases"),
        help="the release folders (default: releases/ here)",
    )
    p.add_argument(
        "--only", default="", help="comma-separated tags to list (default: all)"
    )
    p.add_argument("--owner", default="microNOTA")
    p.add_argument("--repo", default="microNOTA")
    p.add_argument("--listen", default="0.0.0.0")
    p.add_argument(
        "--port", type=int, default=8444, help="the API port; 0 picks a free one"
    )
    p.add_argument(
        "--files-port",
        type=int,
        default=8445,
        help="the files port; 0 picks a free one",
    )
    p.add_argument(
        "--files-host",
        default="",
        help="the host name the redirect names (default: the one the request used)",
    )
    p.add_argument("--no-tls", action="store_true")
    p.add_argument("--tls-cert", default=str(HERE / "server.local.pem"))
    p.add_argument("--tls-key", default=str(HERE / "server.local.key"))
    p.add_argument("--ca-cert", default=str(HERE / "ca.local.pem"))
    p.add_argument("--ca-key", default=str(HERE / "ca.local.key"))
    p.add_argument("--files-cert", default="")
    p.add_argument("--files-key", default="")
    p.add_argument(
        "--fault-file",
        default="FIRMWARE.BIN",
        help="the file name the faults apply to; * = every file",
    )
    p.add_argument(
        "--cut-at", type=int, default=None, help="stop after N body bytes and close"
    )
    p.add_argument(
        "--cut-count", type=int, default=1, help="how many responses are cut (0 = all)"
    )
    p.add_argument(
        "--slow", type=float, default=None, help="pace the body at KBPS KiB/s"
    )
    p.add_argument("--bad-hash", action="store_true")
    p.add_argument("--ignore-range", action="store_true")
    args = p.parse_args(argv)
    args.only = [t for t in args.only.split(",") if t]
    if args.cut_at is not None and args.cut_at < 0:
        sys.exit("--cut-at: a number of bytes from 0")
    if args.slow is not None and args.slow <= 0:
        sys.exit("--slow: a positive KiB/s")
    return args


class Running:
    """The two listeners, serving on threads; `close()` ends them and removes the temporary certificate."""

    def __init__(self, api, files, tmp):
        self.api, self.files, self.tmp = api, files, tmp
        self.threads = [
            threading.Thread(target=s.serve_forever, args=(0.05,), daemon=True) for s in (api, files)
        ]

    @property
    def ports(self):
        return self.api.server_address[1], self.files.server_address[1]

    def start(self):
        self.started = True
        for thread in self.threads:
            thread.start()

    def close(self):
        for server in (self.api, self.files):
            if self.started:
                server.shutdown()
            server.server_close()
        for thread in self.threads:
            if self.started:
                thread.join()
        if self.tmp:
            shutil.rmtree(self.tmp, ignore_errors=True)


def make_servers(argv):
    """The configured, not yet serving listeners of a command line (`main` serves them; the tests use port 0)."""
    args = parse_args(argv)
    state = State(args)
    tls_api = tls_files = tmp = None
    if not args.no_tls:
        tls_api = tls_context(args.tls_cert, args.tls_key)
        cert, key = args.files_cert, args.files_key
        if not cert:
            tmp = tempfile.mkdtemp(prefix="releasefake-")
            cert, key = make_files_cert(args, tmp)
        tls_files = tls_context(cert, key)
    api = Server((args.listen, args.port), "api", state, tls_api)
    files = Server((args.listen, args.files_port), "files", state, tls_files)
    state.files_port = files.server_address[1]
    state.api_port = api.server_address[1]
    return Running(api, files, tmp)


def main(argv):
    running = make_servers(argv)
    state = running.api.state
    args = state.args
    api_port, files_port = running.ports
    log(
        "listening",
        api_port=api_port,
        files_port=files_port,
        tls="off" if args.no_tls else "on",
        releases=",".join(r["tag"] for r in state.releases()) or "none",
        cut_at=args.cut_at if args.cut_at is not None else "off",
        slow=args.slow or "off",
        bad_hash=args.bad_hash,
        ignore_range=args.ignore_range,
    )
    running.start()
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        pass
    finally:
        running.close()


if __name__ == "__main__":
    main(sys.argv[1:])

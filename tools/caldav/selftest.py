#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Self-test of the CalDAV test server over its TLS endpoint: one PASS/FAIL line per check.

    python3 -I tools/caldav/selftest.py --spawn       resets, starts, tests and stops the server (port 5232 or --port)
    python3 -I tools/caldav/selftest.py               tests a server that start.sh already runs (after reset.sh)

Standard library only: `http.client` with `ssl` and the LAN fake's test CA, `xml.etree`. The user and secret are read from
`config.local/`. The changed and deleted entry is a scratch event, so the seed is back as it was at the end.
`--mutate-wrong-password` sends the right secret in the must-fail case: the run then has to print a FAIL and exit 1.
"""

import argparse
import base64
import http.client
import os
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
CONFIG = HERE / "config.local"
CA = HERE.parent / "fakeservice" / "ca.local.pem"
USER = "nota"
NS = {"d": "DAV:", "c": "urn:ietf:params:xml:ns:caldav"}
XML = {"Content-Type": "application/xml; charset=utf-8"}
SCRATCH = (
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//microNOTA//selftest//EN\r\nBEGIN:VEVENT\r\nUID:selftest-scratch\r\n"
    "DTSTAMP:20261101T120000Z\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
)


class Client:
    def __init__(self, host, port, secret, cafile=CA):
        self.host, self.port = host, port
        self.auth = (
            "Basic "
            + base64.b64encode(f"{USER}:{secret}".encode()).decode()
        )
        self.ctx = (
            ssl.create_default_context(cafile=str(cafile))
            if cafile
            else ssl.create_default_context()
        )

    def request(self, method, path, body=None, headers=None):
        conn = http.client.HTTPSConnection(
            self.host, self.port, context=self.ctx, timeout=15
        )
        try:
            conn.request(
                method,
                path,
                body=body,
                headers={"Authorization": self.auth, **(headers or {})},
            )
            resp = conn.getresponse()
            return (
                resp.status,
                {k.lower(): v for k, v in resp.getheaders()},
                resp.read().decode("utf-8"),
            )
        finally:
            conn.close()

    def propfind(self, path, prop_xml, depth="0"):
        body = f'<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop>{prop_xml}</d:prop></d:propfind>'
        status, _, text = self.request("PROPFIND", path, body, {**XML, "Depth": depth})
        return status, ET.fromstring(text) if text.lstrip().startswith("<") else None

    def query(self, path, comp, start=None, end=None):
        rng = f'<c:time-range start="{start}" end="{end}"/>' if start else ""
        body = (
            '<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/><c:calendar-data/></d:prop>'
            f'<c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="{comp}">{rng}</c:comp-filter></c:comp-filter></c:filter>'
            "</c:calendar-query>"
        )
        status, _, text = self.request("REPORT", path, body, {**XML, "Depth": "1"})
        out = {}
        if status == 207:
            for resp in ET.fromstring(text).findall("d:response", NS):
                data = resp.find(".//c:calendar-data", NS)
                out[resp.findtext("d:href", namespaces=NS)] = (
                    data.text if data is not None else ""
                )
        return status, out


class Report:
    def __init__(self):
        self.failed = 0

    def check(self, name, ok, detail=""):
        self.failed += 0 if ok else 1
        print(
            f"{'PASS' if ok else 'FAIL'}  {name}"
            + ("" if ok or not detail else f"  ({detail})"),
            flush=True,
        )
        return ok


def hrefs(tree, xpath):
    return [e.text for e in tree.findall(xpath, NS)] if tree is not None else []


def discovery(cl, rep):
    status, headers, _ = cl.request("GET", "/.well-known/caldav")
    rep.check(
        "discovery: /.well-known/caldav redirects",
        status in (301, 302, 307, 308) and "location" in headers,
        f"{status}",
    )
    root = headers.get("location", "/")
    root = root[root.find("/", 8) :] if root.startswith("http") else root
    status, tree = cl.propfind(root, "<d:current-user-principal/>")
    principal = (hrefs(tree, ".//d:current-user-principal/d:href") or [""])[0]
    rep.check(
        "discovery: current-user-principal",
        status == 207 and principal == f"/{USER}/",
        f"{status} {principal}",
    )
    status, tree = cl.propfind(principal, "<c:calendar-home-set/>")
    home = (hrefs(tree, ".//c:calendar-home-set/d:href") or [""])[0]
    rep.check(
        "discovery: calendar-home-set",
        status == 207 and home.startswith(f"/{USER}/"),
        f"{status} {home}",
    )
    status, tree = cl.propfind(
        home,
        "<d:resourcetype/><d:displayname/><c:supported-calendar-component-set/>",
        "1",
    )
    found = {}
    for resp in tree.findall("d:response", NS) if tree is not None else []:
        if resp.find(".//c:calendar", NS) is not None:
            comps = [c.get("name") for c in resp.findall(".//c:comp", NS)]
            found[resp.findtext("d:href", namespaces=NS)] = comps
    rep.check(
        "discovery: the event calendar and the task list",
        found.get(f"/{USER}/calendar/") == ["VEVENT"]
        and found.get(f"/{USER}/tasks/") == ["VTODO"],
        str(found),
    )
    return f"/{USER}/calendar/", f"/{USER}/tasks/"


def events(cl, rep, cal):
    def uids(start, end):
        status, got = cl.query(cal, "VEVENT", start, end)
        return status, sorted(h.rsplit("/", 1)[-1] for h in got), got

    status, names, _ = uids("20261101T000000Z", "20270401T000000Z")
    rep.check(
        "query: the whole seed range finds the 4 events",
        status == 207 and len(names) == 4,
        f"{status} {names}",
    )
    status, names, got = uids("20261116T000000Z", "20261117T000000Z")
    series = next((t for h, t in got.items() if "seed-series" in h), "")
    rep.check(
        "query: the series' changed occurrence (RECURRENCE-ID, moved, 19:30)",
        status == 207
        and "RECURRENCE-ID;TZID=Europe/Berlin:20261116T180000" in series
        and "Choir (moved)" in series
        and "DTSTART;TZID=Europe/Berlin:20261116T193000" in series,
        f"{status} {names}",
    )
    status, names, got = uids("20261123T000000Z", "20261124T000000Z")
    rep.check(
        "query: the cancelled occurrence (EXDATE) is not found",
        status == 207 and names == [],
        f"{status} {names}",
    )
    status, names, got = uids("20261130T000000Z", "20261201T000000Z")
    rep.check(
        "query: the series' ordinary Monday is found",
        status == 207 and any("seed-series" in n for n in names),
        f"{status} {names}",
    )
    status, names, got = uids("20270328T000000Z", "20270328T030000Z")
    dst = next(iter(got.values()), "")
    rep.check(
        "query: the event across the spring change",
        status == 207
        and len(names) == 1
        and "seed-dst" in names[0]
        and "DTEND;TZID=Europe/Berlin:20270328T040000" in dst,
        f"{status} {names}",
    )
    status, names, got = uids("20261115T000000Z", "20261116T000000Z")
    rep.check(
        "query: the all-day event",
        status == 207
        and len(names) == 1
        and "seed-allday" in names[0]
        and "DTSTART;VALUE=DATE:20261115" in next(iter(got.values())),
        f"{status} {names}",
    )
    status, names, _ = uids("20261110T080000Z", "20261110T090000Z")
    rep.check(
        "query: the single event (Berlin 09:00 is 08:00 UTC)",
        status == 207 and len(names) == 1 and "seed-single" in names[0],
        f"{status} {names}",
    )


def tasks(cl, rep, lst):
    status, got = cl.query(lst, "VTODO")
    text = {h.rsplit("/", 1)[-1]: t for h, t in got.items()}
    ok = status == 207 and len(text) == 3
    rep.check("tasks: the list holds 3 VTODO", ok, f"{status} {sorted(text)}")
    rep.check(
        "tasks: an open one, a done one, one with a due date",
        any("STATUS:NEEDS-ACTION" in t and "DUE" not in t for t in text.values())
        and any("STATUS:COMPLETED" in t and "COMPLETED:" in t for t in text.values())
        and any("DUE;TZID=Europe/Berlin:20261130T120000" in t for t in text.values()),
        "",
    )


def etag_of(cl, path):
    status, headers, _ = cl.request("GET", path)
    return status, headers.get("etag", "")


def write_and_delete(cl, rep, cal):
    path = cal + "selftest-scratch.ics"
    ics = {"Content-Type": "text/calendar; charset=utf-8"}
    status, _, _ = cl.request(
        "PUT", path, SCRATCH.format("Scratch v1"), {**ics, "If-None-Match": "*"}
    )
    rep.check(
        "write: PUT a new scratch event (If-None-Match: *)", status == 201, str(status)
    )
    status, etag = etag_of(cl, path)
    rep.check(
        "write: GET returns it with an ETag",
        status == 200 and etag != "",
        f"{status} {etag}",
    )
    status, _, _ = cl.request(
        "PUT", path, SCRATCH.format("Scratch stale"), {**ics, "If-Match": '"stale"'}
    )
    rep.check(
        "write: PUT with a stale If-Match is refused (412)", status == 412, str(status)
    )
    status, _, _ = cl.request(
        "PUT", path, SCRATCH.format("Scratch v2"), {**ics, "If-Match": etag}
    )
    rep.check(
        "write: PUT a change with the current If-Match",
        status in (200, 204),
        str(status),
    )
    status, _, body = cl.request("GET", path)
    rep.check(
        "write: GET shows the change",
        status == 200 and "Scratch v2" in body,
        str(status),
    )
    status, etag = etag_of(cl, path)
    status, _, _ = cl.request("DELETE", path, None, {"If-Match": etag})
    rep.check("write: DELETE with If-Match", status in (200, 204), str(status))
    status, _, _ = cl.request("GET", path)
    rep.check("write: the deleted event is gone (404)", status == 404, str(status))


def refusals(args, secret, rep):
    wrong = secret if args.mutate_wrong_password else "wrong-secret-" + secret[:4]
    status, _, _ = Client(args.host, args.port, wrong).request(
        "PROPFIND", f"/{USER}/", None, {"Depth": "0"}
    )
    rep.check("auth: a wrong password must fail (401)", status == 401, str(status))
    try:
        Client(args.host, args.port, secret, cafile=None).request("GET", "/")
        refused = False
    except ssl.SSLError:
        refused = True
    rep.check("tls: a client without the test CA must fail", refused, "")


def wait_for_port(host, port, proc, seconds=20):
    end = time.time() + seconds
    while time.time() < end and proc.poll() is None:
        try:
            with socket.create_connection((host, port), timeout=1):
                return True
        except OSError:
            time.sleep(0.2)
    return False


def run(args):
    secret = (
        (CONFIG / "secret").read_text().strip() if (CONFIG / "secret").exists() else ""
    )
    if not secret or not CA.exists():
        sys.exit(
            "run tools/caldav/reset.sh and tools/fakeservice/make_ca.sh first (no secret or test CA)"
        )
    rep = Report()
    cl = Client(args.host, args.port, secret)
    cal, lst = discovery(cl, rep)
    events(cl, rep, cal)
    tasks(cl, rep, lst)
    write_and_delete(cl, rep, cal)
    refusals(args, secret, rep)
    print(f"{'FAILED' if rep.failed else 'PASSED'}: {rep.failed} failed")
    return 1 if rep.failed else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=5232)
    ap.add_argument(
        "--spawn",
        action="store_true",
        help="reset.sh, then start.sh for the run, stopped afterwards",
    )
    ap.add_argument(
        "--mutate-wrong-password",
        action="store_true",
        help="demonstrates that the must-fail case can fail",
    )
    args = ap.parse_args()
    if not args.spawn:
        return run(args)
    subprocess.run([str(HERE / "reset.sh")], check=True, stdout=subprocess.DEVNULL)
    with tempfile.TemporaryDirectory() as tmp:
        env = {
            **os.environ,
            "CALDAV_PORT": str(args.port),
            "CALDAV_LOG": str(Path(tmp) / "radicale.log"),
        }
        proc = subprocess.Popen([str(HERE / "start.sh")], env=env)
        try:
            if not wait_for_port(args.host, args.port, proc):
                print("FAIL  the server did not start", file=sys.stderr)
                return 1
            return run(args)
        finally:
            proc.send_signal(signal.SIGTERM)
            proc.wait(timeout=10)


if __name__ == "__main__":
    sys.exit(main())

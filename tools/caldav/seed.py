#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Fills the CalDAV test server with big calendars through its own PUTs, and edits it.

    python3 -I tools/caldav/seed.py --events 1000 --tasks 2000 --series 20 --lists 4     fill a reset server (reset.sh, start.sh)
    python3 -I tools/caldav/seed.py --change 200 --edit all                              later: change objects and the board runs' edits

Unlike seedload.py (which writes Radicale's storage files) every object goes through `PUT`, `MKCALENDAR` or `PROPPATCH`, so the
collections' sync tokens and ETags advance as for a real client. Standard library only. The data is a pure function of
`--seed` and `--base` (the clock is read only for the `event-tomorrow` edit): N events spread from 30 days before `--base`
to 400 days after it (inside the read window and beyond it), K weekly series (each with an `EXDATE` and one moved
occurrence; every third one open-ended), N tasks over L lists (`/nota/tasks/`, then `/nota/tasks-2/` and so on). The
objects are named `gen-ev-nnnnn`, `gen-se-nnn` and `gen-td-nnnnn`; filling twice fails with a 412 (run reset.sh first).
`--change M` edits M generated objects (a summary suffix and a SEQUENCE bump, with `If-Match`), `--remove R` deletes R of
them, `--edit` does the small edits of the board runs: `task-done`, `event-tomorrow`, `list-rename`, or `all`.
"""

import argparse
import base64
import datetime as dt
import http.client
import os
import random
import re
import socket
import ssl
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(os.path.abspath(__file__)).parent
USER = "nota"
NS = {"d": "DAV:", "c": "urn:ietf:params:xml:ns:caldav"}
ICS = {"Content-Type": "text/calendar; charset=utf-8"}
XML = {"Content-Type": "application/xml; charset=utf-8"}
STAMP = "20261101T120000Z"
EVENTS_HOME, TASKS_HOME = f"/{USER}/calendar/", f"/{USER}/tasks/"
SEED_OPEN = "seed-open_nota.test.ics"  # the name seedload.py gives the seed's open task
RENAMED = "Renamed list"
TIMEZONE = (
    "BEGIN:VTIMEZONE", "TZID:Europe/Berlin",
    "BEGIN:DAYLIGHT", "TZOFFSETFROM:+0100", "TZOFFSETTO:+0200", "TZNAME:CEST", "DTSTART:19700329T020000",
    "RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU", "END:DAYLIGHT",
    "BEGIN:STANDARD", "TZOFFSETFROM:+0200", "TZOFFSETTO:+0100", "TZNAME:CET", "DTSTART:19701025T030000",
    "RRULE:FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU", "END:STANDARD",
    "END:VTIMEZONE",
)  # fmt: skip
NOUNS = ["Dentist", "Choir", "Standup", "Lunch with Anna", "Review", "Yoga", "Piano lesson", "Parent evening", "Car service",
         "Planning", "Football", "Bake sale", "Haircut", "Workshop", "Call with Max", "Book club", "Müller family", "Café Zürich",
         "Invoice run", "Garden day"]  # fmt: skip
CHORES = ["Buy stamps", "Renew passport", "Water the plants", "Send the form", "Call the landlord", "Order filters", "Pay rent",
          "Fix the bike", "Plan the trip", "Write to Åsa", "Back up photos", "Return the books", "Clean the oven"]  # fmt: skip
PLACES = [
    "Main Street 4",
    "Room 2.14",
    "Café, Old Town",
    "Online",
    "Gym; hall B",
    "Südbahnhof",
]
NOTES = ["Bring the folder\nand the blue pen", "Ask about the invoice, the contract; and the dates", "Back door, ring twice",
         "A long description that goes on and on so that the line has to be folded by the writer, at least once, "
         "somewhere around the seventy-fifth octet, with ümlauts and commas, to be sure."]  # fmt: skip
CATEGORIES = ["home", "work", "errands", "family", "health", "money"]


def escape(text):
    return (
        text.replace("\\", "\\\\")
        .replace(";", "\\;")
        .replace(",", "\\,")
        .replace("\n", "\\n")
    )


def fold(line):
    """RFC 5545 3.1: no content line over 75 octets; continuation lines start with one space; UTF-8 sequences stay whole."""
    if len(line.encode()) <= 75:
        return line
    parts, cur, used = [], "", 0
    for ch in line:
        n = len(ch.encode())
        if used + n > 75:
            parts.append(cur)
            cur, used = " ", 1
        cur, used = cur + ch, used + n
    return "\r\n".join(parts + [cur])


def calendar(components, zone=True):
    lines = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//microNOTA//caldav seed.py//EN",
        "CALSCALE:GREGORIAN",
    ]
    lines += list(TIMEZONE) if zone else []
    lines += components
    lines.append("END:VCALENDAR")
    return "\r\n".join(fold(line) for line in lines) + "\r\n"


def ymd(day):
    return day.strftime("%Y%m%d")


def local(day, hour, minute=0):
    return f"{ymd(day)}T{hour:02d}{minute:02d}00"


def text_props(rng, extra_location=0.4, extra_note=0.2):
    lines = []
    if rng.random() < extra_location:
        lines.append("LOCATION:" + escape(rng.choice(PLACES)))
    if rng.random() < extra_note:
        lines.append("DESCRIPTION:" + escape(rng.choice(NOTES)))
    return lines


def event(index, rng, base):
    """One single VEVENT: Berlin time (60 %), UTC (15 %), a day (15 %) or several days (10 %); returns (name, text)."""
    day = base + dt.timedelta(days=rng.randint(-30, 400))
    uid = f"gen-ev-{index:05d}"
    lines = ["BEGIN:VEVENT", f"UID:{uid}@nota.test", f"DTSTAMP:{STAMP}"]
    kind, hour = rng.random(), rng.randint(6, 21)
    minute = rng.choice((0, 15, 30, 45))
    if kind < 0.60:
        lines += [
            f"DTSTART;TZID=Europe/Berlin:{local(day, hour, minute)}",
            f"DTEND;TZID=Europe/Berlin:{local(day, hour + 1, minute)}",
        ]
    elif kind < 0.75:
        lines += [
            f"DTSTART:{local(day, hour, minute)}Z",
            f"DTEND:{local(day, hour + 1, minute)}Z",
        ]
    else:
        days = 1 if kind < 0.90 else rng.randint(2, 4)
        lines += [
            f"DTSTART;VALUE=DATE:{ymd(day)}",
            f"DTEND;VALUE=DATE:{ymd(day + dt.timedelta(days=days))}",
        ]
    lines.append(f"SUMMARY:{escape(rng.choice(NOUNS))} {index}")
    lines += text_props(rng) + ["END:VEVENT"]
    return uid + ".ics", calendar(lines)


def series(index, rng, base):
    """A weekly series in Berlin time with an EXDATE and one moved occurrence; every third one is open-ended."""
    start = base + dt.timedelta(days=rng.randint(-20, 6))
    hour, uid = rng.randint(7, 20), f"gen-se-{index:03d}"
    rule = [
        "COUNT=%d" % rng.randint(30, 80),
        "UNTIL=%sT215900Z" % ymd(start + dt.timedelta(weeks=70)),
        None,
    ][(index - 1) % 3]
    rrule = (
        "FREQ=WEEKLY;BYDAY="
        + ("MO", "TU", "WE", "TH", "FR", "SA", "SU")[start.weekday()]
        + (";" + rule if rule else "")
    )
    name = f"{rng.choice(NOUNS)} {index}"
    skipped, moved = start + dt.timedelta(weeks=3), start + dt.timedelta(weeks=5)
    master = ["BEGIN:VEVENT", f"UID:{uid}@nota.test", f"DTSTAMP:{STAMP}", f"DTSTART;TZID=Europe/Berlin:{local(start, hour)}",
              f"DTEND;TZID=Europe/Berlin:{local(start, hour + 1)}", f"RRULE:{rrule}",
              f"EXDATE;TZID=Europe/Berlin:{local(skipped, hour)}", f"SUMMARY:{escape(name)}", "END:VEVENT"]  # fmt: skip
    exception = ["BEGIN:VEVENT", f"UID:{uid}@nota.test", f"DTSTAMP:{STAMP}", f"RECURRENCE-ID;TZID=Europe/Berlin:{local(moved, hour)}",
                 f"DTSTART;TZID=Europe/Berlin:{local(moved, hour + 1, 30)}", f"DTEND;TZID=Europe/Berlin:{local(moved, hour + 2, 30)}",
                 f"SUMMARY:{escape(name)} (moved)", "END:VEVENT"]  # fmt: skip
    return uid + ".ics", calendar(master + exception)


def task(index, rng, base):
    """One VTODO: a due date (a day, Berlin time or UTC) for half of them, priority, categories, 20 % done."""
    uid = f"gen-td-{index:05d}"
    lines = [
        "BEGIN:VTODO",
        f"UID:{uid}@nota.test",
        f"DTSTAMP:{STAMP}",
        f"SUMMARY:{escape(rng.choice(CHORES))} {index}",
    ]
    if rng.random() < 0.5:
        day = base + dt.timedelta(days=rng.randint(-20, 120))
        form = rng.random()
        if form < 0.4:
            lines.append(f"DUE;VALUE=DATE:{ymd(day)}")
        elif form < 0.8:
            lines.append(
                f"DUE;TZID=Europe/Berlin:{local(day, rng.randint(6, 21), rng.choice((0, 30)))}"
            )
        else:
            lines.append(f"DUE:{local(day, rng.randint(6, 21))}Z")
    if rng.random() < 0.5:
        lines.append(f"PRIORITY:{rng.randint(1, 9)}")
    if rng.random() < 0.4:
        lines.append(
            "CATEGORIES:"
            + ",".join(escape(c) for c in rng.sample(CATEGORIES, rng.randint(1, 3)))
        )
    lines += text_props(rng, 0.0, 0.15)
    state = rng.random()
    if state < 0.20:
        done = base - dt.timedelta(days=rng.randint(0, 60))
        lines += [
            "STATUS:COMPLETED",
            f"COMPLETED:{local(done, 12)}Z",
            "PERCENT-COMPLETE:100",
        ]
    elif state < 0.25:
        lines += ["STATUS:IN-PROCESS", "PERCENT-COMPLETE:%d" % rng.choice((10, 50, 80))]
    else:
        lines.append("STATUS:NEEDS-ACTION")
    return uid + ".ics", calendar(lines + ["END:VTODO"])


def list_path(number):
    """The collection of task list `number` (0-based): the seed's own first, then tasks-2, tasks-3, ..."""
    return TASKS_HOME if number == 0 else f"/{USER}/tasks-{number + 1}/"


def tomorrow_event(day):
    lines = ["BEGIN:VEVENT", "UID:edit-tomorrow@nota.test", f"DTSTAMP:{STAMP}", f"DTSTART;TZID=Europe/Berlin:{local(day, 10)}",
             f"DTEND;TZID=Europe/Berlin:{local(day, 11)}", "SUMMARY:Tomorrow's errand", "END:VEVENT"]  # fmt: skip
    return calendar(lines)


def mark_done(text, when):
    """The open VTODO as a done one (the `task-done` edit); raises if it is not open."""
    if "STATUS:NEEDS-ACTION" not in text:
        raise Failure("the seed task is not open any more (reset.sh first)")
    done = [f"COMPLETED:{when}", "PERCENT-COMPLETE:100"]
    text = text.replace("STATUS:NEEDS-ACTION", "STATUS:COMPLETED")
    return text.replace("END:VTODO", "\r\n".join(done) + "\r\nEND:VTODO", 1)


def touch(text):
    """A changed copy of an object: the first SUMMARY gets ' (edited)' once and SEQUENCE goes up by one (the first VEVENT/VTODO)."""
    lines = text.replace("\r\n", "\n").rstrip("\n").split("\n")
    first = next(i for i, line in enumerate(lines) if line.startswith("SUMMARY"))
    if not lines[first].endswith(" (edited)"):
        lines[first] += " (edited)"
    seq = next(
        (i for i, line in enumerate(lines) if line.startswith("SEQUENCE:")), None
    )
    if seq is None:
        lines.insert(first + 1, "SEQUENCE:1")
    else:
        lines[seq] = "SEQUENCE:%d" % (int(lines[seq][9:]) + 1)
    return "\r\n".join(lines) + "\r\n"


class Failure(Exception):
    pass


class Dav:
    """A kept-alive HTTP(S) connection with Basic auth; TLS verifies against the test CA (plain HTTP only to a loopback host)."""

    def __init__(self, url, secret, cafile):
        m = re.fullmatch(r"(https?)://([^/:]+)(?::(\d+))?/?", url)
        if not m:
            raise Failure(f"not a base URL: {url}")
        self.scheme, self.host = m.group(1), m.group(2)
        self.port = int(m.group(3) or (443 if self.scheme == "https" else 80))
        if self.scheme == "http" and self.host not in ("127.0.0.1", "localhost"):
            raise Failure("plain http only to 127.0.0.1 or localhost")
        self.ctx = (
            ssl.create_default_context(cafile=str(cafile))
            if self.scheme == "https"
            else None
        )
        self.auth = "Basic " + base64.b64encode(f"{USER}:{secret}".encode()).decode()
        self.conn = None
        self.writes = 0

    def close(self):
        if self.conn:
            self.conn.close()
            self.conn = None

    def request(self, method, path, body=None, headers=None):
        data = body.encode() if isinstance(body, str) else body
        for attempt in (0, 1):
            if self.conn is None:
                cls = (
                    http.client.HTTPSConnection
                    if self.ctx
                    else http.client.HTTPConnection
                )
                kw = {"context": self.ctx} if self.ctx else {}
                self.conn = cls(self.host, self.port, timeout=30, **kw)
                self.conn.connect()
                self.conn.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            try:
                self.conn.request(
                    method,
                    path,
                    body=data,
                    headers={"Authorization": self.auth, **(headers or {})},
                )
                resp = self.conn.getresponse()
                out = (
                    resp.status,
                    {k.lower(): v for k, v in resp.getheaders()},
                    resp.read().decode("utf-8"),
                )
                if method not in ("GET", "PROPFIND"):
                    self.writes += 1
                return out
            except (
                http.client.RemoteDisconnected,
                http.client.CannotSendRequest,
                BrokenPipeError,
                ConnectionResetError,
            ):
                self.conn = None
                if attempt:
                    raise Failure(f"{method} {path}: the server closed the connection")
        raise AssertionError("unreachable")

    def expect(self, method, path, ok, body=None, headers=None):
        status, hdr, text = self.request(method, path, body, headers)
        if status == 401:
            raise Failure("401: wrong user or password (check --secret-file)")
        if status not in ok:
            hint = (
                " (already seeded: run tools/caldav/reset.sh first)"
                if status == 412
                else ""
            )
            raise Failure(f"{method} {path}: {status}{hint}")
        return hdr, text

    def put_new(self, path, text):
        self.expect("PUT", path, (201,), text, {**ICS, "If-None-Match": "*"})

    def put_over(self, path, text, etag):
        self.expect("PUT", path, (200, 201, 204), text, {**ICS, "If-Match": etag})

    def fetch(self, path):
        hdr, text = self.expect("GET", path, (200,))
        return text, hdr.get("etag", "")

    def listing(self, path):
        """The item names of a collection with their ETags (PROPFIND, Depth 1)."""
        body = '<d:propfind xmlns:d="DAV:"><d:prop><d:getetag/></d:prop></d:propfind>'
        _, text = self.expect("PROPFIND", path, (207,), body, {**XML, "Depth": "1"})
        out = {}
        for resp in ET.fromstring(text).findall("d:response", NS):
            href = resp.findtext("d:href", namespaces=NS) or ""
            etag = resp.findtext(".//d:getetag", namespaces=NS) or ""
            if href.startswith(path) and href != path:
                out[href[len(path) :]] = etag
        return out

    def make_list(self, path, title):
        body = (
            '<c:mkcalendar xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:set><d:prop>'
            f'<d:displayname>{title}</d:displayname><c:supported-calendar-component-set><c:comp name="VTODO"/>'
            "</c:supported-calendar-component-set></d:prop></d:set></c:mkcalendar>"
        )
        status, _, _ = self.request("MKCALENDAR", path, body, XML)
        if status not in (201, 405, 409):  # 405/409: it exists already
            raise Failure(f"MKCALENDAR {path}: {status}")

    def rename(self, path, title):
        body = f'<d:propertyupdate xmlns:d="DAV:"><d:set><d:prop><d:displayname>{title}</d:displayname></d:prop></d:set></d:propertyupdate>'
        self.expect("PROPPATCH", path, (207,), body, XML)


def fill(dav, args, out):
    base = dt.date.fromisoformat(args.base)
    rng = random.Random(f"{args.seed}:fill")
    for number in range(1, args.lists):
        dav.make_list(list_path(number), f"Generated list {number + 1}")
    batches = [
        (EVENTS_HOME, event, args.events),
        (EVENTS_HOME, series, args.series),
        (None, task, args.tasks),
    ]
    for home, make, count in batches:
        for index in range(1, count + 1):
            name, text = make(index, rng, base)
            target = home or list_path((index - 1) % args.lists)
            dav.put_new(target + name, text)
            if index % 500 == 0:
                out(f"  {make.__name__}: {index} of {count}")


def generated(dav):
    """Every generated object as a path, sorted: the events' home, then each task list."""
    homes = [f"/{USER}/{name}" for name in sorted(dav.listing(f"/{USER}/")) if name.endswith("/")]
    paths = []
    for home in homes:
        paths += [home + name for name in sorted(dav.listing(home)) if name.startswith("gen-")]
    return paths


def change(dav, args, out):
    paths = generated(dav)
    rng = random.Random(f"{args.seed}:change")
    if args.change + args.remove > len(paths):
        raise Failure(
            f"--change and --remove ask for {args.change + args.remove} objects, the server has {len(paths)} generated ones"
        )
    picked = rng.sample(paths, args.change + args.remove)
    for path in picked[: args.change]:
        text, etag = dav.fetch(path)
        dav.put_over(path, touch(text), etag)
    for path in picked[args.change :]:
        _, etag = dav.fetch(path)
        dav.expect("DELETE", path, (200, 204), None, {"If-Match": etag})
    out(f"  changed {args.change}, removed {args.remove}")


def upsert(dav, path, text):
    status, _, _ = dav.request("PUT", path, text, {**ICS, "If-None-Match": "*"})
    if status == 412:
        _, etag = dav.fetch(path)
        dav.put_over(path, text, etag)
    elif status != 201:
        raise Failure(f"PUT {path}: {status}")


def edits(dav, names, today, out):
    if "task-done" in names:
        text, etag = dav.fetch(TASKS_HOME + SEED_OPEN)
        dav.put_over(
            TASKS_HOME + SEED_OPEN, mark_done(text, ymd(today) + "T080000Z"), etag
        )
        out("  task-done: the seed's open task is done")
    if "event-tomorrow" in names:
        upsert(
            dav,
            EVENTS_HOME + "edit-tomorrow.ics",
            tomorrow_event(today + dt.timedelta(days=1)),
        )
        out(
            f"  event-tomorrow: an event on {today + dt.timedelta(days=1)} at 10:00 Berlin"
        )
    if "list-rename" in names:
        dav.rename(TASKS_HOME, RENAMED)
        out(f"  list-rename: {TASKS_HOME} is now called {RENAMED!r}")


def parse(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--events", type=int, default=0, help="single events (default 0)")
    ap.add_argument(
        "--tasks", type=int, default=0, help="tasks over the lists (default 0)"
    )
    ap.add_argument(
        "--series",
        type=int,
        default=0,
        help="weekly series, extra to --events (default 0)",
    )
    ap.add_argument(
        "--lists",
        type=int,
        default=1,
        help="task lists, the seed's own included (default 1)",
    )
    ap.add_argument("--seed", default="1", help="the random seed (default 1)")
    ap.add_argument(
        "--base",
        default="2026-11-01",
        help="the date the spread is centred on (default 2026-11-01)",
    )
    ap.add_argument(
        "--change",
        type=int,
        default=0,
        metavar="M",
        help="change M generated objects through the server",
    )
    ap.add_argument(
        "--remove",
        type=int,
        default=0,
        metavar="R",
        help="delete R generated objects through the server",
    )
    ap.add_argument(
        "--edit",
        action="append",
        choices=("task-done", "event-tomorrow", "list-rename", "all"),
        default=[],
    )
    ap.add_argument(
        "--today",
        default=None,
        help="the date of event-tomorrow's 'today' (default: the clock)",
    )
    ap.add_argument(
        "--base-url",
        default="https://127.0.0.1:5232",
        help="the server (default https://127.0.0.1:5232)",
    )
    ap.add_argument(
        "--cafile", default=str(HERE.parent / "fakeservice" / "ca.local.pem")
    )
    ap.add_argument("--secret-file", default=str(HERE / "config.local" / "secret"))
    args = ap.parse_args(argv)
    if (
        min(args.events, args.tasks, args.series, args.change, args.remove) < 0
        or args.lists < 1
    ):
        ap.error("counts must not be negative and --lists is at least 1")
    if args.tasks and args.lists > args.tasks:
        ap.error("--lists is larger than --tasks")
    return args


def run(args, out=print):
    try:
        secret = Path(args.secret_file).read_text().strip()
    except OSError:
        raise Failure(
            f"no secret at {args.secret_file}: run tools/caldav/start.sh once"
        )
    dav = Dav(args.base_url, secret, args.cafile)
    try:
        if args.events or args.tasks or args.series:
            fill(dav, args, out)
            out(
                f"filled: {args.events} events, {args.series} series, {args.tasks} tasks, {args.lists} lists"
            )
        if args.change or args.remove:
            change(dav, args, out)
        names = (
            {"task-done", "event-tomorrow", "list-rename"}
            if "all" in args.edit
            else set(args.edit)
        )
        if names:
            today = dt.date.fromisoformat(args.today) if args.today else dt.date.today()
            edits(dav, names, today, out)
        out(f"done: {dav.writes} writes through the server")
    finally:
        dav.close()


def main(argv=None):
    args = parse(argv)
    try:
        run(args)
    except (Failure, OSError, ssl.SSLError) as err:
        print(f"seed.py: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

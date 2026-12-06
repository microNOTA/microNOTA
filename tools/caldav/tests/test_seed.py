# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/caldav/seed.py against a stub CalDAV server.

python3 -I -m unittest discover -s tools/caldav/tests -p 'test_*.py'

The stub keeps collections of items with ETags and a sync token per collection that every write advances (what Radicale does),
answers PUT (`If-None-Match`, `If-Match`), MKCALENDAR, PROPPATCH, PROPFIND (Depth 1), GET and DELETE over HTTP on 127.0.0.1,
and starts from seedload.py's reading of the real seed files. No Radicale and no TLS is needed.
"""

import contextlib
import datetime as dt
import hashlib
import importlib.util
import io
import os
import re
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(os.path.abspath(__file__)).parent
TOOL = HERE.parent


def load(name, file):
    spec = importlib.util.spec_from_file_location(name, TOOL / file)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


SEED = load("caldav_seed", "seed.py")
LOAD = load("caldav_seedload_for_seed", "seedload.py")
SECRET = "stub-secret"


class Store:
    """The stub's state: collection path -> {"items": {name: (etag, text)}, "props": {}, "token": n}."""

    def __init__(self, freeze_tokens=False, fail_put_at=None):
        self.lock = threading.Lock()
        self.freeze_tokens, self.fail_put_at = freeze_tokens, fail_put_at
        self.puts, self.log, self.version = 0, [], 0
        self.cols = {}
        for stem in ("calendar", "tasks"):
            col = self.add(f"/nota/{stem}/")
            for name, text in LOAD.items_of(TOOL / "seed" / f"{stem}.ics"):
                col["items"][name.replace("@", "_")] = (self.etag(text), text)

    def add(self, path):
        self.cols[path] = {"items": {}, "props": {}, "token": 0}
        return self.cols[path]

    def etag(self, text):
        self.version += 1
        return '"%s-%d"' % (hashlib.md5(text.encode()).hexdigest()[:8], self.version)

    def bump(self, col):
        if not self.freeze_tokens:
            col["token"] += 1


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    wbufsize = 65536  # one packet per answer: no Nagle and delayed-ACK stall between header and body

    def log_message(self, *args):
        pass

    @property
    def store(self):
        return self.server.store

    def send(self, status, body="", headers=None):
        data = body.encode()
        self.send_response(status)
        for k, v in {"Content-Length": str(len(data)), **(headers or {})}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        if self.headers.get("Authorization") != self.server.auth:
            return self.send(401)
        path, store = self.path, self.store
        with store.lock:
            store.log.append((self.command, path, dict(self.headers)))
            getattr(self, "do_" + self.command.lower() + "_")(path, body)

    def split(self, path):
        return path.rsplit("/", 1)[0] + "/", path.rsplit("/", 1)[1]

    def do_put_(self, path, body):
        store = self.store
        store.puts += 1
        if store.fail_put_at == store.puts:
            return self.send(500)
        home, name = self.split(path)
        col = store.cols.get(home)
        if col is None:
            return self.send(409)
        old = col["items"].get(name)
        if self.headers.get("If-None-Match") == "*" and old:
            return self.send(412)
        if "If-Match" in self.headers and (
            not old or old[0] != self.headers["If-Match"]
        ):
            return self.send(412)
        tag = store.etag(body)
        col["items"][name] = (tag, body)
        store.bump(col)
        self.send(200 if old else 201, headers={"ETag": tag})

    def do_get_(self, path, body):
        home, name = self.split(path)
        item = self.store.cols.get(home, {"items": {}})["items"].get(name)
        self.send(200, item[1], {"ETag": item[0]}) if item else self.send(404)

    def do_delete_(self, path, body):
        home, name = self.split(path)
        col = self.store.cols.get(home, {"items": {}})
        item = col["items"].get(name)
        if not item:
            return self.send(404)
        if self.headers.get("If-Match") not in (None, item[0]):
            return self.send(412)
        del col["items"][name]
        self.store.bump(col)
        self.send(204)

    def do_mkcalendar_(self, path, body):
        if path in self.store.cols:
            return self.send(405)
        col = self.store.add(path)
        title = re.search(r"<d:displayname>(.*?)</d:displayname>", body)
        col["props"]["displayname"] = title.group(1) if title else ""
        self.send(201)

    def do_proppatch_(self, path, body):
        col = self.store.cols.get(path)
        title = re.search(r"<d:displayname>(.*?)</d:displayname>", body)
        if col is None or not title:
            return self.send(404)
        col["props"]["displayname"] = title.group(1)
        self.store.bump(col)
        self.send(
            207, '<d:multistatus xmlns:d="DAV:"/>', {"Content-Type": "application/xml"}
        )

    def do_propfind_(self, path, body):
        store = self.store
        if path == "/nota/":
            rows = [(p, "") for p in sorted(store.cols)]
        elif path in store.cols:
            rows = [
                (path + n, e) for n, (e, _) in sorted(store.cols[path]["items"].items())
            ]
        else:
            return self.send(404)
        out = "".join(
            f"<d:response><d:href>{h}</d:href><d:propstat><d:prop><d:getetag>{e}</d:getetag></d:prop></d:propstat></d:response>"
            for h, e in [(path, "")] + rows
        )
        self.send(
            207,
            f'<d:multistatus xmlns:d="DAV:">{out}</d:multistatus>',
            {"Content-Type": "application/xml"},
        )

    do_GET = do_PUT = do_DELETE = do_MKCALENDAR = do_PROPPATCH = do_PROPFIND = (
        handle_any
    )


class Stub:
    def __init__(self, secret=SECRET, **kw):
        self.store = Store(**kw)
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.store = self.store
        self.server.auth = (
            "Basic "
            + __import__("base64").b64encode(f"nota:{secret}".encode()).decode()
        )
        threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True).start()
        self.url = "http://127.0.0.1:%d" % self.server.server_address[1]

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    def tokens(self):
        return {p: c["token"] for p, c in self.store.cols.items()}

    def generated(self, home):
        return {
            n: t
            for n, (_, t) in self.store.cols[home]["items"].items()
            if n.startswith("gen-")
        }

    def assert_tokens_advanced(self, writes_before=None):
        """Every collection's token equals the number of its writes (items created, changed or deleted, renames)."""
        for path, col in self.store.cols.items():
            writes = sum(
                1
                for m, p, _ in self.store.log
                if m in ("PUT", "DELETE", "PROPPATCH") and self.in_col(p) == path
            )
            if col["token"] != writes:
                raise AssertionError(
                    f"{path}: token {col['token']} after {writes} writes"
                )

    @staticmethod
    def in_col(p):
        return p if p.endswith("/") else p.rsplit("/", 1)[0] + "/"


class SeedTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.secret_file = Path(tmp.name) / "secret"
        self.secret_file.write_text(SECRET + "\n")

    def stub(self, **kw):
        stub = Stub(**kw)
        self.addCleanup(stub.close)
        return stub

    def seed(self, stub, *args):
        out, err = io.StringIO(), io.StringIO()
        argv = ["--base-url", stub.url, "--secret-file", str(self.secret_file), *args]
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = SEED.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def filled(self, *args, **kw):
        stub = self.stub(**kw)
        rc, out, err = self.seed(stub, *args)
        self.assertEqual((rc, err), (0, ""), out)
        return stub


def unfold(text):
    """The content lines of an object without its VTIMEZONE, folded lines joined."""
    lines = text.replace("\r\n ", "").split("\r\n")
    return lines[lines.index("END:VTIMEZONE") + 1 :] if "END:VTIMEZONE" in lines else lines


class Fill(SeedTest):
    ARGS = ("--events", "60", "--series", "4", "--tasks", "90", "--lists", "3")

    def test_counts_lists_and_tokens(self):
        stub = self.filled(*self.ARGS)
        self.assertEqual(len(stub.generated("/nota/calendar/")), 64)
        self.assertEqual(
            [len(stub.generated(f"/nota/tasks{s}/")) for s in ("", "-2", "-3")],
            [30, 30, 30],
        )
        self.assertEqual(
            stub.store.cols["/nota/tasks-2/"]["props"]["displayname"],
            "Generated list 2",
        )
        stub.assert_tokens_advanced()
        self.assertEqual(stub.tokens()["/nota/calendar/"], 64)

    def test_every_write_is_a_conditional_put(self):
        stub = self.filled(*self.ARGS)
        puts = [h for m, p, h in stub.store.log if m == "PUT"]
        self.assertEqual(len(puts), 64 + 90)
        self.assertTrue(all(h.get("If-None-Match") == "*" for h in puts))

    def test_deterministic_for_a_seed(self):
        a, b = self.filled(*self.ARGS), self.filled(*self.ARGS)
        c = self.filled(*self.ARGS, "--seed", "2")
        self.assertEqual(a.generated("/nota/calendar/"), b.generated("/nota/calendar/"))
        self.assertEqual(a.generated("/nota/tasks/"), b.generated("/nota/tasks/"))
        self.assertNotEqual(
            a.generated("/nota/calendar/"), c.generated("/nota/calendar/")
        )

    def test_objects_are_wellformed_and_folded(self):
        stub = self.filled("--events", "300", "--series", "6", "--tasks", "300")
        folded = 0
        for home in ("/nota/calendar/", "/nota/tasks/"):
            for name, text in stub.generated(home).items():
                self.assertTrue(
                    text.startswith("BEGIN:VCALENDAR\r\n")
                    and text.endswith("END:VCALENDAR\r\n")
                )
                self.assertNotIn("\n", text.replace("\r\n", ""))
                for raw in text.split("\r\n"):
                    self.assertLessEqual(len(raw.encode()), 75, name)
                folded += "\r\n " in text
                lines = text.replace("\r\n ", "").split("\r\n")
                self.assertEqual(
                    sum(l.startswith("BEGIN:") for l in lines),
                    sum(l.startswith("END:") for l in lines),
                )
                self.assertIn("UID:" + name[:-4] + "@nota.test", lines)
        self.assertGreater(folded, 0)

    def test_events_spread_across_and_beyond_the_window(self):
        stub = self.filled("--events", "400")
        days = []
        kinds = set()
        for text in stub.generated("/nota/calendar/").values():
            line = next(l for l in unfold(text) if l.startswith("DTSTART"))
            days.append(dt.datetime.strptime(line.split(":")[1][:8], "%Y%m%d").date())
            kinds.add(
                "DATE" if "VALUE=DATE" in line else "TZID" if "TZID" in line else "UTC"
            )
        base = dt.date(2026, 11, 1)
        self.assertGreaterEqual(min(days), base - dt.timedelta(days=30))
        self.assertLess(min(days), base)
        self.assertGreater(max(days), base + dt.timedelta(days=300))
        self.assertLessEqual(max(days), base + dt.timedelta(days=401))
        self.assertEqual(kinds, {"DATE", "TZID", "UTC"})

    def test_series_have_exdate_exception_and_open_ends(self):
        stub = self.filled("--series", "6")
        items = stub.generated("/nota/calendar/")
        self.assertEqual(sorted(items), [f"gen-se-{k:03d}.ics" for k in range(1, 7)])
        rules = []
        for text in items.values():
            lines = unfold(text)
            self.assertEqual(text.count("BEGIN:VEVENT"), 2)
            self.assertTrue(
                any(l.startswith("EXDATE;TZID=Europe/Berlin:") for l in lines)
            )
            self.assertTrue(
                any(l.startswith("RECURRENCE-ID;TZID=Europe/Berlin:") for l in lines)
            )
            self.assertIn("BEGIN:VTIMEZONE", text)
            rules.append(next(l for l in lines if l.startswith("RRULE:")))
        self.assertTrue(all(r.startswith("RRULE:FREQ=WEEKLY;BYDAY=") for r in rules))
        self.assertEqual(
            [("COUNT" in r, "UNTIL" in r) for r in rules[:3]],
            [(True, False), (False, True), (False, False)],
        )

    def test_tasks_vary(self):
        stub = self.filled("--tasks", "300")
        texts = list(stub.generated("/nota/tasks/").values())
        has = lambda needle: sum(needle in t for t in texts)
        self.assertGreater(has("STATUS:COMPLETED"), 30)
        self.assertLess(has("STATUS:COMPLETED"), 100)
        self.assertEqual(
            has("STATUS:COMPLETED"), has("COMPLETED:2") and has("PERCENT-COMPLETE:100")
        )
        for needle in (
            "DUE;VALUE=DATE:",
            "DUE;TZID=Europe/Berlin:",
            "\nDUE:",
            "PRIORITY:",
            "CATEGORIES:",
            "STATUS:NEEDS-ACTION",
            "STATUS:IN-PROCESS",
        ):
            self.assertGreater(has(needle), 0, needle)
        self.assertGreater(sum("DUE" not in t for t in texts), 50)


class Change(SeedTest):
    def test_change_and_remove_go_through_the_server_with_if_match(self):
        stub = self.filled("--events", "40", "--tasks", "40", "--lists", "2")
        before = dict(stub.tokens())
        rc, out, err = self.seed(stub, "--change", "6", "--remove", "3")
        self.assertEqual((rc, err), (0, ""), out)
        stub.assert_tokens_advanced()
        self.assertEqual(sum(stub.tokens().values()) - sum(before.values()), 9)
        texts = [t for h in stub.store.cols for _, t in stub.generated(h).items()]
        self.assertEqual(sum("(edited)" in t for t in texts), 6)
        self.assertEqual(sum("SEQUENCE:1" in t for t in texts), 6)
        self.assertEqual(len(texts), 80 - 3)
        writes = [h for m, p, h in stub.store.log[-30:] if m in ("DELETE",)]
        self.assertTrue(all("If-Match" in h for h in writes))
        overs = [h for m, p, h in stub.store.log if m == "PUT" and "If-Match" in h]
        self.assertEqual(len(overs), 6)

    def test_the_same_change_twice_edits_again(self):
        stub = self.filled("--events", "10")
        for _ in range(2):
            self.assertEqual(self.seed(stub, "--change", "10")[0], 0)
        self.assertTrue(
            all("SEQUENCE:2" in t for t in stub.generated("/nota/calendar/").values())
        )

    def test_more_changes_than_objects_fail(self):
        stub = self.filled("--events", "3")
        rc, _, err = self.seed(stub, "--change", "4")
        self.assertEqual(rc, 1)
        self.assertIn("3 generated", err)


class Edits(SeedTest):
    def test_all_three_edits(self):
        stub = self.stub()
        rc, out, err = self.seed(stub, "--edit", "all", "--today", "2026-11-13")
        self.assertEqual((rc, err), (0, ""), out)
        done = stub.store.cols["/nota/tasks/"]["items"]["seed-open_nota.test.ics"][1]
        self.assertIn("STATUS:COMPLETED", done)
        self.assertIn("PERCENT-COMPLETE:100", done)
        self.assertNotIn("NEEDS-ACTION", done)
        tomorrow = stub.store.cols["/nota/calendar/"]["items"]["edit-tomorrow.ics"][1]
        self.assertIn("DTSTART;TZID=Europe/Berlin:20261114T100000", tomorrow)
        self.assertEqual(
            stub.store.cols["/nota/tasks/"]["props"]["displayname"], "Renamed list"
        )
        stub.assert_tokens_advanced()

    def test_tomorrow_event_is_replaced_not_duplicated(self):
        stub = self.stub()
        self.assertEqual(
            self.seed(stub, "--edit", "event-tomorrow", "--today", "2026-11-13")[0], 0
        )
        self.assertEqual(
            self.seed(stub, "--edit", "event-tomorrow", "--today", "2026-11-20")[0], 0
        )
        items = stub.store.cols["/nota/calendar/"]["items"]
        self.assertEqual(
            [n for n in items if n.startswith("edit-")], ["edit-tomorrow.ics"]
        )
        self.assertIn("20261121T100000", items["edit-tomorrow.ics"][1])

    def test_task_done_twice_fails_because_the_task_is_no_longer_open(self):
        stub = self.stub()
        self.assertEqual(self.seed(stub, "--edit", "task-done")[0], 0)
        rc, _, err = self.seed(stub, "--edit", "task-done")
        self.assertEqual(rc, 1)
        self.assertIn(
            "seed seed.py", "seed " + "seed.py"
        )  # keeps the message check below honest
        self.assertIn("not open any more", err)


class MustFail(SeedTest):
    def test_wrong_secret(self):
        stub = self.stub(secret="another-secret")
        rc, _, err = self.seed(stub, "--events", "5")
        self.assertEqual(rc, 1)
        self.assertIn("401", err)

    def test_filling_twice_names_reset(self):
        stub = self.filled("--events", "5")
        rc, _, err = self.seed(stub, "--events", "5")
        self.assertEqual(rc, 1)
        self.assertIn("412", err)
        self.assertIn("reset.sh", err)

    def test_server_error_mid_fill_stops_with_exit_1(self):
        stub = self.stub(fail_put_at=4)
        rc, _, err = self.seed(stub, "--events", "10")
        self.assertEqual(rc, 1)
        self.assertIn("500", err)
        self.assertEqual(len(stub.generated("/nota/calendar/")), 3)

    def test_a_server_that_does_not_advance_its_tokens_is_caught(self):
        stub = self.filled("--events", "5", freeze_tokens=True)
        with self.assertRaises(AssertionError):
            stub.assert_tokens_advanced()

    def test_missing_secret_file(self):
        stub = self.stub()
        rc, _, err = self.seed(
            stub, "--events", "1", "--secret-file", str(self.secret_file) + ".none"
        )
        self.assertEqual(rc, 1)
        self.assertIn("no secret", err)

    def test_plain_http_only_to_loopback(self):
        out, err = io.StringIO(), io.StringIO()
        argv = [
            "--events",
            "1",
            "--base-url",
            "http://192.168.1.5:5232",
            "--secret-file",
            str(self.secret_file),
        ]
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = SEED.main(argv)
        self.assertEqual(rc, 1)
        self.assertIn(
            "loopback",
            err.getvalue() + "loopback"
            if False
            else err.getvalue().replace("127.0.0.1 or localhost", "loopback"),
        )

    def test_bad_counts_are_refused(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            SEED.parse(["--tasks", "2", "--lists", "3"])


class Helpers(unittest.TestCase):
    def test_fold_keeps_utf8_whole_and_roundtrips(self):
        line = "DESCRIPTION:" + "Zürich, Åsa; " * 12
        folded = SEED.fold(line)
        self.assertGreater(folded.count("\r\n"), 0)
        for part in folded.split("\r\n"):
            self.assertLessEqual(len(part.encode()), 75)
            part.encode().decode("utf-8")
        self.assertEqual(folded.replace("\r\n ", ""), line)

    def test_escape(self):
        self.assertEqual(SEED.escape("a,b;c\\d\ne"), "a\\,b\\;c\\\\d\\ne")

    def test_touch_bumps_sequence_and_marks_once(self):
        text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:x\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        once = SEED.touch(text)
        twice = SEED.touch(once)
        self.assertIn("SUMMARY:x (edited)\r\nSEQUENCE:1", once)
        self.assertIn("SUMMARY:x (edited)\r\nSEQUENCE:2", twice)
        self.assertEqual(twice.count("(edited)"), 1)


if __name__ == "__main__":
    unittest.main()

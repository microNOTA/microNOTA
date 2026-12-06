# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the analyser's reading of field log v5.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'

The fixtures are the sim's `fl=5` day (`tests/day5`, and `tests/day5content` from a build with `fieldlog-content`), both written
by `field_day_v5` and never edited here; the older days (`day`, `day4`, `old`) must read as before; the rest are small texts
built in the test. `test_the_check_that_must_fail` is the case that has to FAIL for the run to prove the check works.
"""

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")
README = os.path.join(os.path.dirname(HERE), "README.md")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_v5", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_v5"] = A
spec.loader.exec_module(A)


def files(day, *names):
    return [os.path.join(HERE, day, n) for n in (names or ("TELEM.TXT", "FLD_0001.LOG"))]


DAY5, DAY5C = files("day5"), files("day5content")


def section(text, title):
    """The body of the `### title` subsection of a report."""
    head = f"### {title}\n"
    start = text.index(head) + len(head)
    ends = [i for i in (text.find("\n### ", start), text.find("\n## ", start)) if i >= 0]
    return text[start : min(ends) if ends else len(text)]


T = "T,boot={b},wake={w},utc={u},awake_ms={a},vbat_start={v0},vbat_end={v1},fl=5{tail}\n"
TIMER = (
    "T,boot={b},wake=timer,utc={u},awake_ms=140,vbat_start={v},vbat_end={v},rec_s=0,play_s=0,web_home_s=0,web_ap_s=0,req=0,"
    "net=0,tx=0,wake_short=0,frame_ms=na,cap_ms=na,rst=deep_sleep,unexp=0,fl=5,drift={d},alm=0,for=none{uncov},build=x,fc=0\n"
)


def timer(boot, utc, drift, v=3900, uncov=False):
    return TIMER.format(b=boot, u=utc, d=drift, v=v, uncov=",uncov=1" if uncov else "")


def session(boot, utc=2000, wake="button_a", awake_ms=60000, events=(), tail="", v0=4000, v1=3990):
    """(`T,` text, `S,` block text) of one session; `events` are `up,rest` pairs."""
    t = T.format(b=boot, w=wake, u=utc, a=awake_ms, v0=v0, v1=v1, tail=tail)
    f = f"S,boot={boot},utc={utc},wake={wake},awake_ms={awake_ms}\n"
    f += "".join(f"E,boot={boot},up={up},k={rest}\n" for up, rest in events)
    return t, f


class Case(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = self._tmp.name

    def write(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)
        return path

    def analyse(self, telem="", *fld):
        paths = [self.write("TELEM.TXT", telem)] if telem else []
        paths += [self.write(f"FLD_{i + 1:04d}.LOG", text) for i, text in enumerate(fld)]
        return A.analyse(paths)


class Day5Test(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.res = A.analyse(DAY5)
        cls.text = cls.res.text
        cls.by_boot = {s.boot: s for s in cls.res.sessions}

    def test_the_section_exists_and_names_its_parts(self):
        self.assertIn("Field log v5 (`fl=5`)", self.text)
        for part in (
            "Attempts per memo",
            "Queue history",
            "Alarms: planned, fired, missed",
            "Why a trigger stayed offline",
            "Date resolutions",
            "Polls while awake",
            "Battery over the day and the night",
            "The clock's drift at the timer wakes",
            "The log's own room (flushed blocks, dropped lines)",
        ):
            self.assertIn(f"### {part}\n", self.text, part)

    def test_flushed_lines_come_back_to_their_session(self):
        self.assertEqual(len(self.res.sessions), 17)
        self.assertEqual(len(self.res.data.blocks), 5)
        self.assertFalse(any(b.rec.raw == A.NO_HEADER for b in self.res.data.blocks))
        flushed = self.by_boot[17]
        self.assertEqual(len(flushed.kind("q")), 300)
        self.assertEqual(flushed.s("flush"), "1")
        header = flushed.block.rec.lineno
        before = [e for e in flushed.events if e.lineno < header]
        self.assertGreaterEqual(len(before), 256, "the flushed lines lie before the S, line in the file")
        self.assertIs(flushed.events[0], before[0], "and come first in the session")

    def test_the_wire_line_and_the_attempt_line_are_not_counted_together(self):
        row = next(l for l in self.text.splitlines() if l.startswith("| transcription ms"))
        self.assertIn("| 2 | 3700 |", row)
        att = A.attempt_lines(self.res.sessions, "tx")
        wire = A.wire_lines(self.res.sessions, "tx")
        self.assertEqual((len(att), len(wire)), (3, 2))
        self.assertTrue(all("cl" in e.fields for _, e in att))
        self.assertTrue(all("class" in e.fields for e in wire))

    def test_attempts_per_memo(self):
        body = section(self.text, "Attempts per memo")
        self.assertIn("| tx | 5 | 2 | transient:503/answered > text | 1 |", body)
        self.assertIn("| org | 4 | 1 | answer |", body)
        self.assertIn("`org` attempt line with no memo (`m=na`): ended", body)
        self.assertNotIn("title (`ttl`", body, "no content, no title column")
        self.assertLess(body.index("| tx | 5 |"), body.index("| org | 4 |"), "a failed attempt first")

    def test_queue_history_groups_equal_paths_and_flags_the_open_ones(self):
        body = section(self.text, "Queue history")
        self.assertIn("315 queue change(s) of 304 (step, memo) pair(s)", body)
        row = next(l for l in body.splitlines() if "5001, 5002" in l)
        self.assertIn("| tx | queued | 300 |", row)
        self.assertIn("open at the end", row)
        self.assertIn("| tx | queued > taken > skipped > taken > done | 1 | 5 |", body)
        done = next(l for l in body.splitlines() if "queued > taken > done |" in l and l.startswith("| org"))
        self.assertNotIn("open", done)

    def test_alarms_are_fired_missed_or_open(self):
        body = section(self.text, "Alarms: planned, fired, missed")
        self.assertIn("planned 11 (7 of them clear the chip), fired 1, missed 3", body)
        self.assertRegex(body, r"\| 2025-10-06 09:10:00Z \| 2 \| fired \| boot 2 alarm .* \| 1 \|")
        self.assertRegex(body, r"\| 2025-10-06 09:20:02Z \| 2 \| \*\*missed\*\* \| boot 15 alarm")
        self.assertIn("no alarm wake took it): 1 (boot 6).", body)

    def test_reasons_offline(self):
        body = section(self.text, "Why a trigger stayed offline")
        self.assertIn("| nothing | 5 | 1, 2, 15, 16, 17 |", body)
        self.assertIn("| join | 1 | 16 |", body)

    def test_polls_read_against_their_counter(self):
        body = section(self.text, "Polls while awake")
        self.assertIn("| boot 1 power_on 2025-10-06 08:59:59Z | 21 | 21 |", body)
        self.assertIn("3912 to 3912 (min 3912)", body)
        self.assertIn("| app | 2000 |", body)
        for s in self.res.sessions:
            if s.kind("poll"):
                self.assertEqual(len(s.kind("poll")), s.n("poll_n"), s.label())

    def test_the_night_is_a_stretch_with_its_voltage_at_both_ends(self):
        body = section(self.text, "Battery over the day and the night")
        night = [l for l in body.splitlines() if l.startswith("| 2025") and "| night |" in l]
        self.assertEqual(len(night), 4)
        self.assertTrue(all("| -4 | -2.0 |" in l for l in night), night)
        self.assertEqual(sum("| day |" in l for l in body.splitlines()), 9)
        self.assertTrue(any("boot 9 timer" in l for l in night))

    def test_the_nights_table_reads_the_timer_wakes_of_the_night(self):
        # boots 9 to 12 are the timer wakes of 23:11, 01:11, 03:11 and 05:11 UTC (every two hours in this fixture)
        rows = [l for l in section(self.text, "Battery over the day and the night").splitlines() if l.startswith("| night of")]
        self.assertEqual(len(rows), 1, rows)
        self.assertIn("| night of 2025-10-06 |", rows[0])
        self.assertIn("| 4 | 3966 | 3954 | -12 |", rows[0])

    def test_drift_under_a_second_is_noise(self):
        body = section(self.text, "The clock's drift at the timer wakes")
        self.assertRegex(body, r"\| boot 4 timer .* \| 420 \| noise \(under 1 s\) \|")
        self.assertRegex(body, r"\| boot 3 timer .* \| na \| na \|")
        self.assertRegex(body, r"\| boot 9 timer .* \| 2150 \| \*\*drift\*\* \|")
        self.assertIn("12 timer wake(s): 11 with a drift, 1 `na`, 6 of one second or more; largest 2230 ms", body)

    def test_the_room_names_the_flushed_session_and_nothing_dropped(self):
        body = section(self.text, "The log's own room (flushed blocks, dropped lines)")
        self.assertIn("| boot 17 button_a 2025-10-07 12:59:59Z | 1 | none | 308 | 0 | 0 |", body)

    def test_findings(self):
        texts = " ".join(f.text for f in self.res.findings)
        self.assertIn("1 attempt line(s) of a thread that ended", texts)
        self.assertIn("1 reminder(s) found missed without a tone", texts)
        self.assertIn("1 timer wake(s) found a reminder due more than 60 s ago", texts)
        self.assertIn("6 timer wake(s) with the chip's clock one second or more from the system time", texts)
        self.assertNotIn("`drop=`", texts)
        self.assertNotIn("drift=na", texts)

    def test_every_finding_quotes_a_line(self):
        for f in self.res.findings:
            self.assertTrue(f.evidence, f.text)

    def test_values(self):
        found = A.find_values(self.res)
        got = {n: found[n].value for n in found if n.startswith(("alm_", "uncov", "clock_", "tx_att", "org_att", "fld_d", "fld_f"))}
        self.assertEqual(
            got,
            {
                "alm_fired.count": 1,
                "alm_missed.count": 3,
                "alm_planned.count": 11,
                "uncov.count": 1,
                "clock_drift_abs_ms.max": 2230,
                "tx_attempts.count": 3,
                "org_attempts.count": 3,
                "fld_dropped.sum": 0,
                "fld_flush.sum": 1,
            },
        )
        self.assertEqual(found["uncov.count"].where(), "TELEM.TXT:6")
        self.assertEqual(found["clock_drift_abs_ms.max"].where(), "TELEM.TXT:14")


class ContentTest(unittest.TestCase):
    def test_titles_show_only_when_the_build_logged_them(self):
        text = A.analyse(DAY5C).text
        body = section(text, "Attempts per memo")
        self.assertIn("title (`ttl`, content builds)", body)
        self.assertIn("| org | 4 | Zebra dentist visit | 1 | answer |", body)
        self.assertIn("| org | 5 | Memo 5 organised | 1 | answer |", body)
        self.assertNotIn("Zebra", A.analyse(DAY5).text)


class OlderFixturesTest(unittest.TestCase):
    def test_a_log_without_fl5_has_no_v5_section_and_the_same_requests(self):
        for day, n in (("day", 3), ("old", None)):
            names = ("TELEM.TXT", "FLD_0001.LOG") if day == "day" else ("TELEM.TXT",)
            res = A.analyse(files(day, *names))
            self.assertNotIn("Field log v5", res.text, day)
            if n:
                self.assertEqual(len(res.sessions), n)
            found = A.find_values(res)
            for name in ("alm_fired.count", "uncov.count", "tx_attempts.count", "fld_dropped.sum", "fld_flush.sum"):
                self.assertNotIn(name, found, f"{day} {name}: no data, never 0")

    def test_day4_reads_with_the_v5_part_and_the_wire_lines_alone_in_the_request_table(self):
        res = A.analyse(files("day4"))
        self.assertEqual(len(res.sessions), 4)
        self.assertIn("Field log v5", res.text)
        self.assertIn("| transcription ms (`k=tx`) | 1 | 3700 |", res.text)


class FlushTest(Case):
    def test_a_flushed_group_joins_the_block_that_follows_it_even_in_the_next_file(self):
        t, block = session(7, events=[(900, "bat,what=rec,mv=3900")])
        flushed = "".join(f"E,boot=7,up={up},k=q,s=tx,m={up},ev=queued\n" for up in (10, 20, 30))
        other = "E,boot=6,up=5,k=q,s=tx,m=1,ev=queued\n"
        res = self.analyse(t, flushed, block)
        self.assertEqual(len(res.sessions), 1)
        self.assertEqual([e.fields["k"] for e in res.sessions[0].events], ["q", "q", "q", "bat"])
        res = self.analyse(t, flushed + block)
        self.assertEqual(len(res.sessions[0].kind("q")), 3)
        res = self.analyse(t, flushed + other + block)
        self.assertEqual(len(res.sessions), 3, "a group of another boot between is not merged")

    def test_a_flushed_group_without_its_block_stays_a_block_of_its_own(self):
        flushed = "E,boot=7,up=10,k=q,s=tx,m=1,ev=queued\n"
        res = self.analyse("", flushed)
        self.assertEqual(len(res.sessions), 1)
        self.assertEqual(res.data.blocks[0].rec.raw, A.NO_HEADER)


class DropsTest(Case):
    def test_drop_by_kind_is_a_finding_and_a_row_with_semicolons_split(self):
        t, block = session(3, tail=",drop=tx:3;q:1,flush=2")
        res = self.analyse(t, block)
        self.assertEqual(A.parse_drops("tx:3;q:1"), {"tx": 3, "q": 1})
        self.assertEqual(A.parse_drops(None), {})
        body = section(res.text, "The log's own room (flushed blocks, dropped lines)")
        self.assertIn("| boot 3 button_a", body)
        self.assertIn("| 2 | q 1; tx 3 |", body)
        self.assertTrue(any("`drop=` in 1 session line(s): q 1, tx 3" in f.text for f in res.findings))
        self.assertEqual(A.find_values(res)["fld_dropped.sum"].value, 4)
        self.assertEqual(A.find_values(res)["fld_flush.sum"].value, 2)

    def test_no_drop_key_is_no_finding(self):
        res = self.analyse(*session(3, tail=",flush=0"))
        self.assertFalse(any("`drop=`" in f.text for f in res.findings))
        self.assertIn("Nothing dropped", section(res.text, "The log's own room (flushed blocks, dropped lines)"))


class DriftTest(Case):
    def test_only_noise_is_no_finding_and_a_second_is(self):
        quiet = timer(1, 1000, 400) + timer(2, 8200, -999) + timer(3, 15400, 0)
        res = self.analyse(quiet)
        self.assertFalse(any("one second or more" in f.text for f in res.findings))
        self.assertIn("0 of one second or more; largest -999 ms", section(res.text, "The clock's drift at the timer wakes"))
        res = self.analyse(quiet + timer(4, 22600, -1000))
        self.assertTrue(any("1 timer wake(s) with the chip's clock one second" in f.text for f in res.findings))

    def test_na_everywhere_is_a_finding(self):
        res = self.analyse(timer(1, 1000, "na") + timer(2, 8200, "na"))
        self.assertTrue(any("`drift=na` at every one of 2 timer wake(s)" in f.text for f in res.findings))
        self.assertNotIn("clock_drift_abs_ms.max", A.find_values(res))

    def test_a_long_table_keeps_the_first_and_the_last_row(self):
        lines = "".join(timer(i, 1000 + 7200 * i, 2000 + i) for i in range(1, 100))
        body = section(self.analyse(lines).text, "The clock's drift at the timer wakes")
        self.assertIn("| boot 1 timer", body)
        self.assertIn("| boot 99 timer", body)
        self.assertIn("more timer wakes not shown", body)


class AttemptTest(Case):
    def test_a_failure_shows_its_status_net_kind_and_reach(self):
        ev = [
            (100, "tx,m=7,r=1,cl=transient,st=0,nk=timeout,rc=timed-out,ms=30000,tx=na,rx=na,n=1,hp=2,hv=0,hj=0"),
            (200, "tx,m=7,r=1,cl=service,st=429,nk=na,rc=answered,ms=800,tx=na,rx=na,n=2,hp=2,hv=0,hj=0"),
            (300, "tx,m=7,r=1,cl=text,st=na,nk=na,rc=na,ms=900,tx=na,rx=12,n=3,hp=2,hv=0,hj=0"),
            (400, "tx,bytes=1000,ms=900,class=text"),
        ]
        res = self.analyse(*session(1, events=ev))
        body = section(res.text, "Attempts per memo")
        self.assertIn("| tx | 7 | 3 | transient:no answer/timeout/timed-out > service:429/answered > text |", body)
        self.assertIn("transcription ms (`k=tx`) | 1 | 900 |", res.text)

    def test_an_answer_cut_at_the_output_limit_is_a_failed_attempt_of_its_own_class(self):
        # `cl=incomplete` counts as a failure like `transient`, with no status word
        ev = [
            (100, "org,m=3,r=1,cl=incomplete,st=na,nk=na,rc=na,ms=21000,tx=19000,rx=na,n=1,fs=0"),
            (200, "org,m=3,r=1,cl=answer,st=na,nk=na,rc=na,ms=2500,tx=19000,rx=na,n=2,fs=1"),
            (300, "org,m=1,r=1,cl=answer,st=na,nk=na,rc=na,ms=2500,tx=900,rx=na,n=3,fs=0"),
        ]
        res = self.analyse(*session(1, events=ev))
        body = section(res.text, "Attempts per memo")
        self.assertIn("| org | 3 | 2 | incomplete > answer | 1 |", body)
        self.assertLess(body.index("| org | 3 |"), body.index("| org | 1 |"), "the failed memo first")

    def test_an_ended_thread_and_a_refused_commit_are_a_finding(self):
        ev = [(1, "org,m=na,cl=ended,n=1"), (2, "org,m=9,cl=commit,st=na,nk=na,rc=na,ms=1,tx=na,rx=na,n=2")]
        res = self.analyse(*session(1, events=ev))
        text = [f for f in res.findings if f.category == "failed-request" and "cl=ended" in f.text]
        self.assertEqual(len(text), 1)
        self.assertEqual(len(text[0].evidence), 2)


class RunValuesTest(Case):
    """The values of the field board run: line kinds, timer wakes, the poll's cost, the build id."""

    def day(self):
        return A.find_values(A.analyse(DAY5))

    def test_the_kinds_of_line_and_the_timer_wakes_are_counted(self):
        got = {n: v.value for n, v in self.day().items() if n.endswith("_lines.count") or n.startswith("timer_") or n == "awake_ms.timer.max"}
        self.assertEqual(
            got,
            {
                "q_lines.count": 315,
                "off_lines.count": 6,
                "date_lines.count": 1,
                "poll_lines.count": 39,
                "timer_wakes.count": 12,
                "timer_drift.count": 11,
                "timer_alm.count": 12,
                "awake_ms.timer.max": 140,
            },
        )

    def test_an_old_log_has_none_of_them(self):
        found = A.find_values(A.analyse(files("old", "TELEM.TXT")))
        for name in ("q_lines.count", "timer_wakes.count", "timer_drift.count", "build_mismatch.count", "poll_us.max"):
            self.assertNotIn(name, found)

    def test_the_cost_of_a_poll_is_the_largest_us(self):
        poll = "E,boot=1,up={up},k=poll,free=91000,largest=48000,min=70000,mv=3912,mhz=80,st=app:1500{us}\n"
        t, block = session(1)
        block += poll.format(up=5000, us=",us=1840") + poll.format(up=10000, us=",us=2210") + poll.format(up=15000, us="")
        found = A.find_values(self.analyse(t, block))
        self.assertEqual(found["poll_us.max"].value, 2210)
        self.assertEqual(found["poll_lines.count"].value, 3)

    def build(self, ident):
        res = A.analyse(DAY5)
        res.build_id = ident
        return A.find_values(res)

    def test_a_line_of_another_build_is_a_mismatch(self):
        self.assertEqual(self.build("day5")["build_mismatch.count"].value, 0)
        found = self.build("0123456789")
        self.assertEqual(found["build_mismatch.count"].value, 12)

    def test_no_build_id_is_no_data(self):
        self.assertNotIn("build_mismatch.count", self.day())

    def test_the_command_line_takes_the_id(self):
        out = os.path.join(self.dir, "r.md")
        for ident, expect in (("day5", "0"), ("other", "12")):
            p = subprocess.run(
                [sys.executable, "-I", TOOL, *DAY5, "-o", out, "--values", "--build-id", ident],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(p.returncode, 0, p.stderr)
            with open(os.path.join(self.dir, "values.json"), encoding="utf-8") as fh:
                self.assertEqual(str(json.load(fh)["values"]["build_mismatch.count"]["value"]), expect)


class MustFailTest(Case):
    """The check that proves the reading: a run file that expects what the log does not have must FAIL (exit 1), and the
    same file against a clean log must PASS; an old log with no `fl=5` line must FAIL on no data, never pass on a zero."""

    RUN = '[[check]]\nvalue = "alm_missed.count"\nop = "=="\nlimit = 0\n\n[[check]]\nvalue = "fld_dropped.sum"\nop = "=="\nlimit = 0\n'

    def cli(self, paths, run):
        out = os.path.join(self.dir, "out", "report.md")
        runfile = self.write("run.toml", run)
        p = subprocess.run(
            [sys.executable, "-I", TOOL, *paths, "-o", out, "--assert", runfile],
            capture_output=True,
            text=True,
            check=False,
        )
        with open(os.path.join(os.path.dirname(out), "checks.md"), encoding="utf-8") as fh:
            return p.returncode, fh.read()

    def test_the_check_that_must_fail(self):
        code, checks = self.cli(DAY5, self.RUN)
        self.assertEqual(code, 1, checks)
        self.assertIn("FAIL", checks)
        row = next(l for l in checks.splitlines() if "alm_missed.count" in l)
        self.assertIn("FAIL", row)
        self.assertIn("3", row)
        drop = next(l for l in checks.splitlines() if "fld_dropped.sum" in l)
        self.assertIn("PASS", drop, "the second check holds, only the first fails")

    def test_the_same_checks_pass_on_a_clean_log(self):
        t, block = session(1, tail=",drop=tx:0")
        paths = [self.write("TELEM.TXT", t), self.write("FLD_0001.LOG", block)]
        res = A.analyse(paths)
        self.assertEqual(A.find_values(res)["alm_missed.count"].value, 0)
        code, checks = self.cli(paths, self.RUN)
        self.assertEqual(code, 0, checks)

    def test_an_old_log_has_no_data_for_them(self):
        code, checks = self.cli(files("old", "TELEM.TXT"), self.RUN)
        self.assertEqual(code, 1)
        self.assertEqual(checks.count("**FAIL no data**"), 2, checks)


class ReadmeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(README, encoding="utf-8") as fh:
            cls.text = fh.read()

    def test_the_new_values_and_keys_are_named(self):
        for name in ("alm_fired.count", "alm_missed.count", "uncov.count", "clock_drift_abs_ms.max", "tx_attempts.count", "org_attempts.count", "fld_dropped.sum", "fld_flush.sum"):
            self.assertIn(f"`{name}`", self.text, name)
        for key in ("drift", "alm", "uncov", "merge_flushed", "day5", "fl=5"):
            self.assertIn(key, self.text, key)

    def test_every_kind_of_the_day_is_a_row(self):
        res = A.analyse(DAY5)
        kinds = {e.fields["k"] for s in res.sessions for e in s.events}
        for kind in kinds - {"na"}:
            self.assertRegex(self.text, rf"\| `{kind}`", kind)


if __name__ == "__main__":
    unittest.main()


class NightTableTest(Case):
    """The night table is made of the runs of timer wakes between 22:00 and 06:00 UTC (the
    default period is 1 800 s). The log is built here: 2025-10-06 12:00Z on, a timer wake every half hour, the cell losing 1 mV
    a wake."""

    START = 1759752060  # 2025-10-06 12:01:00Z (a minute in, so that no wake sits on the edge of the night)
    PERIOD = 1800

    def log(self, wakes, skip=(), button_at=None):
        lines, boot = "", 1
        for i in range(wakes):
            if i in skip:
                continue
            lines += timer(boot, self.START + self.PERIOD * i, 3, v=4000 - i)
            boot += 1
            if button_at == i:
                lines += session(boot, self.START + self.PERIOD * i + 60, wake="button_a", v0=4000 - i, v1=4000 - i)[0]
                boot += 1
        return lines

    def body(self, wakes, **kw):
        return section(self.analyse(self.log(wakes, **kw)).text, "Battery over the day and the night")

    def rows(self, body):
        return [l for l in body.splitlines() if l.startswith("| night of")]

    def test_three_nights_are_three_rows_with_their_voltages(self):
        rows = self.rows(self.body(48 * 3 - 20))  # from 12:01 on day 1 to 05:31 on day 4
        self.assertEqual(len(rows), 3, rows)
        first = rows[0]
        self.assertIn("| 2025-10-06 22:01:00Z |", first)
        self.assertIn("| 7.5 |", first, "22:01 to 05:31")
        self.assertIn("| 16 |", first, "16 timer wakes")
        self.assertIn("| 3980 | 3965 | -15 | -2.0 |", first)

    def test_a_timer_wake_by_day_is_not_part_of_a_night(self):
        body = self.body(20)  # 12:00 to 21:30: no night yet
        self.assertEqual(self.rows(body), [])
        self.assertIn("No night in the log", body)
        self.assertNotIn("\nnone\n", body.split("Awake sessions")[0].split("Stretches")[0])

    def test_a_session_of_another_kind_cuts_the_night(self):
        # the button session at 01:00 (wake 26) splits the timer wakes into two runs, each at least two wakes long
        rows = self.rows(self.body(34, button_at=26))
        self.assertEqual(len(rows), 2, rows)

    def test_a_night_with_one_wake_is_no_night(self):
        body = self.body(46, skip=range(0, 45))  # one wake at 11:00 next... nothing in a row
        self.assertEqual(self.rows(body), [])

    def test_the_default_period_does_not_call_every_wake_early(self):
        res = self.analyse(self.log(40))
        self.assertNotIn("EARLY", res.text.split("## 14.")[1].split("## 15.")[0])

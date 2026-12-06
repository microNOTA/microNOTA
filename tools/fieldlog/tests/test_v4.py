# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the analyser's reading of field log v4.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'

The fixtures are the sim's `fl=4` day (`tests/day4`, written by `field_day_v4`; never edited here), the `fl=3` day
and the `fl=2` file; the rest are small texts built in the test.
"""

import importlib.util
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")
README = os.path.join(os.path.dirname(HERE), "README.md")
DAY4 = os.path.join(HERE, "day4")
DAY = os.path.join(HERE, "day")
OLD = os.path.join(HERE, "old")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_v4", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_v4"] = A
spec.loader.exec_module(A)

DAY4_FILES = [os.path.join(DAY4, "TELEM.TXT"), os.path.join(DAY4, "FLD_0001.LOG")]
DAY_FILES = [os.path.join(DAY, "TELEM.TXT"), os.path.join(DAY, "FLD_0001.LOG")]

T_LINE = "T,boot={b},wake={w},utc={u},awake_ms={a},vbat_start=4000,vbat_end=3990,fl=4\n"


def session(boot=1, wake="button_a", utc=2000, awake_ms=60000, events=()):
    """A `T,` line and an FLD block of one session: (telem text, fld text)."""
    t = T_LINE.format(b=boot, w=wake, u=utc, a=awake_ms)
    f = f"S,boot={boot},utc={utc},wake={wake},awake_ms={awake_ms}\n"
    f += "".join(f"E,boot={boot},up={up},k={rest}\n" for up, rest in events)
    return t, f


def heap(at, free, low):
    return f"heap,at={at},free={free},largest=1000,min={low}"


def hp(free, low):
    return f"hp,free={free},largest=1000,min={low}"


def section(text, title):
    """The body of the `### title` subsection of a report."""
    head = f"### {title}\n"
    start = text.index(head) + len(head)
    ends = [
        i for i in (text.find("\n### ", start), text.find("\n## ", start)) if i >= 0
    ]
    return text[start : min(ends) if ends else len(text)]


class Case(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = self._tmp.name

    def analyse(self, *sessions):
        paths = []
        for name, i in (("TELEM.TXT", 0), ("FLD_0001.LOG", 1)):
            path = os.path.join(self.dir, name)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write("".join(s[i] for s in sessions))
            paths.append(path)
        return A.analyse(paths)


class Day4Test(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.res = A.analyse(DAY4_FILES)
        cls.by_boot = {s.boot: s for s in cls.res.sessions}

    def test_it_reads_the_v4_day_whole(self):
        self.assertEqual(len(self.res.sessions), 4)
        self.assertEqual(self.res.data.bad, [])
        self.assertIn("## 16. Field log v4 (`fl=4`)", self.res.text)

    def test_the_timeline_joins_its_lines_and_adds_the_steps_up(self):
        entries, bad = A.timeline(self.by_boot[2])
        self.assertEqual(bad, 0)
        # up=105 for the first entry, then dt 1625, 0, 20000 on one line
        self.assertEqual(
            entries,
            [
                (105, "v.Reminder"),
                (1730, "g.AS"),
                (1730, "v.Home"),
                (21730, "v.Standby"),
            ],
        )
        first = self.by_boot[1]
        entries, bad = A.timeline(first)
        self.assertEqual((len(entries), bad), (63, 0))
        self.assertEqual(first.n("tl_n"), 63)
        self.assertEqual(entries[:2], [(195, "v.Home"), (2095, "g.AL")])
        # entry 32 opens the second line at its own `up`
        self.assertEqual(entries[32][0], 86230)
        self.assertEqual(A.timeline_end(first), (63, 0))

    def test_every_session_has_its_timeline_in_the_report(self):
        body = section(self.res.text, "Timeline per session")
        self.assertEqual(body.count("- **boot "), 4)
        self.assertIn("63 entries read", body)
        self.assertIn("0.2 Home · 2.1 A long · 2.2 Recording", body)
        self.assertIn("1.7 chord short · 1.7 Joining", body)

    def test_the_reminder_table_has_planned_shown_and_the_difference(self):
        rows = A.reminder_rows(self.res.sessions)
        self.assertEqual(len(rows), 1)
        r = rows[0]
        self.assertEqual(r["session"].boot, 2)
        self.assertEqual(r["plan"], 1759741800)
        # start = utc - awake_ms = 1759741823 - 22.295 s; the alert came up 105 ms after it
        self.assertAlmostEqual(r["shown"], 1759741800.81, places=3)
        self.assertEqual(r["off_ms"], 1010)
        self.assertEqual(r["clock_ms"], 810)
        self.assertEqual((r["woke"], r["outcome"]), ("alarm", "later"))
        body = section(self.res.text, "Reminders (planned, shown, difference)")
        self.assertIn(
            "| boot 2 alarm 2025-10-06 09:10:00Z | alarm | 2025-10-06 09:10:00Z | 2025-10-06 09:10:00Z | 1010 | 810 | later |",
            body,
        )

    def test_sessions_without_a_reminder_make_no_row(self):
        others = [s for s in self.res.sessions if s.boot != 2]
        self.assertEqual(A.reminder_rows(others), [])

    def test_the_fallback_has_its_reason_and_joins(self):
        rows = A.hotspot_rows(self.res.sessions)
        self.assertEqual(len(rows), 1)
        s, e = rows[0]
        self.assertEqual(s.boot, 4)
        self.assertEqual(
            (e.fields["why"], e.n("nets"), e.fields["j"]),
            ("none_found", 1, "0:8000:none_found"),
        )
        body = section(self.res.text, "Hotspot fallback reasons")
        self.assertIn("| 9.9 | none_found | 1 | net 0: 8 s none_found |", body)
        self.assertIn("| none_found | 1 |", body)

    def test_the_heap_over_time_comes_from_the_poll_lines(self):
        # the sim's poll runs every 5 s; the last session's block holds the part of the hour
        # that was not sent in mid-session
        ev = A.heap_series(self.by_boot[4])
        self.assertEqual(len(ev), 132)
        self.assertEqual([e.n("up") for e in ev[:2]], [3155095, 3160095])
        self.assertEqual(ev[-1].n("up"), 3810095)
        body = section(self.res.text, "Heap over time")
        self.assertIn(
            "| 132 | 3155.1 to 3810.1 | 99400 | 100900 | 102400 | -3000 | 79500 |", body
        )
        self.assertIn("| 4 | 5.1 to 20.1 | 120000 |", body)

    def test_the_markers_say_where_the_user_was(self):
        rows = A.marker_rows(self.res.sessions)
        self.assertEqual([e.n("n") for _, e, _, _ in rows], [1, 2])
        self.assertEqual(
            {(v, g) for _, _, v, g in rows}, {("Toast/Settings", "B long")}
        )
        body = section(self.res.text, "Markers")
        self.assertIn(
            "| 1 | 2025-10-06 09:01:36Z | 97.69 | Toast/Settings | B long |", body
        )

    def test_the_stack_lows_are_listed_with_their_event_and_screen(self):
        rows = A.stack_low_rows(self.res.sessions)
        self.assertEqual(
            [(e.n("free"), e.fields["ev"], e.fields["v"]) for _, e in rows],
            [(3300, "a_down", "WebReady"), (2800, "b_down", "Settings")],
        )
        body = section(self.res.text, "Stack lows")
        self.assertIn("| 98.89 | app | 2800 | b_down | Settings |", body)
        self.assertIn("Lowest: 2800 B (FLD_0001.LOG:51).", body)

    def test_the_first_frame_clock_and_locks_are_listed(self):
        body = section(
            self.res.text, "CPU clock and power-management locks at the first frame"
        )
        self.assertEqual(body.count("| 160 | 160 | 80 | 0 | 1 | 0 | 2 |"), 2)
        self.assertNotIn("differ", body)


class V4ValuesTest(Case):
    def test_the_day_values_name_their_lines(self):
        found = A.find_values(A.analyse(DAY4_FILES))
        at = lambda n: (found[n].value, found[n].where())
        self.assertEqual(at("alert_shown_off_ms.max"), (1010, "FLD_0001.LOG:85"))
        self.assertEqual(at("cpu_mhz.first_frame"), (160, "FLD_0001.LOG:60"))
        self.assertEqual(at("pm_locks.first_frame"), (3, "FLD_0001.LOG:60"))
        self.assertEqual(at("pm_locks_cpu.first_frame")[0], 1)
        self.assertEqual(at("pm_locks_apb.first_frame")[0], 0)
        self.assertEqual(at("pm_locks_nols.first_frame")[0], 2)
        self.assertEqual(at("ls")[0], 0)
        self.assertEqual(found["cpu_mhz.first_frame"].n, 2)

    def test_the_day_has_no_web_open_step_so_no_web_window(self):
        # the sim's hotspot hour has periodic lines but no `web_open` step: no window, no value, not a zero
        found = A.find_values(A.analyse(DAY4_FILES))
        self.assertNotIn("heap_web.min", found)

    def test_the_kinds_follow_spec_00(self):
        kinds = {n: v.kind for n, v in A.REGISTRY.items()}
        self.assertEqual(kinds["alert_shown_off_ms.max"], "time")
        for name in ("cpu_mhz.first_frame", "pm_locks.first_frame", "ls"):
            self.assertEqual(kinds[name], "none")

    def test_no_reminder_and_no_pm_line_give_no_data(self):
        res = self.analyse(session(events=[(100, "tl,i=0,s=0:v.Home")]))
        found = A.find_values(res)
        for name in ("alert_shown_off_ms.max", "cpu_mhz.first_frame", "ls"):
            self.assertNotIn(name, found)

    def test_an_alert_shown_awake_has_no_difference_to_report(self):
        res = self.analyse(
            session(
                events=[
                    (500, "rem,plan=na,shown_up=500,off_ms=na,woke=awake,outcome=done")
                ]
            )
        )
        self.assertNotIn("alert_shown_off_ms.max", A.find_values(res))

    def test_the_shown_difference_is_signed_and_the_max_is_the_latest(self):
        a = session(
            boot=1,
            wake="alarm",
            utc=2000,
            events=[
                (900, "rem,plan=1940,shown_up=900,off_ms=-250,woke=alarm,outcome=done")
            ],
        )
        b = session(
            boot=2,
            wake="alarm",
            utc=9000,
            events=[
                (900, "rem,plan=8940,shown_up=900,off_ms=1500,woke=alarm,outcome=later")
            ],
        )
        f = A.find_values(self.analyse(a, b))["alert_shown_off_ms.max"]
        self.assertEqual((f.value, f.n), (1500, 2))

    def test_the_first_pm_line_is_the_value_and_an_unreadable_one_is_no_data(self):
        pm = "pm,mhz={m},max=160,min=80,ls=1,cpu={c},apb=0,nols=1"
        a = session(boot=1, utc=2000, events=[(600, pm.format(m=80, c="?"))])
        b = session(boot=2, utc=9000, events=[(600, pm.format(m=160, c=1))])
        res = self.analyse(a, b)
        found = A.find_values(res)
        self.assertEqual(found["cpu_mhz.first_frame"].value, 80)
        self.assertEqual(found["ls"].value, 1)
        # `cpu=?`: the locks are unread, a later session does not stand in for them
        self.assertNotIn("pm_locks.first_frame", found)
        self.assertNotIn("pm_locks_cpu.first_frame", found)
        self.assertEqual(found["pm_locks_apb.first_frame"].value, 0)
        self.assertIn(
            "differ",
            section(
                res.text, "CPU clock and power-management locks at the first frame"
            ),
        )


class WebWindowTest(Case):
    def web(self, *events):
        return A.find_values(self.analyse(session(events=events))).get("heap_web.min")

    def test_periodic_lines_inside_the_window_lower_it(self):
        f = self.web(
            (2000, heap("web_open", 60000, 20000)),
            (30000, hp(52000, 20000)),
            (60000, hp(47000, 20000)),
            (70000, heap("web_close", 55000, 20000)),
        )
        # the file's lines: S header is line 1
        self.assertEqual((f.value, f.line, f.n), (47000, 4, 4))

    def test_periodic_lines_outside_the_window_do_not_count(self):
        f = self.web(
            (1000, hp(9000, 20000)),
            (2000, heap("web_open", 60000, 20000)),
            (3000, heap("web_close", 55000, 20000)),
            (60000, hp(8000, 20000)),
        )
        self.assertEqual(f.value, 55000)

    def test_a_window_without_a_close_runs_to_the_end_of_the_session(self):
        f = self.web((2000, heap("web_open", 60000, 20000)), (30000, hp(41000, 20000)))
        self.assertEqual(f.value, 41000)

    def test_periodic_lines_alone_open_no_window(self):
        self.assertIsNone(self.web((30000, hp(1000, 1000)), (60000, hp(900, 900))))

    def test_a_low_inside_the_window_counts_a_low_from_before_it_does_not(self):
        before = self.web(
            (1000, hp(90000, 20000)),
            (2000, heap("web_open", 60000, 20000)),
            (30000, hp(58000, 20000)),
            (60000, heap("web_close", 57000, 20000)),
        )
        self.assertEqual(before.value, 57000)
        inside = self.web(
            (2000, heap("web_open", 60000, 60000)),
            (30000, hp(58000, 31000)),
            (60000, heap("web_close", 57000, 31000)),
        )
        self.assertEqual(inside.value, 31000)

    def test_the_session_windows_ignore_periodic_lines(self):
        res = self.analyse(
            session(
                events=[
                    (1000, heap("sess_join", 90000, 90000)),
                    (30000, hp(5000, 5000)),
                    (60000, heap("sess_end", 85000, 90000)),
                ]
            )
        )
        self.assertEqual(A.find_values(res)["heap_session.min"].value, 85000)


class ControlsTest(Case):
    """A v4 session with nothing to report in a part gives an empty part, never a zero row."""

    def setUp(self):
        super().setUp()
        self.res = self.analyse(session(events=[(100, "tl,i=0,s=0:v.Home;900:g.AS")]))

    def test_no_reminder_gives_no_row_and_no_table(self):
        self.assertEqual(A.reminder_rows(self.res.sessions), [])
        body = section(self.res.text, "Reminders (planned, shown, difference)")
        self.assertEqual(body.strip(), "none")

    def test_every_other_part_without_lines_says_none(self):
        for title in (
            "Hotspot fallback reasons",
            "Heap over time",
            "Markers",
            "Stack lows",
            "CPU clock and power-management locks at the first frame",
        ):
            self.assertEqual(section(self.res.text, title).strip(), "none", title)

    def test_a_session_line_of_fl4_alone_shows_the_part_with_nothing_in_it(self):
        res = self.analyse(session())
        self.assertIn("## 16. Field log v4 (`fl=4`)", res.text)
        self.assertEqual(section(res.text, "Timeline per session").strip(), "none")

    def test_the_old_formats_have_no_v4_part(self):
        for files in (DAY_FILES, [os.path.join(OLD, "TELEM.TXT")]):
            res = A.analyse(files)
            self.assertFalse(A.v4_present(res.sessions))
            self.assertNotIn("Field log v4", res.text)
            self.assertNotIn("### Timeline per session", res.text)

    def test_the_day_report_keeps_its_sixteen_sections(self):
        res = A.analyse(DAY_FILES)
        heads = [l for l in res.text.splitlines() if l.startswith("## ")]
        self.assertEqual(len(heads), 16)
        self.assertTrue(heads[-1].endswith("Ranked findings"))


class TimelineTest(Case):
    def test_a_missing_line_and_a_bad_entry_are_counted_not_fatal(self):
        res = self.analyse(
            session(
                events=[
                    (100, "tl,i=0,s=0:v.Home;x:g.AS;500:v.Menu"),
                    (9000, "tl,end=1,n=5,drop=2"),
                ]
            )
        )
        s = res.sessions[0]
        entries, bad = A.timeline(s)
        self.assertEqual(entries, [(100, "v.Home"), (600, "v.Menu")])
        self.assertEqual(bad, 1)
        self.assertEqual(A.timeline_end(s), (5, 2))
        body = section(res.text, "Timeline per session")
        self.assertIn(
            "2 entries read of 5 kept (a line is missing or unreadable), 2 dropped beyond the cap, 1 unreadable",
            body,
        )

    def test_the_labels(self):
        self.assertEqual(A.entry_label("v.Toast/Settings"), "Toast/Settings")
        self.assertEqual(A.entry_label("g.BL"), "B long")
        self.assertEqual(A.entry_label("g.CS"), "chord short")
        self.assertEqual(A.entry_label("v.other"), "other")
        self.assertEqual(A.entry_label("zzz"), "zzz")

    def test_the_screen_and_press_at_a_time(self):
        entries = [(100, "v.Home"), (900, "g.AS"), (900, "v.Menu"), (5000, "g.BL")]
        self.assertEqual(A.timeline_at(entries, 50), (None, None))
        self.assertEqual(A.timeline_at(entries, 900), ("Menu", "A short"))
        self.assertEqual(A.timeline_at(entries, 99999), ("Menu", "B long"))


class JoinsTest(unittest.TestCase):
    def test_joins(self):
        self.assertEqual(A.join_words("-"), [])
        self.assertEqual(
            A.join_words("0:8000:none_found;1:12:timeout"),
            ["net 0: 8 s none_found", "net 1: 0.012 s timeout"],
        )


class StackLowTest(Case):
    def test_the_lowest_is_the_smallest_free_not_the_latest(self):
        res = self.analyse(
            session(
                events=[
                    (10, "stk,thr=app,free=3900,ev=a_up,v=Home"),
                    (20, "stk,thr=app,free=2600,ev=b_down,v=Menu"),
                    (30, "stk,thr=app,free=3100,ev=a_down,v=Home"),
                ]
            )
        )
        body = section(res.text, "Stack lows")
        self.assertIn("Lowest: 2600 B (FLD_0001.LOG:3).", body)
        self.assertEqual(
            [e.n("free") for _, e in A.stack_low_rows(res.sessions)], [3900, 2600, 3100]
        )


class ReadmeTest(unittest.TestCase):
    """The README documents every new line, key and value."""

    @classmethod
    def setUpClass(cls):
        with open(README, encoding="utf-8") as fh:
            cls.text = fh.read()

    def test_every_new_line_is_a_row(self):
        for kind in A.V4_KINDS:
            self.assertIn(f"| `{kind}` |", self.text, kind)

    def test_every_new_key_of_the_t_line_is_named(self):
        for key in ("tl_n", "tl_drop", "mark_n", "hpp_n", "stk_n"):
            self.assertIn(key, self.text, key)
        self.assertIn("`fl=4`", self.text)

    def test_every_new_key_of_a_line_is_named(self):
        keys = (
            "i=", "s=", "end=1", "n=", "drop=",
            "plan", "shown_up", "off_ms", "woke", "outcome",
            "why", "nets", "j=",
            "mhz", "nols", "ls",
            "free", "largest",
            "thr", "ev",
            "codec_ms", "rf_full_ms", "rf_part_ms", "rf_fast_ms", "tls_b",
        )  # fmt: skip
        for key in keys:
            self.assertIn(key, self.text, key)

    def test_every_registered_value_has_a_row(self):
        for name in A.REGISTRY:
            base = name.split(".")[0]
            if base.startswith("stk_") or name.startswith("awake_ms."):
                continue  # the families have one row each
            self.assertIn(f"`{name}`", self.text, name)


if __name__ == "__main__":
    unittest.main()

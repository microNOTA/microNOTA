# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/fieldlog/analyse.py .

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'
"""

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")
DAY = os.path.join(HERE, "day")
OLD = os.path.join(HERE, "old")

spec = importlib.util.spec_from_file_location("fieldlog_analyse", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse"] = A
spec.loader.exec_module(A)


def read(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read()


def day_files():
    return [os.path.join(DAY, "TELEM.TXT"), os.path.join(DAY, "FLD_0001.LOG")]


def category(res, name):
    return [f for f in res.findings if f.category == name]


class TmpCase(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.dir = self._tmp.name

    def write(self, name, text):
        path = os.path.join(self.dir, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(text)
        return path


class PercentileTest(unittest.TestCase):
    def test_nearest_rank(self):
        self.assertEqual(A.percentile(list(range(1, 11)), 90), 9)
        self.assertEqual(A.percentile(list(range(1, 11)), 50), 5)
        self.assertEqual(A.percentile([1, 2, 3, 4], 50), 2)
        self.assertEqual(A.percentile([7], 90), 7)
        self.assertEqual(A.percentile([3, None, 1], 50), 1)
        self.assertIsNone(A.percentile([], 50))

    def test_num(self):
        self.assertEqual(A.num("12"), 12)
        self.assertEqual(A.num("-840"), -840)
        self.assertIsNone(A.num("na"))
        self.assertIsNone(A.num("0x10"))
        self.assertIsNone(A.num("nan"))


class DayFixtureTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.res = A.analyse(day_files())

    def test_sessions_are_paired(self):
        r = self.res
        self.assertEqual(len(r.sessions), 3)
        self.assertTrue(all(s.t and s.block for s in r.sessions))
        self.assertEqual([s.boot for s in r.sessions], [1, 2, 3])
        self.assertEqual(r.metrics["unreadable"], 0)

    def test_alarm_wake(self):
        alarm = [s for s in self.res.sessions if s.wake == "alarm"]
        self.assertEqual(len(alarm), 1)
        self.assertEqual(alarm[0].n("alarm_off_s"), 1)
        self.assertIn("| 1 | 1 |", self.res.text)
        self.assertIn("`alarm_off_s`: p50 1, max 1", self.res.text)

    def test_refused_sleeps_in_session_3(self):
        s3 = self.res.sessions[2]
        self.assertEqual(s3.n("refused"), 2)
        self.assertEqual(len(s3.kind("refuse")), 2)
        f = category(self.res, "refused-sleep")
        self.assertEqual(len(f), 1)
        self.assertIn("2 refused sleep(s)", f[0].text)
        self.assertEqual(sum("k=refuse" in e for e in f[0].evidence), 2)

    def test_crash_free(self):
        self.assertEqual(self.res.data.crashes, [])
        self.assertEqual(category(self.res, "crash"), [])
        self.assertEqual(category(self.res, "unexpected-wake"), [])

    def test_thr_render_finding(self):
        f = category(self.res, "thr")
        self.assertEqual(len(f), 1)
        self.assertIn("MemoDetail", f[0].text)
        self.assertIn(
            "k=thr,what=render,name=MemoDetail,v=31000,limit=20000", f[0].evidence[0]
        )
        slow = category(self.res, "slow-screen")
        self.assertEqual(len(slow), 1)
        self.assertIn("MemoDetail", slow[0].text)
        self.assertGreater(
            self.res.findings.index(slow[0]), self.res.findings.index(f[0])
        )

    def test_tx_and_org_percentiles_and_tokens(self):
        t = self.res.text
        self.assertIn(
            "| transcription ms (`k=tx`) | 1 | 3700 | 3700 | 3700 | 3700 |", t
        )
        self.assertIn(
            "| organising round ms (`k=org`) | 1 | 4600 | 4600 | 4600 | 4600 |", t
        )
        self.assertEqual(self.res.metrics["tokens_in"], 910)
        self.assertEqual(self.res.metrics["tokens_out"], 130)
        self.assertIn("in 910, out 130", t)

    def test_standby_is_marked_and_needs_timer_wakes(self):
        t = self.res.text
        self.assertIn("Standby (UPPER BOUND)", t)
        self.assertIn("not a measurement of the product image", t)
        self.assertIn("RTC slow memory powered in deep sleep", t)
        self.assertIsNone(self.res.metrics["standby_slope"])
        self.assertIn("none (no run of two timer wakes", t)
        self.assertNotIn("Awake slope", t)

    def test_awake_and_screens(self):
        t = self.res.text
        self.assertIn(
            "| MemoDetail | 3 | 28000 | 31000 | **OVER** (median first frame 31000 us over 20000, mean of the later frames 26500 us over 20000) | 31000 | 640 |",
            t,
        )
        self.assertIn("| Reminder | 2 | 18000 | 18000 |  | 18000 | 600 |", t)
        self.assertIn("| all wakes | 3 | 22.3 | 24.6 | 104.1 | 104.1 |", t)

    def test_failed_radio_and_card_findings(self):
        self.assertIn("not_found", category(self.res, "failed-request")[0].text)
        self.assertEqual(len(category(self.res, "card")), 2)
        self.assertEqual(self.res.metrics["heapmin"], 41500)

    def test_every_finding_quotes_a_line(self):
        raw = "".join(read(p) for p in day_files())
        self.assertTrue(self.res.findings)
        for f in self.res.findings:
            self.assertTrue(f.evidence)
            for e in f.evidence:
                body = e.split(": ", 1)[1]
                self.assertLessEqual(len(body), A.QUOTE_MAX)
                if "[...]" not in body:
                    self.assertIn(body, raw)
                else:
                    for frag in body.removesuffix(",[...]").split(",[...],"):
                        self.assertIn(frag, raw)

    def test_findings_are_ranked(self):
        ranks = [f.rank for f in self.res.findings]
        self.assertEqual(ranks, sorted(ranks))


# the old fixture's timer wakes are two hours apart (the default is now 1 800 s)
OLD_PERIOD_S = 7200


class OldFormatTest(TmpCase):
    def setUp(self):
        super().setUp()
        self.path = os.path.join(OLD, "TELEM.TXT")

    def test_old_lines_without_fld(self):
        res = A.analyse([self.path], timer_wake_s=OLD_PERIOD_S)
        self.assertEqual(len(res.sessions), 7)
        self.assertEqual(res.metrics["unreadable"], 0)
        self.assertEqual(res.findings, [])
        self.assertIn("6 old (no fl)", res.text)
        self.assertIn("none", res.text.split("## 16. Ranked findings")[1])
        self.assertEqual(res.metrics["standby_runs"], 1)
        self.assertAlmostEqual(res.metrics["standby_slope"], 2.0, delta=0.01)

    def test_timer_wake_gaps_and_wake_counts(self):
        res = A.analyse([self.path], timer_wake_s=7200)
        self.assertEqual(sum(1 for s in res.sessions if s.wake == "timer"), 2)
        self.assertIn(
            "Timer wakes: 2; 1 with a directly preceding line, compared with the armed 7200 s",
            res.text,
        )
        self.assertIn("1 without one", res.text)

    def test_torn_and_garbled_last_line(self):
        base = read(self.path)
        for tail in (
            "T,boot=9,wake=timer,utc=17920",
            "T,boot=10,wake=button_a,utc=1792030000,awake_ms=20000,vbat_start=39",
            "\x00\x00\x00 garbage\xff",
        ):
            path = self.write("TELEM.TXT", base + tail)
            res = A.analyse([path], timer_wake_s=OLD_PERIOD_S)
            self.assertEqual(len(res.sessions), 7, tail)
            self.assertEqual(res.metrics["unreadable"], 1, tail)
            self.assertIn("1 unreadable", res.text)
            self.assertEqual(len(category(res, "other")), 1)

    def test_fl2_line_without_closing_fl_is_torn(self):
        path = self.write(
            "TELEM.TXT",
            "T,boot=1,wake=timer,utc=1792000000,awake_ms=140,vbat_start=4000,vbat_end=4000,rst=deep_sleep,end=idle\n",
        )
        res = A.analyse([path], timer_wake_s=OLD_PERIOD_S)
        self.assertEqual(res.sessions, [])
        self.assertEqual(res.metrics["unreadable"], 1)

    def test_unknown_keys_and_na_values(self):
        line = "T,boot=1,wake=button_a,utc=na,awake_ms=1000,vbat_start=na,vbat_end=na,future_key=7,rst=sw,fl=3\n"
        res = A.analyse([self.write("TELEM.TXT", line)])
        self.assertEqual(len(res.sessions), 1)
        self.assertIsNone(res.sessions[0].utc)
        self.assertIsNone(res.sessions[0].n("vbat_end"))
        self.assertIsNone(res.metrics["standby_slope"])


def tline(boot, wake, utc, awake_ms, extra=""):
    return (
        f"T,boot={boot},wake={wake},utc={utc},awake_ms={awake_ms},vbat_start=4000,vbat_end=3990,rec_s=0,play_s=0,"
        f"web_home_s=0,web_ap_s=0,req=0,net=0,tx=0,wake_short=0,frame_ms=100,cap_ms=na,rst=deep_sleep,end=idle,"
        f"sw_ms=500,refused=0,restarts=0{extra},fl=2\n"
    )


class CrashTest(TmpCase):
    def test_crash_block_comes_first(self):
        telem = self.write(
            "TELEM.TXT",
            tline(1, "button_a", 1792000100, 20000, ",unexp=1,heapmin=30000,stk_ui=300")
            + tline(
                2,
                "button_a",
                1792003700,
                10000,
                ",rst=task_wdt".replace(",rst=task_wdt", ""),
            ),
        )
        fld = self.write(
            "FLD_0001.LOG",
            "CRASH|boot=6,rst=task_wdt,ring=valid,total=40,task=ui,cause=wdt,pc=0x400d1234,bt=0x400d1234:0x400d2345,dump=ok\n"
            "CRUMBS|100:Key(A) 250:Render(Home) 900:SleepRequest\n"
            "S,boot=1,utc=1792000100,wake=button_a,awake_ms=20000\n"
            "E,boot=1,up=5000,k=thr,what=stack,name=ui,v=300,limit=512\n"
            "S,boot=2,utc=1792003700,wake=button_a,awake_ms=10000\n"
            "E,boot=2,up=100,k=warn,lvl=e,t=firmware::ui,m=boom\n",
        )
        res = A.analyse([telem, fld])
        self.assertEqual(len(res.sessions), 2)
        self.assertEqual(len(res.data.crashes), 1)
        first = res.findings[0]
        self.assertEqual(first.category, "crash")
        self.assertIn("task_wdt", first.text)
        self.assertEqual(len(first.evidence), 2)
        self.assertIn("CRASH|boot=6,rst=task_wdt", first.evidence[0])
        self.assertIn(
            "CRUMBS|100:Key(A) 250:Render(Home) 900:SleepRequest", first.evidence[1]
        )
        cats = [f.category for f in res.findings]
        self.assertLess(cats.index("crash"), cats.index("unexpected-wake"))
        self.assertLess(cats.index("unexpected-wake"), cats.index("thr"))
        self.assertLess(cats.index("thr"), cats.index("low-margin"))
        self.assertLess(cats.index("low-margin"), cats.index("warning"))
        self.assertIn("### 1. [crash]", res.text)
        self.assertIn("Crash blocks", res.text)
        self.assertIn("dump=ok", res.text)

    def test_multiple_sessions_in_two_fld_files_and_reset_reasons(self):
        telem = self.write(
            "TELEM.TXT",
            tline(1, "power_on", 1792000100, 20000)
            + tline(1, "button_a", 1792003700, 10000).replace(
                "rst=deep_sleep", "rst=brownout"
            ),
        )
        a = self.write(
            "FLD_0001.LOG",
            "S,boot=1,utc=1792000100,wake=power_on,awake_ms=20000\nE,boot=1,up=10,k=refuse,n=1\n",
        )
        b = self.write(
            "FLD_0002.LOG",
            "S,boot=1,utc=1792003700,wake=button_a,awake_ms=10000\nE,boot=1,up=20,k=card,what=out\n",
        )
        res = A.analyse([telem, a, b])
        self.assertEqual(len(res.sessions), 2)
        self.assertEqual([len(s.events) for s in res.sessions], [1, 1])
        self.assertEqual(res.sessions[1].events[0].fields["k"], "card")
        crash = category(res, "crash")
        self.assertEqual(len(crash), 1)
        self.assertIn("brownout", crash[0].text)
        self.assertEqual(len(res.sessions[0].events), 1)

    def test_utc_na_pairs_in_file_order(self):
        telem = self.write(
            "TELEM.TXT",
            tline(1, "button_a", "na", 1000) + tline(1, "button_a", "na", 2000),
        )
        fld = self.write(
            "FLD_0001.LOG",
            "S,boot=1,utc=na,wake=button_a,awake_ms=1000\nE,boot=1,up=1,k=refuse,n=1\n"
            "S,boot=1,utc=na,wake=button_a,awake_ms=2000\nE,boot=1,up=2,k=card,what=in\n",
        )
        res = A.analyse([telem, fld])
        self.assertEqual(len(res.sessions), 2)
        self.assertEqual(res.sessions[0].events[0].fields["k"], "refuse")
        self.assertEqual(res.sessions[1].events[0].fields["k"], "card")

    def test_events_without_header_and_crumbs_without_crash(self):
        fld = self.write(
            "FLD_0001.LOG", "CRUMBS|1:a 2:b\nE,boot=5,up=1,k=card,what=out\n"
        )
        res = A.analyse([fld])
        self.assertEqual(len(res.sessions), 1)
        self.assertEqual(
            category(res, "crash")[0].evidence[0].split(": ", 1)[1], "CRUMBS|1:a 2:b"
        )


def vline(boot, wake, utc, awake_ms, vs, ve, extra=""):
    return tline(boot, wake, utc, awake_ms, extra).replace(
        "vbat_start=4000,vbat_end=3990", f"vbat_start={vs},vbat_end={ve}"
    )


BASE = 1792000000


class HeapGroupsTest(TmpCase):
    def telem(self, rows):
        """rows: (heapmin, extra); the sessions are an hour apart."""
        return self.write(
            "TELEM.TXT",
            "".join(
                tline(
                    i + 1,
                    "button_a",
                    BASE + 3600 * (i + 1),
                    20000,
                    f",heap0=185000,heap1=150000,heapmin={h}{extra}",
                )
                for i, (h, extra) in enumerate(rows)
            ),
        )

    def day(self):
        rows = [(39684, "")] * 4 + [
            (40224, ""),
            (39000, ""),
            (16076, ",web_n=1,web_home_s=237,rec_s=145,tx_n=2,org_n=2,req=41"),
            (38000, ",web_n=0,rec_s=9,tx_n=1,org_n=1,req=0"),
        ]
        thr = "".join(
            f"S,boot={i},utc={BASE + 3600 * i},wake=button_a,awake_ms=20000\n"
            f"E,boot={i},up=10,k=thr,what=heap,name=internal,v={h},limit=40960\n"
            for i, h in ((1, 39684), (2, 39684), (7, 16076))
        )
        return A.analyse([self.telem(rows), self.write("FLD_0001.LOG", thr)])

    def test_groups_floor_near_and_below(self):
        res = self.day()
        self.assertEqual(res.metrics["heap_floor"], 39684)
        self.assertEqual(res.metrics["heap_below"], 2)
        self.assertEqual(res.metrics["heapmin"], 16076)
        self.assertIn("Radio floor: `heapmin` 39684 B in 4 of 8 sessions", res.text)
        self.assertIn("more than 1024 B below it: 2", res.text)

    def test_only_the_last_group_is_a_finding_and_it_ranks_first(self):
        res = self.day()
        heap = category(res, "heap")
        self.assertEqual(len(heap), 1)
        self.assertEqual(res.findings[0].category, "heap")
        self.assertIn("16076 B", heap[0].text)
        self.assertEqual(len(heap[0].evidence), 2)
        self.assertIn("heapmin=16076", heap[0].evidence[0])
        self.assertIn("heapmin=38000", heap[0].evidence[1])
        for key in ("web_home_s=237", "rec_s=145", "tx_n=2", "org_n=2", "req=41"):
            self.assertIn(key, heap[0].evidence[0])

    def test_the_floor_is_not_a_threshold_crossing_per_session(self):
        res = self.day()
        self.assertEqual(category(res, "thr"), [])
        low = category(res, "low-margin")
        self.assertEqual(len(low), 1)
        self.assertIn("under 40960 B but not below the radio floor", low[0].text)
        self.assertIn("4 of them at the floor 39684 B", low[0].text)

    def test_the_limit_decides_the_verdict_word(self):
        res = self.day()
        self.assertIn("limit 40960 B (UNDER)", res.text)
        self.assertIn("(UNDER the limit by 1276 B)", res.text)
        ok = A.analyse([self.telem([(60000, "")] * 3 + [(50000, "")])])
        self.assertIn("limit 40960 B (above)", ok.text)
        self.assertEqual(category(ok, "low-margin"), [])
        (f,) = category(ok, "heap")
        self.assertIn("above the 40960 B limit", f.text)

    def test_without_a_shared_value_every_session_under_the_limit_is_listed(self):
        res = A.analyse([self.telem([(50000, ""), (30000, ""), (20000, "")])])
        self.assertIsNone(res.metrics["heap_floor"])
        self.assertEqual(len(category(res, "heap")[0].evidence), 2)
        self.assertIn("No radio floor", res.text)

    def test_a_tie_takes_the_higher_value(self):
        res = A.analyse([self.telem([(30000, "")] * 2 + [(50000, "")] * 2)])
        self.assertEqual(res.metrics["heap_floor"], 50000)
        self.assertEqual(res.metrics["heap_below"], 2)

    def test_heap0_is_one_line(self):
        res = self.day()
        self.assertIn("`heap0` is 185000 B at every wake (8 sessions)", res.text)
        self.assertNotIn("first heap0", res.text)
        telem = self.write(
            "T2.TXT",
            tline(1, "button_a", BASE + 10, 1000, ",heap0=185000,heapmin=50000")
            + tline(2, "button_a", BASE + 20, 1000, ",heap0=185000,heapmin=50000")
            + tline(3, "alarm", BASE + 30, 1000, ",heap0=183000,heapmin=50000"),
        )
        odd = A.analyse([telem])
        self.assertIn("at 2 of 3 wakes and differs at 1", odd.text)
        self.assertIn("boot 3 alarm", odd.text.split("Farthest")[1])

    def test_heap0_minus_heap1_only_for_long_sessions(self):
        telem = self.write(
            "TELEM.TXT",
            tline(1, "button_a", BASE + 10, 20000, ",heap0=185000,heap1=100000,heapmin=50000")
            + tline(2, "button_a", BASE + 4000, 600000, ",heap0=185000,heap1=170000,heapmin=50000"),
        )
        res = A.analyse([telem])
        self.assertIn("awake 300 s or more: median 15000 B, max 15000 B", res.text)
        self.assertIn("1 sessions", res.text.split("awake 300 s or more")[1][:80])


class StandbyTest(TmpCase):
    def run_of(self, rows, extra_lines=""):
        return A.analyse([self.write("TELEM.TXT", rows + extra_lines)])

    def test_a_run_of_timer_wakes_gives_mv_per_hour_and_ma(self):
        rows = (
            vline(5, "timer", BASE + 7200, 150, 3995, 3994)
            + vline(6, "timer", BASE + 14400, 150, 3993, 3993)
            + vline(7, "timer", BASE + 21600, 150, 3992, 3992)
        )
        res = self.run_of(rows)
        self.assertEqual(res.metrics["standby_runs"], 1)
        self.assertAlmostEqual(res.metrics["standby_slope"], 2 / 3.9999, delta=0.001)
        self.assertAlmostEqual(res.metrics["standby_ma"], 0.5 * 0.5 / 1.0, delta=0.005)
        self.assertIn("**0.25 mA +/- 0.13**", res.text)
        self.assertIn("0.500 mAh per mV of a 500 mAh cell", res.text)
        self.assertIn("UPPER BOUND", res.text)

    def test_a_loaded_reading_never_makes_a_slope(self):
        rows = (
            vline(1, "button_a", BASE + 100, 20000, 4000, 3990)
            + vline(2, "timer", BASE + 7300, 150, 3980, 3979)
            + vline(3, "button_a", BASE + 14400, 20000, 3966, 3960)
        )
        res = self.run_of(rows)
        self.assertIsNone(res.metrics["standby_slope"])
        self.assertEqual(res.metrics["standby_runs"], 0)
        self.assertIn("a timer wake with a session of another kind on each side: 1", res.text)
        self.assertNotIn("Awake slope", res.text)
        self.assertIn("12 to 14 mV", res.text)

    def test_a_session_between_two_timer_wakes_splits_the_run(self):
        rows = (
            vline(5, "timer", BASE + 7200, 150, 3995, 3994)
            + vline(6, "button_a", BASE + 9000, 20000, 3980, 3975)
            + vline(7, "timer", BASE + 16200, 150, 3970, 3970)
        )
        self.assertEqual(self.run_of(rows).metrics["standby_runs"], 0)

    def test_a_missing_line_splits_the_run(self):
        rows = vline(5, "timer", BASE + 7200, 150, 3995, 3994) + vline(
            7, "timer", BASE + 21600, 150, 3993, 3992
        )
        self.assertEqual(self.run_of(rows).metrics["standby_runs"], 0)

    def test_charging_is_skipped(self):
        rows = vline(5, "timer", BASE + 7200, 150, 3995, 3994) + vline(
            6, "timer", BASE + 14400, 150, 4040, 4040
        )
        res = self.run_of(rows)
        self.assertEqual(res.metrics["standby_runs"], 0)
        self.assertIn("voltage rose by more than 30 mV (charging): 1", res.text)

    def test_timer_wake_without_a_clock_is_not_used(self):
        rows = vline(5, "timer", "na", 150, 3995, 3994) + vline(
            6, "timer", BASE + 14400, 150, 3993, 3993
        )
        res = self.run_of(rows)
        self.assertEqual(res.metrics["standby_runs"], 0)
        self.assertIn("timer wake without a clock: 1", res.text)

    def test_the_curve_rises_from_empty_to_full(self):
        mv = [m for m, _ in A.BAT_CURVE]
        pct = [p for _, p in A.BAT_CURVE]
        self.assertEqual(mv, sorted(set(mv)))
        self.assertEqual(pct, sorted(set(pct)))
        self.assertEqual((pct[0], pct[-1]), (0, 100))

    def test_charge_per_mv_follows_the_curve(self):
        self.assertAlmostEqual(A.mah_per_mv(3993), 0.5)
        self.assertAlmostEqual(A.mah_per_mv(3700), 5 * 10 / 30)
        self.assertIsNone(A.mah_per_mv(3300))
        self.assertIsNone(A.mah_per_mv(None))


class ScreenVerdictTest(TmpCase):
    def res(self, views):
        """views: one tuple of `v_` values per session."""
        return A.analyse(
            [
                self.write(
                    "TELEM.TXT",
                    "".join(
                        tline(i + 1, "button_a", BASE + 3600 * (i + 1), 9000, "," + v)
                        for i, v in enumerate(views)
                    ),
                )
            ]
        )

    def test_one_cold_frame_does_not_make_a_view_over(self):
        res = self.res(
            [
                "v_Menu=10/5000/30000/600/6000/0/10",
                "v_Menu=10/6000/35000/600/6000/0/10",
                "v_Menu=10/90000/150000/600/6000/0/10",
            ]
        )
        row = next(r for r in res.text.splitlines() if r.startswith("| Menu |"))
        self.assertEqual(
            [c.strip() for c in row.strip("|").split("|")][:6],
            ["Menu", "30", "7167", "6000", "", "90000"],
        )
        self.assertEqual(category(res, "slow-screen"), [])

    def test_the_mean_decides(self):
        res = self.res(["v_Home=10/40000/300000/600/6000/0/10"] * 2)
        (f,) = category(res, "slow-screen")
        self.assertIn("mean 30000 us", f.text)
        self.assertIn("**OVER** (mean, median of the session maxima)", res.text)

    def test_the_median_of_the_session_maxima_decides(self):
        res = self.res(["v_Home=10/25000/90000/600/6000/0/10"] * 3)
        row = next(r for r in res.text.splitlines() if r.startswith("| Home |"))
        self.assertIn("**OVER** (median of the session maxima)", row)
        self.assertNotIn("(mean", row)
        self.assertEqual(len(category(res, "slow-screen")), 1)

    def test_two_frame_views_show_the_larger_and_the_smaller_frame(self):
        res = self.res(
            [
                "v_Home=2/63000/69000/600/1200/1/1",
                "v_Home=2/114000/120000/600/1200/1/1",
                "v_Home=3/6000/12000/600/1800/0/3",
            ]
        )
        row = next(r for r in res.text.splitlines() if r.startswith("| Home | 2 |"))
        self.assertIn("63000 / 63000 / 114000", row)
        self.assertIn("6000 / 6000 / 6000", row)
        self.assertIn("The order of the two is not in the log", res.text)


class CaptureTest(TmpCase):
    def res(self, rows):
        return A.analyse(
            [
                self.write(
                    "TELEM.TXT",
                    "".join(
                        tline(i + 1, "button_a", BASE + 3600 * (i + 1), 90000, "," + e)
                        for i, e in enumerate(rows)
                    ),
                )
            ]
        )

    def test_section_and_findings(self):
        res = self.res(
            [
                "cap_n=1,cap_over=0,pool_low=3,wr_max_ms=60,stall=1/20/3/0/0/1,under=0,radio_n=1,rec_n=1",
                "cap_n=2,cap_over=1,pool_low=2,wr_max_ms=166,stall=0/10/0/0/0/0,under=1,radio_n=0,rec_n=2",
                "cap_n=0,cap_over=0,pool_low=na,wr_max_ms=0,stall=0/0/0/0/0/0,under=0,radio_n=1,rec_n=0",
            ]
        )
        t = res.text.split("## 12. Capture")[1].split("## 13.")[0]
        self.assertIn("`cap_n` 3 in 2 session(s)", t)
        self.assertIn("Capture overruns `cap_over`: **1**", t)
        self.assertIn("playback underruns `under`: **1**", t)
        self.assertIn("**2** (lowest) in 1 of 2 session(s)", t)
        self.assertIn("under 3 in 1", t)
        self.assertIn("166 ms (boot 2 button_a", t)
        self.assertIn("1/30/3/0/0/1", t)
        self.assertIn("also had a radio session in the same wake (`radio_n` above 0): 1 of 2", t)
        self.assertEqual(res.metrics["pool_low"], 2)
        texts = [f.text for f in category(res, "other")]
        self.assertTrue(any("`cap_over` is above 0" in x for x in texts))
        self.assertTrue(any("capture pool fell under 3 free blocks of 5" in x for x in texts))

    def test_no_capture_fields_no_section_body(self):
        res = A.analyse([os.path.join(OLD, "TELEM.TXT")])
        self.assertIn("## 12. Capture\n\nnone", res.text)


class TimerWakeTest(TmpCase):
    def res(self, lines, **kw):
        kw.setdefault("timer_wake_s", 7200)  # these rows are spaced two hours apart; the default is 1800
        return A.analyse([self.write("TELEM.TXT", "".join(lines))], **kw)

    def test_early_and_late_are_flagged_over_five_percent(self):
        end = BASE + 100
        res = self.res(
            [
                tline(1, "button_a", end, 20000),
                tline(2, "timer", end + 7200 + 5, 150),
                tline(3, "timer", end + 7200 + 5 + 7600, 150),
                tline(4, "timer", end + 7200 + 5 + 7600 + 6000, 150),
                tline(5, "timer", end + 7200 + 5 + 7600 + 6000 + 8975, 150),
            ]
        )
        t = res.text.split("## 14.")[1]
        self.assertIn("4 with a directly preceding line", t)
        self.assertIn("**3 more than 5 % off**", t)
        self.assertEqual(sum("**LATE**" in r for r in t.splitlines()), 2)
        self.assertEqual(sum("**EARLY**" in r for r in t.splitlines()), 1)
        (f,) = [x for x in category(res, "other") if "timer wake" in x.text]
        self.assertIn("late 7600 s", f.text)
        self.assertEqual(len(f.evidence), 3)

    def test_the_default_period_is_the_one_the_field_build_arms(self):
        # the build arms its sleeping poll at 1 800 s; at 7 200 s every wake was EARLY
        self.assertEqual(A.TIMER_WAKE_S, 1800)
        end = BASE + 100
        lines = [tline(1, "button_a", end, 20000)]
        lines += [tline(2 + i, "timer", end + 1800 * (i + 1) + 2 * i, 150) for i in range(5)]
        t = A.analyse([self.write("TELEM.TXT", "".join(lines))]).text.split("## 14.")[1]
        self.assertIn("0 more than 5 % off", t)
        self.assertNotIn("EARLY", t)

    def test_custom_period(self):
        end = BASE + 100
        lines = [tline(1, "button_a", end, 20000), tline(2, "timer", end + 3600, 150)]
        self.assertIn("0 more than 5 % off", self.res(lines, timer_wake_s=3600).text)
        self.assertIn("1 more than 5 % off", self.res(lines).text)

    def test_a_missing_line_before_the_wake_is_not_compared(self):
        res = self.res(
            [tline(1, "button_a", BASE, 20000), tline(5, "timer", BASE + 7200, 150)]
        )
        self.assertIn("0 with a directly preceding line", res.text)
        self.assertIn("1 without one", res.text)

    def test_flagged_rows_survive_the_row_limit(self):
        rows, t = [], BASE
        lines = [tline(1, "button_a", t, 20000)]
        for i in range(2, 80):
            t += 9000 if i == 70 else 7200
            lines.append(tline(i, "timer", t, 150))
        res = self.res(lines)
        table = [r for r in res.text.split("## 14.")[1].splitlines() if r.startswith("| boot")]
        self.assertLessEqual(len(table), 41)
        self.assertTrue(any("**LATE**" in r for r in table))


class WakeStageTest(TmpCase):
    """`k=wake` events: the stages of the wake path."""

    def wake(self, i, kind, stages, first="render_us=91000,present_ms=1478,wave_ms=1250"):
        utc = BASE + 3600 * i
        tail = ",".join(f"{k}={v}" for k, v in stages.items())
        return (
            tline(i, kind, utc, 9000, ",fl=3")
            + f"S,boot={i},utc={utc},wake={kind},awake_ms=9000\n"
            + f"E,boot={i},up=9000,k=wake,{tail},{first}\n"
        )

    def res(self, sessions):
        t, f = "", ""
        for i, (kind, stages) in enumerate(sessions, 1):
            both = self.wake(i, kind, stages)
            t += "".join(l + "\n" for l in both.split("\n") if l.startswith("T,"))
            f += "".join(l + "\n" for l in both.split("\n") if not l.startswith("T,"))
        return A.analyse([self.write("TELEM.TXT", t), self.write("FLD_0001.LOG", f)])

    STAGES = dict(
        main=96, gate=148, nvs=187, bootrun=236, card=301, list=560, agenda=2220,
        ui=312, prepared=389, scene=603, handed=640, done=2118,
    )

    def section(self, res, kind="button_a"):
        return res.text.split(f"Wake `{kind}`")[1].split("##")[0]

    def test_stages_come_in_time_order_with_their_step_and_share(self):
        t = self.section(self.res([("button_a", self.STAGES)]))
        rows = [l for l in t.splitlines() if l.startswith("| ") and "---" not in l][1:12]
        self.assertEqual(
            [r.split("|")[1].strip() for r in rows],
            "main gate nvs bootrun card ui prepared list scene handed done".split(),
        )
        done = next(r for r in rows if r.startswith("| done"))
        self.assertIn("| 70 % |", done)
        self.assertIn("| 1478 |", done)
        self.assertIn("| main | 1 | 96 | 96..96 | 96 | 96 | 5 % |", t)

    def test_a_stage_behind_the_first_picture_has_no_share_of_it(self):
        t = self.section(self.res([("button_a", self.STAGES)]))
        self.assertIn("| agenda | 1 | 2220 | 2220..2220 | 102 | 102 | after |", t)

    def test_the_first_picture_is_judged_against_p_list_time(self):
        t = self.section(self.res([("button_a", self.STAGES)]))
        self.assertIn("First picture (`done`): p50 2118 ms, max 2118 ms, 1 of 1 over 2000 ms **OVER**", t)
        quick = dict(self.STAGES, done=1900)
        t = self.section(self.res([("button_a", quick)]))
        self.assertIn("0 of 1 over 2000 ms", t)
        self.assertNotIn("**OVER**", t)

    def test_first_frame_numbers_are_listed_apart_from_the_stages(self):
        t = self.section(self.res([("button_a", self.STAGES)]))
        self.assertIn("| render_us | 1 | 91000 | 91000 |", t)
        self.assertIn("| wave_ms | 1 | 1250 | 1250 |", t)

    def test_wakes_are_grouped_by_kind_and_medians_are_over_sessions(self):
        res = self.res(
            [
                ("button_a", dict(self.STAGES, done=2000)),
                ("button_a", dict(self.STAGES, done=2200)),
                ("button_a", dict(self.STAGES, done=2100)),
                ("alarm", dict(self.STAGES, done=2400)),
            ]
        )
        a = self.section(res)
        self.assertIn("3 session(s)", a)
        self.assertIn("p50 2100 ms, max 2200 ms, 2 of 3 over 2000 ms", a)
        self.assertIn("1 session(s)", self.section(res, "alarm"))

    def test_a_stage_the_start_did_not_pass_is_left_out_not_zero(self):
        few = {k: v for k, v in self.STAGES.items() if k not in ("agenda", "list")}
        t = self.section(self.res([("button_a", few)]))
        self.assertNotIn("| agenda |", t)
        self.assertNotIn("| list |", t)
        self.assertIn("| scene | 1 | 603 |", t)

    def test_lines_of_an_older_build_have_no_stage_section(self):
        res = A.analyse([self.write("TELEM.TXT", tline(1, "button_a", BASE, 9000, ",fl=2"))])
        self.assertNotIn("Wake path stages", res.text)


class FirstFrameTest(TmpCase):
    def res(self, rows):
        """rows: (v_ value, vf value) per session."""
        text = "".join(
            tline(i + 1, "button_a", BASE + 3600 * (i + 1), 9000, f",v_Home={v},vf_Home={vf},fl=3")
            for i, (v, vf) in enumerate(rows)
        )
        return A.analyse([self.write("TELEM.TXT", text)])

    def row(self, res):
        t = res.text.split("First against later frames")[1]
        return next(r for r in t.splitlines() if r.startswith("| Home |"))

    def test_the_cold_frame_and_the_steady_ones_are_separate(self):
        res = self.res(
            [
                ("9/63000/91000/600/3000/1/8", 63000),
                ("9/114000/142000/600/3000/1/8", 114000),
                ("5/70000/110000/600/3000/1/4", 70000),
            ]
        )
        cells = [c.strip() for c in self.row(res).strip("|").split("|")]
        self.assertEqual(cells[:6], ["Home", "3", "70000", "114000", "20", "4800"])
        self.assertEqual(cells[6], "")
        self.assertEqual(cells[7], "0")

    def test_the_later_mean_decides_the_verdict_and_a_bigger_later_frame_is_counted(self):
        res = self.res([("5/30000/160000/600/3000/1/4", 20000)])
        cells = [c.strip() for c in self.row(res).strip("|").split("|")]
        self.assertEqual(cells[5], "35000")
        self.assertEqual(cells[6], "**OVER**")
        self.assertEqual(cells[7], "1")

    def cells(self, res, view="Home"):
        t = res.text.split("First against later frames")[1]
        row = next(r for r in t.splitlines() if r.startswith(f"| {view} |"))
        return [c.strip() for c in row.strip("|").split("|")]

    def screens_row(self, res, view="Home"):
        t = res.text.split("## 5. Screens")[1].split("First against later frames")[0]
        return next(r for r in t.splitlines() if r.startswith(f"| {view} |"))

    def test_a_plain_wakes_home_at_65_ms_is_within_its_first_limit(self):
        res = self.res([("9/58000/110000/600/3000/1/8", 58000)] * 3)
        self.assertEqual(self.cells(res)[8:], ["65000", ""])
        self.assertNotIn("OVER", self.screens_row(res))
        self.assertEqual(category(res, "slow-screen"), [])

    def test_a_home_first_frame_over_65_ms_is_over(self):
        res = self.res([("9/70000/122000/600/3000/1/8", 70000)] * 3)
        self.assertEqual(self.cells(res)[8:], ["65000", "**OVER**"])
        self.assertIn("median first frame 70000 us over 65000", self.screens_row(res))
        (f,) = category(res, "slow-screen")
        self.assertIn("median first frame 70000 us over 65000", f.text)

    def test_home_later_frames_keep_the_20_ms_limit(self):
        res = self.res([("5/50000/170000/600/3000/1/4", 50000)] * 3)
        self.assertEqual(self.cells(res)[8:], ["65000", ""])
        self.assertIn("mean of the later frames 30000 us over 20000", self.screens_row(res))

    def test_another_views_first_frame_keeps_the_20_ms_limit(self):
        text = tline(1, "button_a", BASE, 9000, ",v_Menu=3/30000/60000/600/1800/0/3,vf_Menu=30000,fl=3")
        res = A.analyse([self.write("TELEM.TXT", text)])
        self.assertEqual(self.cells(res, "Menu")[8:], ["20000", "**OVER**"])

    def test_a_view_with_one_frame_has_no_later_mean(self):
        res = self.res([("1/63000/63000/600/600/1/0", 63000)])
        cells = [c.strip() for c in self.row(res).strip("|").split("|")]
        self.assertEqual(cells[4:6], ["0", "na"])

    def test_a_line_without_vf_adds_nothing(self):
        res = A.analyse(
            [self.write("TELEM.TXT", tline(1, "button_a", BASE, 9000, ",v_Home=3/6000/12000/600/1800/0/3,fl=2"))]
        )
        self.assertNotIn("First against later frames", res.text)


class HeapStepTest(TmpCase):
    def log(self, sessions):
        """sessions: (heapmin, [event line tails]) per session."""
        t, f = "", ""
        for i, (low, events) in enumerate(sessions, 1):
            utc = BASE + 3600 * i
            t += tline(i, "button_a", utc, 20000, f",heap0=185000,heap1=150000,heapmin={low},web_n=1,fl=3")
            f += f"S,boot={i},utc={utc},wake=button_a,awake_ms=20000\n"
            f += "".join(f"E,boot={i},{e}\n" for e in events)
        return A.analyse([self.write("TELEM.TXT", t), self.write("FLD_0001.LOG", f)])

    def steps(self, res):
        t = res.text.split("Heap by step")[1].split("Smallest free stack")[0]
        return [
            [c.strip() for c in r.strip("|").split("|")]
            for r in t.splitlines()
            if r.startswith("| ") and "---" not in r and "up s" not in r
        ]

    def test_the_session_with_the_lowest_minimum_is_shown_in_time_order(self):
        res = self.log(
            [
                (39684, ["up=1000,k=heap,at=web_open,free=100000,largest=60000,min=39684"]),
                (
                    16076,
                    [
                        "up=9000,k=heap,at=tx_end,free=40000,largest=20000,min=16076,live=web+tx+tls",
                        "up=2000,k=heap,at=web_open,free=120000,largest=70000,min=60000",
                        "up=5000,k=heap,at=conn_open,free=70000,largest=30000,min=40000,conn=3",
                    ],
                ),
            ]
        )
        text = res.text.split("Heap by step")[1]
        self.assertIn("boot 2 button_a", text.split("Smallest")[0])
        self.assertIn("`heapmin` 16076 B", text)
        rows = self.steps(res)
        self.assertEqual([r[1] for r in rows[:3]], ["web_open", "conn_open", "tx_end"])
        self.assertEqual(rows[1][5:7], ["3", ""])
        self.assertEqual(rows[2][6], "web+tx+tls")
        self.assertEqual(rows[1][7], "-50000")
        self.assertEqual(rows[2][7], "-30000")

    def test_the_largest_falls_between_two_steps_are_listed(self):
        res = self.log(
            [
                (
                    50000,
                    [
                        "up=1,k=heap,at=web_open,free=120000,largest=70000,min=90000",
                        "up=2,k=heap,at=tx_begin,free=118000,largest=70000,min=90000",
                        "up=3,k=heap,at=tx_end,free=70000,largest=30000,min=50000",
                    ],
                )
            ]
        )
        t = res.text.split("largest falls")[1].split("Smallest")[0]
        rows = [r for r in t.splitlines() if r.startswith("| 48000") or r.startswith("| 2000")]
        self.assertEqual(len(rows), 2)
        self.assertIn("tx_begin | tx_end", rows[0])

    def test_new_lows_are_grouped_by_what_was_running(self):
        res = self.log(
            [
                (
                    30000,
                    [
                        "up=1,k=heap,at=tx_end,free=50000,largest=20000,min=35000,live=web+tx",
                        "up=2,k=heap,at=org_end,free=50000,largest=20000,min=30000,live=web+org",
                        "up=3,k=heap,at=org_end,free=50000,largest=20000,min=28000,live=web+org",
                    ],
                )
            ]
        )
        t = res.text.split("New lows under the limit")[1].split("Smallest")[0]
        self.assertIn("| web+org | 2 | 28000 |", t)
        self.assertIn("| web+tx | 1 | 35000 |", t)

    def test_a_log_without_steps_has_no_step_section(self):
        res = self.log([(39684, [])])
        self.assertNotIn("Heap by step", res.text)

    def test_the_logger_cost_lists_the_step_counters(self):
        res = A.analyse(
            [self.write("TELEM.TXT", tline(1, "button_a", BASE, 9000, ",fl_b=10,hp_n=12,hp_drop=3,fl=3"))]
        )
        self.assertIn("| hp_n | 1 | 12 |", res.text)
        self.assertIn("| hp_drop | 1 | 3 |", res.text)


class EmptyAndCliTest(TmpCase):
    def test_empty_file(self):
        res = A.analyse([self.write("TELEM.TXT", "")])
        self.assertEqual(res.sessions, [])
        self.assertEqual(res.findings, [])
        self.assertIn("Sessions: 0", res.text)
        self.assertNotIn("Traceback", res.text)

    def test_only_garbage(self):
        res = A.analyse(
            [self.write("TELEM.TXT", "hello\n\n\x00\x00\nT,\nE,boot=x\nS,boot=1\n")]
        )
        self.assertEqual(res.sessions, [])
        self.assertEqual(res.metrics["unreadable"], 4)
        self.assertEqual(len(category(res, "other")), 1)

    def run_cli(self, *args):
        return subprocess.run(
            [sys.executable, "-I", TOOL, *args],
            capture_output=True,
            text=True,
            timeout=60,
        )

    def test_cli_end_to_end(self):
        out = os.path.join(self.dir, "new", "dir", "report.md")
        p = self.run_cli(*day_files(), "-o", out)
        self.assertEqual(p.returncode, 0, p.stderr)
        lines = p.stdout.strip().splitlines()
        self.assertEqual(lines[0], out)
        self.assertIn("3 sessions", lines[1])
        text = read(out)
        self.assertTrue(text.startswith("# Field log report"))
        self.assertIn("## 16. Ranked findings", text)
        self.assertIn("MemoDetail", text)

    def test_cli_with_unreadable_lines_exits_zero(self):
        path = self.write(
            "TELEM.TXT",
            read(os.path.join(OLD, "TELEM.TXT")) + "T,boot=1,wake=pow",
        )
        out = os.path.join(self.dir, "r.md")
        p = self.run_cli(path, "-o", out)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("1 unreadable", p.stdout)

    def test_cli_empty_file_and_missing_file(self):
        out = os.path.join(self.dir, "r.md")
        self.assertEqual(self.run_cli(self.write("E.TXT", ""), "-o", out).returncode, 0)
        self.assertTrue(os.path.exists(out))
        p = self.run_cli(os.path.join(self.dir, "nope.TXT"), "-o", out)
        self.assertEqual(p.returncode, 2)


if __name__ == "__main__":
    unittest.main()

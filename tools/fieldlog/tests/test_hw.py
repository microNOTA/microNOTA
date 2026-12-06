# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the hardware line `k=hw`, its registry values and `--since-power-on`.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'
"""

import importlib.util
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")
DAY4 = os.path.join(HERE, "day4")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_hw", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_hw"] = A
spec.loader.exec_module(A)

DAY4_FILES = [os.path.join(DAY4, "TELEM.TXT"), os.path.join(DAY4, "FLD_0001.LOG")]
T_LINE = "T,boot={b},wake={w},utc={u},awake_ms={a},vbat_start=4000,vbat_end=3990,stk_app={s},fl=4\n"


def session(boot, wake, utc, stk=5000, hw=None):
    """(telem text, fld text) of one session; `hw` is the fields of its `k=hw` line."""
    t = T_LINE.format(b=boot, w=wake, u=utc, a=60000, s=stk)
    f = f"S,boot={boot},utc={utc},wake={wake},awake_ms=60000\n"
    if hw:
        f += f"E,boot={boot},up=60000,k=hw,{hw}\n"
    return t, f


class Case(unittest.TestCase):
    def analyse(self, *sessions, since=False):
        with tempfile.TemporaryDirectory() as d:
            telem, fld = os.path.join(d, "TELEM.TXT"), os.path.join(d, "FLD_0001.LOG")
            with open(telem, "w") as fh:
                fh.write("".join(t for t, _ in sessions))
            with open(fld, "w") as fh:
                fh.write("".join(f for _, f in sessions))
            return A.analyse([telem, fld], since_power_on=since)


class HwValuesTest(Case):
    def test_the_day_gives_the_hardware_values_with_their_line(self):
        found = A.find_values(A.analyse(DAY4_FILES))
        at = lambda n: (found[n].value, found[n].where())  # noqa: E731
        self.assertEqual(at("codec_start_ms.max"), (41, "FLD_0001.LOG:61"))
        self.assertEqual(at("refresh_ms.full.max"), (1478, "FLD_0001.LOG:61"))
        self.assertEqual(at("refresh_ms.partial.max"), (612, "FLD_0001.LOG:61"))
        self.assertEqual(at("refresh_ms.fast.max"), (280, "FLD_0001.LOG:61"))
        self.assertEqual(at("tls_client_b.max"), (7900, "FLD_0001.LOG:61"))

    def test_a_measure_never_taken_is_no_data_and_not_a_zero(self):
        res = self.analyse(session(1, "button_a", 2000, hw="codec_n=1,codec_ms=40"))
        found = A.find_values(res)
        self.assertEqual(found["codec_start_ms.max"].value, 40)
        for name in ("refresh_ms.full.max", "refresh_ms.fast.max", "tls_client_b.max"):
            self.assertNotIn(name, found)
        self.assertNotIn(
            "codec_start_ms.max", A.find_values(self.analyse(session(1, "button_a", 2000)))
        )

    def test_the_largest_over_the_run_counts(self):
        a = session(1, "power_on", 2000, hw="rf_full_n=1,rf_full_ms=1400,tls_n=1,tls_b=7000")
        b = session(2, "button_a", 3000, hw="rf_full_n=2,rf_full_ms=1600,tls_n=1,tls_b=7900")
        found = A.find_values(self.analyse(a, b))
        self.assertEqual(
            (found["refresh_ms.full.max"].value, found["refresh_ms.full.max"].n), (1600, 2)
        )
        self.assertEqual(found["tls_client_b.max"].value, 7900)

    def test_the_kinds_are_times_and_heap_uses(self):
        kinds = {n: v.kind for n, v in A.REGISTRY.items()}
        for name in ("codec_start_ms.max", "refresh_ms.full.max", "refresh_ms.partial.max", "refresh_ms.fast.max"):
            self.assertEqual(kinds[name], "time", name)
        # a heap a thing takes grows for the worse: not the floor rule (a fall is no finding)
        self.assertEqual(kinds["tls_client_b.max"], "heapuse")
        self.assertEqual(kinds["tls_heap.max"], "heapuse")
        self.assertEqual(kinds["heap_web.min"], "heap")

    def test_the_report_has_a_hardware_table(self):
        res = A.analyse(DAY4_FILES)
        self.assertIn("### Hardware times", res.text)
        self.assertIn("| 41 x1 | 1478 x1 | 612 x2 | 280 x1 | 7900 x1 |", res.text)


class SignedOffsetTest(Case):
    """A run wants "no more than N early or late", and the signed maxima hide an early one."""

    def alarm(self, boot, off, shown):
        t, f = session(boot, "alarm", 2000 + boot * 1000)
        t = t.replace(",fl=4", f",alarm_off_s={off},fl=4")
        f += f"E,boot={boot},up=900,k=rem,plan=1,shown_up=900,off_ms={shown},woke=alarm,outcome=done\n"
        return t, f

    def test_an_early_alarm_is_big_in_the_absolute_value_and_small_in_the_signed_one(self):
        found = A.find_values(self.analyse(self.alarm(1, -45, -40000)))
        self.assertEqual(found["alarm_off_s.max"].value, -45)
        self.assertEqual(found["alarm_off_abs_s.max"].value, 45)
        self.assertEqual(found["alert_shown_off_ms.max"].value, -40000)
        self.assertEqual(found["alert_shown_off_abs_ms.max"].value, 40000)

    def test_the_largest_size_wins_whatever_its_sign(self):
        res = self.analyse(self.alarm(1, -45, -40000), self.alarm(2, 12, 9000))
        found = A.find_values(res)
        self.assertEqual(found["alarm_off_abs_s.max"].value, 45)
        self.assertEqual(found["alert_shown_off_abs_ms.max"].value, 40000)
        self.assertEqual(found["alarm_off_abs_s.max"].n, 2)

    def test_na_is_no_data(self):
        res = self.analyse(session(1, "alarm", 2000))
        self.assertNotIn("alarm_off_abs_s.max", A.find_values(res))


class SincePowerOnTest(Case):
    OLD = session(8, "button_a", 1000, stk=2104)
    NEW = [session(1, "power_on", 2000, stk=5544), session(2, "button_a", 3000, stk=6688)]

    def test_the_session_before_the_flash_is_left_out(self):
        res = self.analyse(self.OLD, *self.NEW, since=True)
        self.assertEqual([s.boot for s in res.sessions], [1, 2])
        self.assertEqual(res.data.dropped, (1, 1))
        self.assertEqual(A.find_values(res)["stk_app.min"].value, 5544)
        self.assertIn("were left out: 1 session line(s) and 1 block(s)", res.text)

    def test_without_the_option_the_old_session_stands_in_the_minimum(self):
        # the control: the number the registry gave (2 104 B) comes from the old image
        res = self.analyse(self.OLD, *self.NEW)
        self.assertEqual(A.find_values(res)["stk_app.min"].value, 2104)
        self.assertIsNone(res.data.dropped)
        self.assertNotIn("left out", res.text)

    def test_the_last_power_on_starts_the_run(self):
        first = [session(1, "power_on", 1000), session(2, "button_a", 1500)]
        res = self.analyse(*first, session(1, "power_on", 4000), session(2, "alarm", 4500), since=True)
        self.assertEqual([(s.boot, s.wake) for s in res.sessions], [(1, "power_on"), (2, "alarm")])

    def test_without_a_power_on_session_nothing_is_left_out(self):
        res = self.analyse(self.OLD, session(9, "button_a", 2000), since=True)
        self.assertEqual(len(res.sessions), 2)
        self.assertEqual(res.data.dropped, (0, 0))
        self.assertNotIn("awake_ms.power_on.sum", A.find_values(res))

    def test_a_power_on_that_is_not_boot_one_is_not_the_start_of_a_run(self):
        res = self.analyse(self.OLD, session(5, "power_on", 2000), since=True)
        self.assertEqual(len(res.sessions), 2)


if __name__ == "__main__":
    unittest.main()

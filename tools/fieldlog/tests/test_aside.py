# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the values the analyser reads for a memo set aside and put back.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'
"""

import importlib.util
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_aside", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_aside"] = A
spec.loader.exec_module(A)

ATTEMPT = "k=org,m={m},r=1,cl={cl},st={st},nk={nk},rc={rc},ms=30000,tx=900,rx=na,n={n},fs={fs}"
TIMEOUT = dict(cl="transient", st=0, nk="timeout", rc="timed-out")
ANSWER = dict(cl="answer", st="na", nk="na", rc="na")


def attempt(up, m, n, fs, **how):
    return f"E,boot={{boot}},up={up},{ATTEMPT.format(m=m, n=n, fs=fs, **how)}"


def queue(up, step, m, ev):
    return f"E,boot={{boot}},up={up},k=q,s={step},m={m},ev={ev}"


# Memo 1 times out in sessions 1 to 3 while a newer memo is answered in 2 and 3 (session 1 has no other memo), is set aside in
# 3, put back in 4 and answered there; session 5 is a later one with a failure that is not a timeout.
SESSIONS = [
    ("power_on", 45000, 1, [attempt(31000, 1, 1, 0, **TIMEOUT)], 0),
    (
        "button_a",
        70000,
        2,
        [
            attempt(30000, 1, 1, 1, **TIMEOUT),
            attempt(32000, 2, 2, 0, **ANSWER),
            queue(32100, "org", 2, "done"),
        ],
        0,
    ),
    (
        "button_a",
        80000,
        3,
        [
            attempt(30000, 1, 1, 2, **TIMEOUT),
            queue(30100, "org", 1, "aside"),
            attempt(32000, 3, 2, 0, **ANSWER),
            queue(32100, "org", 3, "done"),
        ],
        0,
    ),
    (
        "button_a",
        900000,
        4,
        [
            queue(5000, "org", 1, "back"),
            attempt(31000, 1, 1, 0, **ANSWER),
            queue(31100, "org", 1, "done"),
            attempt(33000, 4, 2, 0, **ANSWER),
            queue(33100, "org", 4, "done"),
        ],
        1,
    ),
    (
        "button_a",
        60000,
        5,
        [attempt(30000, 5, 1, 0, cl="transient", st=503, nk="na", rc="answered")],
        0,
    ),
]


def logs(sessions):
    telem, fld = [], []
    for i, (wake, awake, boot, events, queued) in enumerate(sessions):
        utc = 1759741000 + 300 * i
        extra = f",toast_queued={queued}" if queued else ""
        telem.append(
            f"T,boot={boot},wake={wake},utc={utc},awake_ms={awake},vbat_start=4000,vbat_end=3990{extra},fl=5"
        )
        fld.append(f"S,boot={boot},utc={utc},wake={wake},awake_ms={awake}")
        fld += [e.format(boot=boot) for e in events]
    return "\n".join(telem) + "\n", "\n".join(fld) + "\n"


def values(sessions):
    telem, fld = logs(sessions)
    with tempfile.TemporaryDirectory() as tmp:
        paths = []
        for name, text in (("TELEM.TXT", telem), ("FLD_0001.LOG", fld)):
            path = os.path.join(tmp, name)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)
            paths.append(path)
        return A.find_values(A.analyse(paths))


class AsideValues(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.found = values(SESSIONS)

    def value(self, name):
        return self.found[name].value

    def test_the_timeouts_the_fails_and_the_queue_lines_are_counted(self):
        self.assertEqual(self.value("org_timed_out.count"), 3)
        self.assertEqual(self.value("org_fs.max"), 2)
        self.assertEqual(self.value("q_aside_org.count"), 1)
        self.assertEqual(self.value("q_aside_tx.count"), 0)
        self.assertEqual(self.value("q_back_org.count"), 1)
        self.assertEqual(self.value("q_done_org.count"), 4)

    def test_a_newer_memo_is_answered_in_the_sessions_that_timed_out_after_the_first(
        self,
    ):
        self.assertEqual(self.value("org_newer_in_timeout.count"), 2)

    def test_the_memo_is_followed_from_aside_through_back_to_done(self):
        self.assertEqual(self.value("aside_back_done.count"), 1)

    def test_the_longest_session_and_the_toast_are_read(self):
        self.assertEqual(self.value("awake_ms.all.max"), 900000)
        self.assertEqual(self.value("toast_queued.sum"), 1)

    def test_done_without_a_back_after_the_aside_is_not_the_retry(self):
        lines = [s for s in SESSIONS]
        lines[3] = (
            "button_a",
            900000,
            4,
            [queue(31100, "org", 1, "done"), attempt(33000, 4, 2, 0, **ANSWER)],
            0,
        )
        found = values(lines)
        self.assertEqual(found["aside_back_done.count"].value, 0)
        self.assertEqual(found["q_back_org.count"].value, 0)

    def test_a_log_without_fl5_gives_no_data_for_the_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "TELEM.TXT")
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(
                    "T,boot=1,wake=power_on,utc=1759741317,awake_ms=5000,vbat_start=4000,vbat_end=3990,fl=3\n"
                )
            found = A.find_values(A.analyse([path]))
        for name in (
            "org_timed_out.count",
            "q_aside_org.count",
            "q_back_org.count",
            "org_newer_in_timeout.count",
            "aside_back_done.count",
        ):
            self.assertNotIn(name, found, name)


if __name__ == "__main__":
    unittest.main()

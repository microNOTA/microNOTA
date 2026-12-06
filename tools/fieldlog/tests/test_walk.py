# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the values the analyser reads for the walk, the scroll and the player.

python3 -I -m unittest discover -s tools/fieldlog/tests -p 'test_*.py'
"""

import importlib.util
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(os.path.dirname(HERE), "analyse.py")

spec = importlib.util.spec_from_file_location("fieldlog_analyse_walk", TOOL)
A = importlib.util.module_from_spec(spec)
sys.modules["fieldlog_analyse_walk"] = A
spec.loader.exec_module(A)

# Session 1: a scroll (Workbench, 14 partial frames, 3 of them the presses'), then the Standby screen 20 s after the last press.
# Session 2: the walk and a playback twice (the Event screen, a dialog, the replay, no "cannot play" toast); Standby 20.4 s after.
# Session 3: a Standby after the memo list, 60 s after the press (a playback or a sync in between): not the scroll's concern.
TELEM = """\
T,boot=1,wake=power_on,utc=1759741317,awake_ms=45000,vbat_start=4000,vbat_end=3990,sw_ms=200,v_Workbench=16/30000/200000/640/9000/2/14,g_rel_a=0/na/na,g_rel_b=3/410/760,scr_Workbench=1,scr_MemoDetail=1,play_n=0,fl=5
T,boot=2,wake=button_a,utc=1759741500,awake_ms=90000,vbat_start=3990,vbat_end=3970,sw_ms=210,v_Workbench=30/31000/260000/910/21000/3/26,g_rel_a=2/380/450,g_rel_b=5/400/1180,scr_Workbench=2,scr_Event=1,scr_Dialog=1,scr_MemoDetail=2,play_n=2,fl=5
T,boot=3,wake=button_a,utc=1759741900,awake_ms=70000,vbat_start=3970,vbat_end=3950,sw_ms=200,scr_Memos=1,fl=5
"""
FLD = """\
S,boot=1,utc=1759741317,wake=power_on,awake_ms=45000
E,boot=1,up=44000,k=tl,i=0,s=0:v.Memos;500:g.BL;100:v.MemoDetail;300:v.Workbench;1000:g.BS;24000:g.BS;19000:v.Standby
E,boot=1,up=44100,k=tl,end=1,n=7,drop=0
S,boot=2,utc=1759741500,wake=button_a,awake_ms=90000
E,boot=2,up=100,k=tl,i=0,s=0:v.Memos;500:g.BL;100:v.MemoDetail;300:v.Workbench;2000:g.BS;3000:g.BL;100:v.Event;4000:g.AL;50:v.Workbench;20400:v.Standby
E,boot=2,up=89000,k=tl,end=1,n=9,drop=0
S,boot=3,utc=1759741900,wake=button_a,awake_ms=70000
E,boot=3,up=100,k=tl,i=0,s=0:v.Memos;500:g.BS;60000:v.Standby
E,boot=3,up=69000,k=tl,end=1,n=3,drop=0
"""


class WalkValues(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        paths = []
        for name, text in (("TELEM.TXT", TELEM), ("FLD_0001.LOG", FLD)):
            path = os.path.join(cls._tmp.name, name)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)
            paths.append(path)
        cls.found = A.find_values(A.analyse(paths))

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def value(self, name):
        return self.found[name].value

    def test_the_screens_and_the_playbacks_are_counted(self):
        self.assertEqual(self.value("scr_Workbench.sum"), 3)
        self.assertEqual(self.value("scr_Event.sum"), 1)
        self.assertEqual(self.value("scr_Dialog.sum"), 1)
        self.assertEqual(self.value("scr_MemoDetail.sum"), 3)
        self.assertEqual(self.value("play_n.sum"), 2)

    def test_a_counter_the_line_leaves_out_is_zero_and_not_missing(self):
        self.assertEqual(self.value("toast_cannot_play.sum"), 0)

    def test_the_workbench_frames_come_from_the_seventh_and_fourth_number(self):
        self.assertEqual(self.value("bench_partial.max"), 26)
        self.assertEqual(self.value("bench_partial.sum"), 40)
        self.assertEqual(self.value("bench_present_ms.max"), 910)

    def test_the_press_to_picture_time_is_the_largest_of_the_sessions(self):
        self.assertEqual(self.value("press_b_ms.max"), 1180)
        self.assertEqual(self.value("press_a_ms.max"), 450)

    def test_the_gap_to_standby_is_taken_from_the_last_gesture_before_it(self):
        self.assertEqual(self.value("bench_idle_to_standby_ms.min"), 19000)
        self.assertEqual(self.value("bench_idle_to_standby_ms.max"), 20450)

    def test_no_timeline_and_no_workbench_give_no_data(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "TELEM.TXT")
            with open(path, "w", encoding="utf-8") as fh:
                fh.write("T,boot=1,wake=power_on,utc=1759741317,awake_ms=5000,vbat_start=4000,vbat_end=3990,fl=5\n")
            found = A.find_values(A.analyse([path]))
        for name in (
            "bench_idle_to_standby_ms.max",
            "bench_partial.max",
            "press_b_ms.max",
            "play_n.sum",
            "scr_Event.sum",
        ):
            self.assertNotIn(name, found, name)
        self.assertEqual(found["toast_cannot_play.sum"].value, 0)


if __name__ == "__main__":
    unittest.main()

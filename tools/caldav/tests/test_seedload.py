# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of tools/caldav/seedload.py and the seed files.

python3 -I -m unittest discover -s tools/caldav/tests -p 'test_*.py'
"""

import contextlib
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(os.path.abspath(__file__)).parent
TOOL = HERE.parent
spec = importlib.util.spec_from_file_location("caldav_seedload", TOOL / "seedload.py")
S = importlib.util.module_from_spec(spec)
sys.modules["caldav_seedload"] = S
spec.loader.exec_module(S)


def seed_into(target):
    with contextlib.redirect_stdout(io.StringIO()):
        S.main(TOOL / "seed", target)


class SeedLoad(unittest.TestCase):
    def load(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        target = Path(tmp.name) / "config.local" / "collections"
        seed_into(target)
        return target / "collection-root" / "nota"

    def test_calendar_items_and_props(self):
        cal = self.load() / "calendar"
        names = sorted(p.name for p in cal.glob("*.ics"))
        self.assertEqual(names, ["seed-allday_nota.test.ics", "seed-dst_nota.test.ics", "seed-series_nota.test.ics",
                                 "seed-single_nota.test.ics"])
        props = json.loads((cal / ".Radicale.props").read_text())
        self.assertEqual(props["tag"], "VCALENDAR")
        self.assertEqual(props["C:supported-calendar-component-set"], "VEVENT")

    def test_series_keeps_exception_and_exdate_in_one_item(self):
        text = (self.load() / "calendar" / "seed-series_nota.test.ics").read_bytes().decode()
        self.assertEqual(text.count("BEGIN:VEVENT"), 2)
        self.assertIn("RECURRENCE-ID;TZID=Europe/Berlin:20261116T180000", text)
        self.assertIn("EXDATE;TZID=Europe/Berlin:20261123T180000", text)
        self.assertIn("BEGIN:VTIMEZONE", text)
        self.assertNotIn("\n", text.replace("\r\n", ""))
        self.assertTrue(text.startswith("BEGIN:VCALENDAR\r\n") and text.endswith("END:VCALENDAR\r\n"))

    def test_tasks_are_open_done_and_due(self):
        folder = self.load() / "tasks"
        texts = [p.read_text() for p in folder.glob("*.ics")]
        self.assertEqual(len(texts), 3)
        self.assertEqual(sum("STATUS:COMPLETED" in t for t in texts), 1)
        self.assertEqual(sum("DUE;" in t for t in texts), 1)
        self.assertEqual(json.loads((folder / ".Radicale.props").read_text())["C:supported-calendar-component-set"], "VTODO")

    def test_reset_rewrites_changed_storage(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        target = Path(tmp.name) / "config.local" / "collections"
        seed_into(target)
        extra = target / "collection-root" / "nota" / "calendar" / "extra.ics"
        extra.write_text("x")
        seed_into(target)
        self.assertFalse(extra.exists())

    def test_refuses_to_wipe_another_folder(self):
        with tempfile.TemporaryDirectory() as tmp:
            keep = Path(tmp) / "keep.txt"
            keep.write_text("x")
            with self.assertRaises(SystemExit):
                S.main(TOOL / "seed", Path(tmp))
            self.assertTrue(keep.exists())


if __name__ == "__main__":
    unittest.main()

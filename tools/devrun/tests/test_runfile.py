# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the run file's reading, validation and runbook.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import unittest

import support

R = support.load("runfile")


def refused(test, text):
    """The problems of a run file that must be refused (the file is written to a temp dir)."""
    with support.tmpdir() as d:
        path = support.write(os.path.join(d, "r.toml"), text)
        with test.assertRaises(R.RunFileError) as cm:
            R.load(path)
        return cm.exception.problems


def variant(old, new, base=support.RUNFILE):
    assert old in base, old
    return base.replace(old, new, 1)


class Valid(unittest.TestCase):
    def load(self, text):
        with support.tmpdir() as d:
            return R.load(support.write(os.path.join(d, "r.toml"), text))

    def test_fields_are_read(self):
        rf = self.load(support.RUNFILE)
        self.assertEqual((rf.name, rf.user_minutes), ("short", 5))
        self.assertEqual(rf.features, ["fieldlog", "fake-service"])
        self.assertTrue(rf.default_features)
        self.assertEqual(
            [s["kind"] for s in rf.steps], ["flash", "user", "wait", "note"]
        )
        self.assertEqual(rf.checks[0]["value"], "stk_app.min")
        self.assertFalse(rf.has_fakes())

    def test_the_agent_may_start_a_file_without_user_and_card_steps(self):
        self.assertFalse(R.agent_may_start(self.load(support.RUNFILE)))
        self.assertTrue(R.agent_may_start(self.load(support.AGENT_RUNFILE)))
        card = variant('kind = "note"', 'kind = "card"\n[[step]]\nkind = "note"')
        self.assertFalse(R.agent_may_start(self.load(card)))

    def test_fakes_and_build_variants_load(self):
        text = support.RUNFILE.replace(
            "[[step]]",
            '[fakes]\nlan = { boardset = "f8reg", args = ["--port", "8443"] }\ncaldav = true\n\n[[step]]',
            1,
        ).replace(
            'features = ["fieldlog", "fake-service"]',
            'features = []\ndefault_features = false\nsdkconfig = ["sdkconfig.extra"]\n'
            'rustflags = ["--cfg", "espidf_picolibc"]\ntarget_dir = "target-picolibc"\nenv = { NOTA_X = "1" }',
        )
        rf = self.load(text)
        self.assertEqual(rf.lan, {"boardset": "f8reg", "args": ["--port", "8443"]})
        self.assertTrue(rf.caldav and rf.has_fakes())
        self.assertFalse(rf.default_features)
        self.assertEqual(rf.target_dir, "target-picolibc")

    def test_the_field_image(self):
        # `image = "field"` has fieldlog and no defaults of its own; the other keys that say so are refused
        field = support.RUNFILE.replace(
            'features = ["fieldlog", "fake-service"]',
            'image = "field"\nfeatures = ["fake-service"]',
        )
        rf = self.load(field)
        self.assertTrue(rf.field and not rf.default_features)
        self.assertEqual(rf.cargo_profile, "release-fld")
        self.assertEqual(self.load(support.RUNFILE).cargo_profile, "release")

    def test_the_runbook_has_every_step_once(self):
        rf = self.load(support.RUNFILE)
        text = R.runbook(rf)
        for fragment in (
            "Wait for Home.",
            "WAIT 25 s (the idle sleep)",
            "FLASH",
            "NOTE: Nothing to do.",
            "stk_app.min >= 2048",
            "at most 5 min",
        ):
            self.assertIn(fragment, text)
        self.assertIn("the user starts this run", text)
        self.assertIn(
            "the agent may start this run", R.runbook(self.load(support.AGENT_RUNFILE))
        )

    def test_values_come_from_the_analysers_registry_not_a_copy(self):
        A = R.load_analyser()
        text = variant('value = "stk_app.min"', 'value = "devrun_probe.max"')
        self.assertTrue(refused(self, text))
        A.register("devrun_probe.max", "ms", "time", "a probe", lambda res: None)
        try:
            self.assertEqual(self.load(text).checks[0]["value"], "devrun_probe.max")
        finally:
            del A.REGISTRY["devrun_probe.max"]


class ExampleRunFile(unittest.TestCase):
    def test_the_smoke_example_loads_and_needs_the_user_for_the_card(self):
        rf = R.load(os.path.join(support.TOOL, "examples", "smoke.toml"))
        self.assertEqual(rf.name, "smoke")
        self.assertFalse(R.agent_may_start(rf))


class Extends(unittest.TestCase):
    """A variant of a run file (a regression run on another library) names it in `extends` and gives only what differs."""

    CHILD = """
extends = "base.toml"

[run]
name = "short-variant"

[build]
sdkconfig = ["sdkconfig.extra"]
rustflags = ["--cfg", "espidf_time64"]
replace_rustflags = true
target_dir = "target/variant"

[[check]]
value = "heap_web.min"
op = ">="
limit = 32768
"""

    def load(self, child, base=support.RUNFILE):
        with support.tmpdir() as d:
            support.write(os.path.join(d, "base.toml"), base)
            return R.load(support.write(os.path.join(d, "child.toml"), child))

    def test_the_child_overrides_keys_and_adds_checks(self):
        rf = self.load(self.CHILD)
        self.assertEqual((rf.name, rf.user_minutes), ("short-variant", 5))
        self.assertEqual(rf.features, ["fieldlog", "fake-service"], "from the base")
        self.assertEqual(rf.sdkconfig, ["sdkconfig.extra"])
        self.assertTrue(rf.replace_rustflags)
        self.assertEqual(rf.extends, "base.toml")
        self.assertEqual(
            [s["kind"] for s in rf.steps], ["flash", "user", "wait", "note"]
        )
        self.assertEqual(
            [c["value"] for c in rf.checks], ["stk_app.min", "heap_web.min"]
        )

    def test_a_check_of_the_same_value_replaces_the_bases(self):
        child = (
            self.CHILD + '\n[[check]]\nvalue = "stk_app.min"\nop = ">="\nlimit = 4096\n'
        )
        rf = self.load(child)
        self.assertEqual(
            [(c["value"], c["limit"]) for c in rf.checks],
            [("heap_web.min", 32768), ("stk_app.min", 4096)],
        )

    def test_the_childs_steps_replace_the_bases(self):
        rf = self.load(self.CHILD + '\n[[step]]\nkind = "flash"\n')
        self.assertEqual([s["kind"] for s in rf.steps], ["flash"])

    def test_a_path_a_missing_file_and_a_chain_are_refused(self):
        for name in ("../base.toml", "/tmp/base.toml", "base.txt"):
            with self.assertRaises(R.RunFileError) as cm:
                self.load(self.CHILD.replace('"base.toml"', f'"{name}"'))
            self.assertIn("extends", str(cm.exception))
        with self.assertRaises(R.RunFileError):
            self.load(self.CHILD.replace('"base.toml"', '"gone.toml"'))
        with self.assertRaises(R.RunFileError) as cm:
            self.load(self.CHILD, base='extends = "other.toml"\n' + support.RUNFILE)
        self.assertIn("one level only", str(cm.exception))

    def test_replace_rustflags_needs_flags_and_bin_a_name(self):
        problems = refused(
            self,
            variant(
                'features = ["fieldlog", "fake-service"]',
                'replace_rustflags = true\nbin = "Bad Name"',
            ),
        )
        self.assertTrue(any("replace_rustflags needs" in p for p in problems), problems)
        self.assertTrue(any("bin must be" in p for p in problems), problems)


class Refusals(unittest.TestCase):
    def has(self, problems, fragment):
        self.assertTrue(any(fragment in p for p in problems), (fragment, problems))

    def test_the_field_image_refuses_its_own_keys_and_unknown_names(self):
        def build(*lines):
            return support.RUNFILE.replace(
                'features = ["fieldlog", "fake-service"]', "\n".join(lines)
            )

        for extra in ("default_features = false", 'bin = "spike_x"'):
            self.has(refused(self, build('image = "field"', extra)), "image")
        self.has(refused(self, build('image = "fieldy"')), "image must be")

    def test_unreadable_files(self):
        with self.assertRaises(R.RunFileError):
            R.load("/nonexistent/run.toml")
        self.has(refused(self, "this is [not toml"), "r.toml")

    def test_unknown_tables_and_keys(self):
        self.has(
            refused(self, support.RUNFILE + "\n[extra]\nx = 1\n"),
            "unknown table 'extra'",
        )
        self.has(
            refused(self, variant("user_minutes = 5", "user_minutes = 5\nspeed = 1")),
            "unknown key 'speed'",
        )
        self.has(
            refused(
                self, variant('features = ["fieldlog", "fake-service"]', "colour = 1")
            ),
            "unknown key 'colour'",
        )
        self.has(
            refused(self, variant('say = "Wait for Home."', 'say = "x"\nwhy = "y"')),
            "unknown key 'why'",
        )
        self.has(refused(self, support.RUNFILE + "speed = 1\n"), "unknown key 'speed'")

    def test_unknown_step_kind(self):
        self.has(
            refused(self, variant('kind = "note"', 'kind = "reboot"')),
            "unknown kind 'reboot'",
        )

    def test_a_page_step_names_an_action_and_needs_the_lan_fakes_board_set(self):
        page = variant(
            'kind = "note"\nsay = "Nothing to do."', 'kind = "page"\ndo = "sections"'
        )
        self.has(refused(self, page), "a page step needs [fakes] lan")
        lan = page.replace(
            "[[step]]", '[fakes]\nlan = { boardset = "f17m3" }\n\n[[step]]', 1
        )
        with support.tmpdir() as d:
            rf = R.load(support.write(os.path.join(d, "r.toml"), lan))
        self.assertIn(
            "PAGE: the harness drives the board's page (sections", R.runbook(rf)
        )
        for bad in ('do = "Sections; rm"', 'do = ""', "do = 3"):
            self.has(
                refused(self, lan.replace('do = "sections"', bad)),
                "do must be an action",
            )
        self.has(
            refused(self, lan.replace('do = "sections"', 'say = "x"')), "missing 'do'"
        )

    def test_a_value_outside_the_registry_or_an_op_outside_the_five(self):
        self.has(
            refused(self, variant("stk_app.min", "no_such_value")),
            "not in the registry",
        )
        self.has(refused(self, variant('op = ">="', 'op = "!="')), "op")
        self.has(
            refused(self, variant("limit = 2048", 'limit = "big"')), "not a number"
        )

    def test_no_check_is_refused(self):
        text = support.RUNFILE.split("[[check]]")[0]
        self.has(refused(self, text), "no [[check]]")

    def test_user_time_over_the_limit(self):
        self.has(
            refused(self, variant("user_minutes = 5", "user_minutes = 16")),
            "over the limit",
        )
        self.has(
            refused(self, variant("user_minutes = 5", "user_minutes = 0")), "positive"
        )
        # exactly the limit is allowed
        with support.tmpdir() as d:
            R.load(
                support.write(
                    os.path.join(d, "r.toml"),
                    variant("user_minutes = 5", "user_minutes = 15"),
                )
            )

    def test_waits_over_the_declared_time(self):
        self.has(
            refused(self, variant("seconds = 25", "seconds = 301")),
            "more than user_minutes",
        )

    def test_run_name_must_be_a_folder_name(self):
        for bad in ("../x", "A b", "", "x/y"):
            self.has(
                refused(self, variant('name = "short"', f'name = "{bad}"')), "name"
            )

    def test_build_rules(self):
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]',
                    'rustflags = ["--cfg", "x"]',
                ),
            ),
            "needs a target_dir",
        )
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]', 'sdkconfig = ["../x"]'
                ),
            ),
            "sdkconfig",
        )
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]', 'sdkconfig = ["a;b"]'
                ),
            ),
            "sdkconfig",
        )
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]',
                    'env = { ESP_IDF_SDKCONFIG_DEFAULTS = "x" }',
                ),
            ),
            "set by the harness",
        )
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]', 'target_dir = "/abs"'
                ),
            ),
            "target_dir",
        )
        self.has(
            refused(
                self,
                variant(
                    'features = ["fieldlog", "fake-service"]', 'default_features = "no"'
                ),
            ),
            "default_features",
        )

    def test_steps(self):
        self.has(
            refused(self, variant('[[step]]\nkind = "flash"\n', "")),
            "exactly one flash",
        )
        self.has(
            refused(
                self,
                variant(
                    '[[step]]\nkind = "flash"\n',
                    '[[step]]\nkind = "flash"\n[[step]]\nkind = "flash"\n',
                ),
            ),
            "exactly one flash",
        )
        self.has(refused(self, variant('say = "Wait for Home."', "")), "missing 'say'")
        self.has(
            refused(self, variant("seconds = 25", "seconds = 0")), "positive integer"
        )
        self.has(
            refused(self, variant("seconds = 25", 'seconds = "x"')), "positive integer"
        )
        http = variant(
            'kind = "note"\nsay = "Nothing to do."',
            'kind = "http"\nget = ["api/v1/tasks"]',
        )
        self.has(refused(self, http), "starting with '/'")
        self.has(
            refused(
                self, variant('kind = "note"\nsay = "Nothing to do."', 'kind = "http"')
            ),
            "missing 'get'",
        )
        self.has(
            refused(
                self,
                support.RUNFILE.split("[[step]]")[0]
                + '[[check]]\nvalue = "stk_app.min"\nop = ">="\nlimit = 1\n',
            ),
            "no [[step]]",
        )

    def test_fakes(self):
        base = support.RUNFILE.replace("[[step]]", "[fakes]\n%s\n\n[[step]]", 1)
        self.has(refused(self, base % 'lan = { boardset = "../x" }'), "boardset")
        self.has(
            refused(self, base % 'lan = { boardset = "f8reg", speed = 1 }'),
            "unknown key 'speed'",
        )
        self.has(refused(self, base % 'lan = "yes"'), "lan must be a table")
        self.has(refused(self, base % 'caldav = "yes"'), "caldav")
        self.has(refused(self, base % "smtp = true"), "unknown key 'smtp'")
        self.has(
            refused(self, base % 'caldav_seed = ["--events", "1"]'),
            "caldav_seed needs caldav = true",
        )
        self.has(
            refused(self, base % "caldav = true\ncaldav_seed = [1000]"),
            "caldav_seed must be a list of strings",
        )

    def test_a_caldav_seed_is_read(self):
        base = support.RUNFILE.replace("[[step]]", "[fakes]\n%s\n\n[[step]]", 1)
        with support.tmpdir() as d:
            path = support.write(
                os.path.join(d, "r.toml"),
                base % 'caldav = true\ncaldav_seed = ["--events", "1000"]',
            )
            self.assertEqual(R.load(path).caldav_seed, ["--events", "1000"])

    def test_logs_must_be_relative_card_globs(self):
        self.has(
            refused(
                self,
                variant(
                    'logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]',
                    'logs = ["/etc/passwd"]',
                ),
            ),
            "logs",
        )
        self.has(
            refused(
                self,
                variant(
                    'logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]', 'logs = ["../x"]'
                ),
            ),
            "logs",
        )

    def test_every_problem_is_listed_at_once(self):
        text = (
            variant("user_minutes = 5", "user_minutes = 99")
            .replace('kind = "note"', 'kind = "reboot"')
            .replace("stk_app.min", "nope")
        )
        problems = refused(self, text)
        self.has(problems, "over the limit")
        self.has(problems, "unknown kind")
        self.has(problems, "not in the registry")


if __name__ == "__main__":
    unittest.main()

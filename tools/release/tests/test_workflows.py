# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the repository conditions of .github/workflows/ci.yml and release.yml.

python3 -I -m unittest discover -s tools/release/tests -p 'test_*.py'

The workflow files serve two repositories (the public microNOTA/microNOTA and the private development one): ci.yml's jobs run
in the public repository on pushes and pull requests and elsewhere only by hand, release.yml's job only in the public one.
The files are read as text (the standard library has no YAML parser): the job ids and each job's `if:` line, which are then
evaluated for every repository and event.
"""

import os
import re
import unittest

ROOT = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
)
PUBLIC = "microNOTA/microNOTA"
OTHERS = ("microNOTA/microNOTA-dev", "someone/microNOTA", "microNOTA/other")
EVENTS = ("push", "pull_request", "workflow_dispatch")


def read(name):
    with open(os.path.join(ROOT, ".github", "workflows", name), encoding="utf-8") as f:
        return f.read()


def jobs(text):
    """{job id: the job's lines}: the keys indented by two spaces under the top-level `jobs:`."""
    lines = text.splitlines()
    start = lines.index("jobs:") + 1
    found, current = {}, None
    for line in lines[start:]:
        if line and not line.startswith((" ", "#")):
            break
        match = re.fullmatch(r"  ([A-Za-z0-9_-]+):\s*", line)
        if match:
            current = found.setdefault(match.group(1), [])
        elif current is not None:
            current.append(line)
    return found


def condition(job_lines):
    found = [
        line[len("    if:") :].strip()
        for line in job_lines
        if line.startswith("    if:")
    ]
    return found[0] if len(found) == 1 else None


def holds(expression, repository, event, outputs=None):
    """The value of a job's `if:` (the operators of these files: ==, ||, &&, parentheses and string literals)."""
    values = {"github.repository": repository, "github.event_name": event}
    for name in ("code", "host"):
        values[f"needs.changes.outputs.{name}"] = (outputs or {}).get(name, "true")
    python = expression.replace("||", " or ").replace("&&", " and ")
    python = re.sub(
        r"\b(github\.(?:repository|event_name)|needs\.changes\.outputs\.\w+)\b(?!['\"])",
        lambda m: repr(values[m.group(1)]),
        python,
    )
    return bool(
        eval(python, {"__builtins__": {}}, {})
    )  # the expression is this repository's own file


def environment(expression, event, ref):
    """The environment name a job's `environment:` expression gives (`&&` and `||` return an operand, as in Python)."""
    python = re.sub(r"^\$\{\{\s*|\s*\}\}$", "", expression)
    python = python.replace("||", " or ").replace("&&", " and ")
    python = python.replace("github.event_name", repr(event))
    python = re.sub(r"startsWith\(github\.ref, ('[^']*')\)", lambda m: f"{ref!r}.startswith({m.group(1)})", python)
    return eval(python, {"__builtins__": {}}, {})  # the expression is this repository's own file


class CiTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = read("ci.yml")
        cls.jobs = jobs(cls.text)

    def test_the_jobs_are_the_expected_ones_and_none_is_a_secret_scan(self):
        self.assertEqual(list(self.jobs), ["changes", "host", "firmware"])
        self.assertNotIn("gitleaks", self.text)

    def test_every_job_has_a_condition(self):
        for name, lines in self.jobs.items():
            self.assertIsNotNone(condition(lines), name)

    def test_in_the_public_repository_every_job_runs_on_every_trigger(self):
        for name, lines in self.jobs.items():
            for event in EVENTS:
                self.assertTrue(holds(condition(lines), PUBLIC, event), (name, event))

    def test_in_any_other_repository_only_a_run_by_hand_starts_a_job(self):
        for name, lines in self.jobs.items():
            for repository in OTHERS:
                for event in EVENTS:
                    want = event == "workflow_dispatch"
                    self.assertEqual(
                        holds(condition(lines), repository, event),
                        want,
                        (name, repository, event),
                    )

    def test_the_change_filter_still_skips_the_jobs_it_should(self):
        outputs = {"code": "false", "host": "false"}
        for name in ("host", "firmware"):
            for repository, event in (
                (PUBLIC, "push"),
                (PUBLIC, "pull_request"),
                (OTHERS[0], "workflow_dispatch"),
            ):
                self.assertFalse(
                    holds(condition(self.jobs[name]), repository, event, outputs),
                    (name, repository, event),
                )

    def test_the_firmware_job_runs_on_pull_requests(self):
        self.assertNotIn("pull_request", condition(self.jobs["firmware"]))

    def test_the_host_job_runs_the_guard_on_every_path_where_the_tree_is_public(self):
        self.assertIn(
            "python3 -I tools/guard/guard.py --all-enforce --if-public",
            "\n".join(self.jobs["host"]),
        )

    def test_the_triggers(self):
        head = self.text.split("jobs:")[0]
        self.assertRegex(head, r"(?m)^  push: \{ branches: \[main\] \}$")
        self.assertRegex(head, r"(?m)^  pull_request:$")
        self.assertRegex(head, r"(?m)^  workflow_dispatch:$")


class ReleaseTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = read("release.yml")
        cls.jobs = jobs(cls.text)

    def test_every_job_runs_only_in_the_public_repository(self):
        self.assertTrue(self.jobs)
        for name, lines in self.jobs.items():
            expression = condition(lines)
            self.assertIsNotNone(expression, name)
            for event in EVENTS:
                self.assertTrue(holds(expression, PUBLIC, event), (name, event))
                for repository in OTHERS:
                    self.assertFalse(
                        holds(expression, repository, event), (name, repository, event)
                    )

    def test_the_triggers_are_tags_and_a_run_by_hand(self):
        head = self.text.split("jobs:")[0]
        self.assertIn('push: { tags: ["v*"] }', head)
        self.assertRegex(head, r"(?m)^  workflow_dispatch:$")

    def test_only_a_pushed_version_tag_names_the_release_environment(self):
        lines = self.jobs["firmware"]
        found = [l for l in lines if l.startswith("    environment:")]
        self.assertEqual(len(found), 1)
        expression = found[0][len("    environment:") :].strip()
        self.assertRegex(expression, r"^\$\{\{ .* \}\}$")
        for event, ref, name in (
            ("push", "refs/tags/v0.1.0-rc.1", "release"),
            ("push", "refs/tags/v0.1.0", "release"),
            ("push", "refs/heads/main", ""),
            ("push", "refs/tags/other", ""),
            ("workflow_dispatch", "refs/heads/main", ""),
            ("workflow_dispatch", "refs/tags/v0.1.0", ""),
        ):
            self.assertEqual(environment(expression, event, ref), name, (event, ref))

    def test_the_key_is_read_by_one_step_that_runs_for_the_same_tags_only(self):
        self.assertEqual(self.text.count("secrets.NOTA_RELEASE_KEY"), 1)
        step = self.text.split("- name: Sign A and B with the project key")[1].split(
            "      # a run by hand"
        )[0]
        self.assertIn("secrets.NOTA_RELEASE_KEY", step)
        self.assertIn(
            "if: github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')",
            step,
        )


class PinTest(unittest.TestCase):
    def test_every_action_of_a_third_party_is_pinned_by_a_commit_hash(self):
        for name in ("ci.yml", "release.yml"):
            uses = re.findall(r"(?m)^\s*-?\s*uses:\s*(\S+)", read(name))
            self.assertTrue(uses, name)
            for use in uses:
                owner, _, version = use.partition("@")
                if owner.startswith("actions/"):
                    self.assertTrue(version, use)  # GitHub's own: by tag
                else:
                    self.assertRegex(version, r"^[0-9a-f]{40}$", (name, use))


if __name__ == "__main__":
    unittest.main()

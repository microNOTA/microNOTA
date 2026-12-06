# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""Tests of the repository's .gitignore: one sample path per rule is ignored, the files that must stay tracked are not, and
no tracked file is ignored.

python3 -I -m unittest discover -s tools/guard/tests -p 'test_*.py'

`git check-ignore --no-index` is used so a sample is judged by the rules alone, whether or not the path exists or is tracked.
"""

import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))

# One sample per rule of .gitignore, in the file's order.
IGNORED = [
    "target/debug/firmware",
    ".embuild/espressif/tools",
    "sdkconfig",
    "managed_components/espressif__mdns/mdns.c",
    "build/out.bin",
    "tools/fakeservice/ca.local.key",
    "tools/fakeservice/server.local.pem",
    "tools/release/keys/dev.local.pem",
    "tools/release/keys/project.local.pem",
    "foo.local.toml",
    "firmware/build.local.toml",
    "tools/caldav/venv.local/bin/python",
    "tools/caldav/config.local/config",
    ".env",
    "tools/n8n/.env",
    "release-signing.pem",
    "some/dir/id_rsa.key",
    "backup.p12",
    "owner_key.bin",
    "card_key_1.bin",
    "cert.der",
    ".vscode/settings.json",
    ".idea/workspace.xml",
    ".direnv/cache",
    "src/main.rs.swp",
    "notes.txt~",
    ".DS_Store",
    "docs/Thumbs.db",
    "tools/__pycache__/x.pyc",
    ".pytest_cache/v/cache",
    ".mypy_cache/3.13/x.json",
    ".ruff_cache/0.1/x",
    ".venv/bin/python",
    "venv/bin/python",
    "venv-test/bin/python",
    "tools/n8n/node_modules/x/index.js",
    "card/NOTA/LOG/X_0001.LOG",
    "NOTA/REC/0001.WAV",
    "tools/stuff/NOTA/REC/0001.WAV",
    "devrun/regression-0001/report.md",
    "tools/devrun/runs/regression-0001/report.md",
    "run.log",
    "tools/foo/out.log",
    "tmp/scratch.txt",
]

# Files that are committed on purpose and must not be ignored (public keys and a fixture folder named like a card copy).
KEPT = [
    "tools/release/keys/project.pub.pem",
    "tools/release/keys/backup.pub.pem",
    "tools/release/keys/dev.pub.pem",
    "crates/core/tests/fixtures/sig/key1.pub.pem",
    "tools/release/tests/fixtures/proj.pub.pem",
    "crates/core/tests/fixtures/NOTA/REC/0001.WAV",
    "tools/fakeservice/make_ca.sh",
    "tools/fakeservice/releases/.gitignore",
    "tools/devrun/runs/regression.toml",
    "Cargo.lock",
    "crates/core/src/lib.rs",
    "docs/outlet/schema/outlet.json",
]


def git(*args, cwd=REPO, stdin=None):
    return subprocess.run(
        ["git", *args], cwd=cwd, input=stdin, capture_output=True, text=True, check=True
    )


class IgnoreRules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # The rules are judged in a scratch repository holding only a copy of .gitignore: no clone's
        # .git/info/exclude and no global ignore file can hide a missing rule.
        cls.scratch = tempfile.TemporaryDirectory()
        git("init", "-q", cwd=cls.scratch.name)
        shutil.copy(os.path.join(REPO, ".gitignore"), cls.scratch.name)

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def ignored(self, paths):
        res = subprocess.run(
            ["git", "-c", "core.excludesFile=/dev/null", "check-ignore", "--no-index", "--stdin"],
            cwd=self.scratch.name,
            input="\n".join(paths) + "\n",
            capture_output=True,
            text=True,
        )
        self.assertIn(res.returncode, (0, 1), res.stderr)
        return set(res.stdout.split("\n")) - {""}

    def test_every_sample_path_is_ignored(self):
        got = self.ignored(IGNORED)
        self.assertEqual([p for p in IGNORED if p not in got], [], "sample paths no rule ignores")

    def test_committed_files_are_not_ignored(self):
        self.assertEqual(sorted(self.ignored(KEPT)), [], "files that must stay tracked are ignored")

    def test_the_kept_keys_are_really_tracked(self):
        tracked = set(git("ls-files").stdout.split("\n"))
        keys = [p for p in KEPT if p.endswith(".pub.pem") or p.endswith("make_ca.sh")]
        self.assertEqual([p for p in keys if p not in tracked], [])

    def test_no_tracked_file_is_ignored(self):
        listed = git("ls-files", "-ci", "--exclude-standard").stdout.split("\n")
        self.assertEqual([p for p in listed if p], [], "tracked files an ignore rule matches")

    def test_header_says_the_per_clone_exclude_is_never_needed(self):
        with open(os.path.join(REPO, ".gitignore"), encoding="utf-8") as f:
            head = " ".join(f.readline().lstrip("# ").strip() for _ in range(5))
        self.assertIn(".git/info/exclude", head)
        self.assertIn("never needed for safety", head)


if __name__ == "__main__":
    unittest.main()

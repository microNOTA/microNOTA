# SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
# SPDX-License-Identifier: GPL-3.0-or-later

"""The image maker of the update runs: the version's four places, the tree's state, the order of build, pad, sign and check.
Every process is a stub: no ESP build, no espsecure.

python3 -I -m unittest discover -s tools/devrun/tests -p 'test_*.py'
"""

import os
import shutil
import types
import unittest

import support

R = support.load("relimages")

PLACES = (
    "firmware/Cargo.toml",
    "crates/core/Cargo.toml",
    "sdkconfig.defaults",
    "Cargo.lock",
)


def real_tree(dest):
    """The four files of this very repository, so a change of the release procedure breaks a test here."""
    for name in PLACES:
        support.write(os.path.join(dest, name), "")
        shutil.copyfile(os.path.join(support.REPO, name), os.path.join(dest, name))
    return dest


class TheVersion(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.tree = real_tree(os.path.join(self._tmp.name, "tree"))
        self.addCleanup(self._tmp.cleanup)

    def read(self, name):
        with open(os.path.join(self.tree, name), encoding="utf-8") as fh:
            return fh.read()

    def test_this_repositorys_version_is_found_in_all_four_places(self):
        old = R.current_version(self.tree)
        R.set_version(self.tree, old, "9.8.7")
        self.assertEqual(R.current_version(self.tree), "9.8.7")
        self.assertIn('CONFIG_APP_PROJECT_VER="9.8.7"', self.read("sdkconfig.defaults"))
        self.assertEqual(self.read("Cargo.lock").count('version = "9.8.7"'), 2)
        self.assertIn('version = "9.8.7"', self.read("crates/core/Cargo.toml"))
        for name in PLACES:
            if name != "Cargo.lock":
                self.assertNotIn(f'"{old}"', self.read(name), name)

    def test_a_pre_release_version_works_too(self):
        old = R.current_version(self.tree)
        R.set_version(self.tree, old, "0.3.0-rc.2")
        self.assertEqual(R.current_version(self.tree), "0.3.0-rc.2")

    def test_a_place_that_is_not_there_is_refused_and_nothing_is_half_written(self):
        old = R.current_version(self.tree)
        os.remove(os.path.join(self.tree, "sdkconfig.defaults"))
        support.write(os.path.join(self.tree, "sdkconfig.defaults"), "CONFIG_X=y\n")
        with self.assertRaises(R.RelImagesError) as ctx:
            R.set_version(self.tree, old, "0.2.0")
        self.assertIn("sdkconfig.defaults holds 0 place(s)", str(ctx.exception))

    def test_a_lock_file_with_one_package_too_many_is_refused(self):
        old = R.current_version(self.tree)
        with open(os.path.join(self.tree, "Cargo.lock"), "a", encoding="utf-8") as fh:
            fh.write(f'\n[[package]]\nname = "firmware"\nversion = "{old}"\n')
        with self.assertRaises(R.RelImagesError) as ctx:
            R.set_version(self.tree, old, "0.2.0")
        self.assertIn("Cargo.lock does not hold", str(ctx.exception))


class TheRepository(unittest.TestCase):
    def setUp(self):
        self._tmp = support.tmpdir()
        self.repo = support.make_repo(os.path.join(self._tmp.name, "repo"))
        self.addCleanup(self._tmp.cleanup)

    def test_a_clean_branch_gives_its_commit(self):
        self.assertEqual(
            R.repo_state(self.repo),
            support.sh(self.repo, "git", "rev-parse", "HEAD").strip(),
        )

    def test_a_changed_tracked_file_is_refused_an_untracked_one_is_not(self):
        support.write(os.path.join(self.repo, "new.txt"), "x")
        R.repo_state(self.repo)
        support.write(os.path.join(self.repo, "partitions.csv"), "changed")
        with self.assertRaises(R.RelImagesError):
            R.repo_state(self.repo)

    def test_a_detached_head_is_refused(self):
        support.sh(self.repo, "git", "checkout", "-q", "--detach")
        with self.assertRaises(R.RelImagesError):
            R.repo_state(self.repo)

    def test_the_main_checkout_is_found_from_a_worktree(self):
        other = os.path.join(self._tmp.name, "other")
        support.sh(self.repo, "git", "worktree", "add", "-q", "--detach", other)
        self.assertEqual(
            os.path.realpath(R.main_checkout(other)), os.path.realpath(self.repo)
        )


class TheBuild(unittest.TestCase):
    """build_version over a throwaway repository that has the four files, with stub builds and stub tools."""

    def setUp(self):
        self._tmp = support.tmpdir()
        self.root = self._tmp.name
        self.addCleanup(self._tmp.cleanup)
        self.repo = real_tree(os.path.join(self.root, "repo"))
        support.sh(self.repo, "git", "init", "-q", "-b", "main")
        support.sh(self.repo, "git", "config", "user.email", "t@example.invalid")
        support.sh(self.repo, "git", "config", "user.name", "t")
        support.sh(self.repo, "git", "add", "-f", ".")
        support.sh(self.repo, "git", "commit", "-q", "-m", "init")
        self.commit = support.sh(self.repo, "git", "rev-parse", "HEAD").strip()
        support.write(
            os.path.join(self.repo, "tools/release/keys/dev.local.pem"), "KEY"
        )
        self.out = os.path.join(self.root, "out")
        os.makedirs(self.out)
        self.calls, self.lines, self.breaks = [], [], None
        python = os.path.join(
            self.repo, ".embuild/espressif/python_env/idf6.0_py3/bin/python"
        )
        support.write(python, "")
        self.report = types.SimpleNamespace(make_image=self.make_image)
        self.devrun = types.SimpleNamespace(build_plan=self.build_plan)
        self.rf = types.SimpleNamespace(updater=True)

    def make_image(self, tree, elf, out):
        self.calls.append(("pad", os.path.basename(elf), os.path.basename(out)))
        support.write(out, "PADDED " + os.path.basename(elf))

    def build_plan(self, rf, tree, updater=False):
        elf = "updater" if updater else "firmware"
        release = os.path.join(tree, "target", "xtensa-esp32s3-espidf", "release")
        return types.SimpleNamespace(
            script=f"build {elf}",
            argv=["build", elf],
            env={"X": "1"},
            release_dir=release,
            elf=elf,
        )

    def runner(
        self, argv, cwd=None, env=None, capture_output=False, text=False, check=False
    ):
        if argv[0] == "build":
            self.calls.append(("build", argv[1], R.current_version(cwd)))
            if self.breaks == "build":
                return types.SimpleNamespace(returncode=101)
            path = os.path.join(
                cwd, "target", "xtensa-esp32s3-espidf", "release", argv[1]
            )
            support.write(path, "ELF")
            return types.SimpleNamespace(returncode=0, stdout="", stderr="")
        if "espsecure" in argv:
            self.calls.append(
                ("sign", os.path.basename(argv[-2]), os.path.basename(argv[-1]))
            )
            if self.breaks == "sign":
                return types.SimpleNamespace(returncode=2, stdout="", stderr="no key")
            support.write(argv[-2], "SIGNED")
            return types.SimpleNamespace(returncode=0, stdout="", stderr="")
        self.calls.append(
            ("check", argv[argv.index("--kind") + 1], os.path.basename(argv[-1]))
        )
        if self.breaks == "check":
            return types.SimpleNamespace(
                returncode=1, stdout="", stderr="imagecheck: version differs"
            )
        return types.SimpleNamespace(returncode=0, stdout="", stderr="")

    def go(self, version="0.2.0"):
        return R.build_version(
            self.devrun,
            self.report,
            self.rf,
            self.repo,
            self.repo,
            self.commit,
            version,
            self.out,
            self.runner,
            self.lines.append,
        )

    def test_the_images_are_built_at_the_new_version_padded_signed_and_checked(self):
        made = self.go()
        self.assertEqual(
            made,
            {
                "a": os.path.join(self.out, "v0.2.0-a.bin"),
                "b": os.path.join(self.out, "v0.2.0-b.bin"),
            },
        )
        self.assertEqual(
            [c[:2] for c in self.calls],
            [("build", "firmware"), ("pad", "firmware"), ("sign", "v0.2.0-a.bin"), ("check", "A"),
             ("build", "updater"), ("pad", "updater"), ("sign", "v0.2.0-b.bin"), ("check", "B")],
        )  # fmt: skip
        self.assertEqual(
            [c[2] for c in self.calls if c[0] == "build"], ["0.2.0", "0.2.0"]
        )
        for name in made.values():
            with open(name) as fh:
                self.assertEqual(fh.read(), "SIGNED")
        self.assertFalse([f for f in os.listdir(self.out) if f.endswith(".padded")])

    def test_the_tree_is_put_back_after_a_build(self):
        old = R.current_version(self.repo)
        self.go()
        self.assertEqual(R.current_version(self.repo), old)
        self.assertEqual(
            support.sh(
                self.repo, "git", "status", "--porcelain", "--untracked-files=no"
            ),
            "",
        )

    def test_the_tree_is_put_back_after_a_failed_build_too(self):
        old = R.current_version(self.repo)
        self.breaks = "build"
        with self.assertRaises(R.RelImagesError) as ctx:
            self.go()
        self.assertIn("the build failed", str(ctx.exception))
        self.assertEqual(R.current_version(self.repo), old)

    def test_a_failed_signature_or_descriptor_check_stops_the_run(self):
        for what, word in (
            ("sign", "espsecure sign_data failed"),
            ("check", "version differs"),
        ):
            self.calls.clear()
            self.breaks = what
            with self.assertRaises(R.RelImagesError) as ctx:
                self.go()
            self.assertIn(word, str(ctx.exception))
            self.assertNotIn("updater", [c[1] for c in self.calls if c[0] == "build"])

    def test_without_b_only_a_is_made(self):
        self.rf.updater = False
        made = self.go()
        self.assertEqual(list(made), ["a"])

    def test_no_signing_key_is_named_with_the_command_that_makes_it(self):
        os.remove(os.path.join(self.repo, "tools/release/keys/dev.local.pem"))
        with self.assertRaises(R.RelImagesError) as ctx:
            self.go()
        self.assertIn("tools/release/keys/README.md", str(ctx.exception))


class TheCommandLine(unittest.TestCase):
    def test_a_version_that_is_none_is_refused_before_anything_runs(self):
        said = []
        for bad in ("v0.2.0", "0.2", "0.2.0-beta", "latest", "0.2.0 "):
            code = R.main(["tools/devrun/examples/smoke.toml", bad], out=said.append)
            self.assertEqual(code, 1, bad)
        self.assertTrue(all("no version" in s for s in said))

    def test_a_run_file_that_is_refused_is_named(self):
        said = []
        code = R.main(["/nonexistent.toml", "0.2.0"], out=said.append)
        self.assertEqual(code, 1)
        self.assertIn("nonexistent", said[0])


if __name__ == "__main__":
    unittest.main()

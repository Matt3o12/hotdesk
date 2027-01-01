"""Tests of .github/update-rust.py without the internet: GitHub's list and Cargo are replaced.

`nix flake check` runs them.
"""

import contextlib
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).parent.parent / ".github/update-rust.py"
spec = importlib.util.spec_from_file_location("update_rust", SCRIPT)
update_rust = importlib.util.module_from_spec(spec)
spec.loader.exec_module(update_rust)


def hole(name, versions, fixed):
    return {
        "package": {"ecosystem": "rust", "name": name},
        "vulnerable_version_range": versions,
        "first_patched_version": fixed,
    }


class UpdateRust(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(folder.name)

    def lock(self, *libraries):
        source = 'source = "registry"\n'
        entries = [
            f'[[package]]\nname = "{name}"\nversion = "{version}"\n{source}'
            for name, version in libraries
        ]
        # Our own crate has no source, and nobody looks for holes in it.
        entries.append('[[package]]\nname = "hotdesk"\nversion = "0.1.0"\n')
        Path("Cargo.lock").write_text("\n".join(entries))

    def run_script(self, *holes, refused=()):
        """What it prints, its warnings, and the updates that it asks Cargo for."""
        updates = []

        def run(command, **_):
            if command[0] == "gh":
                self.assertNotIn("hotdesk", " ".join(command))
                lines = "".join(json.dumps(entry) + "\n" for entry in holes)
                return subprocess.CompletedProcess(command, 0, lines)
            self.assertEqual(command[:2], ["cargo", "update"])
            library, precise = command[2:]
            name, old = library.split("@")
            new = precise.removeprefix("--precise=")
            updates.append((name, old, new))
            if name in refused:
                return subprocess.CompletedProcess(command, 101)
            lock = Path("Cargo.lock").read_text()
            entry = f'name = "{name}"\nversion = "'
            self.assertIn(f'{entry}{old}"', lock)
            Path("Cargo.lock").write_text(
                lock.replace(f'{entry}{old}"', f'{entry}{new}"')
            )
            return subprocess.CompletedProcess(command, 0)

        output, warnings = io.StringIO(), io.StringIO()
        with (
            mock.patch.object(subprocess, "run", run),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(warnings),
        ):
            update_rust.main()
        return output.getvalue(), warnings.getvalue(), updates

    def test_takes_the_first_version_without_the_hole(self):
        self.lock(("tar", "0.4.44"), ("other", "1.0.0"))
        output, warnings, _ = self.run_script(hole("tar", "< 0.4.45", "0.4.45"))
        self.assertEqual((output, warnings), ("tar: 0.4.44 -> 0.4.45\n", ""))

    def test_leaves_versions_without_the_hole_alone(self):
        self.lock(("one", "1.10.0"), ("two", "2.0.0"), ("two", "1.3.0"))
        holes = [
            hole("one", ">= 1.2.0, < 1.9.0", "1.9.0"),
            hole("two", "< 1.4", "1.4"),
        ]
        output, _, updates = self.run_script(*holes)
        self.assertEqual(updates, [("two", "1.3.0", "1.4.0")])
        self.assertEqual(output, "two: 1.3.0, 2.0.0 -> 1.4.0, 2.0.0\n")

    def test_one_without_a_fix_does_not_stop_the_others(self):
        self.lock(("major", "1.0.0"), ("none", "1.0.0"), ("tar", "0.4.44"))
        holes = [
            hole("major", "< 2.0.0", "2.0.0"),
            hole("none", "<= 1.0.0", None),
            hole("tar", "= 0.4.44", "0.4.45"),
        ]
        output, warnings, _ = self.run_script(*holes, refused=["major"])
        self.assertEqual(output, "tar: 0.4.44 -> 0.4.45\n")
        self.assertIn("major 1.0.0 has a security hole, but cannot", warnings)
        self.assertIn("none 1.0.0 has a security hole, but there is no fix", warnings)

    def test_a_pre_release_comes_before_its_release(self):
        self.lock(("early", "1.0.0-rc.2"))
        _, _, updates = self.run_script(hole("early", "< 1.0.0", "1.0.0"))
        self.assertEqual(updates, [("early", "1.0.0-rc.2", "1.0.0")])

    def test_changes_nothing_without_holes(self):
        self.lock(("tar", "0.4.44"))
        before = Path("Cargo.lock").read_text()
        self.assertEqual(self.run_script(), ("", "", []))
        self.assertEqual(Path("Cargo.lock").read_text(), before)


if __name__ == "__main__":
    unittest.main()

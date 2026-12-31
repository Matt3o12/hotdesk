"""Tests of `nix run .#update` without Nix or the internet: both are replaced, only the signatures are real.

`nix flake check` runs them. gpg and sqv are found through PATH, and nix/update.py through PYTHONPATH.
"""

import contextlib
import hashlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import update

OLD, NEW = "20261201T080000Z", "20261210T080000Z"
DAY = 24 * 60 * 60
INDEXES = [f"main/binary-{name}/Packages.xz" for name in ("amd64", "arm64")]


def package_list(date, **versions):
    """A list as nixpkgs generates it. Hyphens in names are underscores here."""
    lines = []
    for name, version in versions.items():
        file = f"{name.replace('_', '-')}_{version}_arm64.deb"
        lines.append(f'url = "https://example.org/{date}/pool/{file}";')
        lines.append(f'name = "{file.replace("~", "")}";')
    return "\n".join(lines) + "\n"


class Update(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.keys = {}
        for name in ("debian", "stranger"):
            home = Path(folder.name, name)
            home.mkdir(mode=0o700)
            cls.gpg(home, "--quick-gen-key", f"{name}@example.org", "ed25519", "sign")
            cls.keys[name] = home / "public"
            cls.keys[name].write_bytes(cls.gpg(home, "--export"))

    @staticmethod
    def gpg(home, *arguments, **options):
        command = ["gpg", "--homedir", home, "--batch", "--passphrase", "", *arguments]
        return subprocess.run(
            command, check=True, capture_output=True, **options
        ).stdout

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(folder.name)

        # What is there before the update
        update.PINNED.parent.mkdir(parents=True)
        update.PINNED.write_text(json.dumps({"date": OLD}))
        for path in update.LISTS.values():
            path.write_text(package_list(OLD, git="1.0", libssl3="3.5~1"))
        self.lock("a" * 40, 0)

        # What the world has. Without a change by the test, there is nothing new.
        self.commit = ("a" * 40, 0)
        self.urgent = {"kernel": {"version": "6.18.1", "patches": ["one"]}}
        self.new_urgent = self.urgent
        self.lists = dict.fromkeys(update.LISTS, package_list(NEW, git="1.1"))
        self.snapshots = {"debian": [], "debian-security": []}
        self.signer = "debian"
        self.releases = {
            "debian": self.release("trixie"),
            "debian-security": self.release(
                "trixie-security", "Valid-Until: Thu, 17 Dec 2026 08:00:00 UTC"
            ),
        }
        for name in ("nix", "download"):
            patch = mock.patch.object(update, name, getattr(self, name))
            patch.start()
            self.addCleanup(patch.stop)
        self.before = self.content()

    def lock(self, commit, date):
        locked = {"rev": commit, "lastModified": date}
        update.LOCK.write_text(json.dumps({"nodes": {"nixpkgs": {"locked": locked}}}))

    @staticmethod
    def release(suite, *fields):
        hashes = [
            f" {hashlib.sha256((suite + name).encode()).hexdigest()} 1 {name}"
            for name in INDEXES
        ]
        lines = ["Origin: Debian", f"Codename: {suite}", *fields, "SHA256:", *hashes]
        return "\n".join(lines) + "\n"

    def nix(self, *arguments):
        """Stands in for all of Nix."""
        match arguments:
            case ("eval", "--json", ".#update.urgent"):
                is_old = json.loads(update.LOCK.read_text())["nodes"]["nixpkgs"][
                    "locked"
                ]["rev"].startswith("a")
                return json.dumps(self.urgent if is_old else self.new_urgent)
            case ("flake", "update", "nixpkgs"):
                self.lock(*self.commit)
                return ""
            case ("build", *_, attribute):
                result = self.lists[attribute.rpartition(".")[2]]
                if result is None:
                    raise update.Failure("nix failed")
                Path("result").write_text(result)
                return "result\n"
        self.fail(f"unexpected: nix {arguments}")

    def download(self, address):
        path = address.removeprefix("https://snapshot.debian.org/")
        for archive, dates in self.snapshots.items():
            if path == f"mr/timestamp?archive={archive}&after={OLD}":
                return json.dumps({"result": {archive: dates} if dates else {}})
            if path.startswith(f"archive/{archive}/{NEW}/dists/"):
                home = self.keys[self.signer].parent
                text = self.releases[archive].encode()
                return self.gpg(home, "--clearsign", input=text).decode()
        self.fail(f"unexpected: {address}")

    @staticmethod
    def content():
        return {path: path.read_bytes() for path in update.FILES}

    def update(self, *options):
        """Runs the program and returns what it prints, or why it failed."""
        output = io.StringIO()
        arguments = ["update", str(self.keys["debian"]), *options]
        with (
            mock.patch("sys.argv", arguments),
            contextlib.redirect_stdout(output),
        ):
            try:
                update.main()
            except SystemExit as error:
                return str(error)
        return output.getvalue()

    def assert_failure(self, reason):
        self.assertRegex(self.update(), f"^Nothing was updated: .*{reason}")
        self.assertEqual(self.content(), self.before)

    def new_debian(self):
        self.snapshots = {"debian": [NEW], "debian-security": [NEW]}

    def test_nothing_new(self):
        self.assertEqual(self.update(), "Nothing has changed.\n")
        self.assertEqual(self.content(), self.before)

    def test_everything_new(self):
        self.commit = ("b" * 40, 9 * DAY)
        self.new_urgent = {"kernel": {"version": "6.18.2", "patches": []}}
        self.new_debian()
        self.lists["arm64"] = package_list(NEW, git="1.0", libssl3="3.5~2", jq="1")
        self.lists["amd64"] = package_list(NEW, git="1.0")
        self.assertEqual(
            self.update(),
            "nixpkgs: aaaaaaaaaaaa (1 January 1970) -> bbbbbbbbbbbb (10 January 1970)\n"
            "  kernel 6.18.1 -> 6.18.2\n"
            "Debian: 1 December 2026 -> 10 December 2026\n"
            "  jq 1 added\n"
            "  libssl3 3.5~1 -> 3.5~2\n"
            "  libssl3 removed\n",
        )
        pinned = json.loads(update.PINNED.read_text())
        self.assertEqual(pinned["date"], NEW)
        # What `nix hash` prints for the hash in the signed text
        digest = hashlib.sha256(b"trixie-securitymain/binary-arm64/Packages.xz")
        expected = subprocess.run(
            ["base64"], input=digest.digest(), capture_output=True, check=True
        ).stdout
        self.assertEqual(
            pinned["arm64"]["security"], f"sha256-{expected.decode().strip()}"
        )
        for key, path in update.LISTS.items():
            self.assertEqual(path.read_text(), self.lists[key])

    def test_only_the_date_of_debian_is_new(self):
        self.new_debian()
        same = package_list(NEW, git="1.0", libssl3="3.5~1")
        self.lists = dict.fromkeys(update.LISTS, same)
        self.assertEqual(self.update(), "Nothing has changed.\n")
        self.assertEqual(self.content(), self.before)

    def test_the_older_of_both_archives_counts(self):
        self.snapshots = {"debian": [NEW], "debian-security": [NEW, "20261211T080000Z"]}
        self.assertIn("-> 10 December 2026\n", self.update())
        self.assertEqual(json.loads(update.PINNED.read_text())["date"], NEW)

    def test_waits_for_both_archives(self):
        self.snapshots["debian-security"] = [NEW]
        self.assertEqual(self.update(), "Nothing has changed.\n")

    def test_due_after_a_week_or_for_something_urgent(self):
        kernel = self.urgent["kernel"]
        for days, new, expected in [
            (6, kernel, "No update is due.\n"),
            (7, kernel, "nixpkgs: "),
            (1, {**kernel, "version": "6.18.2"}, "  kernel 6.18.1 -> 6.18.2\n"),
            (1, {**kernel, "patches": ["two"]}, "  kernel 6.18.1 with other patches\n"),
        ]:
            with self.subTest(days=days, new=new):
                self.lock("a" * 40, 0)
                self.commit = ("b" * 40, days * DAY)
                self.new_urgent = {"kernel": new}
                self.assertIn(expected, self.update("--if-due"))
                changed = self.content() != self.before
                self.assertEqual(changed, expected != "No update is due.\n")

    def test_signed_by_someone_else(self):
        self.new_debian()
        self.commit = ("b" * 40, 9 * DAY)
        self.signer = "stranger"
        self.assert_failure("Debian has not signed")

    def test_changed_after_the_signature(self):
        self.new_debian()
        original = self.download
        with mock.patch.object(
            update,
            "download",
            lambda address: original(address).replace("Origin: Debian", "Origin: Me"),
        ):
            self.assert_failure("Debian has not signed")

    def test_another_release_of_debian(self):
        self.new_debian()
        self.releases["debian"] = self.release("bookworm")
        self.assert_failure("the InRelease of trixie is for 'bookworm'")

    def test_old_security_updates(self):
        self.new_debian()
        self.releases["debian-security"] = self.release(
            "trixie-security", "Valid-Until: Wed, 09 Dec 2026 08:00:00 UTC"
        )
        self.assert_failure("only valid until")

    def test_strange_date(self):
        self.snapshots["debian"] = ["20261210T080000Z/../../evil"]
        self.assert_failure("strange date")

    def test_failure_at_the_end_restores_everything(self):
        self.new_debian()
        self.commit = ("b" * 40, 9 * DAY)
        self.lists["arm64"] = None
        self.assert_failure("nix failed")

    def test_wrong_folder(self):
        update.LOCK.unlink()
        self.assertIn("main folder of hotdesk", self.update())


if __name__ == "__main__":
    unittest.main()

"""Prepared dev shells: how they are kept, refreshed and deleted."""

import os
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from harness.cases import DevShellTest, WithUpdates, manual
from harness.hotdesk import TIMEOUT, run, start, stop_started
from harness.places import ROOT
from harness.vendors import VendorServer


class DevShellCache(WithUpdates, DevShellTest):
    """With a cache of its own for each test."""

    def setUp(self):
        super().setUp()
        self.cache = Path(tempfile.mkdtemp(prefix="c", dir=ROOT))
        self.addCleanup(shutil.rmtree, self.cache)
        self.addCleanup(self.assert_nothing_left, self.cache)
        self.addCleanup(stop_started)

    def environment(self, **variables):
        return super().environment(**variables) | {"HOTDESK_CACHE_DIR": str(self.cache)}

    def start(self):
        return start(*("shell", "-c", "tool"), cwd=self.project, env=self.environment())

    def test_several_at_once(self):
        started = [self.start() for _ in range(3)]
        results = [process.communicate(timeout=2 * TIMEOUT) for process in started]
        outputs = [stdout for stdout, _ in results]
        self.assertEqual(outputs, [b"version 1\n"] * 3, results)
        count = sum(self.PREPARING in stderr.decode() for _, stderr in results)
        self.assertEqual(count, 1)
        self.assertEqual(len(self.kept()), 1)

    def test_interrupted(self):
        build = self.project / "build.sh"
        build.write_text(f"echo building >&2; sleep 1; {self.BUILD}")
        for number in signal.SIGTERM, signal.SIGKILL:
            for delay in 0, 1.5:
                process = self.start()
                while self.PREPARING.encode() not in process.stderr.readline():
                    pass
                time.sleep(delay)
                process.send_signal(number)
                process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, -number)
                self.assertEqual(self.kept(), [])
        self.assertEqual(self.use("tool"), ("version 1\n", True))

    def test_a_disk_that_is_gone_is_prepared_again(self):
        self.use("true")
        self.kept()[0].unlink()
        self.assertEqual(self.use("tool"), ("version 1\n", True))

    def test_the_log_says_why_it_is_prepared_again(self):
        self.use("true")
        (self.project / "version").write_text("2")
        env = self.environment(HOTDESK_STDERR_LOG="debug")
        result = run("shell", "-c", "tool", cwd=self.project, env=env)
        errors = result.stderr.decode()
        self.assertEqual(
            (result.returncode, result.stdout), (0, b"version 2\n"), errors
        )
        reason = "a dev shell from before is not used, because something has changed"
        self.assertIn(reason, errors)
        self.assertIn("the dev shell is ready after", errors)

    def test_packages_are_used_again(self):
        """Those of the last version of the shell, or of another shell of the project."""
        self.git("add", ".", cwd=self.project)
        flake = self.project / "flake.nix"
        # The first shell brings the source of the second one, and Nix has to notice there what decides about it.
        flake.write_text(
            self.FLAKE.replace("NAME = name;", 'NAME = name; SOURCE = "${self}";')
        )
        build = self.project / "build.sh"
        build.write_text(f"{self.BUILD}\ncat /proc/sys/kernel/random/uuid > $out/id")
        script = """
            cat "$(dirname "$(type -P tool)")/../id" "$SOURCE/version"; echo; echo "$FOUND"
            # Nix knows all of it, and cleaning up does not delete it.
            nix-collect-garbage > /dev/null 2>&1
            nix-store --verify --check-contents > /dev/null 2>&1
            nix-store --query --requisites "$(type -P tool)" > /dev/null
            tool > /dev/null
        """
        first, prepared = self.use(script)
        self.assertTrue(prepared)
        self.assertEqual(self.use(script, "--dev-shell", "ci"), (first, True))
        (self.project / "listed/two").write_text("")
        self.git("add", ".", cwd=self.project)
        for options in (), ("--dev-shell", "ci"):
            output, prepared = self.use(script, *options)
            self.assertTrue(prepared)
            self.assertEqual(output, first.replace("one", "one two"))
        # A refresh does the same, and replaces what fits.
        count = len(self.kept())
        self.assertEqual(self.use(script, "--refresh-dev-shell"), (output, True))
        self.assertEqual(len(self.kept()), count)
        # Somebody who does not trust them gets others.
        shutil.rmtree(self.cache / "dev-shells")
        output, _ = self.use(script)
        self.assertNotEqual(output.splitlines()[0], first.splitlines()[0])

    def test_the_user_decides_when_it_changes(self):
        config = self.root / "hotdesk.toml"
        config.write_text('dev-shell-refresh = "manual"\n')
        manual = {"HOTDESK_PROJECT_CONFIG": config}
        self.git("commit", "-qm", "flake", cwd=self.project)
        linked = self.worktree(self.project, "linked")
        # There is nothing yet that could do.
        self.assertEqual(self.use("tool", cwd=linked, **manual), ("version 1\n", True))
        self.assertEqual(self.use("tool", **manual), ("version 1\n", False))
        (self.project / "version").write_text("2")

        def start(expected, *options):
            result = run(
                *(*options, "shell", "-c", "tool"),
                cwd=self.project,
                env=self.environment(**manual),
            )
            errors = result.stderr.decode()
            self.assertEqual((result.returncode, result.stdout), expected, errors)
            return errors

        for _ in range(2):
            errors = start((0, b"version 1\n"))
            self.assertIn("less than a day ago in", errors)
            self.assertIn("/linked. The same command with --refresh", errors)
            self.assertNotIn(self.PREPARING, errors)
        # Another shell is no version of this one.
        errors = start((0, b"version 2\n"), "--dev-shell", "ci")
        self.assertIn(self.PREPARING, errors)
        # If an update fails, the earlier one is still there.
        (self.project / "flake.nix").write_text("broken")
        start((1, b""), "--refresh-dev-shell")
        start((0, b"version 1\n"))
        self.git("checkout", "-q", "flake.nix", cwd=self.project)
        errors = start((0, b"version 2\n"), "--refresh-dev-shell")
        self.assertIn(self.PREPARING, errors)
        self.assertEqual(self.use("tool", **manual), ("version 2\n", False))

    def serve(self, folder):
        """Serves a folder on the host. Returns the server, its address, and an image in which Nix can reach it.

        The VM that prepares a shell gets nothing from its user, so only the image can tell it to use the proxy without
        encryption. The host takes this address for itself, and no program in the VM leaves the proxy out for it.
        """
        image = self.root / "image"
        image.mkdir()
        original = Path(os.environ["HOTDESK_E2E_IMAGE"])
        for name in "root.img", "cmdline":
            shutil.copyfile(original / name, image / name)

        def change(command):
            subprocess.run(
                ["debugfs", "-w", "-R", command, image / "root.img"],
                # It could not read the path of this folder in a command.
                cwd=self.root,
                check=True,
                capture_output=True,
            )

        path, copy = "/etc/hotdesk/sshd_config", self.root / "sshd_config"
        change(f"dump {path} {copy.name}")
        text = copy.read_text()
        proxy = "SetEnv http_proxy=socks5h://127.0.0.1:1080 "
        self.assertEqual(text.count("\nSetEnv "), 1)
        copy.write_text(text.replace("\nSetEnv ", f"\n{proxy}"))
        change(f"rm {path}")
        change(f"write {copy.name} {path}")
        server = VendorServer(folder)
        self.addCleanup(server.stop)
        return server, f"http://0.0.0.0:{server.server_port}", image

    def test_a_flake_on_a_server(self):
        def publish(version):
            (self.project / "version").write_text(version)
            self.git("add", ".", cwd=self.project)
            self.git("commit", "-qm", version, cwd=self.project)
            self.git("push", "-q", site / "shells.git", "main", cwd=self.project)
            self.git("update-server-info", cwd=site / "shells.git")
            return self.git("rev-parse", "HEAD", cwd=self.project)[:12]

        def command(*arguments, status=0):
            result = run(
                *arguments, cwd=other, env=self.environment(HOTDESK_IMAGE=image)
            )
            errors = " ".join(result.stderr.decode().split())
            self.assertEqual(result.returncode, status, errors)
            return result.stdout.decode(), errors

        def use(script, *options):
            return self.use(script, *options, cwd=third, HOTDESK_IMAGE=image)

        def tool(*options, status=0):
            return command(*shell, *options, "shell", "-c", "tool", status=status)

        site = self.folder("site")
        self.git("init", "-q", "--bare", "-b", "main", "shells.git", cwd=site)
        first = publish("1")
        server, url, image = self.serve(site)
        address = f"git+{url}/shells.git"
        shell = ("--dev-shell", f"{address}#ci")
        other, third = self.folder("other"), self.folder("third")

        output, errors = tool()
        self.assertEqual(output, "version 1\n")
        self.assertIn(f"the dev shell {address}#ci comes from commit {first} (", errors)
        # Nothing changes until the user wants it. All projects share it.
        second = publish("2")
        server.asked.clear()
        self.assertEqual(tool(), ("version 1\n", ""))
        self.assertEqual(use("tool", *shell), ("version 1\n", False))
        self.assertEqual(server.asked, [])
        self.assertIn(f"from commit {first} (", command(*shell, "config")[0])
        # Also if it is prepared again, or if it is another shell
        for disk in self.kept():
            shutil.rmtree(disk.parent)
        output, errors = tool()
        self.assertEqual(output, "version 1\n")
        self.assertIn(f"still comes from commit {first} (", errors)
        script = 'echo "$NAME $(tool)"'
        output = use(script, "--dev-shell", address)
        self.assertEqual(output, ("default version 1\n", True))

        output, errors = tool("--refresh-dev-shell")
        self.assertEqual(output, "version 2\n")
        self.assertIn(f"now comes from commit {second} (", errors)
        self.assertIn(f"Before, it was commit {first} (", errors)
        self.assertEqual(tool(), ("version 2\n", ""))

        third_version = publish("3")
        self.assertIn(f" {address}\n", command("storage")[0])
        delete = ("storage", "delete", "--project", address)
        self.assertIn(address, command(*delete, "--dry-run")[0])
        self.assertEqual(tool(), ("version 2\n", ""))
        command(*delete)
        self.assertNotIn(address, command("storage")[0])
        output, errors = tool()
        self.assertEqual(output, "version 3\n")
        self.assertIn(f"comes from commit {third_version} (", errors)

        # What is not in Git has no commit.
        archive = ("archive", "--prefix=a/", "-o", site / "a.tar.gz", "HEAD")
        self.git(*archive, cwd=self.project)
        archive = ("--dev-shell", f"{url}/a.tar.gz")
        self.assertEqual(use("tool", *archive), ("version 3\n", True))
        self.assertEqual(use("tool", *archive), ("version 3\n", False))
        shown = command(*archive, "config")[0]
        self.assertIn("# The dev shell comes from the content sha256-", shown)

        # An update that fails changes nothing.
        server.stop()
        tool("--refresh-dev-shell", status=1)
        self.assertEqual(tool(), ("version 3\n", ""))

    @manual("a change of what a dev shell needs from the image")
    def test_a_new_image_can_use_it(self):
        self.assertEqual(self.use("tool"), ("version 1\n", True))
        original = Path(os.environ["HOTDESK_E2E_IMAGE"])
        image = self.root / "image"
        image.mkdir()
        for name in "root.img", "cmdline":
            shutil.copyfile(original / name, image / name)
        result = run(
            *("shell", "-c", "tool"),
            cwd=self.project,
            env=self.environment(HOTDESK_IMAGE=image),
        )
        self.assertEqual((result.returncode, result.stdout), (0, b"version 1\n"))
        self.assertNotIn(self.PREPARING, result.stderr.decode())
        # hotdesk takes the copy for another image, and has used it.
        self.assertEqual(len(list((self.cache / "templates").glob("*.img"))), 2)

    def test_an_updated_system_can_use_it(self):
        self.assertEqual(self.use("tool"), ("version 1\n", True))
        self.use_archive()
        self.add()
        for command, output in (
            (("update",), b""),
            (("shell", "-c", "tool; zip -h"), b"version 1\nzip 99\n"),
        ):
            env = self.with_updates(self.environment())
            # The agents have nothing to do with this, and cannot be updated.
            env["HOTDESK_CONFIG"] = str(self.without_agents())
            result = run(*command, cwd=self.project, env=env)
            errors = result.stderr.decode()
            self.assertEqual((result.returncode, result.stdout), (0, output), errors)
            self.assertNotIn(self.PREPARING, errors)
        # Also a shell that only stands for the current one
        (self.project / "version").write_text("2")
        env |= {"HOTDESK_PROJECT_CONFIG": str(self.root / "manual.toml")}
        (self.root / "manual.toml").write_text('dev-shell-refresh = "manual"\n')
        result = run(*command, cwd=self.project, env=env)
        errors = result.stderr.decode()
        self.assertEqual((result.returncode, result.stdout), (0, output), errors)
        self.assertIn("The same command with --refresh-dev-shell", errors)

    def without_agents(self):
        file = self.root / "without-agents.toml"
        names = "claude", "antigravity"
        lines = [f"[profiles.{name}]\nenable = false\n" for name in names]
        file.write_text("".join(lines))
        return file

    def test_running_sessions_do_not_need_the_original(self):
        self.use("true")
        process = start(
            *("shell", "-c", "echo started; read -r _; tool"),
            cwd=self.project,
            env=self.environment(),
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        shutil.rmtree(self.cache / "dev-shells")
        stdout, _ = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((process.returncode, stdout), (0, b"version 1\n"))

    def test_every_start_cleans_up(self):
        self.use("true")
        (disk,) = self.kept()
        old = time.time() - 91 * 24 * 3600
        os.utime(disk.with_name("info.json"), (old, old))
        # The one in use counts as new again.
        self.assertEqual(self.use("tool"), ("version 1\n", False))
        self.assertEqual(self.kept(), [disk])
        os.utime(disk.with_name("info.json"), (old, old))
        # As if hotdesk was killed
        work = disk.parents[1] / "work"
        work.mkdir()
        (work / "file").write_text("")
        plain = self.folder("plain")
        self.assertEqual(self.use("echo ok", cwd=plain), ("ok\n", False))
        self.assertEqual((self.kept(), work.exists()), ([], False))

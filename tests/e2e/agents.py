"""Installing agents, from a package or from their vendor."""

import io
import os
import shutil
import signal
import socket
import subprocess
import tarfile
import time

from harness.cases import AntigravityTest, ConfigurationTest
from harness.hotdesk import (
    HOTDESK,
    NO_SERVER,
    TIMEOUT,
    TOOLS,
    VENDOR,
    popen,
    processes,
    run,
    start,
    wait_until,
)
from harness.places import CACHE
from harness.system import IS_MAC
from harness.terminal import Terminal
from harness.vendors import FileServer, publish_antigravity


class AgentTest(ConfigurationTest):
    """Installs agents, and does not share them with other tests. Small programs stand in for them."""

    # The start of what hotdesk says when it installs something
    INSTALLING = None

    def setUp(self):
        self.agents = CACHE / "agents"
        # Comes last. The next start of another test finds the shared ones again then.
        self.addCleanup(shutil.rmtree, self.agents, ignore_errors=True)
        super().setUp()
        if self.agents.is_symlink():
            self.agents.unlink()
        else:
            shutil.rmtree(self.agents, ignore_errors=True)
        self.agents.mkdir()
        self.project = self.folder("project")

    def use(self, script="claude", *options):
        """Runs a script in a VM. Returns its output, and whether hotdesk has installed something."""
        command = ("shell", "-ec", script)
        result = run(*options, *command, cwd=self.project, env=self.variables())
        self.assertEqual(result.returncode, 0, result.stderr)
        stderr = result.stderr.decode()
        self.assertEqual(stderr.count("\n"), stderr.count(self.INSTALLING), stderr)
        return result.stdout.decode(), self.INSTALLING in stderr

    def use_twice_at_once(self):
        """Returns the outputs, and how often something was installed."""
        command = ("shell", "-c", "claude")
        started = [
            start(*command, cwd=self.project, env=self.variables()) for _ in range(2)
        ]
        results = [process.communicate(timeout=2 * TIMEOUT) for process in started]
        count = sum(self.INSTALLING in stderr.decode() for _, stderr in results)
        return [stdout.decode() for stdout, _ in results], count


class AgentPackage(AgentTest):
    """An agent from the Nix store of the host."""

    PACKAGE = os.environ["HOTDESK_E2E_PACKAGE"]
    INSTALLING = "preparing /nix/store/"

    def setUp(self):
        super().setUp()
        self.choose(self.PACKAGE)

    def choose(self, package):
        self.global_file.write_text(f'[profiles.claude]\npackage = "{package}"\n')

    def test_it_is_prepared_once(self):
        expected = "from a package\nHello, world!\n"
        self.assertEqual(self.use(), (expected, True))
        self.assertEqual(self.use(), (expected, False))
        # Without the shell
        result = run("claude", "-g", "hi", cwd=self.project, env=self.variables())
        self.assertEqual(result.stdout.decode(), "from a package\nhi\n", result.stderr)

    def test_profiles_inherit_it(self):
        self.folder("home/other")
        with self.global_file.open("a") as file:
            file.write('[profiles.other]\ninherits = "claude"\nstate = "~/other"\n')
        output, _ = self.use("claude", "--profile", "other")
        self.assertIn("from a package", output)

    def test_the_vm_only_sees_what_it_needs(self):
        others = [os.environ["HOTDESK"], str(TOOLS)]
        script = f"""
            for path in {" ".join(others)}; do [ ! -e "$path" ]; done
            nix path-info -r {self.PACKAGE}
        """
        output, _ = self.use(script)
        self.assertIn(self.PACKAGE, output.splitlines())
        self.assertIn("hotdesk-e2e-dependency", output)

    def test_nix_keeps_it(self):
        script = "nix-collect-garbage > /dev/null 2>&1; nix-store --verify > /dev/null 2>&1; claude"
        self.assertIn("from a package", self.use(script)[0])

    def test_a_session_cannot_change_it(self):
        script = f"""
            for path in {self.PACKAGE}/bin/claude /opt/hotdesk/agent/store/*/bin/claude; do
                if sudo sh -c 'echo changed > "$1"' sh "$path" 2> /dev/null; then exit 1; fi
            done
            # Root can write to its own copy of the disk, but nobody else gets that.
            disk=$(findmnt -no SOURCE /opt/hotdesk/agent)
            sudo dd if=/dev/zero of="$disk" bs=1M count=8 conv=fsync 2> /dev/null || :
            sudo ln -sf /bin/false /usr/local/bin/claude
        """
        self.use(script)
        output, prepared = self.use()
        self.assertIn("from a package", output)
        self.assertFalse(prepared)

    def test_two_at_once(self):
        outputs, count = self.use_twice_at_once()
        self.assertEqual(outputs, ["from a package\nHello, world!\n"] * 2)
        self.assertEqual(count, 1)

    def test_running_sessions_do_not_need_the_original(self):
        script = "echo started; read -r _; claude"
        process = start(
            *("shell", "-c", script), cwd=self.project, env=self.variables()
        )
        process.expect("started")
        shutil.rmtree(self.agents)
        stdout, _ = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertIn(b"from a package", stdout)

    def test_what_cannot_be_used(self):
        missing = "/nix/store/00000000000000000000000000000000-missing"
        cases = [
            ("/usr", "is not a package in the Nix store"),
            (f"{self.PACKAGE}/bin", "is not a package in the Nix store"),
            (missing, "does not exist"),
            # There is no agent in it.
            (str(TOOLS), "claude"),
        ]
        if IS_MAC:
            of_host = os.environ["HOTDESK_E2E_PACKAGE_OF_HOST"]
            cases.append((of_host, "Linux"))
        for package, message in cases:
            with self.subTest(package):
                self.choose(package)
                self.assert_refused(message, cwd=self.project, env=self.variables())
                result = run("doctor", cwd=self.project, env=self.variables())
                self.assertEqual(result.returncode, 1)
                (line,) = [
                    line
                    for line in result.stdout.decode().splitlines()
                    if line.startswith("problem") and "agent" in line
                ]
                self.assertIn(package, result.stdout.decode(), line)


class AgentDownload(AgentTest):
    """An agent from its vendor, for which a server on this computer stands in."""

    INSTALLING = "downloading Claude Code"

    def setUp(self):
        super().setUp()
        self.site = self.folder("site")
        for version in (VENDOR / "site").iterdir():
            if version.is_dir():
                (self.site / version.name).symlink_to(version)
        self.publish("1.0.0")
        self.server = FileServer(self.site)
        self.addCleanup(self.server.stop)
        self.url = self.server.url

    def variables(self, **variables):
        return super().variables(HOTDESK_CLAUDE_SERVER=self.url, **variables)

    def publish(self, version, channel="latest"):
        (self.site / channel).write_text(f"{version}\n")

    def choose(self, version):
        self.global_file.write_text(f'[profiles.claude]\nversion = "{version}"\n')

    def go_offline(self):
        self.url = NO_SERVER

    def known(self, channel="latest"):
        """What hotdesk remembers about a channel: the time of the next check, the version, and an error"""
        return (self.agents / f"claude-{channel}").read_text().split("\n")

    def a_day_later(self):
        _, *rest = self.known()
        (self.agents / "claude-latest").write_text("\n".join(["1", *rest]))

    def is_updating(self):
        return any("hotdesk-update-agent" in line for line in processes())

    def wait_for_update(self):
        wait_until(lambda: not self.is_updating(), "the update does not end")

    def stored(self):
        """The disks of all versions, and files that should not be there"""
        disks = list(self.agents.glob("*/*/root.img"))
        left = [*self.agents.glob("*/work"), *self.agents.glob("*/new")]
        left += self.agents.glob(".*")
        return len(disks), left

    def test_the_newest_version_is_downloaded_once(self):
        self.assertEqual(self.use("claude a 'b  c'"), ("small 1.0.0 a b  c\n", True))
        self.assertIn("/latest", self.server.asked)
        self.server.asked.clear()
        self.publish("1.0.1")
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        result = run("claude", "x", cwd=self.project, env=self.variables())
        self.assertEqual(result.stdout, b"small 1.0.0 x\n", result.stderr)
        self.assertEqual(self.server.asked, [])
        self.assertEqual(self.stored(), (1, []))

    def test_updates_are_for_the_next_session(self):
        self.use()
        self.publish("1.0.1")
        self.a_day_later()
        # The update takes longer than the session, which has to end without it.
        self.server.go_on.clear()
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        self.assertTrue(self.is_updating())
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        self.server.go_on.set()
        self.wait_for_update()
        self.assertEqual(self.use(), ("small 1.0.1\n", False))
        self.assertEqual(self.stored(), (2, []))

    def test_an_update_at_once(self):
        def update(status=0):
            result = run("update", cwd=self.project, env=self.variables())
            self.assertEqual(result.returncode, status, result.stderr)
            return " ".join(result.stderr.decode().split())

        # What nobody has used is not downloaded.
        self.assertNotIn("Claude", update())
        self.use()
        self.assertIn("Claude Code 1.0.0 is the newest version", update())
        self.publish("1.0.1")
        text = update()
        self.assertIn("new sessions use Claude Code 1.0.1 instead of 1.0.0", text)
        self.assertIn("HOTDESK_IMAGE is set", text)
        self.assertEqual(self.use(), ("small 1.0.1\n", False))
        self.publish("9.9.9")
        self.assertIn("cannot update Claude Code", update(status=1))
        self.choose("1.0.0")
        self.assertIn("you have chosen the version 1.0.0", update())
        self.assertEqual(self.use(), ("small 1.0.0\n", False))

    def test_a_shell_has_the_agent_of_the_default_profile(self):
        look = "command -v claude || echo none"
        off = "[profiles.claude]\nenable = false\n"
        self.global_file.write_text(f"default-profile = false\n{off}")
        self.assertEqual(self.use(look), ("none\n", False))
        for command in ("doctor", "update"):
            result = run(command, cwd=self.project, env=self.variables())
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(b"Claude Code", result.stdout + result.stderr)
        self.assertFalse(self.is_updating())
        self.assertEqual((self.server.asked, self.stored()), ([], (0, [])))

        # Not the version of the built-in profile, which is switched off
        work = '[profiles.work]\ninherits = "claude"\nversion = "stable"\n'
        self.global_file.write_text(f'default-profile = "work"\n{off}{work}')
        self.publish("1.0.0", "stable")
        self.assertEqual(self.use(), ("small 1.0.0\n", True))
        self.publish("1.0.1", "stable")
        result = run("update", cwd=self.project, env=self.variables())
        self.assertIn(b"new sessions use Claude Code 1.0.1", result.stderr)
        self.assertEqual(self.use(), ("small 1.0.1\n", False))
        # Without any word, its agent starts.
        result = run(cwd=self.project, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"small 1.0.1\n"))

    def test_an_update_that_fails_changes_nothing(self):
        self.use()
        for version in ("1.0.2", "1.0.3", "9.9.9", "../1.0.1"):
            with self.subTest(version):
                self.publish(version)
                self.a_day_later()
                self.assertEqual(self.use(), ("small 1.0.0\n", False))
                self.wait_for_update()
                _, known, error, _ = self.known()
                self.assertEqual(known, "1.0.0")
                self.assertNotEqual(error, "")
                self.server.asked.clear()
                self.assertEqual(self.use(), ("small 1.0.0\n", False))
                self.assertEqual(self.server.asked, [])
                self.assertEqual(self.stored(), (1, []))
        result = run("doctor", cwd=self.project, env=self.variables())
        text = " ".join(result.stdout.decode().split())
        self.assertIn("sessions start with version 1.0.0: ", text)

    def test_without_internet(self):
        self.go_offline()
        result = run("claude", cwd=self.project, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn(
            "cannot install the agent: cannot download", result.stderr.decode()
        )
        result = run(
            *("shell", "-c", "echo works"), cwd=self.project, env=self.variables()
        )
        self.assertEqual((result.returncode, result.stdout), (0, b"works\n"))
        self.assertIn("starting without Claude Code", result.stderr.decode())
        self.assertEqual(self.stored(), (0, []))

        self.url = self.server.url
        self.use()
        self.go_offline()
        self.a_day_later()
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        self.wait_for_update()

    def test_a_server_that_does_not_answer(self):
        self.use()
        self.a_day_later()
        silent = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(silent.close)
        self.url = f"http://127.0.0.1:{silent.getsockname()[1]}"
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        self.assertTrue(self.is_updating())
        silent.close()
        self.wait_for_update()

    def test_a_channel_and_an_exact_version(self):
        self.publish("1.0.1", "stable")
        self.choose("stable")
        self.assertEqual(self.use(), ("small 1.0.1\n", True))
        self.server.asked.clear()
        self.choose("1.0.0")
        self.assertEqual(self.use(), ("small 1.0.0\n", True))
        self.go_offline()
        self.assertEqual(self.use(), ("small 1.0.0\n", False))
        self.assertNotIn("/latest", self.server.asked)
        self.assertNotIn("/stable", self.server.asked)
        self.choose("stable")
        self.assertEqual(self.use(), ("small 1.0.1\n", False))

    def test_what_is_not_from_the_vendor_is_refused(self):
        for version, message in (
            ("1.0.2", "does not have a valid signature"),
            ("1.0.3", "is damaged"),
            ("1.0.9", "does not exist"),
        ):
            with self.subTest(version):
                self.choose(version)
                result = run("claude", cwd=self.project, env=self.variables())
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(message, result.stderr.decode())
                self.assertEqual(self.stored(), (0, []))
                result = run("doctor", cwd=self.project, env=self.variables())
                text = " ".join(result.stdout.decode().split())
                self.assertIn(f"({version}) is not installed, and the last", text)
                self.assertIn(message, text)
                self.assertNotIn("no warnings", text)

    def test_doctor_without_an_installed_version(self):
        for version in ("latest", "1.0.0"):
            self.choose(version)
            result = run("doctor", cwd=self.project, env=self.variables())
            self.assertEqual(result.returncode, 0)
            text = " ".join(result.stdout.decode().split())
            self.assertEqual(text.count(f"({version}) is not installed yet"), 1)
        self.assertEqual(self.server.asked, [])

    def test_nobody_waits_for_what_the_update_has_open(self):
        self.use()
        self.a_day_later()
        self.server.go_on.clear()
        self.publish("1.0.1")
        # Whoever reads the output waits until nobody has it open any more.
        script = 'exec 3>&1; "$@"'
        command = ["sh", "-c", script, "sh", *HOTDESK, "shell", "-c", "claude"]
        process = popen(command, self.variables(), self.project)
        stdout, stderr = process.communicate(timeout=TIMEOUT / 2)
        self.assertEqual((stdout, stderr), (b"small 1.0.0\n", b""))
        self.assertTrue(self.is_updating())
        self.server.go_on.set()
        self.wait_for_update()

    def downloads(self):
        lines = subprocess.check_output(["ps", "-axww", "-o", "pid=,command="])
        address = f"{self.server.url}/1.0."
        return [line for line in lines.decode().splitlines() if address in line]

    def assert_download_ends(self):
        # The server would go on for much longer.
        end = time.monotonic() + 3
        while self.downloads() and time.monotonic() < end:
            time.sleep(0.05)
        left = self.downloads()
        self.server.go_on.set()
        self.assertEqual(left, [])

    def test_a_download_ends_with_hotdesk(self):
        self.server.is_slow = True
        self.server.go_on.clear()
        process = start("claude", cwd=self.project, env=self.variables())
        wait_until(self.downloads, "no download")
        process.kill()
        process.communicate()
        self.assert_download_ends()

    def test_a_download_ends_with_the_update(self):
        self.use()
        self.publish("1.0.1")
        self.a_day_later()
        self.server.is_slow = True
        self.server.go_on.clear()
        self.use()
        wait_until(self.downloads, "no download")
        (update,) = [line for line in processes() if "hotdesk-update-agent" in line]
        os.kill(int(update.split()[0]), signal.SIGKILL)
        self.assert_download_ends()

    def test_mistakes_in_other_profiles(self):
        for mistake in ('version = "newest"', 'package = "/usr"'):
            for state in ("true", "false"):
                with self.subTest(mistake, enable=state):
                    self.global_file.write_text(
                        f'[profiles.other]\ninherits = "claude"\nenable = {state}\n{mistake}\n'
                    )
                    self.assert_refused(
                        "profile 'other'", cwd=self.project, env=self.variables()
                    )

    def test_the_key_of_the_vendor_is_the_default(self):
        env = self.variables(HOTDESK_CLAUDE_KEY="")
        result = run("claude", cwd=self.project, env=env)
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn("does not have a valid signature", result.stderr.decode())

    def test_an_interrupted_download(self):
        for number in signal.SIGINT, signal.SIGTERM, signal.SIGKILL:
            with self.subTest(number):
                self.server.go_on.clear()
                process = start("claude", cwd=self.project, env=self.variables())
                while self.INSTALLING.encode() not in process.stderr.readline():
                    self.assertIsNone(process.poll())
                process.send_signal(number)
                process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, -number)
                self.server.go_on.set()
                self.assertEqual(self.stored()[0], 0)
        self.assertEqual(self.use(), ("small 1.0.0\n", True))
        self.assertEqual(self.stored(), (1, []))

    def test_two_at_once(self):
        outputs, count = self.use_twice_at_once()
        self.assertEqual((outputs, count), (["small 1.0.0\n"] * 2, 1))

    def test_the_progress_shows_in_a_terminal(self):
        self.server.go_on.clear()
        variables = self.variables()
        with Terminal("claude", cwd=self.project, **variables) as terminal:
            terminal.expect("downloading Claude Code 1.0.0 (1MB), once per version")
            terminal.expect("%")
            self.server.go_on.set()
            terminal.expect_end(0)
            self.assertIn("small 1.0.0", terminal.text())
            self.assertNotIn("%", terminal.text())

    def test_versions_that_cannot_be(self):
        for version in ("newest", "../1.0.0", "1.0", ""):
            with self.subTest(version):
                self.choose(version)
                message = "is not a version of Claude Code"
                self.assert_refused(message, cwd=self.project, env=self.variables())
        self.file.write_text('version = "1.0.0"\n')
        self.global_file.write_text("")
        self.assert_refused("version", cwd=self.project, env=self.variables())
        self.assertEqual(self.server.asked, [])


class AntigravityDownload(AgentTest):
    """What differs from Claude: there is only the newest version, and nobody has signed it."""

    INSTALLING = "downloading Antigravity"
    OPTIONS = ("--profile", "antigravity")

    def setUp(self):
        super().setUp()
        self.site = self.folder("site")
        self.server = FileServer(self.site)
        self.addCleanup(self.server.stop)
        self.publish("1.0.0")
        # Without Antigravity's own sandbox, hotdesk leaves the arguments as they are.
        settings = self.home / ".gemini" / AntigravityTest.SETTINGS
        settings.parent.mkdir(parents=True)
        settings.write_text('{"agentMode": "plan"}')

    def variables(self, **variables):
        return super().variables(
            HOTDESK_ANTIGRAVITY_SERVER=self.server.url, **variables
        )

    def publish(self, version, names=("antigravity",), **changes):
        """A small program stands in for the real one."""
        program = (
            f'#!/bin/sh\necho "small {version}" "$AGY_CLI_DISABLE_AUTO_UPDATE" "$@"\n'
        )
        archive = f"{version}.tar.gz"
        with tarfile.open(self.site / archive, "w:gz") as file:
            for name in names:
                entry = tarfile.TarInfo(name)
                entry.size = len(program)
                file.addfile(entry, io.BytesIO(program.encode()))
        publish_antigravity(self.site, self.server.url, version, archive, **changes)

    def choose(self, setting):
        self.global_file.write_text(f"[profiles.antigravity]\n{setting}\n")

    def use_agy(self):
        return self.use("agy a 'b  c'", *self.OPTIONS)

    def update(self):
        """Lets a day pass, and runs a session with the old version that looks for a new one."""
        known = self.agents / "antigravity-latest"
        known.write_text("\n".join(["1", *known.read_text().split("\n")[1:]]))
        self.assertEqual(self.use_agy(), ("small 1.0.0 true a b  c\n", False))
        wait_until(
            lambda: not any("hotdesk-update-agent" in line for line in processes()),
            "the update does not end",
        )
        return known.read_text().split("\n")

    def test_updates_are_for_the_next_session(self):
        self.assertEqual(self.use_agy(), ("small 1.0.0 true a b  c\n", True))
        self.server.asked.clear()
        self.publish("1.0.1")
        env = self.variables()
        result = run("antigravity", "x", cwd=self.project, env=env)
        self.assertEqual(result.stdout, b"small 1.0.0 true x\n", result.stderr)
        self.assertEqual(self.server.asked, [])
        # The new version is not what it should be.
        self.publish("1.0.1", sha512="0" * 128)
        self.assertEqual(self.update()[1], "1.0.0")
        result = run("doctor", cwd=self.project, env=env)
        text = " ".join(result.stdout.decode().split())
        self.assertIn("the last update of Antigravity has failed", text)
        self.publish("1.0.1")
        self.assertEqual(self.update()[1], "1.0.1")
        self.assertEqual(self.use_agy(), ("small 1.0.1 true a b  c\n", False))

    def test_what_is_not_right_is_refused(self):
        other = FileServer(self.site)
        self.addCleanup(other.stop)
        for publish, message in (
            ({"sha512": "0" * 128}, "is damaged"),
            ({"url": f"{other.url}/1.0.0.tar.gz"}, "only accepts addresses"),
            ({"names": ["antigravity", "other"]}, "more than the program"),
            ({"names": ["../antigravity"]}, "something other than the program"),
        ):
            with self.subTest(message):
                self.publish("1.0.0", **publish)
                result = run("antigravity", cwd=self.project, env=self.variables())
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(message, result.stderr.decode())
                self.assertEqual(list(self.agents.glob("*/*/root.img")), [])
        self.assertEqual(other.asked, [])

    def test_versions_that_cannot_be(self):
        for version in "stable", "1.0.0":
            with self.subTest(version):
                self.choose(f'version = "{version}"')
                self.assert_refused(
                    'only "latest"', cwd=self.project, env=self.variables()
                )
        self.assertEqual(self.server.asked, [])

    def test_a_package(self):
        self.choose(f'package = "{AgentPackage.PACKAGE}"')
        command = ("shell", "-c", 'agy; echo "$AGY_CLI_DISABLE_AUTO_UPDATE"')
        env = self.variables()
        result = run(*self.OPTIONS, *command, cwd=self.project, env=env)
        expected = b"from a package\nHello, world!\ntrue\n"
        self.assertEqual(result.stdout, expected, result.stderr)
        result = run("antigravity", "-g", "hi", cwd=self.project, env=env)
        self.assertEqual(result.stdout, b"from a package\nhi\n", result.stderr)
        self.assertEqual(self.server.asked, [])

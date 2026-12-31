"""What hotdesk logs, and how it shows that."""

import os
import re
import resource
import shutil
import signal
import subprocess
import time
from pathlib import Path

from harness.cases import SessionTest
from harness.hotdesk import TIMEOUT, run, start, wait_until
from harness.system import HYPERVISOR
from harness.terminal import Terminal


class Log(SessionTest):
    """What hotdesk logs about sessions, and how it shows that together with the log of the VM."""

    TIME = r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"

    def setUp(self):
        super().setUp()
        self.state = self.folder("state")
        self.logs = self.state / "log"
        self.more = {}

    def variables(self):
        return {
            **super().variables(),
            "HOTDESK_STATE_DIR": str(self.state),
            **self.more,
        }

    def log(self, *arguments):
        """The lines that the command shows. It has nothing else to say."""
        result = run("log", *arguments, cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        return result.stdout.decode().splitlines()

    def refused(self, *arguments):
        result = run("log", *arguments, cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        return result.stderr.decode()

    def in_vm(self, script):
        """Another program in the session. The script is an argument, so the log must not have it."""
        command = ("exec", "sh", "-ec", f": secret-argument; {script}")
        result = run(*command, cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stderr), (0, b""), result.stdout)

    def test_both_sides_of_a_session(self):
        self.assertIn("'hotdesk log list --all'", self.refused())
        session = self.begin()
        self.in_vm(r"""
            logger -t mine from the VM
            printf '\033]52;c;aGk=\007evil\n' | logger -t hostile
            sudo true hidden-argument
        """)
        [file] = self.logs.iterdir()
        self.assertRegex(file.name, r"^\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-main\.log$")
        modes = [path.stat().st_mode & 0o777 for path in (self.logs, file)]
        self.assertEqual(modes, [0o700, 0o600])

        lines = self.log()
        for line in lines:
            self.assertRegex(
                line, f"^(host   |journal) {self.TIME} (ERROR|WARN |INFO |DEBUG) "
            )
        self.assertEqual(lines, sorted(lines, key=lambda line: line.split()[1]))
        text = "\n".join(lines)
        self.assertIn(f"the project is {self.main}", text)
        self.assertIn("the VM is ready after", text)
        self.assertRegex(text, r"(?m)^journal .* INFO  mine(\[\d+\])?: from the VM$")
        self.assertIn(r"\u{1b}]52;c;aGk=\u{7}evil", text)
        self.assertNotIn("\x1b", text)

        host, journal = self.log("--host"), self.log("--vm", "main", "--journal")
        self.assertEqual(host, file.read_text().splitlines())
        self.assertFalse([line for line in host if "from the VM" in line])
        self.assertFalse([line for line in journal if "the project is" in line])
        self.assertTrue([line for line in journal if "from the VM" in line])
        self.assertEqual(self.log("--host", "-n", "2"), host[-2:])
        self.assertEqual(self.log("--lines", "0"), [])
        self.assertEqual(len(self.log("--journal", "-n3")), 3)
        # The session and the other program
        self.assertEqual(len({line.split()[2] for line in host[1:]}), 2)
        # Arguments can be passwords. The journal has some, so it does not stay on the host.
        self.assertTrue([line for line in journal if "hidden-argument" in line])
        for path in self.state.rglob("*"):
            if path.is_file():
                for secret in b"secret-argument", b"hidden-argument", b"read -r _":
                    self.assertNotIn(secret, path.read_bytes())

        title, row = self.log("list")
        self.assertEqual(title.split(), ["NAME", "STATE", "PROJECT", "STARTED", "LOG"])
        name, state, project, _, path = re.split("  +", row)
        self.assertEqual((name, state), ("main", "running"))
        self.assertEqual((project, path), (str(self.main), str(file)))

        self.end(session)
        ended = self.log()
        self.assertEqual(ended, file.read_text().splitlines())
        self.assertIn("the session has ended with status 0", ended[-1])
        self.assertEqual(self.log("--vm", "main", "-f"), ended)
        self.assertIn("the session has ended", self.refused("--journal"))
        self.assertIn("named 'other'", self.refused("--vm", "other"))
        [_, row] = self.log("list", "--all")
        self.assertEqual(re.split("  +", row)[1], "ended")

    def test_programs_of_hotdesk_in_the_vm(self):
        session = self.begin()
        # The second one is not usable, but the program is more important.
        script = """
            mkdir /tmp/bin; ln -s /bin/echo /tmp/bin/vi; PATH=/tmp/bin:$PATH
            # Only set in a terminal
            EDITOR=/usr/lib/hotdesk/hotdesk-editor
            $EDITOR -R 2>&1; HOTDESK_STDERR_LOG=debgu $EDITOR -R 2>&1
            wl-paste 2>&1 || HOTDESK_STDERR_LOG=debug wl-paste 2>&1 || true
            # On GitHub, the shell was once not allowed to start wl-paste. If that comes back, this tells more.
            { id; echo "$PATH"; ls -ld /usr/local/bin /usr/lib/hotdesk; ls -l /usr/local/bin/wl-paste /usr/lib/hotdesk; } >&2
        """
        command = ("exec", "sh", "-c", script)
        result = run(*command, cwd=self.main, env=self.variables())
        lines = result.stdout.decode().splitlines()
        details = result.stderr.decode()
        self.assertEqual(lines[:1], ["-R"])
        self.assertRegex(lines[1], "^hotdesk: .*HOTDESK_STDERR_LOG.*debgu")
        self.assertEqual(lines[2:4], ["-R", "Nothing is copied"], details)
        self.assertEqual(
            lines[4:],
            [
                "hotdesk: info: wl-paste: there is no image to paste",
                "Nothing is copied",
            ],
        )
        journal = "\n".join(self.log("--journal"))
        reason = "not in the editor of the host: the argument is an option and no file"
        self.assertRegex(journal, rf"INFO  hotdesk-editor\[\d+\]: {reason}")
        self.assertRegex(
            journal, r"INFO  wl-paste(\[\d+\])?: there is no image to paste"
        )
        self.end(session)

    def test_new_messages(self):
        session = self.begin()
        follow = start("log", "-f", "-n", "1", cwd=self.main, env=self.variables())
        # What comes after this one is not lost.
        follow.stdout.readline()
        self.in_vm("logger -t mine first; logger -t mine second")
        # What the VM logs right before its end may not arrive any more.
        output = b""
        os.set_blocking(follow.stdout.fileno(), False)

        def has_both():
            nonlocal output
            output += follow.stdout.read() or b""
            return b": second\n" in output

        wait_until(has_both, "the last message does not arrive")
        os.set_blocking(follow.stdout.fileno(), True)
        self.end(session)
        # It ends together with the session, and does not disturb that.
        rest, errors = follow.communicate(timeout=TIMEOUT)
        output += rest
        self.assertEqual((follow.returncode, errors), (0, b""))
        self.assertRegex(output.decode(), "(?s)mine.*: first\n.*mine.*: second\n")
        self.assertIn(b"the session has ended with status 0", output)
        self.assertEqual(
            session.stderr.read() if not session.stderr.closed else b"", b""
        )

    HANGS = "the journal of the VM may not be complete"

    def with_warning(self, *arguments):
        """The lines, and what else the command has to say"""
        result = run("log", *arguments, cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def test_a_vm_that_does_not_answer(self):
        session = self.begin()
        self.in_vm("""
            printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/journalctl > /dev/null
            sudo chmod +x /usr/local/bin/journalctl
        """)
        output, errors = self.with_warning()
        self.assertIn("the VM is ready after", output)
        self.assertIn(self.HANGS, errors)
        self.assertIn(self.HANGS, self.refused("--journal"))
        # Whoever quits the pager does not wait for the VM either.
        variables = {
            "HOTDESK_STATE_DIR": self.state,
            "HOTDESK_CACHE_DIR": self.cache,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "HOME": self.home,
            "PAGER": "true",
        }
        begin = time.monotonic()
        with Terminal("log", cwd=self.main, columns=200, **variables) as terminal:
            terminal.expect_end(0)
        self.assertLess(time.monotonic() - begin, 10)
        self.end(session)

    def test_a_vm_that_is_still_booting(self):
        slow = 'case " $* " in *"/runs/"*) sleep 10 ;; esac'
        env = {
            **self.variables(),
            "HOTDESK_TOOLS": str(self.tools_after({HYPERVISOR: slow})),
        }
        command = ("shell", "-c", "echo ready; read -r _")
        session = start(*command, cwd=self.main, env=env)
        wait_until(lambda: self.names() == ["main"], "no session")
        output, errors = self.with_warning()
        self.assertIn("starting a VM", output)
        self.assertIn("it is not ready yet", errors)
        self.assertEqual(session.stdout.readline(), b"ready\n")
        self.end(session)

    def names(self):
        return list(self.list_for_scripts())

    def test_a_journal_that_ends_early(self):
        session = self.begin()
        follow = start("log", "-f", "-n", "1", cwd=self.main, env=self.variables())
        follow.stdout.readline()
        self.in_vm("until sudo pkill journalctl; do sleep 0.1; done")
        self.assertIn(b"has ended early", follow.stderr.readline())
        self.end(session)
        output, errors = follow.communicate(timeout=TIMEOUT)
        self.assertEqual((follow.returncode, errors), (0, b""))
        self.assertIn(b"the session has ended with status 0", output)

    def test_many_files(self):
        self.logs.mkdir(mode=0o700)
        for number in range(300):
            file = self.logs / f"2026-01-01T09-00-00-a{number}.log"
            file.write_text(f"2026-01-01T09:00:00.000Z INFO  7 number {number}\n")

        def limit():
            _, most = resource.getrlimit(resource.RLIMIT_NOFILE)
            resource.setrlimit(resource.RLIMIT_NOFILE, (256, most))

        command = ("log", "--all")
        env = self.variables()
        process = start(*command, cwd=self.main, env=env, preexec_fn=limit)
        output, errors = process.communicate(timeout=TIMEOUT)
        self.assertEqual((process.returncode, errors), (0, b""))
        self.assertEqual(len(output.splitlines()), 300)

    def test_updates_that_fail_before_they_start(self):
        """Nobody sees what these programs print."""
        tools = Path(os.environ["HOTDESK_E2E_TOOLS"])
        nowhere = "/dev/null/folder"
        for name, arguments in (
            ("hotdesk-update-system", [nowhere, "kernel", "image", ""]),
            (
                "hotdesk-update-agent",
                ["antigravity", "latest", nowhere, "mke2fs", *"abc"],
            ),
        ):
            with self.subTest(name):
                env = self.variables() | {"HOTDESK_LOG_FOLDER": str(self.logs)}
                command = [tools / name, *arguments]
                result = subprocess.run(
                    command, check=False, env=env, capture_output=True
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                [line] = self.log("--background")
                self.assertIn(" WARN  ", line)
                self.assertIn("cannot update", line)
                shutil.rmtree(self.logs)

    def test_everything_at_once(self):
        self.logs.mkdir(mode=0o700)
        (self.logs / "background-2026-01-01.log").write_text(
            "2026-01-01T10:00:00.000Z INFO  7 an update\n"
        )
        old = self.logs / "2026-01-01T09-00-00-old.log"
        old.write_text(
            "2026-01-01T09:00:00.000Z INFO  7 hotdesk: the project is /old\n"
        )
        self.assertEqual(
            self.log("--all"),
            [
                f"old {old.read_text().strip()}",
                "background 2026-01-01T10:00:00.000Z INFO  7 an update",
            ],
        )
        self.assertEqual(
            self.log("--background"), ["2026-01-01T10:00:00.000Z INFO  7 an update"]
        )
        self.assertEqual(self.log("--vm", "old"), [old.read_text().strip()])
        follow = start("log", "-f", "--all", "-n0", cwd=self.main, env=self.variables())
        # The files of new sessions appear too. The start of a session deletes old ones.
        week = 8 * 24 * 60 * 60
        os.utime(old, (time.time() - week,) * 2)
        self.end(self.begin())
        self.assertTrue(follow.stdout.readline().startswith(b"main "))
        follow.send_signal(signal.SIGINT)
        follow.communicate(timeout=TIMEOUT)
        self.assertEqual(follow.returncode, -signal.SIGINT)
        self.assertFalse(old.exists())

    def test_the_pager(self):
        self.logs.mkdir(mode=0o700)
        file = self.logs / "background-2026-01-01.log"
        file.write_text("2026-01-01T10:00:00.000Z INFO  7 an update\n")
        for pager, expected, status in (
            ("sed s/an/the/", "the update", 0),
            ("", "an update", 0),
            ("missing-pager", "the pager 'missing-pager' was not found", 1),
            # It does not want to read anything.
            ("true", "[exit 0", 0),
        ):
            with self.subTest(pager):
                variables = {
                    "HOTDESK_STATE_DIR": self.state,
                    "HOME": self.home,
                    "PAGER": pager,
                }
                command = ("log", "--background")
                with Terminal(
                    *command, cwd=self.main, columns=200, **variables
                ) as terminal:
                    terminal.expect(expected)
                    terminal.expect_end(status)

    def test_how_much_is_logged(self):
        self.more = {"HOTDESK_LOG": "debgu"}
        result = run("shell", "-c", "echo started", cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn(b"HOTDESK_LOG", result.stderr)
        self.assertIn(b"debgu", result.stderr)

        self.more = {"HOTDESK_LOG": "off", "HOTDESK_STDERR_LOG": "info"}
        session = self.begin()
        self.assertIn("has no log", self.refused("--host"))
        self.end(session)
        self.assertFalse(self.logs.exists() and any(self.logs.iterdir()))

        self.more = {"HOTDESK_LOG": "debug", "HOTDESK_STDERR_LOG": "info"}
        result = run("shell", "-c", "echo started", cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"started\n"))
        self.assertIn(b"the VM is ready after", result.stderr)
        self.assertNotIn(b"DEBUG", result.stderr)
        self.assertTrue([line for line in self.log() if " DEBUG " in line])

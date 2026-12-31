"""Other programs in the VM of a session that already runs."""

import hashlib
import os
import pty
import re
import resource
import select
import shlex
import shutil
import signal
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from harness.cases import SessionTest
from harness.hotdesk import (
    HOTDESK,
    SAVING,
    TIMEOUT,
    environment,
    run,
    runs,
    start,
    wait_until,
)
from harness.system import HYPERVISOR, IS_MAC
from harness.terminal import Terminal

from e2e.forced_exit import ForcedExit


class Exec(SessionTest):
    """Other programs in the VM of a session that already runs."""

    ENDED = "hotdesk: the session 'main' has ended, and everything in its VM with it"

    def exec(self, *arguments, cwd=None, stdin=b"", status=0):
        """Runs the command, and returns its output. It has nothing else to say."""
        result = run(
            "exec", *arguments, cwd=cwd or self.main, env=self.variables(), stdin=stdin
        )
        self.assertEqual((result.returncode, result.stderr), (status, b""))
        return result.stdout

    def refused(self, *arguments, cwd=None):
        """What the command says that does not succeed."""
        result = run("exec", *arguments, cwd=cwd or self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        return result.stderr.decode()

    def start_exec(self, script, **options):
        """Returns a program in the VM that has started."""
        process = start(
            *("exec", "sh", "-c", f"echo started; {script}"),
            cwd=self.main,
            env=self.variables(),
            **options,
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        return process

    def terminal(self, *arguments, **options):
        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "HOTDESK_CACHE_DIR": self.cache,
        }
        terminal = Terminal("exec", *arguments, cwd=self.main, **variables, **options)
        return self.enterContext(terminal)

    def test_it_is_the_same_vm(self):
        process = start(
            *("shell", "-c", "echo ready; read -r _; cat /tmp/trace"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(process.stdout.readline(), b"ready\n")
        self.exec("sh", "-c", "echo from exec > /tmp/trace")
        self.assertEqual(self.exec("cat", "/tmp/trace"), b"from exec\n")
        # It does not count as a session.
        self.assertEqual(self.list(), [["main", str(self.main), "shell"]])
        output, errors = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((output, errors), (b"from exec\n", b""))
        self.assertEqual(process.returncode, 0)

    def test_pipes_and_exit_status(self):
        session = self.begin()
        arguments = ["", " a  b ", "it's", '"$HOME" `id`', "two\nlines", "*", "ä", "--"]
        # Options only count before the command.
        arguments += ["--vm", "other", "--help"]
        output = self.exec("printf", "%s\\0", *arguments)
        self.assertEqual(output.decode().split("\0")[:-1], arguments)
        self.assertEqual(self.exec("--vm", "main", "echo", "--vm"), b"--vm\n")
        data = os.urandom(20_000_000)
        self.assertTrue(self.exec("cat", stdin=data) == data)
        self.assertEqual(self.exec(stdin=b"echo hi; exit 3", status=3), b"hi\n")
        killed = run(
            *("exec", "sh", "-c", "kill -TERM $$"), cwd=self.main, env=self.variables()
        )
        self.assertEqual(killed.returncode, 128 + 15)
        # ssh uses this one for its own errors.
        self.exec("sh", "-c", "exit 255", status=255)
        result = run("exec", "missing", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 127)
        self.assertIn(b"missing: not found", result.stderr)
        self.end(session)

    def test_which_session(self):
        missing = f"hotdesk: no session of {self.main} is running"
        self.assertTrue(self.refused("true").startswith(missing))
        self.assertIn("still being prepared cannot be joined", self.refused("true"))
        session = self.begin()
        other = self.folder("other")
        self.assertIn(f"no session of {other} is", self.refused("true", cwd=other))
        self.assertEqual(
            self.refused("--vm", "wrong", "true"),
            "hotdesk: there is no session 'wrong'. Running are: main\n",
        )
        second = self.begin("--name", "second")
        self.assertIn("--vm chooses one of them: main, second", self.refused("true"))
        self.exec("--vm", "second", "touch", "/tmp/second")
        self.exec("--vm", "main", "test", "-e", "/tmp/second", status=1)
        terminal = self.terminal("ls", "/tmp/second")
        # The question is there before its last line. The terminal would show the answer in between.
        terminal.expect("Number:")
        terminal.send("2\r")
        terminal.expect("\n/tmp/second")
        terminal.expect_end(0)
        self.end(session)
        self.end(second)

    def test_where_it_starts(self):
        self.git("init", cwd=self.main)
        inside = self.folder("dev/main/deep/in it")
        nested = self.folder("dev/main/nested")
        self.git("init", cwd=nested)
        other = self.folder("other")
        link = self.root / "link"
        link.symlink_to(self.main / "deep")
        session = self.begin()
        self.assertEqual(self.exec("pwd"), f"{self.main}\n".encode())
        for folder in inside, link / "in it":
            self.assertEqual(self.exec("pwd", cwd=folder), f"{inside}\n".encode())
        for folder in nested, other:
            output = self.exec("--vm", "main", "pwd", cwd=folder)
            self.assertEqual(output, f"{self.main}\n".encode())
        self.end(session)

    def test_the_editor_of_the_user(self):
        """The dialog and the editor are in the terminal of the command, and the other one goes on."""
        editor = self.root / "editor"
        editor.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$@" > "$0.seen"; printf new > "$1"\n'
        )
        editor.chmod(0o755)
        variables = self.variables() | {
            "HOTDESK_STATE_DIR": str(self.folder("state")),
            "VISUAL": shlex.quote(str(editor)),
        }
        options = {
            name: value
            for name, value in variables.items()
            if name.startswith("HOTDESK_") or name in ("HOME", "VISUAL")
        }
        script = "echo ready; while read -r line; do echo got $line; done"
        main = self.enterContext(
            Terminal("shell", "-c", script, cwd=self.main, answers=True, **options)
        )
        main.expect("ready")
        # Only the editor of the session matters, and not where the command runs.
        options["VISUAL"] = "false"
        # Ctrl+G is a key like any other.
        script = "stty raw -echo; echo READY; head -c 1 > /dev/null; stty sane; $EDITOR a.md; cat a.md; echo; exit 7"
        terminal = self.enterContext(
            Terminal(
                *("exec", "bash", "-c", script),
                cwd=self.main,
                answers=True,
                columns=200,
                **options,
            )
        )
        terminal.expect("READY")
        terminal.send("\x07")
        terminal.expect("y  open")
        self.assertIn("Open this file in your editor?", terminal.text())
        main.send("one\r")
        main.expect("got one")
        self.assertNotIn("─ hotdesk ─", main.text())
        terminal.send("y")
        terminal.expect("READY")
        terminal.expect("new\n[exit 7, settings same]")
        self.assertEqual((self.main / "a.md").read_text(), "new")
        seen = Path(f"{editor}.seen").read_text().strip()
        self.assertEqual(Path(seen).name, "a.md")
        # By its name, as a command and in a shell
        for name, command, before in (
            ("c.md", ("vim", "c.md"), ""),
            ("d.md", (), "vim d.md\r"),
        ):
            terminal = self.enterContext(
                Terminal(
                    *("exec", *command),
                    cwd=self.main,
                    answers=True,
                    columns=200,
                    **options,
                )
            )
            if before:
                terminal.expect("$")
                terminal.send(before)
            terminal.expect("y  open")
            terminal.send("y")
            if before:
                terminal.wait_for((self.main / name).exists, "not saved")
                terminal.expect("$")
                terminal.send("exit\r")
            terminal.expect_end(0)
            self.assertEqual((self.main / name).read_text(), "new")
        # Nothing of it is left.
        (folder,) = runs(self.cache)
        sockets = {path.name for path in folder.iterdir() if path.name[0] == "e"}
        self.assertLessEqual(sockets, {"ed.sock"})
        # The session ends while a dialog is open.
        terminal = self.enterContext(
            Terminal(
                *("exec", "sh", "-c", "$EDITOR b"),
                cwd=self.main,
                answers=True,
                columns=200,
                **options,
            )
        )
        terminal.expect("y  open")
        main.send("\x04")
        main.expect_end(0)
        terminal.expect(self.ENDED)
        terminal.expect_end(1)
        self.assertFalse((self.main / "b").exists())

    def test_variables_are_those_of_the_session(self):
        (self.home / ".claude").mkdir()
        self.global_file.write_text("""
            [env]
            KEPT = "first"
            GONE = "yes"
            MY_SECRET = "sk-the-secret"
            ANTHROPIC_AUTH_TOKEN = "sk-the-token"
        """)
        # The profile also passes on what the host has.
        host = {
            "CLAUDE_CODE_OAUTH_TOKEN": "sk-the-token",
            "ANTHROPIC_API_KEY": "sk-the-token",
            "MCP_TIMEOUT": "1234",
        }
        command = ("--profile", "claude", "shell", "-c")
        process = start(
            *(*command, "env; echo ready; read -r _"),
            cwd=self.main,
            env={**self.variables(), **host},
        )
        lines = iter(process.stdout.readline, b"ready\n")
        before = {line.decode().strip() for line in lines}
        self.assertIn("ANTHROPIC_AUTH_TOKEN=sk-the-token", before)
        self.assertIn("MCP_TIMEOUT=1234", before)
        self.global_file.write_text('[env]\nKEPT = "second"\nNEW = "yes"')

        after = set(self.exec("env").decode().splitlines())
        self.assertLessEqual(
            {"KEPT=first", "GONE=yes", "MY_SECRET=sk-the-secret"}, after
        )
        self.assertNotIn("NEW=yes", after)
        # Everything that is missing belongs to Claude.
        names = {line.split("=")[0] for line in before - after}
        names = {
            name for name in names if not name.startswith(("ANTHROPIC_", "CLAUDE"))
        }
        self.assertLessEqual(names, {"MCP_TIMEOUT", "GIT_PAGER", "PAGER", "SHLVL", "_"})
        self.assertNotRegex("\n".join(after), "ANTHROPIC|CLAUDE|sk-the-token|PAGER")

        # Nobody else on the host sees the values.
        running = self.start_exec("read -r _")
        listed = subprocess.check_output(["ps", "-axww", "-o", "command="])
        self.assertIn(b"SendEnv=FOR_THE_VM_MY_SECRET", listed)
        self.assertNotIn(b"sk-the", listed)
        for path in runs(self.cache)[0].iterdir():
            if path.is_file() and not path.name.startswith("root.img"):
                self.assertNotIn(b"sk-the", path.read_bytes(), path)
        running.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(running.returncode, 0)
        process.communicate(b"\n", timeout=TIMEOUT)

    def test_any_variable_arrives(self):
        values = {
            # As long as possible: Linux has a limit for the name and the value.
            "LONG": b"a" * (131_070 - len("FOR_THE_VM_LONG")),
            "LINES_OF_TEXT": b'it\'s\ntwo "$HOME" `id` \\ * %\n\n',
            "NO_TEXT": b"\xff\xfe",
            "EMPTY": b"",
            # These belong to Bash, which would not set them.
            "UID": b"7",
            "OPTARG": b"x y",
            "PIPESTATUS": b"x y",
            # Looks like a name on the way into the VM.
            "FOR_THE_VM_X": b"1",
        }
        # Bash would end a script that sets this one to such a value.
        lines = ["[env]", 'OPTIND = "x y"']
        for name, value in values.items():
            # One line break at the end does not count.
            end = b"\n" if value.endswith(b"\n") else b""
            (self.global_file.parent / name).write_bytes(value + end)
            lines.append(f'{name} = {{ file = "{name}" }}')
        self.global_file.write_text("\n".join(lines))
        expected = "".join(
            f"{hashlib.sha256(value + b'\n').hexdigest()} {name}\n"
            for name, value in values.items()
        )
        # Not in a loop of Bash, which has values of its own for some.
        look = "".join(
            f"printenv {name} | sha256sum | sed 's/ .*/ {name}/'; " for name in values
        )
        process = start(
            *("shell", "-c", f"dash -c {shlex.quote(look)}; echo ready; read -r _"),
            cwd=self.main,
            env=self.variables(),
        )
        lines = [process.stdout.readline().decode() for _ in range(len(values) + 1)]
        self.assertEqual("".join(lines), f"{expected}ready\n")
        self.assertEqual(self.exec("dash", "-c", look).decode(), expected)
        self.end(process)

    def test_in_a_terminal(self):
        session = self.begin()
        terminal = self.terminal(rows=30, columns=100)
        terminal.expect("agent@hotdesk")
        terminal.send("stty size; echo $TERM\r")
        terminal.expect("30 100\nxterm-256color")
        terminal.resize(40, 120)
        terminal.send("clear; stty size\r")
        terminal.expect("40 120")
        # The program says it itself, see `test_ctrl_c_only_reaches_the_program`.
        terminal.send("sh -c 'echo started; exec sleep 100'\r")
        terminal.expect("\nstarted")
        terminal.send("\x03")
        terminal.send("echo status $?\r")
        terminal.expect("status 130")
        terminal.send("exit 7\r")
        terminal.expect_end(7)
        terminal = self.terminal("sh", "-c", "echo started; sleep 100")
        terminal.expect("started")
        terminal.send("\x03\x03\x03")
        terminal.expect_end(130)
        self.end(session)

    def test_several_do_not_disturb_each_other(self):
        session = self.begin()
        first, second, killed = (self.start_exec("cat") for _ in range(3))
        terminal = self.terminal()
        terminal.expect("agent@hotdesk")
        terminal.close()
        killed.kill()
        killed.communicate(timeout=TIMEOUT)
        self.assertEqual(first.communicate(b"1", timeout=TIMEOUT)[0], b"1")
        self.assertEqual(second.communicate(b"2", timeout=TIMEOUT)[0], b"2")
        self.assertEqual(self.exec("echo", "3"), b"3\n")
        self.end(session)

    def test_signals_end_only_the_command(self):
        session = self.begin()
        for number in signal.SIGINT, signal.SIGTERM, signal.SIGHUP:
            with self.subTest(number.name):
                process = self.start_exec("sleep 1234; echo", process_group=0)
                # Everything in the terminal gets it, not only hotdesk.
                os.killpg(process.pid, number)
                process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, -number)
                self.exec("sh", "-c", "! pgrep -f '[s]leep 1234'")
        self.assertIsNone(session.poll())
        self.end(session)

    # Much more than fits into all buffers on the way
    MUCH_OUTPUT = "while :; do echo a server that has something to say; done"

    def users_shell(self):
        """An interactive shell of the user, where Ctrl-Z works."""
        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "HOTDESK_CACHE_DIR": self.cache,
        }
        process, terminal = pty.fork()
        if process == 0:
            os.chdir(self.main)
            command = ["bash", "--norc", "--noprofile", "-i"]
            os.execve(shutil.which("bash"), command, environment(PS1="$ ", **variables))

        def end():
            os.close(terminal)
            os.kill(process, signal.SIGKILL)
            os.waitpid(process, 0)

        self.addCleanup(end)
        os.set_inheritable(terminal, False)
        self.read_until(terminal, b"$ ")
        return terminal

    def read_until(self, terminal, expected):
        """Reads until the terminal has shown this, or something else is true."""
        text = b""

        def is_done():
            nonlocal text
            # A shell can wait until somebody reads what it prints.
            while select.select([terminal], [], [], 0)[0]:
                text += os.read(terminal, 1 << 16)
            return expected() if callable(expected) else expected in text

        wait_until(is_done, f"the terminal does not show {expected}")

    def is_ssh_stopped(self):
        listed = subprocess.check_output(["ps", "-axww", "-o", "stat=,command="])
        found = [line for line in listed.splitlines() if bytes(self.cache) in line]
        return any(re.match(rb"T.*/ssh .*something to say", line) for line in found)

    def ticking(self):
        """A session that prints something all the time until it gets a line."""
        script = "echo ready; while sleep 0.01; do echo tick; done & read -r _; kill $!"
        session = start("shell", "-c", script, cwd=self.main, env=self.variables())
        self.assertEqual(session.stdout.readline(), b"ready\n")
        return session

    def check_nothing_is_stuck(self, session):
        """While an exec does not go on"""
        seen, deadline = 0, time.monotonic() + 10
        output = session.stdout.fileno()
        # More than what may still be on its way
        while seen < 200:
            self.assertLess(time.monotonic(), deadline, "the main program is stuck")
            if select.select([output], [], [], 0.1)[0]:
                seen += os.read(output, 1 << 16).count(b"tick")
        self.assertEqual(self.exec("echo", "hi"), b"hi\n")
        begin = time.monotonic()
        _, errors = session.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((session.returncode, errors), (0, b""))
        self.assertLess(time.monotonic() - begin, 5)

    def test_a_stopped_one_does_not_stop_the_others(self):
        command = f"{shlex.join([*HOTDESK, 'exec'])} sh -c '{self.MUCH_OUTPUT}'"
        log = self.main / "log"
        for name, line, keys in (
            ("Ctrl-Z", f"{command} > log", b"\x1a"),
            # It stops as soon as ssh wants to read from the terminal.
            ("background", f"{command} > log 2>&1 &", b""),
        ):
            with self.subTest(name):
                session = self.ticking()
                terminal = self.users_shell()
                os.write(terminal, f"{line}\n".encode())
                wait_until(lambda: log.exists() and log.stat().st_size, "no output")
                os.write(terminal, keys)
                deadline = time.monotonic() + TIMEOUT
                while not self.is_ssh_stopped():
                    if name == "background":
                        # The shell can be faster, so one key may not be enough.
                        os.write(terminal, b"\n")
                    self.read_until(terminal, b"")
                    self.assertLess(time.monotonic(), deadline, "it was not stopped")
                size = log.stat().st_size
                time.sleep(1)
                self.assertEqual(log.stat().st_size, size)
                if name == "Ctrl-Z":
                    # It can go on.
                    os.write(terminal, b"fg\n")
                    self.read_until(
                        terminal, lambda size=size: log.stat().st_size > size
                    )
                    os.write(terminal, b"\x1a")
                    self.read_until(terminal, b"Stopped")
                self.check_nothing_is_stuck(session)
                os.write(terminal, b"fg\n")
                if name == "Ctrl-Z":
                    self.read_until(terminal, self.ENDED[-30:].encode())
                else:
                    self.read_until(
                        terminal, lambda: self.ENDED in log.read_text()[-1000:]
                    )
                # Nothing is missing before the end.
                lines = set(log.read_bytes().splitlines()[:-3])
                self.assertEqual(lines, {b"a server that has something to say"})
                log.unlink()

    def test_a_terminal_that_takes_nothing_does_not_stop_the_others(self):
        for options in "", " < /dev/null":
            with self.subTest(options):
                session = self.ticking()
                terminal = self.users_shell()
                line = f"{shlex.join([*HOTDESK, 'exec'])} yes{options}\n"
                os.write(terminal, line.encode())
                self.read_until(terminal, b"y\r\ny\r\n")
                # Nobody reads what it prints from now on.
                time.sleep(1)
                self.check_nothing_is_stuck(session)
                self.read_until(terminal, self.ENDED[-30:].encode())

    def test_too_many(self):
        self.file.write_text('[caches]\ntarget = "~/target"')
        script = "echo saved > ~/target/file; echo ready; read -r _"
        # Few files leave little room. On Linux, virtiofsd needs more than 600.
        files, most = (256, 3) if IS_MAC else (640, 9)
        session = start(
            *("shell", "-c", script),
            cwd=self.main,
            env=self.variables(),
            preexec_fn=lambda: resource.setrlimit(
                resource.RLIMIT_NOFILE, (files, files)
            ),
        )
        self.assertEqual(session.stdout.readline(), b"ready\n")
        running = [self.start_exec("read -r _") for _ in range(most)]
        message = (
            f"hotdesk: the session 'main' already runs {most} other programs, and more are "
            "not possible\n"
        )
        self.assertEqual(self.refused("true"), message)
        with ThreadPoolExecutor(20) as pool:
            for refused in pool.map(self.refused, ["true"] * 60):
                self.assertEqual(refused, message)
        first = running.pop()
        first.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(first.returncode, 0)

        def is_possible():
            result = run("exec", "true", cwd=self.main, env=self.variables())
            return result.returncode == 0

        wait_until(is_possible, "the place is not free again")
        # The session has enough files left to save the caches.
        _, errors = session.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(session.returncode, 0)
        self.assertEqual(errors.decode(), "")
        for process in running:
            process.communicate(timeout=TIMEOUT)
            self.assertEqual(process.returncode, 1)
        result = run(
            *("shell", "-c", "cat ~/target/file"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(result.stdout, b"saved\n")

    def test_a_folder_that_a_cache_covers(self):
        self.git("init", cwd=self.main)
        inside = self.folder("dev/main/target/debug")
        self.file.write_text('[caches]\ntarget = "target"')
        session = self.begin()
        self.assertEqual(
            self.refused("pwd", cwd=inside),
            f"hotdesk: the folder {inside} cannot be used in the VM. A cache may cover it there\n",
        )
        self.end(session)

    def test_the_end_of_the_session_ends_everything(self):
        session = self.begin()
        terminal = self.terminal("vim", "file")
        terminal.expect('"file" [New]')
        # It resists as well as it can.
        process = self.start_exec("trap '' HUP INT TERM; while :; do sleep 1; done")
        begin = time.monotonic()
        self.end(session)
        self.assertLess(time.monotonic() - begin, 5)
        _, errors = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 1)
        self.assertEqual(errors.decode(), f"{self.ENDED}\n")
        terminal.expect_end(1)
        self.assertIn(self.ENDED, terminal.text().replace("\n", ""))
        self.assertGreater(
            terminal.raw.rfind(b"\x1b[?1049l"), terminal.raw.rfind(b"\x1b[?1049h")
        )

    def test_a_session_that_is_lost(self):
        # The last one ends the connections before the VM.
        for script in None, "sudo poweroff -f", "sudo reboot":
            with self.subTest(script):
                session = self.begin()
                process = self.start_exec("sleep 100")
                terminal = self.terminal("sh", "-c", "echo started; sleep 100")
                terminal.expect("started")
                if script:
                    self.start_exec(f"{script}; sleep 100")
                else:
                    session.kill()
                terminal.expect_end(1)
                shown = terminal.text().replace("\n", "")
                self.assertIn(self.ENDED, shown)
                self.assertNotIn("Connection to", shown)
                _, errors = process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, 1)
                self.assertEqual(errors.decode().splitlines()[-1], self.ENDED)
                session.communicate(timeout=TIMEOUT)
                self.assertIn("no session of", self.refused("true"))
        # Removes what is left of the one that was killed.
        self.end(self.begin())

    def test_a_connection_that_is_lost(self):
        session = self.begin()
        # Prints the ID of the process that has the connection.
        process = self.start_exec("ps -o ppid= -p $PPID; sleep 100")
        self.exec("sudo", "kill", "-KILL", process.stdout.readline().decode().strip())
        _, errors = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 1)
        message = "hotdesk: the connection to the session 'main' was lost"
        self.assertEqual(errors.decode().splitlines()[-1], message)
        self.exec("true")
        self.end(session)

    def slow_tools(self):
        """Tools whose VMs take a moment before they start."""
        tools = self.tools_without_hypervisor()
        original = Path(os.environ["HOTDESK_E2E_TOOLS"]) / HYPERVISOR
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case " $* " in *"/runs/"*) sleep 3 ;; esac
            exec {original} "$@"
        """)
        (tools / HYPERVISOR).chmod(0o755)
        return {**self.variables(), "HOTDESK_TOOLS": str(tools)}

    WAITING = "hotdesk: waiting for the session 'main', which is still starting\n"

    def test_it_waits_for_a_session_that_starts(self):
        script = "echo ready; read -r _"
        env = self.slow_tools()
        for is_stopped in False, True:
            with self.subTest(is_stopped=is_stopped):
                session = start("shell", "-c", script, cwd=self.main, env=env)
                wait_until(
                    lambda: list(self.cache.glob("runs/*/session.json")), "no session"
                )
                process = start("exec", "echo", "hi", cwd=self.main, env=env)
                self.assertEqual(process.line(), self.WAITING)
                if is_stopped:
                    session.terminate()
                output, errors = process.communicate(timeout=TIMEOUT)
                if is_stopped:
                    message = b"hotdesk: the session 'main' has ended\n"
                    self.assertEqual((process.returncode, errors), (1, message))
                    session.communicate(timeout=TIMEOUT)
                else:
                    self.assertEqual((output, errors), (b"hi\n", b""))
                    self.assertEqual(session.stdout.readline(), b"ready\n")
                    self.end(session)

    def test_a_session_that_ends_accepts_nothing(self):
        (self.main / "target").mkdir()
        self.file.write_text('[caches]\ntarget = "target"')
        script = f"echo new > target/file\n{ForcedExit.HANG.replace('rust/', '')}"
        session = start("shell", "-c", script, cwd=self.main, env=self.variables())
        self.assertEqual(session.stdout.readline(), b"ready\n")
        process = self.start_exec("sleep 100")
        session.stdin.write(b"\n")
        session.stdin.flush()
        # It does not wait for the caches.
        _, errors = process.communicate(timeout=TIMEOUT)
        self.assertEqual(errors.decode(), f"{self.ENDED}\n")
        self.assertRegex(session.line(), SAVING)
        self.assertEqual(
            self.refused("true"), "hotdesk: the session 'main' is already ending\n"
        )
        session.kill()
        session.communicate(timeout=TIMEOUT)
        self.file.write_text("")
        self.end(self.begin())

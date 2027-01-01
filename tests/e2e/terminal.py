"""Commands and shells in a VM, with pipes and in a terminal."""

import base64
import json
import os
import shutil
import signal
import tempfile
from pathlib import Path

from harness.cases import LOGIN, TRUST_QUESTION, Test
from harness.hotdesk import run
from harness.places import ROOT
from harness.terminal import Terminal
from pyte import modes as mode


class Pipes(Test):
    def test_exit_status(self):
        self.assertEqual(run("shell", "-c", "exit 0").returncode, 0)
        self.assertEqual(run("shell", "-c", "exit 42").returncode, 42)
        self.assertEqual(run("shell", "-c", "kill -TERM $$").returncode, 128 + 15)
        # ssh uses this one for its own errors.
        result = run("shell", "-c", "exit 255")
        self.assertEqual((result.returncode, result.stderr), (255, b""))

    def test_arguments_arrive_unchanged(self):
        arguments = [
            "",
            " a  b ",
            "it's",
            '"$HOME" `id`',
            "two\nlines",
            "*",
            "~",
            "\\",
            "ä",
            "--",
        ]
        result = run("shell", "-c", 'printf "%s\\0" "$@"', "sh", *arguments)
        self.assertEqual(result.stdout.decode().split("\0")[:-1], arguments)

    def test_input_and_output_are_unchanged(self):
        # More than fits into any buffer, and in both directions at once.
        data = os.urandom(50_000_000)
        result = run("shell", "-c", "tty >&2; cat", stdin=data)
        self.assertTrue(result.stdout == data)
        self.assertEqual(result.stderr, b"not a tty\n")

    def test_shell_reads_commands_from_a_pipe(self):
        result = run("shell", stdin=b"echo hi; exit 3")
        self.assertEqual((result.stdout, result.returncode), (b"hi\n", 3))

    def test_options(self):
        script = "nproc; awk '/MemTotal/ { print $2 }' /proc/meminfo"
        # By default, both follow from the computer.
        host_cpus = os.cpu_count()
        host_memory = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") >> 20
        default_memory = min(4096, host_memory // 2)
        default_cpus = max(min(host_cpus - 2, default_memory // 512), min(2, host_cpus))
        for options, cpus, memory in (
            (["--cpus", "2", "--memory", "1G"], 2, 1024),
            ([], default_cpus, default_memory),
        ):
            result = run(
                *options,
                "shell",
                "-c",
                f"until [ $(nproc) = {cpus} ]; do :; done; {script}",
            )
            found = [int(line) for line in result.stdout.split()]
            self.assertEqual(found[0], cpus)
            self.assertAlmostEqual(found[1] / 1024, memory, delta=memory * 0.1)

    def test_the_agent_can_become_root_and_write_to_the_disk(self):
        # It also has the tools that it expects on every Debian.
        script = """
            sudo id -u; df --output=size -BG / | tail -1; dd if=/dev/zero of=big bs=1M count=500 status=none
            for tool in python3 git-lfs lsof killall fd fdfind sqlite3 rsync wget tree nc envsubst column; do
                type -P "$tool" > /dev/null || echo "no $tool"
            done
            fd --glob big
            python3 -c 'import ctypes, ssl; print("python")'
            python3 -m venv venv
            venv/bin/python -c 'import sys; print(sys.prefix)'
            venv/bin/pip --version | cut -d ' ' -f 1
        """
        result = run("shell", "-ec", f"cd; {script}")
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        expected = ["0", "64G", "big", "python", "/home/agent/venv", "pip"]
        self.assertEqual(result.stdout.decode().split(), expected)

    def test_the_vm_is_new_each_time(self):
        run("shell", "-c", "touch ~/trace; sudo touch /etc/trace; sync")
        self.assertEqual(run("shell", "-c", "ls ~ /etc | grep trace").stdout, b"")


class InTerminal(Test):
    def shell(self, **options):
        terminal = self.enterContext(Terminal("shell", **options))
        terminal.expect("agent@hotdesk")
        return terminal

    def test_size_and_colours(self):
        terminal = self.shell(rows=30, columns=100)
        terminal.send("stty size; tput colors; echo $COLORTERM $TERM\r")
        terminal.expect("30 100\n256\ntruecolor xterm-256color")
        terminal.resize(40, 120)
        terminal.send("clear; stty size\r")
        terminal.expect("40 120")
        terminal.send("printf '\\033[38;2;1;2;3mcolour\\033[0m\\n'\r")
        terminal.wait_for(
            lambda: b"\x1b[38;2;1;2;3mcolour" in terminal.raw, "no colour"
        )
        terminal.send("exit 7\r")
        terminal.expect_end(7)

    def test_ctrl_c_only_reaches_the_program(self):
        terminal = self.shell()
        # The program itself has to say it. While Bash still starts one, Ctrl+C only reaches Bash, and the program goes on.
        terminal.send("sh -c 'echo started; exec sleep 100'\r")
        terminal.expect("\nstarted")
        terminal.send("\x03")
        terminal.send("echo status $?\r")
        terminal.expect("status 130")
        # ssh would end the session here.
        terminal.send("\r~.\r")
        terminal.send("echo still here | tr a-z A-Z\r")
        # Before its next prompt, Bash does not take Ctrl+D for the end of its input.
        terminal.expect("STILL HERE\nagent@hotdesk")
        terminal.send("\x04")
        terminal.expect_end()

    def test_ctrl_c_ends_a_single_command(self):
        with Terminal("shell", "-c", "echo started; sleep 100") as terminal:
            terminal.expect("started")
            terminal.send("\x03")
            terminal.expect_end(130)

    def test_vim(self):
        terminal = self.shell()
        terminal.send("vim file\r")
        terminal.expect('"file" [New]')
        self.assertIn(b"\x1b[?1049h", terminal.raw)
        terminal.send("ihello from vim\x1b")
        terminal.expect("hello from vim")
        terminal.resize(35, 90)
        # vim marks each line after the end of the file.
        terminal.wait_for(lambda: terminal.text().count("\n~") == 33, "not resized")
        terminal.send(":wq\r")
        terminal.wait_for(lambda: b"\x1b[?1049l" in terminal.raw, "vim does not end")
        terminal.send("clear; wc file; exit\r")
        terminal.expect("1  3 15 file")
        terminal.expect_end(0)

    def test_clipboard(self):
        copy = f"\x1b]52;c;{base64.b64encode(b'copied').decode()}\x07"
        with Terminal("shell", "-c", f"printf '%s' '{copy}'") as terminal:
            terminal.expect_end(0)
            self.assertIn(copy.encode(), terminal.raw)

    def test_a_killed_session_leaves_a_usable_terminal(self):
        # Neovim uses the last two of them.
        modes = r"printf '\033[?1003h\033[?2031h\033[?2048h'; vim file"
        with Terminal("shell", "-c", modes) as terminal:
            terminal.expect('"file" [New]')
            os.kill(terminal.hotdesk_pid(), signal.SIGTERM)
            terminal.expect_end(128 + signal.SIGTERM)
            for on, off in (
                (b"\x1b[?1049h", b"\x1b[?1049l"),
                (b"\x1b[?25l", b"\x1b[?25h"),
                (b"\x1b[?1h", b"\x1b[?1l"),
                (b"\x1b[?1003h", b"\x1b[?1003l"),
                (b"\x1b[?2031h", b"\x1b[?2031l"),
                (b"\x1b[?2048h", b"\x1b[?2048l"),
            ):
                self.assertGreater(terminal.raw.rfind(off), terminal.raw.rfind(on))

    def test_a_killed_session_leaves_a_usable_screen(self):
        """Later text is visible, wraps, and scrolls in the whole window. What was there stays."""
        modes = r"\033[4h\033(0\033[?7l\033[2;5r\033[8;1H\033]1337;MultipartFile=\007\033[1$}"
        script = f"clear; echo BEFORE; printf '{modes}'; sleep 100"
        with Terminal("shell", "-c", script, answers=True) as terminal:
            terminal.expect("BEFORE")
            terminal.wait_for(lambda: len(terminal.screen.hidden) == 2, "still visible")
            os.kill(terminal.hotdesk_pid(), signal.SIGTERM)
            terminal.expect_end(128 + signal.SIGTERM)
            screen = terminal.screen
            self.assertIn(mode.DECAWM, screen.mode)
            self.assertNotIn(mode.IRM, screen.mode)
            self.assertIsNone(screen.margins)
            lines = terminal.text().split("\n")
            self.assertEqual(lines[0], "BEFORE")
            # The cursor was in the line before that. The shell first names the signal.
            # pyte shows the last letter of a sequence for keyboards.
            self.assertEqual("".join(lines[1:8]).strip("u"), "")
            self.assertTrue(lines[8])

    def test_claude_shows_its_screen(self):
        # Without a login, Claude ends when it does not reach its servers.
        home = Path(tempfile.mkdtemp(prefix="home", dir=ROOT))
        self.addCleanup(shutil.rmtree, home)
        (home / ".claude").mkdir()
        (home / ".claude/.credentials.json").write_text(json.dumps(LOGIN))
        with Terminal("claude", rows=40, columns=120, HOME=home) as terminal:
            terminal.expect(TRUST_QUESTION)
            os.kill(terminal.hotdesk_pid(), signal.SIGTERM)
            terminal.expect_end(128 + signal.SIGTERM)

    def test_a_program_that_stops_itself_goes_on(self):
        script = "echo one; kill -STOP $$; echo two; read line; echo $line; exit 6"
        with Terminal("shell", "-c", script) as terminal:
            terminal.expect("one\ntwo")
            terminal.send("three\r")
            terminal.expect("three\nthree")
            terminal.expect_end(6)
        with Terminal("shell", "-c", "echo one; sleep 2; echo two") as terminal:
            terminal.expect("one")
            terminal.send("\x1a")
            terminal.expect("two")
            terminal.expect_end(0)
        # Claude does this itself, and as often as the user presses Ctrl+Z.
        script = (
            "echo one; for n in two three four; do kill -TSTP $$; echo $n; done; exit 6"
        )
        with Terminal("shell", "-c", script) as terminal:
            terminal.expect("one\ntwo\nthree\nfour")
            terminal.expect_end(6)

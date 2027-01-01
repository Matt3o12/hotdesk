"""Starts hotdesk in a terminal, and sees what a user would see."""

import copy
import fcntl
import os
import pty
import re
import select
import shlex
import signal
import struct
import subprocess
import termios
import time
from contextlib import suppress

import pyte

from harness.hotdesk import TIMEOUT, command_line, environment, share_agents
from harness.places import CACHE, PROJECT


class Screen(pyte.Screen):
    """pyte does not know some sequences for colours and keyboards.

    Text can also be hidden, while everything else goes on, see `Answers`."""

    def __init__(self, *arguments):
        self.hidden = set()
        super().__init__(*arguments)

    def draw(self, data):
        if not self.hidden:
            super().draw(data)
        elif self.hidden == {"file"}:
            super().draw("".join(letter for letter in data if not letter.isascii()))

    def select_graphic_rendition(self, *attributes, private=False):
        if not private:
            super().select_graphic_rendition(*attributes)


class Answers:
    """Between a program and a screen: the alternate screen, and answers to what programs ask their terminal."""

    ALTERNATE = (47, 1047, 1049)
    # Until the end of this mode, the user sees what was there before.
    SYNCHRONIZED = 2026
    ESCAPE = re.compile(
        rb"\x1b\[\?(?P<modes>[\d;]+)(?P<state>[hl])|\x1b\[(?P<asked>\??\d+)\$p"
        rb"|\x1b\[0?(?P<name>c)|\x1b (?P<unknown>F)|\x1b\[(?P<display>[01])\$}"
        rb"|\x1b\[(?P<print>[45])i|\x1b\]1337;(?P<file>MultipartFile|FileEnd)[^\x07]*\x07"
    )
    # What may become one of them
    PART = re.compile(rb"\x1b(?: |\[[\d;?$]*|\]1337;[^\x07]*)?\Z")

    def __init__(self, screen, stream, is_behind=False):
        """With `is_behind`, it cannot say which screen it shows, and an answer about the cursor never comes."""
        self.screen = screen
        self.stream = stream
        self.is_behind = is_behind
        self.modes = {7, 25}
        self.before = []
        self.main = None
        self.answer = b""
        # The position of the cursor
        screen.write_process_input = self.add
        self.rest = b""

    def feed(self, data):
        """Returns what the terminal says."""
        data = self.rest + data
        part = self.PART.search(data)
        self.rest = part[0] if part else b""
        data = data[: len(data) - len(self.rest)]
        self.answer = b""
        end = 0
        for found in self.ESCAPE.finditer(data):
            self.stream.feed(data[end : found.start()])
            end = found.end()
            if found["modes"]:
                for mode in map(int, found["modes"].split(b";")):
                    self.set(mode, found["state"] == b"h")
            elif found["asked"]:
                asked = found["asked"].decode()
                state = self.state(int(asked.removeprefix("?"))) if "?" in asked else 2
                self.add(f"\x1b[{asked};{state}$y")
            elif found["name"]:
                self.add("\x1b[?62;22c")
            # Like in Ghostty, which has no status line, and like in iTerm2
            elif found["display"]:
                self.hide("status line", found["display"] == b"1")
            elif found["print"]:
                self.hide("printer", found["print"] == b"5")
            elif found["file"]:
                self.hide("file", found["file"] == b"MultipartFile")
        self.stream.feed(data[end:])
        return b"" if self.is_behind and b"\x1b[6n" in data else self.answer

    def display(self):
        is_waiting = self.SYNCHRONIZED in self.modes
        return self.before if is_waiting else self.screen.display

    def add(self, answer):
        self.answer += answer.encode()

    def hide(self, reason, is_hidden):
        hidden = self.screen.hidden
        (hidden.add if is_hidden else hidden.discard)(reason)

    def state(self, mode):
        if mode in self.ALTERNATE and self.is_behind:
            return 0
        if mode in self.ALTERNATE:
            return 1 if self.main else 2
        known = self.modes | {
            1,
            5,
            6,
            7,
            25,
            69,
            1000,
            1002,
            1003,
            1004,
            1006,
            1007,
            2004,
            2026,
        }
        return (1 if mode in self.modes else 2) if mode in known else 0

    def set(self, mode, is_set):
        screen = self.screen
        if mode == self.SYNCHRONIZED and is_set and mode not in self.modes:
            self.before = screen.display
        if mode not in self.ALTERNATE:
            (self.modes.add if is_set else self.modes.discard)(mode)
            (screen.set_mode if is_set else screen.reset_mode)(mode, private=True)
        elif is_set and not self.main:
            self.main = screen.buffer, copy.copy(screen.cursor)
            screen.buffer = type(screen.buffer)(screen.buffer.default_factory)
            screen.dirty.update(range(screen.lines))
        elif not is_set and self.main:
            screen.buffer, screen.cursor = self.main
            self.main = None
            screen.dirty.update(range(screen.lines))


class Terminal:
    """Runs hotdesk like a shell in a terminal window does."""

    # Survives the signals of the terminal, and tells how hotdesk left everything.
    SHELL = """
        trap : INT QUIT
        # "pendin" is no setting, and changes whenever a program leaves the raw mode.
        settings() { stty -a | sed '1d; s/-*pendin//'; }
        before=$(settings)
        "$@"
        status=$?
        [ "$(settings)" = "$before" ] && result=same || result=changed
        echo "[exit $status, settings $result]"
    """

    def __init__(
        self,
        *arguments,
        rows=24,
        columns=80,
        cache=CACHE,
        cwd=PROJECT,
        answers=False,
        env=None,
        **variables,
    ):
        """Takes an environment like `start`, or variables for the usual one.

        Only with `answers` is it like a real terminal, which programs can ask something. See also `Answers`."""
        self.raw = b""
        self.status = None
        self.screen = Screen(columns, rows)
        self.stream = pyte.ByteStream(self.screen)
        is_behind = answers == "behind"
        self.answers = Answers(self.screen, self.stream, is_behind) if answers else None
        env = env or environment(cache, **variables)
        share_agents(arguments, env)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                fcntl.ioctl(
                    0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0)
                )
                os.chdir(cwd)
                command = self.command(env, *arguments)
                os.execvpe(command[0], command, env)
            finally:
                os._exit(127)
        # Otherwise, the VM of a later terminal could keep this one open.
        os.set_inheritable(self.fd, False)

    def command(self, env, *arguments):
        return ["/bin/sh", "-c", self.SHELL, "sh", *command_line(env, *arguments)]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        # Only after a failure
        running = self.children()
        self.close()
        if self.status is None:
            os.waitpid(self.pid, 0)
        end = time.monotonic() + 10
        for pid in running:
            with suppress(ProcessLookupError):
                while time.monotonic() < end:
                    os.kill(pid, 0)
                    time.sleep(0.01)
                os.kill(pid, signal.SIGKILL)

    def close(self):
        """Closes the window."""
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None

    def resize(self, rows, columns):
        self.screen.resize(rows, columns)
        fcntl.ioctl(
            self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0)
        )

    def send(self, text):
        if self.answers:
            self.catch_up()
        os.write(self.fd, text.encode())

    def text(self):
        display = self.answers.display() if self.answers else self.screen.display
        return "\n".join(line.rstrip() for line in display)

    def wait_for(self, condition, message):
        end = time.monotonic() + TIMEOUT
        while not condition():
            if time.monotonic() > end:
                raise self.failure(f"timeout: {message}")
            # The condition may depend on something else than the screen.
            if not select.select([self.fd], [], [], 0.1)[0]:
                continue
            if reason := self.read():
                raise self.failure(f"ended: {message} ({reason}, {self.shell_end()})")

    def read(self):
        """Shows what has come, and answers. Returns why there is nothing more to read."""
        try:
            data = os.read(self.fd, 65536)
        except OSError as error:
            return str(error)
        if not data:
            return "nothing more to read"
        self.raw += data
        if self.answers:
            if answer := self.answers.feed(data):
                os.write(self.fd, answer)
        else:
            self.stream.feed(data)
        return None

    def catch_up(self):
        """Nobody can press a key while a dialog is still drawn. The question to the terminal comes at its end."""
        end = time.monotonic() + 1
        while self.fd is not None and time.monotonic() < end:
            if not select.select([self.fd], [], [], 0.02)[0] or self.read():
                break

    def go_on(self, seconds):
        """Shows what comes, like a terminal that nobody uses."""
        end = time.monotonic() + seconds
        self.wait_for(lambda: time.monotonic() > end, "cannot happen")

    def failure(self, message):
        # What the screen does not show, such as a sequence that was cut off, may be the reason.
        return AssertionError(
            f"{message}. The screen shows:\n{self.text()}\n"
            f"The last output was:\n{self.raw[-1000:]!r}"
        )

    def shell_end(self):
        """How the shell has ended, once there is nothing more to read."""
        end = time.monotonic() + 2
        while self.status is None and time.monotonic() < end:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.status = os.waitstatus_to_exitcode(status)
            time.sleep(0.01)
        if self.status is None:
            return "the shell still runs"
        return f"the shell has ended with {self.status}"

    def expect(self, text):
        """Waits until the screen shows this text."""
        self.wait_for(lambda: text in self.text(), f"no {text!r}")

    def expect_end(self, status=None):
        """Without a status, any is fine."""
        exit_status = "" if status is None else f"[exit {status}, "
        self.expect(f"{exit_status}settings same]")

    def hotdesk_pid(self):
        """The process ID of hotdesk itself, the only child of the shell."""
        (pid,) = self.children()
        return pid

    def children(self):
        # Without pgrep, which nixpkgs does not have for macOS
        lines = subprocess.check_output(["ps", "-ax", "-o", "pid=,ppid="]).splitlines()
        rows = [map(int, line.split()) for line in lines]
        return [pid for pid, parent in rows if parent == self.pid]


class UsersShell(Terminal):
    """An interactive shell of the user, where Ctrl+Z works. hotdesk starts when the user enters its command."""

    prompts = 0

    def command(self, env, *arguments):
        env["PS1"] = "$ "
        return ["bash", "--norc", "--noprofile", "-i"]

    def enter(self, line):
        """Waits for the new line after it, because until then, what was there before could look like the answer."""
        shown = len(self.raw)
        self.send(f"{line}\r")
        self.wait_for(lambda: b"\n" in self.raw[shown:], "it does not show")

    def start(self, env, *arguments, around=()):
        """Enters the command that starts hotdesk, maybe with another command around it."""
        command = [*around, *command_line(env, *arguments)]
        self.enter(f"clear; {shlex.join(map(str, command))}")

    def expect_prompt(self):
        """Waits until the terminal belongs to the shell, and returns what `$?` was. Its settings have to be right."""
        self.wait_for(
            lambda: (
                os.tcgetpgrp(self.fd) == self.pid
                # A program in raw mode can leave the cursor anywhere.
                and re.search(r"\n *\$\Z", self.text())
            ),
            "no prompt",
        )
        settings = "stty -a | grep -ow -e '-*icanon' -e '-*isig' -e '-*echo' | sort"
        # An earlier answer can still be there.
        self.prompts += 1
        self.enter(f"s=$?; clear; echo {self.prompts}: status $s, $({settings}).")
        # With the next prompt, so that it does not come while something else is entered. Before it, the shell can tell
        # that a program has ended.
        answer = rf"^{self.prompts}: status (\d+), echo icanon isig\.\n(?:.*\n)* *\$\Z"
        ended = re.compile(answer, re.MULTILINE)
        self.wait_for(lambda: ended.search(self.text()), "the settings are wrong")
        return int(ended.search(self.text())[1])

    def expect_stop(self):
        self.expect("Stopped")
        self.expect_prompt()

    def text(self):
        """Each line starts with a new line, also the first one."""
        return f"\n{super().text().rstrip()}"

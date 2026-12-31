"""End-to-end tests: run the real command, which starts real VMs.

Start them with `nix run .#e2e`. Without arguments, several groups run at once, each in a process
and a temporary folder of its own. `--smoke` only runs a few tests, and
`--part 1/3` the first of three parts. Other arguments go to unittest,
for example `-k signal`, and then everything runs one after the other. Those marked with `manual`
only run if they are named. HOTDESK is the command to test. The temporary folder also serves as the
home folder.
"""

import base64
import copy
import errno
import fcntl
import hashlib
import io
import itertools
import json
import os
import platform
import pty
import queue
import random
import re
import resource
import select
import shlex
import shutil
import signal
import socket
import stat
import statistics
import struct
import subprocess
import sys
import tarfile
import tempfile
import termios
import textwrap
import threading
import time
import unittest
import zlib
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import suppress
from datetime import datetime
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pyte
from virtiofs import ROOT as SHARED
from virtiofs import Virtiofs

IS_MAC = sys.platform == "darwin"

# What Nix calls the system of the VMs. A Mac says "arm64" instead of "aarch64".
GUEST = f"{platform.machine().replace('arm64', 'aarch64')}-linux"
IS_X86_64 = GUEST == "x86_64-linux"
only_on_macos = unittest.skipUnless(IS_MAC, "only exists on macOS")
only_on_linux = unittest.skipIf(IS_MAC, "only exists on Linux")

# No VM of the tests reaches the internet, whatever runs in it. Its connections are made by hotdesk,
# and macOS only lets this one, and what it starts, connect to the computer itself. On Linux, all of the
# tests run in a network of their own, see leave_network().
ONLY_LOCAL = [
    "/usr/bin/sandbox-exec",
    "-p",
    """
    (version 1)
    (allow default)
    (deny network-outbound (remote ip "*:*"))
    (allow network-outbound (remote ip "localhost:*"))
    """,
]
if not IS_MAC:
    ONLY_LOCAL = []
HOTDESK = [*ONLY_LOCAL, os.environ["HOTDESK"]]
# Generous, because the host may be busy. Nothing waits this long if all is well.
TIMEOUT = 40


def groups_at_once():
    """How many groups of tests run at the same time. Each one usually has one VM, and rarely up to four."""
    chosen = os.environ.get("HOTDESK_E2E_GROUPS")
    if chosen:
        return max(1, int(chosen))
    memory = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE") >> 30
    return max(1, min(5, os.cpu_count() // 3, memory // 6))


# They start first. Otherwise, everything would wait for one of them at the end.
LONGEST = ("DevShells", "NixBuilds", "Dialogs", "DockerImages", "ForcedExit")

# The names of the tests that only run if somebody names them, and when that is worth it
MANUAL = {}


def manual(when):
    """Marks a test, or a class, that takes long and hardly ever finds something. `when` completes "worth it after"."""

    def mark(test):
        name = test.__qualname__
        MANUAL[name] = when
        is_named = any(f"{word}.".startswith(f"{name}.") for word in sys.argv[1:])
        reason = f"only runs by its full name, worth it after {when}"
        return test if is_named else unittest.skip(reason)(test)

    return mark


# The process that is the VM
HYPERVISOR = "hotdesk-mac-vm" if IS_MAC else "cloud-hypervisor"

# For the helper of Linux, as on a system on which normal users cannot mount folders in a view of their own
ONLY_A_FEW = r"""
    case $1 in check-group)
        printf 'Error: not allowed\n\nCaused by:\n    No space left on device (os error 28)\n' >&2
        exit 1
    esac
"""

# The first number of the version, or 0 on Linux
MACOS = int(platform.mac_ver()[0].split(".")[0]) if IS_MAC else 0

# A part of what hotdesk says on a computer without Rosetta. An older macOS is refused before anything else.
if not IS_MAC:
    WITHOUT_ROSETTA = "only Macs with"
elif MACOS < 26:
    WITHOUT_ROSETTA = "macOS 26 or newer"
else:
    WITHOUT_ROSETTA = "softwareupdate --install-rosetta"

WITHOUT_NESTING = (
    "this Mac cannot run VMs inside of a VM. That needs an M3 chip or a newer one, and macOS 15 or newer"
    if IS_MAC
    else "Error: Nested virtualization requested but not supported"
)

# On Linux, the usual folder is /tmp, which belongs to the VM's system. On a Mac, this is the usual one of the user, also
# if TMPDIR says something else: Claude Code sets it for its commands, and ignores every CLAUDE.md below its own
# "scratchpad", also in a VM. The name of a socket could also become too long.
DARWIN_USER_TEMP_DIR = 65537
ROOT = Path(
    tempfile.mkdtemp(
        prefix="hotdesk-",
        dir=os.confstr(DARWIN_USER_TEMP_DIR) if IS_MAC else Path.home(),
    )
).resolve()
HOME = ROOT / "home"
# Most tests share it, so that the disk is only prepared once.
CACHE = ROOT / "cache"
# What hotdesk remembers for the user
STATE = ROOT / "state"

# Where hotdesk starts, unless a test has a project of its own.
PROJECT = ROOT / "project"
# Git's global configuration, for the tests and for hotdesk
GIT_CONFIG = ROOT / "gitconfig"

# The user may run the tests from inside Claude Code, and has a state folder of their own. Neither
# must reach hotdesk or the VMs.
PRIVATE = (
    *("ANTHROPIC", "CLAUDE", "HOTDESK"),
    *("AGY_", "ANTIGRAVITY", "GEMINI", "GOOGLE"),
)
OTHERS = (
    *("AI_AGENT", "EDITOR", "LESS", "PAGER", "PWD", "TZ", "VISUAL"),
    *("XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"),
)
# hotdesk mentions that it does not use them.
PROXIES = ("ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY")

# Counts the folders of the host that a VM sees, without the one that every session has.
OTHER_FOLDERS = "grep virtiofs /proc/mounts | grep -vc nix-builds"

# Claude believes that it is logged in, until it talks to its servers.
LOGIN = {
    "claudeAiOauth": {
        "accessToken": "sk-ant-oat01-invalid",
        "refreshToken": "sk-ant-ort01-invalid",
        "expiresAt": 4102444800000,
        "scopes": ["user:inference", "user:profile"],
        "subscriptionType": "max",
    }
}
# Old versions have it in an answer, "Yes, I trust this folder", and new ones ask "Trust this folder?".
TRUST_QUESTION = "rust this "

# What Claude's vendor has on its server, as far as the tests need it
VENDOR = Path(os.environ["HOTDESK_E2E_CLAUDE_SERVER"])
# The archive with the real Antigravity
ANTIGRAVITY = Path(os.environ["HOTDESK_E2E_ANTIGRAVITY"])
# The image that comes with hotdesk. The tests without a VM have another one.
IMAGE = os.environ.get("HOTDESK_E2E_IMAGE", "/dev/null")
# Nothing listens there.
NO_SERVER = "http://127.0.0.1:9"
# The installed agents, which all tests share that are not about this. Whoever starts the tests creates it.
AGENTS = Path(os.environ.setdefault("HOTDESK_E2E_AGENTS", str(ROOT / "agents")))

# Stands in for the user's SSH agent. The tests check that nobody connects to it.
AGENT = socket.socket(socket.AF_UNIX)


def environment(cache=CACHE, **variables):
    # PWD is not the folder in which the tests start hotdesk.
    kept = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(PRIVATE) and k not in OTHERS and k.upper() not in PROXIES
    }
    return kept | {
        "HOME": str(HOME),
        "HOTDESK_CACHE_DIR": str(cache),
        "HOTDESK_STATE_DIR": str(STATE),
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
        "SSH_AUTH_SOCK": str(ROOT / "agent"),
        "GIT_CONFIG_GLOBAL": str(GIT_CONFIG),
        "GIT_CONFIG_SYSTEM": "/dev/null",
        # Nothing listens there. Claude would not get further than this computer anyway.
        "ANTHROPIC_BASE_URL": "http://hotdesk:9",
        # The same for `hotdesk doctor` and profiles that do not get the variable above
        "HOTDESK_DOCTOR_SERVER": NO_SERVER,
        "HOTDESK_CLAUDE_SERVER": NO_SERVER,
        "HOTDESK_ANTIGRAVITY_SERVER": NO_SERVER,
        "HOTDESK_CLAUDE_KEY": str(VENDOR / "key.asc"),
        # hotdesk only updates the image that comes with it. No test does that unless it is about updates.
        "HOTDESK_IMAGE": IMAGE,
        # The tests of an old commit would show that it is old.
        "HOTDESK_DATE": "",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        **{name: str(value) for name, value in variables.items()},
    }


# Those that a test has started, and that may still run if it fails.
STARTED = []


def quoted(path):
    """A path for use between quotation marks in TOML."""
    return json.dumps(str(path), ensure_ascii=False)[1:-1]


def run(*arguments, stdin=b"", env=None, cwd=PROJECT):
    """Runs hotdesk without a terminal."""
    process = start(*arguments, env=env, cwd=cwd)
    stdout, stderr = process.communicate(stdin, timeout=TIMEOUT)
    return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)


def start(*arguments, cache=CACHE, env=None, cwd=PROJECT, **options):
    """Starts hotdesk without a terminal and returns immediately."""
    env = env or environment(cache)
    return popen(command_line(env, *arguments), env, cwd, **options)


def command_line(env, *arguments):
    """What starts hotdesk, with and without a terminal."""
    return [*HOTDESK, *accepting(env), *arguments]


def accepting(env):
    """The option for a test that names a project file, because that is hardly ever about the question. The tests of the
    question have their files in the project."""
    return ("--accept-project-files",) if "HOTDESK_PROJECT_CONFIG" in env else ()


def share_agents(arguments, env):
    """Lets hotdesk find the installed agents, unless a test has its own."""
    agents = Path(env.get("HOTDESK_CACHE_DIR") or CACHE) / "agents"
    if (
        env.get("HOTDESK_CLAUDE_SERVER") == NO_SERVER
        and env.get("HOTDESK_ANTIGRAVITY_SERVER") == NO_SERVER
        and "doctor" not in arguments
        and not os.path.lexists(agents)
    ):
        agents.parent.mkdir(parents=True, exist_ok=True)
        with suppress(FileExistsError):
            agents.symlink_to(AGENTS)


# What hotdesk says at the first start in a project. Nearly every test has a new one.
NEW_PROJECT = (
    r"hotdesk: .* is new to hotdesk and has no project files\. "
    r"Only your global configuration applies\.\n"
)
# What hotdesk says only because the computer is busy. That can happen in every test.
SAVING = r"hotdesk: saving everything takes a moment\. Ctrl-C shows what is lost by quitting\n"
BUSY = (
    SAVING,
    r"hotdesk: storing what was prepared takes a moment\n",
    r"hotdesk: waiting for another hotdesk, which prepares the disk for new VMs\n",
    r"hotdesk: waiting for another hotdesk, which cleans up after earlier sessions\n",
)
# What no test expects
USUAL = (NEW_PROJECT, *BUSY)


class Process(subprocess.Popen):
    """A hotdesk whose messages depend neither on how busy the computer is nor on earlier tests."""

    def communicate(self, *arguments, **options):
        stdout, stderr = super().communicate(*arguments, **options)
        for message in USUAL:
            # It says each of them only once.
            stderr = stderr and re.sub(message.encode(), b"", stderr, count=1)
        return stdout, stderr

    def line(self):
        """The next line, but not that the project is new."""
        line = self.stderr.readline().decode()
        return self.line() if re.fullmatch(NEW_PROJECT, line) else line

    def message(self):
        """The next line that does not depend on it."""
        while True:
            line = self.line()
            if not any(re.fullmatch(message, line) for message in BUSY):
                return line


def popen(command, env, cwd=PROJECT, **options):
    share_agents(command, env)
    process = Process(
        command,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        cwd=cwd,
        **options,
    )
    STARTED.append(process)
    return process


def stop_started():
    """Gives hotdesk the time to stop its VM, unless it hangs."""
    while STARTED:
        process = STARTED.pop()
        if process.poll() is None:
            process.terminate()
            try:
                process.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                # Its children could keep the pipes open.
                process.wait()


def vm_processes():
    """The only VM on Linux, and what shares its folders. For each one, that is a process that watches, and virtiofsd,
    which comes last."""
    (vm,) = [line.split()[0] for line in processes() if HYPERVISOR in line]
    found = [vm]
    level = [vm]
    for _ in range(2):
        command = ["pgrep", "-P", ",".join(level)]
        level = subprocess.check_output(command, text=True).split()
        found += level
    return found


def processes(cache=CACHE):
    """All processes that belong to VMs of this cache. Their arguments contain its path."""
    lines = subprocess.check_output(["ps", "-axww", "-o", "pid=,command="])
    return [
        line
        for line in lines.decode(errors="replace").splitlines()
        if f"{cache}/" in line
    ]


def is_free(file):
    """Whether nobody has locked it"""
    try:
        fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


def runs(cache=CACHE):
    folder = cache / "runs"
    return [p for p in folder.iterdir() if p.is_dir()] if folder.exists() else []


def wait_until(condition, message):
    end = time.monotonic() + TIMEOUT
    while not condition():
        if time.monotonic() > end:
            raise AssertionError(f"timeout: {message}")
        time.sleep(0.01)


class Screen(pyte.Screen):
    """pyte does not know some sequences for colours and keyboards."""

    def select_graphic_rendition(self, *attributes, private=False):
        if not private:
            super().select_graphic_rendition(*attributes)


class Answers:
    """Between a program and a screen: the alternate screen, and answers to what programs ask their terminal."""

    ALTERNATE = (47, 1047, 1049)
    ESCAPE = re.compile(
        rb"\x1b\[\?(?P<modes>[\d;]+)(?P<state>[hl])|\x1b\[(?P<asked>\??\d+)\$p"
        rb"|\x1b\[0?(?P<name>c)|\x1b (?P<unknown>F)"
    )
    # What may become one of them
    PART = re.compile(rb"\x1b(?: |\[[\d;?$]*)?\Z")

    def __init__(self, screen, stream, is_behind=False):
        """With `is_behind`, it cannot say which screen it shows, and an answer about the cursor never comes."""
        self.screen = screen
        self.stream = stream
        self.is_behind = is_behind
        self.modes = {7, 25}
        self.main = None
        self.rest = b""

    def feed(self, data):
        """Returns what the terminal says."""
        data = self.rest + data
        part = self.PART.search(data)
        self.rest = part[0] if part else b""
        data = data[: len(data) - len(self.rest)]
        answer = b""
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
                answer += f"\x1b[{asked};{state}$y".encode()
            elif found["name"]:
                answer += b"\x1b[?62;22c"
        self.stream.feed(data[end:])
        return b"" if self.is_behind and b"\x1b[6n" in data else answer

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
        **variables,
    ):
        """Only with `answers` is it like a real terminal, which programs can ask something. See also `Answers`."""
        self.raw = b""
        self.status = None
        self.screen = Screen(columns, rows)
        self.stream = pyte.ByteStream(self.screen)
        is_behind = answers == "behind"
        self.answers = Answers(self.screen, self.stream, is_behind) if answers else None
        env = environment(cache, **variables)
        share_agents(arguments, env)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                fcntl.ioctl(
                    0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0)
                )
                command = ["/bin/sh", "-c", self.SHELL, "sh"]
                command += command_line(env, *arguments)
                os.chdir(cwd)
                os.execve("/bin/sh", command, env)
            finally:
                os._exit(127)
        # Otherwise, the VM of a later terminal could keep this one open.
        os.set_inheritable(self.fd, False)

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
        os.write(self.fd, text.encode())

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen.display)

    def wait_for(self, condition, message):
        end = time.monotonic() + TIMEOUT
        while not condition():
            if time.monotonic() > end:
                raise self.failure(f"timeout: {message}")
            # The condition may depend on something else than the screen.
            if not select.select([self.fd], [], [], 0.1)[0]:
                continue
            try:
                data = os.read(self.fd, 65536)
                reason = "nothing more to read"
            except OSError as error:
                data, reason = b"", str(error)
            if not data:
                raise self.failure(f"ended: {message} ({reason}, {self.shell_end()})")
            self.raw += data
            if self.answers:
                if answer := self.answers.feed(data):
                    os.write(self.fd, answer)
            else:
                self.stream.feed(data)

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

    def expect_end(self, status):
        self.expect(f"[exit {status}, settings same]")

    def hotdesk_pid(self):
        """The process ID of hotdesk itself, the only child of the shell."""
        (pid,) = self.children()
        return pid

    def children(self):
        # Without pgrep, which nixpkgs does not have for macOS
        lines = subprocess.check_output(["ps", "-ax", "-o", "pid=,ppid="]).splitlines()
        rows = [map(int, line.split()) for line in lines]
        return [pid for pid, parent in rows if parent == self.pid]


class Test(unittest.TestCase):
    maxDiff = None

    def assert_nothing_left(self, cache=CACHE):
        left = runs(cache), processes(cache)
        # Otherwise, all later tests would fail too.
        for line in left[1]:
            with suppress(ProcessLookupError):
                os.kill(int(line.split()[0]), signal.SIGKILL)
        for folder in left[0]:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertEqual(left, ([], []))

    def setUp(self):
        # Run last, in the opposite order.
        self.addCleanup(self.assert_nothing_left)
        self.addCleanup(stop_started)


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
        for options, cpus, memory in (
            (["--cpus", "2", "--memory", "1G"], 2, 1024),
            ([], 4, 2048),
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
        terminal.wait_for(lambda: "settings same]" in terminal.text(), "no end")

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
        with Terminal("shell", "-c", "vim file") as terminal:
            terminal.expect('"file" [New]')
            os.kill(terminal.hotdesk_pid(), signal.SIGTERM)
            terminal.expect_end(128 + signal.SIGTERM)
            for on, off in (
                (b"\x1b[?1049h", b"\x1b[?1049l"),
                (b"\x1b[?25l", b"\x1b[?25h"),
            ):
                self.assertGreater(terminal.raw.rfind(off), terminal.raw.rfind(on))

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


class Ending(Test):
    def test_signals_at_any_time(self):
        signals = [signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT]
        # Until long after a program runs
        for step in range(24):
            number = signals[step % len(signals)]
            delay = step * 0.025
            with self.subTest(signal=number.name, delay=f"{delay:.3f}"):
                process = start("shell", "-c", "sleep 100")
                time.sleep(delay)
                process.send_signal(number)
                process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, -number)
                self.assert_nothing_left()

    def test_ctrl_c_during_the_start(self):
        for delay in 0.05, 0.15, 0.25:
            with (
                self.subTest(delay=delay),
                Terminal("shell", "-c", "sleep 100") as terminal,
            ):
                time.sleep(delay)
                terminal.send("\x03")
                terminal.expect_end(130)

    def test_ctrl_c_with_a_pipe(self):
        # Everything in the terminal gets this signal, not only hotdesk.
        process = start("shell", "-c", "echo started; sleep 100", process_group=0)
        self.assertEqual(process.stdout.readline(), b"started\n")
        os.killpg(process.pid, signal.SIGINT)
        process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, -signal.SIGINT)

    def test_closed_window(self):
        with Terminal("shell") as terminal:
            terminal.expect("agent@hotdesk")
            terminal.close()
            wait_until(lambda: not runs() and not processes(), "something is left")

    def test_killed_hotdesk_is_cleaned_up_by_the_next(self):
        live = start("shell")
        self.addCleanup(live.communicate)
        live.stdin.write(b"echo ready\n")
        live.stdin.flush()
        self.assertEqual(live.stdout.readline(), b"ready\n")
        killed = start("shell", "-c", "echo started; sleep 100")
        self.assertEqual(killed.stdout.readline(), b"started\n")
        killed.kill()
        killed.wait()
        self.assertEqual(len(runs()), 2)

        self.assertEqual(run("shell", "-c", "true").returncode, 0)
        self.assertEqual(len(runs()), 1)
        vms = [line for line in processes() if HYPERVISOR in line]
        self.assertEqual(len(vms), 1)
        killed.communicate(timeout=TIMEOUT)

        live.stdin.write(b"echo alive\n")
        live.stdin.flush()
        self.assertEqual(live.stdout.readline(), b"alive\n")
        live.stdin.write(b"exit\n")
        live.stdin.close()
        self.assertEqual(live.wait(timeout=TIMEOUT), 0)

    @only_on_macos
    def test_no_vm_survives_a_killed_hotdesk(self):
        killed = start("shell", "-c", "echo started; sleep 100")
        self.assertEqual(killed.stdout.readline(), b"started\n")
        (folder,) = runs()
        # A part of macOS runs the VM, and it locks the disk. hotdesk relies on that to know when it can use the disk.
        with (folder / "root.img").open() as disk:
            with self.assertRaises(BlockingIOError):
                fcntl.flock(disk, fcntl.LOCK_SH | fcntl.LOCK_NB)
            killed.kill()
            killed.wait()
            wait_until(lambda: not processes(), "still there")
            wait_until(lambda: is_free(disk), "the VM is still there")
        killed.communicate(timeout=TIMEOUT)
        self.assertEqual(run("shell", "-c", "true").returncode, 0)

    def test_reused_process_id(self):
        # This process has the ID that a VM had whose hotdesk was killed.
        unrelated = subprocess.Popen(["sleep", "100"])
        self.addCleanup(unrelated.wait)
        self.addCleanup(unrelated.kill)
        dead = CACHE / "runs" / "1"
        dead.mkdir(parents=True)
        (dead / "lock").touch()
        (dead / "vm").write_text(f"{unrelated.pid}\n")
        self.assertEqual(run("shell", "-c", "true").returncode, 0)
        self.assertIsNone(unrelated.poll())

    def test_stopped_vm(self):
        for command, message in (
            ("sudo poweroff -f", b"the VM has stopped"),
            (
                "sudo reboot -f",
                b"the VM was restarted" if IS_MAC else b"the VM has stopped",
            ),
            # These end the connection first. The reason may only be known later.
            ("sudo reboot", b"hotdesk: the "),
            ("sudo pkill sshd", b"hotdesk: the connection to the VM was lost"),
        ):
            with self.subTest(command):
                result = run("shell", "-c", f"{command}; sleep 100")
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertIn(b"did not confirm", result.stderr)

    @manual("a change of the limit for the start of a VM")
    def test_a_vm_that_hangs_at_the_start_is_given_up(self):
        process = start("shell", "-c", "true")
        wait_until(lambda: any((run / "vm").exists() for run in runs()), "no VM")
        (run,) = runs()
        wait_until(lambda: (run / "vm").read_text().strip(), "no process")
        begin = time.monotonic()
        os.kill(int((run / "vm").read_text().split()[0]), signal.SIGSTOP)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 1)
        message = b"the VM was not ready within 20 seconds, it was still "
        self.assertIn(message, stderr)
        # It depends on the computer how far the VM has come by then.
        doing = stderr.split(message)[1]
        steps = b"booting", b"being set up", b"logging the user in"
        self.assertTrue(doing.startswith(steps), stderr)
        self.assertGreater(time.monotonic() - begin, 15)
        self.assertEqual(processes(), [])

    def test_vm_that_does_not_start(self):
        # As with a broken image. Its own kernel command line is needed to find the disk.
        original = Path(os.environ["HOTDESK_E2E_IMAGE"])
        image = ROOT / "broken-image"
        image.mkdir()
        (image / "root.img").symlink_to(original / "root.img")
        cmdline = (original / "cmdline").read_text()
        (image / "cmdline").write_text(
            cmdline.replace("root=/dev/vda", "root=/dev/vdz")
        )
        result = run("shell", env=environment(HOTDESK_IMAGE=image))
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"the VM has crashed", result.stderr)
        self.assertIn(b"Unable to mount root fs", result.stderr)

    def test_impossible_requests(self):
        for arguments, message in (
            (["--memory", "1M", "shell"], b"needs at least"),
            (["--memory", "9000G", "shell"], b"9216000MB of memory is not possible"),
            (["--cpus", "500", "shell"], b"500 CPUs is not possible"),
            # Linux allows less for a single one.
            (["shell", "-c", "true", *["a" * 100_000] * 2], b"arguments are too long"),
        ):
            with self.subTest(message):
                result = run(*arguments)
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)

    def test_ignored_signals_stay_ignored(self):
        # As with nohup
        script = 'trap "" HUP; exec "$0" "$@"'
        program = "echo started; read; exit 4"
        process = popen(
            ["/bin/sh", "-c", script, *HOTDESK, "shell", "-c", program],
            environment(),
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        process.send_signal(signal.SIGHUP)
        time.sleep(0.2)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 4)

    def test_waiting_for_another_hotdesk_can_be_interrupted(self):
        folder = CACHE / "runs"
        folder.mkdir(parents=True, exist_ok=True)
        with open(folder / "lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            process = start("shell")
            time.sleep(0.3)
            self.assertIsNone(process.poll())
            process.send_signal(signal.SIGINT)
            process.communicate(timeout=5)
        self.assertEqual(process.returncode, -signal.SIGINT)

    def test_unusable_folder_for_sockets(self):
        cache = ROOT / ("long" * 20)
        result = run("shell", env=environment(cache))
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"too long for a socket", result.stderr)
        self.assert_nothing_left(cache)


class FirstStart(Test):
    def setUp(self):
        self.cache = Path(tempfile.mkdtemp(prefix="c", dir=ROOT))
        self.addCleanup(shutil.rmtree, self.cache)
        self.addCleanup(self.assert_nothing_left, self.cache)
        self.addCleanup(stop_started)

    def templates(self):
        return sorted(p.suffix for p in (self.cache / "templates").iterdir())

    def test_several_at_once(self):
        started = [start("shell", "-c", "echo ok", cache=self.cache) for _ in range(4)]
        results = [process.communicate(timeout=TIMEOUT) for process in started]
        self.assertEqual([stdout for stdout, _ in results], [b"ok\n"] * 4)
        self.assertEqual(sum(b"preparing" in stderr for _, stderr in results), 1)
        self.assertEqual(self.templates(), ["", ".img"])

    def test_interrupted(self):
        for number in signal.SIGTERM, signal.SIGKILL:
            process = start("shell", "-c", "true", cache=self.cache)
            process.line()
            time.sleep(0.05)
            process.send_signal(number)
            process.communicate(timeout=TIMEOUT)
            self.assertEqual(process.returncode, -number)
        self.assertNotIn(".img", self.templates())
        self.assertEqual(
            run("shell", "-c", "true", env=environment(self.cache)).returncode, 0
        )
        self.assertEqual(self.templates(), ["", ".img"])


class VendorServer(ThreadingHTTPServer):
    """Stands in for the server of an agent's vendor."""

    def __init__(self, folder):
        self.folder = folder
        self.asked = []
        # Answers to the programs start, but do not go on before this is set.
        self.go_on = threading.Event()
        self.go_on.set()
        # Until then, a little comes all the time.
        self.is_slow = False
        super().__init__(("127.0.0.1", 0), self.Handler)
        self.url = f"http://127.0.0.1:{self.server_port}"
        threading.Thread(target=self.serve_forever, daemon=True).start()

    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *arguments):
            super().__init__(*arguments, directory=arguments[2].folder)

        def log_message(self, *_):
            """Would disturb the output of the tests."""

        def do_GET(self):
            self.server.asked.append(self.path)
            super().do_GET()

        def copyfile(self, source, outputfile):
            if self.path.endswith((".zst", ".gz", ".deb")):
                outputfile.write(source.read(10))
                outputfile.flush()
                with suppress(ConnectionError):
                    while self.server.is_slow and not self.server.go_on.wait(0.3):
                        outputfile.write(source.read(1))
                        outputfile.flush()
                self.server.go_on.wait(TIMEOUT)
            # hotdesk may have given up.
            with suppress(ConnectionError):
                super().copyfile(source, outputfile)

    def stop(self):
        self.go_on.set()
        self.shutdown()
        self.server_close()


def install_claude():
    """Installs the real Claude once for all tests, in the way in which hotdesk updates it."""
    server = VendorServer(VENDOR / "site")
    try:
        install_from(server.url, VENDOR / "key.asc", ONLY_LOCAL)
    finally:
        server.stop()


def install_from(url, key, prefix=()):
    tools = Path(os.environ["HOTDESK_E2E_TOOLS"])
    subprocess.run(
        [
            *(*prefix, tools / "hotdesk-update-agent"),
            *("claude", "latest", AGENTS),
            *(tools / "mke2fs", url, key),
            *(tools / "curl", tools / "zstd", tools / "sqv"),
        ],
        check=True,
    )
    version = (AGENTS / "claude-latest").read_text().split("\n")[1]
    print(f"Claude Code {version}", file=sys.stderr)


def publish_antigravity(site, server, version, archive, **changes):
    """Makes this version the newest one on a server, with an archive that is already there."""
    with (site / archive).open("rb") as file:
        checksum = hashlib.file_digest(file, "sha512").hexdigest()
    manifest = {"version": version, "url": f"{server}/{archive}", "sha512": checksum}
    (site / "manifests").mkdir(exist_ok=True)
    for platform_name in "arm64", "amd64":
        file = site / f"manifests/linux_{platform_name}.json"
        file.write_text(json.dumps(manifest | changes))


def install_antigravity():
    """The same for the real Antigravity."""
    site = ROOT / "antigravity-site"
    site.mkdir()
    (site / "cli.tar.gz").symlink_to(ANTIGRAVITY)
    server = VendorServer(site)
    version = os.environ["HOTDESK_E2E_ANTIGRAVITY_VERSION"]
    publish_antigravity(site, server.url, version, "cli.tar.gz")
    tools = Path(os.environ["HOTDESK_E2E_TOOLS"])
    try:
        subprocess.run(
            [
                *(*ONLY_LOCAL, tools / "hotdesk-update-agent"),
                *("antigravity", "latest", AGENTS),
                *(tools / "mke2fs", server.url, tools / "curl", tools / "zstd"),
            ],
            check=True,
        )
    finally:
        server.stop()
    print(f"Antigravity {version}", file=sys.stderr)


class Isolation(Test):
    def test_nothing_is_written_to_the_home_folder(self):
        # Only covers programs that find it through HOME. ssh asks the system instead, so this
        # does not show that it leaves the real ~/.ssh alone.
        run("shell", "-c", "true")
        self.assertEqual(list(HOME.iterdir()), [])

    def test_the_ssh_agent_is_not_used(self):
        # The VM accepts the login without a key, so ssh has no reason to ask for one. This
        # notices if the agent is passed on to the VM.
        run("shell", "-c", "timeout 5 ssh-add -l")
        # A connection would wait here, even after its other end was closed.
        with self.assertRaises(BlockingIOError):
            AGENT.accept()

    def test_nothing_of_the_host_is_visible(self):
        environment_in_vm = run("shell", "-c", "cd; unset OLDPWD; env").stdout.decode()
        self.assertNotIn(str(ROOT), environment_in_vm)
        self.assertNotIn("SSH_AUTH_SOCK", environment_in_vm)
        # No network card, only the way to the proxy
        devices = run("shell", "-c", "ls /sys/class/net").stdout
        self.assertEqual(devices, b"lo\ntun0\n")


class Network(Test):
    """The servers are on the host, and only listen on its own local address."""

    # Asks the DNS for the address of a name, without /etc/hosts and without understanding the name.
    LOOKUP = r"""
        lookup() {
            perl -MIO::Socket::INET -e '
                my $s = IO::Socket::INET->new(Proto => "udp", PeerAddr => "198.51.100.2:53") or die;
                my $name = join "", map { pack "C/a*", $_ } split /\./, $ARGV[0];
                print $s pack("n6", 1, 256, 1, 0, 0, 0) . "$name\0" . pack("n2", 1, 1);
                alarm 10;
                sysread $s, my $answer, 512;
                # One answer, at the end
                print join(".", unpack "C4", substr $answer, -4), "\n"
                    if unpack("x6 n", $answer) == 1' "$1"
        }
    """
    # Programs that do not know the proxy also have to reach servers on the host. "localhost" always
    # is the VM, but the host takes "127.1" for its own address, and for the VM's DNS it is a name.
    # $ip becomes the address that the VM has invented for it.
    TUNNEL = f"""{LOOKUP}
        ip=$(lookup 127.1)
    """
    # curl would not use the proxy for this name.
    PROXY = 'curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY"'

    # Connects to an address, sends "hello", stops sending, and prints the answer. With a port as the
    # second argument, the address is that of the proxy, and the port belongs to a server on the host.
    HALF_CLOSE = """
        use IO::Socket::INET;
        my ($address, $port) = @ARGV;
        my $s = IO::Socket::INET->new($address) or die "connect: $@";
        if ($port) {
            print $s "CONNECT localhost:$port HTTP/1.1\r\n\r\n"; $s->flush;
            while (<$s>) { last if /^\r/ }
        }
        print $s "hello"; $s->flush; $s->shutdown(1);
        print while <$s>;
    """

    @classmethod
    def setUpClass(cls):
        # Prepares the disk, which hotdesk mentions.
        run("shell", "-c", "true")

    def script(self, script, *arguments, env=None):
        command = ["shell", "-ec", script, "sh", *map(str, arguments)]
        result = run(*command, env=env)
        self.assertEqual(result.returncode, 0, (result.stdout, result.stderr))
        return result.stdout.decode()

    def server(self, handle):
        """Handles each connection in a thread, and returns the port."""
        listener = socket.create_server(("127.0.0.1", 0), backlog=128)
        self.addCleanup(listener.close)

        def accept():
            while True:
                try:
                    connection = listener.accept()[0]
                except OSError:
                    return
                threading.Thread(target=handle, args=(connection,), daemon=True).start()

        threading.Thread(target=accept, daemon=True).start()
        return listener.getsockname()[1]

    def files(self, folder):
        """Serves a folder over HTTP. The end of the connection is the end of a file."""

        class Handler(SimpleHTTPRequestHandler):
            def log_message(self, *_):
                pass

        class Server(ThreadingHTTPServer):
            # Otherwise, only 5 connections can wait.
            request_queue_size = 128

        server = Server(("127.0.0.1", 0), partial(Handler, directory=folder))
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server.server_port

    def folder(self):
        folder = Path(tempfile.mkdtemp(dir=ROOT))
        self.addCleanup(shutil.rmtree, folder)
        (folder / "file").write_text("from the host\n")
        return folder

    def test_programs_with_and_without_support_for_the_proxy(self):
        port = self.files(self.folder())
        # The first command already needs the network.
        output = self.script(
            f"""{self.TUNNEL}
            curl -sS "http://$ip:$1/file"
            sudo curl -sS "http://$ip:$1/file"
            {self.PROXY} "http://localhost:$1/file"
            {self.PROXY} "http://127.0.0.1:$1/file"
            """,
            port,
        )
        self.assertEqual(output, "from the host\n" * 4)

    def test_git_ssh_and_nix(self):
        folder = self.folder()
        env = environment()
        git = partial(subprocess.run, check=True, env=env, capture_output=True)
        git(["git", "init", "-q", "-b", "main", folder / "work"])
        (folder / "work/file").write_text("from a repository\n")
        git(["git", "-C", folder / "work", "add", "."])
        git(["git", "-C", folder / "work", "commit", "-q", "-m", "x"])
        git(["git", "clone", "-q", "--bare", folder / "work", folder / "bare"])
        git(["git", "-C", folder / "bare", "update-server-info"])
        port = self.files(folder)

        greetings = []

        def greet(connection):
            connection.sendall(b"SSH-2.0-test\r\n")
            greetings.append(connection.recv(8))
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            cd
            git clone -q "http://$ip:$1/bare" clone
            cat clone/file
            ssh -o BatchMode=yes -p "$2" "$ip" 2> /dev/null || true
            # The daemon loads it.
            hash=$(printf 'from the host\\n' | sha256sum | cut -d ' ' -f 1)
            cat "$(nix-build --no-out-link -E "import <nix/fetchurl.nix> {{
                url = \\"http://$ip:$1/file\\"; sha256 = \\"$hash\\"; }}" 2> /dev/null)"
            """,
            port,
            self.server(greet),
        )
        self.assertEqual(output, "from a repository\nfrom the host\n")
        self.assertEqual(greetings, [b"SSH-2.0-"])

    def test_reasons_for_failures(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            unused = server.getsockname()[1]
        output = self.script(
            """
            for host in "localhost:$1" does-not-exist.invalid:1; do
                printf 'CONNECT %s HTTP/1.1\\r\\n\\r\\n' "$host" |
                    socat -t 30 - TCP:127.0.0.1:1080 | head -1
            done
            """,
            unused,
        )
        refused, unknown = output.splitlines()
        self.assertRegex(refused, "^HTTP/1.1 502 .*refused")
        self.assertRegex(unknown, "^HTTP/1.1 502 .*lookup")

    def test_each_side_can_finish_first(self):
        def answer_late(connection):
            data = b""
            while part := connection.recv(100):
                data += part
            time.sleep(2)
            connection.sendall(data + b" to you\n")
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            perl -e "$1" "$ip:$2"
            perl -e "$1" 127.0.0.1:1080 "$2"
            """,
            self.HALF_CLOSE,
            self.server(answer_late),
        )
        self.assertEqual(output, "hello to you\n" * 2)

    # Connects like HALF_CLOSE. Sends its input and stops sending. At the same time, it prints what comes
    # back until the other side has finished too. It never gives up.
    PIPE = r"""
        use IO::Socket::INET;
        my ($address, $port) = @ARGV;
        my $s = IO::Socket::INET->new($address) or die "connect: $@";
        if ($port) {
            syswrite $s, "CONNECT localhost:$port HTTP/1.1\r\n\r\n";
            my $header = "";
            until ($header =~ /\r\n\r\n/) { sysread $s, $header, 1, length $header or die }
        }
        sub copy {
            my ($from, $to) = @_;
            while (sysread $from, my $data, 65536) { print $to $data or die "write: $!" }
            $to->flush;
        }
        if (my $child = fork) { copy(*STDIN, $s); $s->shutdown(1); waitpid $child, 0; exit $? >> 8 }
        copy($s, *STDOUT);
    """

    @manual(
        "a change in how the proxy or the tunnel passes on data, or a new hypervisor"
    )
    def test_much_data_in_both_directions(self):
        delays = []

        def echo(connection):
            last = time.monotonic()
            while part := connection.recv(1 << 16):
                connection.sendall(part)
                last = time.monotonic()
            delays.append(time.monotonic() - last)
            connection.close()

        data = os.urandom(50_000_000)
        port = self.server(echo)
        for command in (
            f'{self.TUNNEL} perl -e "$1" "$ip:$2"',
            'perl -e "$1" 127.0.0.1:1080 "$2"',
        ):
            with self.subTest(command):
                arguments = ["-ec", command, "sh", self.PIPE, str(port)]
                result = run("shell", *arguments, stdin=data)
                self.assertEqual(result.stderr, b"")
                self.assertTrue(result.stdout == data)
        # The end must not wait for a timeout anywhere.
        self.assertEqual([delay for delay in delays if delay > 2], [])

    def test_the_end_of_an_upload_arrives(self):
        """macOS can forget it if data is still on the way. The answer depends on it."""

        def count(connection):
            size = 0
            while part := connection.recv(1 << 16):
                size += len(part)
            connection.sendall(b"%d\n" % size)
            connection.close()

        sizes = [1, 20_000, 100_000, 1_000_000, 20_000_000]
        output = self.script(
            f"""{self.TUNNEL}
            for size in {" ".join(map(str, sizes))}; do
                head -c "$size" /dev/zero | timeout 5 perl -e "$1" "$ip:$2"
                head -c "$size" /dev/zero | timeout 5 perl -e "$1" 127.0.0.1:1080 "$2"
            done
            """,
            self.PIPE,
            self.server(count),
        )
        self.assertEqual(output, "".join(f"{size}\n" * 2 for size in sizes))

    # Connects to servers on the host through the proxy.
    CONNECT = r"""
        use IO::Socket::INET;
        $| = 1;
        sub connection {
            my $s = IO::Socket::INET->new("127.0.0.1:1080") or die "connect: $@";
            syswrite $s, "CONNECT localhost:$_[0] HTTP/1.1\r\n\r\n";
            my $header = "";
            until ($header =~ /\r\n\r\n/) { sysread $s, $header, 1, length $header or die }
            $s
        }
    """

    def test_everything_arrives_after_the_other_side_has_finished(self):
        """The last one to send closes the connection at once. macOS can drop what is still on the way."""

        # They run at the same time, so a small upload can overtake a large one.
        sizes = sorted([1, 20_000, 1_000_000, 20_000_000] * 5)
        uploads = queue.Queue()

        def count(connection):
            connection.shutdown(socket.SHUT_WR)
            size = 0
            while part := connection.recv(1 << 16):
                size += len(part)
            uploads.put(size)
            connection.close()

        def send(connection):
            size = b""
            while part := connection.recv(100):
                size += part
            connection.sendall(bytes(int(size)))
            connection.close()

        upload = r"""
            my ($port, @sizes) = @ARGV;
            for my $size (@sizes) {
                my $s = connection($port);
                sysread $s, my $data, 1 and die "not the end";
                print $s "x" x $size or die "write: $!";
                close $s or die "close: $!";
            }
        """
        download = r"""
            my ($port, @sizes) = @ARGV;
            for my $size (@sizes) {
                my $s = connection($port);
                syswrite $s, $size;
                $s->shutdown(1);
                # Until the server has finished
                select undef, undef, undef, 0.1;
                my ($sum, $length) = 0;
                $sum += $length while $length = sysread $s, my $data, 65536;
                print defined $length ? "$sum\n" : "$sum and $!\n";
            }
        """
        run_perl = 'perl -e "$@"'
        self.script(run_perl, self.CONNECT + upload, self.server(count), *sizes)
        self.assertEqual(sorted(uploads.get(timeout=30) for _ in sizes), sizes)
        output = self.script(
            run_perl, self.CONNECT + download, self.server(send), *sizes
        )
        self.assertEqual(output.split("\n"), [*map(str, sizes), ""])

    def test_a_connection_that_is_cut_off_does_not_look_complete(self):
        """The program that passes on connections crashes, more often than systemd allows by default."""
        ends = queue.Queue()

        def receive(connection):
            connection.sendall(b"some")
            try:
                while connection.recv(100):
                    pass
                ends.put("complete")
            except ConnectionResetError:
                ends.put("reset")
            connection.close()

        crash = r"""
            for (1 .. 12) {
                my $s = connection($ARGV[0]);
                sysread $s, my $data, 4;
                syswrite $s, "some";
                my @old = split " ", `pgrep -f ^/usr/lib/hotdesk/bridge`;
                system "sudo", "pkill", "-9", "-f", "^/usr/lib/hotdesk/bridge" and die;
                # pkill does not wait for the end. Until then, the old one can still accept the next connection.
                select undef, undef, undef, 0.01 while grep { -e "/proc/$_" } @old;
            }
        """
        output = self.script(
            f"""perl -e "$1" "$2"
            {self.PROXY} "http://127.0.0.1:$3/file"
            """,
            self.CONNECT + crash,
            self.server(receive),
            self.files(self.folder()),
        )
        self.assertEqual(output, "from the host\n")
        self.assertEqual([ends.get(timeout=30) for _ in range(12)], ["reset"] * 12)

    def test_a_server_that_is_gone_ends_an_upload(self):
        def reset(connection):
            connection.recv(100_000)
            linger = struct.pack("ii", 1, 0)
            connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, linger)
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            for address in "$ip:$2" 127.0.0.1:1080; do
                perl -e "$1" "$address" "$2" < /dev/zero 2> /dev/null || echo failed &
            done
            wait
            """,
            self.PIPE,
            self.server(reset),
        )
        self.assertEqual(output, "failed\nfailed\n")

    @manual(
        "a change of how the proxy or the tunnel accepts and limits connections, or a new hypervisor"
    )
    def test_too_many_connections_and_nonsense(self):
        # The second group goes around the limit in the VM. The session itself goes on, and once they
        # are gone, everything works again.
        output = self.script(
            f"""
            perl -e 'use IO::Socket::INET; use IO::Select;
                my @later = map {{ IO::Socket::INET->new("127.0.0.1:1080") or die "$_: $@" }} 1 .. 950;
                print $_ "GET / HTTP/1.1\\r\\n\\r\\n" for @later;
                sub answers {{ for (@_) {{ sysread $_, my $answer, 1 or die "no answer" }} }}
                # The host waits for the end of those that it has refused, so they still count.
                my @first = splice @later, 0, 900;
                answers(@first);
                print "open\\n";
                print "too many\\n" if IO::Select->new(@later)->can_read(0.5);
                @first = ();
                answers(@later)'
            {self.PROXY} "http://127.0.0.1:$1/file"
            for i in $(seq 1300); do
                socat -u VSOCK-CONNECT:2:1080 /dev/null 2> /dev/null &
            done
            sleep 3
            echo waiting
            kill $(jobs -p) 2> /dev/null || true
            wait
            for i in 1 2 3 4 5; do
                head -c 200000 /dev/urandom | socat - VSOCK-CONNECT:2:1080 > /dev/null 2>&1 || true
            done
            {self.PROXY} --retry 5 --retry-all-errors "http://127.0.0.1:$1/file"
            """,
            self.files(self.folder()),
        )
        self.assertEqual(output, "open\nfrom the host\nwaiting\nfrom the host\n")

    def test_nothing_else_is_reachable(self):
        output = self.script(
            """
            # Servers in the VM, without those for the tunnel itself
            ss -Hltn | awk '$4 !~ /^(198\\.51\\.100\\.1|\\[fdfe:)/ { print $4 }'
            sudo sh -c '
                for port in $(seq 1 1200) 2375 3000 5000 5432 8000 8080 9000; do
                    ! socat -T 1 -u /dev/null "VSOCK-CONNECT:2:$port" 2> /dev/null || echo "$port"
                done
                systemctl stop hotdesk-tunnel
                ! curl -s --noproxy "*" --connect-timeout 2 http://192.0.2.1 || echo reached'
            """
        )
        # The proxy, and where the host waits for connections to ports of the VM that it has asked for. It closes
        # all others, see PortsWithServers.test_the_vm_cannot_use_it.
        self.assertEqual(output, "127.0.0.1:1080\n1080\n1082\n")

    LOCAL = """
        perl -MIO::Socket::INET -e '
            my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0],
                Listen => 5, ReuseAddr => 1) or die;
            open my $ready, ">", "/tmp/ready";
            while (my $c = $s->accept) {
                <$c>; print $c "HTTP/1.0 200 OK\\r\\n\\r\\nfrom the VM\\n"; close $c }' "$1" &
        until [ -e /tmp/ready ]; do sleep 0.01; done
        curl -sS "http://localhost:$1/"
        curl -sS "http://hotdesk:$1/"
        getent hosts app.localhost || echo no address
        kill $!
        lookup localhost
    """

    def test_localhost_is_the_vm(self):
        port = self.files(self.folder())
        output = self.script(self.LOOKUP + self.LOCAL, port)
        self.assertEqual(output, "from the VM\nfrom the VM\nno address\n127.0.0.1\n")

    def test_an_early_answer_arrives(self):
        # The server closes the connection, although the client still sends and only reads later.
        def refuse(connection):
            connection.recv(1000)
            connection.sendall(b"x" * 50_000)
            connection.close()

        client = """
            my $s = IO::Socket::INET->new($ARGV[0]) or die "connect: $@";
            $SIG{PIPE} = "IGNORE";
            if ($ARGV[1]) {
                print $s "CONNECT localhost:$ARGV[1] HTTP/1.1\r\n\r\n"; $s->flush;
                while (<$s>) { last if /^\r/ }
            }
            for (1 .. 50) { print $s "y" x 100_000 or last }
            sleep 1;
            my $answer = join "", <$s>;
            print length $answer, "\n";
        """
        output = self.script(
            f"""{self.TUNNEL}
            perl -MIO::Socket::INET -e "$1" "$ip:$2"
            perl -MIO::Socket::INET -e "$1" 127.0.0.1:1080 "$2"
            """,
            client,
            self.server(refuse),
        )
        self.assertEqual(output, "50000\n" * 2)

    def test_a_proxy_of_the_host_is_not_used(self):
        port = self.files(self.folder())
        script = f'echo $https_proxy; {self.PROXY} "http://127.0.0.1:$1/file"'
        env = environment(HTTPS_PROXY="http://127.0.0.1:1", all_proxy="socks5://x")
        result = run("shell", "-ec", script, "sh", str(port), env=env)
        self.assertEqual(result.stdout, b"http://127.0.0.1:1080\nfrom the host\n")
        self.assertRegex(result.stderr, b"(HTTPS_PROXY|all_proxy) is not used")

    def test_connections_end_with_the_session(self):
        ended = threading.Event()

        def wait(connection):
            connection.sendall(b"connected\n")
            connection.recv(1)
            ended.set()

        script = f"""{self.TUNNEL}
            nohup socat "TCP4:$ip:$1" "OPEN:/tmp/out,creat" > /dev/null 2>&1 &
            until grep -s connected /tmp/out; do sleep 0.01; done
        """
        self.assertEqual(self.script(script, self.server(wait)), "connected\n")
        self.assertTrue(ended.wait(10))


class ProjectTest(Test):
    """Each test has an empty folder for its projects, with a name that needs quoting."""

    # Options with which these tests open a shell. Without a profile, it knows nothing about Claude.
    PROFILE = ()

    @classmethod
    def setUpClass(cls):
        # Prepares the disk, which hotdesk mentions.
        run("shell", "-c", "true")

    def setUp(self):
        super().setUp()
        folder = Path(tempfile.mkdtemp(prefix='it\'s, "a" [tëst] ', dir=ROOT))
        # Read-only files of Git would be in the way on some systems.
        self.addCleanup(shutil.rmtree, folder)
        self.root = folder

    def folder(self, name):
        folder = self.root / name
        folder.mkdir(parents=True)
        return folder

    def script(self, script, *arguments, cwd, options=(), env=None):
        """Runs a script in a VM, which has to succeed, and returns its output."""
        command = ["shell", "-ec", script, "sh", *map(str, arguments)]
        result = run(*self.PROFILE, *options, *command, cwd=cwd, env=env)
        self.assertEqual((result.returncode, result.stderr), (0, b""), result.stdout)
        return result.stdout.decode()

    def assert_refused(self, message, *options, cwd, env=None):
        command = ("shell", "-c", "echo started")
        result = run(*self.PROFILE, *options, *command, cwd=cwd, env=env)
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn(message, result.stderr.decode())

    def snapshot(self):
        return {
            str(path.relative_to(self.root)): (
                path.lstat().st_mode,
                path.lstat().st_mtime_ns,
                os.readlink(path)
                if path.is_symlink()
                else path.read_bytes()
                if path.is_file()
                else sorted(os.listdir(path)),
            )
            for path in [self.root, *self.root.rglob("*")]
        }

    def tools_without_hypervisor(self):
        """A folder with the programs that hotdesk runs on the host, for a test that adds its own hypervisor."""
        tools = self.folder("tools")
        for tool in Path(os.environ["HOTDESK_E2E_TOOLS"]).iterdir():
            if tool.name != HYPERVISOR:
                (tools / tool.name).symlink_to(tool)
        return tools

    def tools_after(self, scripts):
        """Tools that run a script for the shell first, by the name of the program."""
        tools = self.tools_without_hypervisor()
        for name in {HYPERVISOR, *scripts}:
            original = (Path(os.environ["HOTDESK_E2E_TOOLS"]) / name).resolve()
            (tools / name).unlink(missing_ok=True)
            (tools / name).write_text(
                f'#!/bin/sh\n{scripts.get(name, "")}\nexec {original} "$@"\n'
            )
            (tools / name).chmod(0o755)
        self.addCleanup(shutil.rmtree, tools, ignore_errors=True)
        return tools

    def tools_with_a_stuck_vm(self):
        """Tools whose VMs seem to survive when they are killed, and a function that ends what is left of them.

        No program can resist that, so this leaves a process behind that hotdesk does not know. It holds the VM's lock,
        like a process that the system cannot end."""
        tools = self.tools_without_hypervisor()
        original = Path(os.environ["HOTDESK_E2E_TOOLS"]) / HYPERVISOR
        left = self.root / "left"
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case " $* " in *"/runs/"*)
                # Some shells replace the input of what runs in the background.
                exec 3<&0
                sleep 1000 <&3 > /dev/null 2>&1 &
                exec 3<&-
                echo $! >> {shlex.quote(str(left))}
            esac
            exec {original} "$@"
        """)
        (tools / HYPERVISOR).chmod(0o755)

        def end():
            if left.exists():
                for pid in left.read_text().split():
                    os.kill(int(pid), signal.SIGKILL)
                left.unlink()

        self.addCleanup(end)
        return tools, end

    def tools_without_rosetta(self):
        """The tools of hotdesk on a computer without Rosetta, which every Linux computer is."""
        if not IS_MAC:
            return Path(os.environ["HOTDESK_E2E_TOOLS"])
        tools = self.tools_without_hypervisor()
        original = Path(os.environ["HOTDESK_E2E_TOOLS"]) / HYPERVISOR
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case "$1" in check-translator)
                echo {shlex.quote(WITHOUT_ROSETTA)} >&2
                exit 1
            esac
            exec {original} "$@"
        """)
        (tools / HYPERVISOR).chmod(0o755)
        return tools

    def git(self, *arguments, cwd):
        """Runs Git on the host."""
        output = subprocess.run(
            ["git", *map(str, arguments)],
            cwd=cwd,
            env=environment(),
            check=True,
            capture_output=True,
        )
        return output.stdout.decode().strip()

    def repository(self, name="main"):
        folder = self.folder(name)
        self.git("init", "-q", "-b", "main", cwd=folder)
        (folder / "file").write_text("first\n")
        self.git("add", ".", cwd=folder)
        self.git("commit", "-q", "-m", "first", cwd=folder)
        return folder

    def many_worktrees(self, main, count):
        """As Git would create them, but much faster"""
        for number in range(count):
            folder = self.folder(f"trees/{number}")
            entry = main / f".git/worktrees/{number}"
            entry.mkdir(parents=True)
            (entry / "gitdir").write_text(f"{folder}/.git\n")
            (entry / "commondir").write_text("../..\n")
            (entry / "HEAD").write_text("ref: refs/heads/main\n")
            (folder / ".git").write_text(f"gitdir: {entry}\n")

    def worktree(self, repository, name):
        folder = self.root / name
        branch = name.replace("/", "-")
        self.git("worktree", "add", "-q", "-b", branch, folder, cwd=repository)
        return folder


class SharingProcesses(ProjectTest):
    """On Linux, a process shares each folder with the VM, and one shares all other worktrees."""

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.worktree(self.main, "other")

    def start(self):
        session = start("shell", "-c", "echo started; sleep 100", cwd=self.main)
        self.assertEqual(session.stdout.readline(), b"started\n")
        return session

    @only_on_linux
    def test_nothing_survives_a_killed_hotdesk(self):
        killed = self.start()
        vm, *others = vm_processes()
        # Two for each device
        self.assertEqual(len(others), 6)
        killed.kill()
        killed.communicate(timeout=TIMEOUT)
        for pid in vm, *others:
            wait_until(lambda pid=pid: not Path("/proc", pid).exists(), "still there")
        self.assertEqual(run("shell", "-c", "true").returncode, 0)

    @only_on_linux
    def test_folders_that_are_no_longer_shared_end_the_session(self):
        for is_group, name in (False, "/.+"), (True, "the other worktrees"):
            with self.subTest(name):
                session = self.start()
                for watcher in vm_processes()[1:4]:
                    arguments = Path("/proc", watcher, "cmdline").read_bytes()
                    if (b"group" in arguments.split(b"\0")) == is_group:
                        break
                command = ["pgrep", "-P", watcher]
                os.kill(int(subprocess.check_output(command)), signal.SIGKILL)
                _, errors = session.communicate(timeout=TIMEOUT)
                self.assertEqual(session.returncode, 1)
                message = f"the program that shares {name} with the VM has failed"
                self.assertRegex(errors.decode(), message)


class Folders(ProjectTest):
    def test_the_project_is_live_at_the_same_path(self):
        project = self.repository("project")
        (project / "sub").mkdir()
        self.folder("neighbour")
        (self.root / "link").symlink_to(project)
        link = self.root / "link/sub"
        script = (
            "pwd; cat ../file; mkdir ../new; echo from the VM > ../new/file; ls ../.."
        )
        result = run("shell", "-c", script, cwd=link, env=environment(PWD=link))
        self.assertEqual(result.stdout.decode(), f"{project}/sub\nfirst\nproject\n")
        self.assertEqual(result.stderr.decode(), f"hotdesk: the project is {project}\n")
        self.assertEqual((project / "new/file").read_text(), "from the VM\n")
        # The links that lead to the folder were deleted, but not the folder.
        self.assertEqual((project / "file").read_text(), "first\n")

    def test_outside_of_git_only_the_current_folder_is_the_project(self):
        parent = self.folder("parent")
        folder = self.folder("parent/sub")
        (parent / "file").touch()
        script = "ls -A ..; git init -q; git commit -q --allow-empty -m new; git log --format=%an"
        self.assertEqual(self.script(script, cwd=folder), "sub\nGlobal\n")

    def test_the_agent_owns_everything(self):
        project = self.repository()
        # At once, before anything that the setup did as root is forgotten
        self.script(
            "touch new; chmod 600 file; mkdir a; touch a/b; rm file", cwd=project
        )
        self.script(
            "sudo ls -laR . > /dev/null; git status > /dev/null; echo x > new; touch a/c",
            cwd=project,
        )

    # What root in the VM can try with the folder $1 and what is in it. Nothing may succeed.
    TRY = """
        cd /
        attack() {
            for command in 'echo x > "$0/file"' 'echo x >> "$0/file"' 'touch "$0/new"' \
                'mkdir "$0/new"' 'rm -f "$0/file"' 'mv "$0/file" "$0/new"' \
                'ln "$0/file" "$0/new"' 'ln -s x "$0/new"' 'chmod 777 "$0/file"' \
                'truncate -s 0 "$0/file"' 'touch -d 2001-01-01 "$0/file"' 'rmdir "$0/empty"'
            do
                ! sh -c "$command" "$1" 2> /dev/null || echo "succeeded: $command in $1"
            done
        }
    """

    # The same if the folder is a device of its own
    ATTACK = f"""{TRY}
        tag=$(awk -v ORS= '$3 == "virtiofs" && $4 ~ /^ro/ {{ print $1 }}' /proc/mounts)
        attack "$1"
        mount -o remount,rw "$1"
        attack "$1"
        mkdir /other /bind
        mount -t virtiofs -o rw "$tag" /other
        attack /other
        mount --bind "$1" /bind
        mount -o remount,rw,bind /bind
        attack /bind
        umount /bind "$1"
        mount -t virtiofs -o rw "$tag" "$1"
        attack "$1"
    """

    def test_root_cannot_write_to_a_read_only_folder(self):
        folder = self.folder("read only")
        (folder / "file").write_text("content")
        (folder / "empty").mkdir()
        before = [(p.name, p.stat()) for p in sorted(folder.iterdir())]
        output = self.script(
            'cat "$2/file"; sudo sh -c "$1" sh "$2"',
            self.ATTACK,
            folder,
            cwd=self.folder("project"),
            options=["--add-dir", f"{folder}:ro"],
        )
        self.assertEqual(output, "content")
        after = [(p.name, p.stat()) for p in sorted(folder.iterdir())]
        self.assertEqual(
            [(name, s.st_mode, s.st_size, s.st_mtime_ns) for name, s in after],
            [(name, s.st_mode, s.st_size, s.st_mtime_ns) for name, s in before],
        )

    def test_a_folder_replaced_during_the_start_is_not_followed(self):
        # From before hotdesk looks at it until the VM starts, also on a busy computer
        self.replace_during_the_start(1, 2, 4, 8, 19)

    @manual("a change of how folders are checked or shared at the start")
    def test_a_folder_replaced_at_any_moment_of_the_start_is_not_followed(self):
        self.replace_during_the_start(*range(20))

    def replace_during_the_start(self, *steps):
        """As an agent could do in a VM that already runs"""
        project = self.folder("outer/project")
        kept, secret = self.root / "outer/kept", self.folder("secret")
        (project / "file").write_text("right")
        (secret / "file").write_text("secret")
        outputs = []
        for step in steps:
            process = start("shell", "-c", 'cat "$1/file"', "sh", project, cwd=project)
            time.sleep(step * 0.004)
            project.rename(kept)
            project.symlink_to(secret)
            output, _ = process.communicate(timeout=TIMEOUT)
            outputs.append(output)
            project.unlink()
            kept.rename(project)
        self.assertNotIn(b"secret", outputs)
        self.assertIn(b"right", outputs)

    def test_everything_that_programs_do_with_files_works(self):
        project = self.repository()
        output = self.script(
            """
            mkdir -p a/deep b; echo one > a/deep/file; mv a/deep b/moved; mv b/moved/file file2
            ln file2 hard; ln -s file2 soft; mkfifo pipe; echo two >> soft; truncate -s 4 hard
            touch -d 2001-01-01 b; chmod 700 b; mv -T b c; cp -r c d; rm -r d; cat file2; stat -c %h file2
            sed -i s/one/three/ file2; cat file2 hard
            git add file2; git -c user.name=x -c user.email=x commit -qm test; git gc -q; git status --short
            """,
            cwd=project,
        )
        self.assertEqual(output, "one\n2\nthree\none\n?? hard\n?? soft\n")
        self.assertEqual((project / "c").stat().st_mode & 0o777, 0o700)
        self.git("fsck", cwd=project)

    @only_on_linux
    def test_root_in_the_vm_cannot_leave_a_folder(self):
        for access in "rw", "ro":
            with self.subTest(access=access):
                self.leave_a_folder(self.folder(access), access)

    def leave_a_folder(self, home, access):
        project = home / "project"
        for name in ".ssh", "readonly", "project/sub":
            (home / name).mkdir(parents=True)
        for name in (
            ".ssh/id",
            ".bashrc",
            "readonly/file",
            "project/evil",
            "project/mine",
        ):
            (home / name).write_text(name)

        def outside():
            files = [
                path for path in home.rglob("*") if not path.is_relative_to(project)
            ]
            return {path: path.is_dir() or path.read_text() for path in files}

        before = outside()
        # Like hotdesk does it, but with another program instead of the hypervisor. The shell takes the place of
        # hotdesk, because the tests have rights in their network that keep others from seeing their files.
        tools, path = Path(os.environ["HOTDESK_E2E_TOOLS"]), ROOT / f"{access}.sock"
        script = """
            exec 9< "$3"
            "$1/hotdesk-start-vm" vm $$ "$1/virtiofsd" "$2" /proc/$$/fd/9/. "$4" -- sleep 100 &
            wait
        """
        vm = subprocess.Popen(
            ["bash", "-c", script, "bash", tools, path, project, access],
            stderr=subprocess.DEVNULL,
        )
        self.addCleanup(vm.wait)
        self.addCleanup(vm.kill)
        client = Virtiofs(path)
        self.addCleanup(client.close)

        mine, sub = client.lookup("mine"), client.lookup("sub")
        self.assertEqual(client.read(mine), b"project/mine")
        exchange, fifo, file = 2, 0o010644, 0o100644
        for name, *arguments in (
            ("rename", "../.ssh/id", "stolen"),
            ("rename", "evil", "../.bashrc"),
            ("rename", "../../.ssh/id", "stolen", sub, sub),
            ("rename_with", exchange, "evil", "../.bashrc"),
            ("unlink", "../readonly/file"),
            ("unlink", str(home / ".bashrc")),
            ("rmdir", "../readonly"),
            ("mkdir", "../new"),
            ("mkdir", str(home / "new")),
            ("symlink", "../new", "evil"),
            ("link", mine, "../new"),
            ("mknod", "../new", fifo),
            ("mknod", "../new", file),
        ):
            with (
                self.subTest(name=name, arguments=arguments),
                self.assertRaises(OSError),
            ):
                getattr(client, name)(*arguments)
        # It takes this for a name in the folder.
        with suppress(OSError):
            client.create("../new")
        self.assertEqual(outside(), before)

        inside = [
            (client.write, mine, b"changed"),
            (client.rename, "mine", "mine", SHARED, sub),
            (client.link, mine, "link"),
            (client.symlink, "soft", "link"),
            (client.mkdir, "folder"),
            (client.rename_with, exchange, "folder", "link"),
            (client.rmdir, "link"),
            (client.mknod, "fifo", fifo),
        ]
        for action, *arguments in inside:
            if access == "ro":
                self.assertRaises(OSError, action, *arguments)
            else:
                action(*arguments)
        if access == "rw":
            self.assertEqual((project / "sub/mine").read_text(), "changed")

    def check_mounts(self, vm, top):
        """In the view of virtiofsd, which this VM has started through two others"""
        pid = str(vm)
        for _ in range(3):
            pid = subprocess.check_output(["pgrep", "-P", pid], text=True).strip()
        self.assertIn("virtiofsd", Path("/proc", pid, "comm").read_text())
        mounts = Path("/proc", pid, "mountinfo").read_text().splitlines()
        top = str(top).replace(" ", r"\040")
        inside = [mount.split() for mount in mounts]
        inside = [mount for mount in inside if f"{mount[4]}/".startswith(f"{top}/")]
        # Itself, and the two folders
        self.assertEqual(len(inside), 3, mounts)
        for mount in inside:
            self.assertIn("ro", mount[5].split(","), mount)
        # Nothing gets from there to the system.
        self.assertNotIn(" shared:", "\n".join(mounts))

    @only_on_linux
    def test_root_in_the_vm_cannot_leave_or_change_worktrees(self):
        home = self.folder("home")
        top = home / "run"
        top.mkdir()
        (top / "disk").write_text("private")
        for name in "0", "1":
            (home / name / "sub").mkdir(parents=True)
            (home / name / "file").write_text(name)
        (home / "secret").write_text("secret")
        before = {p: p.stat().st_mtime_ns for p in home.rglob("*")}
        tools, path = Path(os.environ["HOTDESK_E2E_TOOLS"]), ROOT / "group.sock"
        script = """
            exec 7< "$3" 8< "$4"
            "$1/hotdesk-start-vm" vm $$ "$1/virtiofsd" "$2" "$5" group 0 /proc/$$/fd/7 7 /proc/$$/fd/8 \\
                -- sleep 100 &
            wait
        """
        folders = home / "0", home / "1", top
        vm = subprocess.Popen(
            ["bash", "-c", script, "bash", tools, path, *folders],
            stderr=subprocess.DEVNULL,
        )
        self.addCleanup(vm.wait)
        self.addCleanup(vm.kill)
        client = Virtiofs(path)
        self.addCleanup(client.close)
        one = client.lookup("0")
        file = client.lookup("file", one)
        self.assertEqual(client.read(file), b"0")
        self.assertEqual(client.read(client.lookup("file", client.lookup("7"))), b"1")
        self.check_mounts(vm.pid, top)
        for name, *arguments in (
            *(
                ("lookup", name)
                for name in ("1", "disk", "../secret", "0/../../secret")
            ),
            *(
                ("lookup", name, one)
                for name in ("../secret", "../../secret", str(home / "secret"), "../7")
            ),
            ("write", file, b"changed"),
            ("create", "new"),
            ("mkdir", "new"),
            ("mkdir", "0/new"),
            ("mkdir", str(home / "new")),
            ("rmdir", "0"),
            ("rmdir", "0/sub"),
            ("unlink", "0/file"),
            ("unlink", str(home / "secret")),
            ("rename", "file", "new", one, one),
            ("rename", "../secret", "stolen", one, one),
            ("link", file, "new"),
            ("symlink", "new", "evil"),
            ("mknod", "0/new", 0o100644),
        ):
            with (
                self.subTest(name=name, arguments=arguments),
                self.assertRaises(OSError),
            ):
                getattr(client, name)(*arguments)
        # Outside, there is nothing to read, however far up somebody goes.
        node = client.lookup("sub", one)
        for _ in range(12):
            node = client.lookup("..", node)
            for path in "secret", "run/disk", "home/secret", str(home / "secret")[1:]:
                with self.assertRaises(OSError):
                    found = node
                    for part in path.split("/"):
                        found = client.lookup(part, found)
                    client.read(found)
        self.assertEqual({p: p.stat().st_mtime_ns for p in home.rglob("*")}, before)

    def test_nested_folders_keep_their_own_access(self):
        outer = self.folder("outer")
        project = self.folder("outer/project")
        inner = self.folder("outer/project/inner")
        output = self.script(
            f"""
            touch "$1/project/inner/new"
            ! sudo touch "$1/new" 2> /dev/null
            # The shell around this script is still in there.
            sudo umount -l "$1/project"
            ! sudo touch "$1/project/inner/other" 2> /dev/null
            {OTHER_FOLDERS}
            """,
            outer,
            cwd=project,
            options=["--add-dir", f"{outer}:ro", "--add-dir", str(inner)],
        )
        self.assertEqual(output, "1\n")
        self.assertEqual([p.name for p in inner.iterdir()], ["new"])

        # Relative paths, links and duplicates
        (self.root / "link").symlink_to(outer)
        result = run(
            *("--add-dir", "..", "--add-dir", f"{self.root}/link:ro"),
            *("shell", "-c", f'touch "$1/new"; {OTHER_FOLDERS}'),
            *("sh", outer),
            cwd=project,
        )
        self.assertEqual(result.stdout, b"1\n")
        self.assertIn(f"{self.root}/link is {outer} in reality", result.stderr.decode())
        self.assertTrue((outer / "new").exists())

    def test_unsuitable_folders_are_refused(self):
        project = self.folder("project")
        for message, *options in (
            ("cannot be read-only", "--add-dir", ".:ro"),
            ("whole home folder", "--add-dir", str(HOME)),
            ("whole home folder", "--add-dir", "/:ro"),
            *([("Use the usual path", "--add-dir", f"/.nofollow{HOME}:ro")] * IS_MAC),
            ("keeps its own data", "--add-dir", str(CACHE)),
            ("belongs to the system", "--add-dir", "/usr/share:ro"),
            ("cannot add missing", "--add-dir", "missing"),
        ):
            with self.subTest(options):
                self.assert_refused(message, *options, cwd=project)
        self.assert_refused("whole home folder", cwd=HOME)
        many = [self.folder(f"many/{number}") for number in range(21)]
        options = [word for folder in many for word in ("--add-dir", str(folder))]
        self.assert_refused("at most 21 folders", *options, cwd=project)

    # Writes through mapped memory, which stays in the VM until somebody asks for it. The
    # process keeps running. Numbers are those of Linux on ARM.
    MAPPED = r"""
        perl -e '
            open(my $file, "+>", $ARGV[0]) or die; truncate($file, 4096) or die;
            my $memory = syscall(MMAP, 0, 4096, 3, 1, fileno($file), 0);
            pipe(my $out, my $in) or die; syswrite($in, "mapped");
            syscall(READ, fileno($out), $memory + 0, 6) == 6 or die;
            $| = 1; print "written\n"; close(STDOUT); close(STDERR); sleep 100
        ' "$1"
    """
    # Linux numbers its system calls differently on each architecture.
    MAPPED = MAPPED.replace("MMAP", "9" if IS_X86_64 else "222")
    MAPPED = MAPPED.replace("READ", "0" if IS_X86_64 else "63")

    def test_the_cache_cannot_be_moved_by_an_agent(self):
        project = self.folder("project")
        (project / "cache").symlink_to(self.folder("target"))
        env = environment(cache=project / "cache/hotdesk")
        self.assert_refused("leads through the link", cwd=project, env=env)

    def test_links_in_other_worktrees_cannot_move_the_cache(self):
        main = self.repository()
        (self.worktree(main, "tree") / "cache").symlink_to(self.folder("target"))
        env = environment(cache=self.root / "tree/cache/hotdesk")
        self.assert_refused("leads through the link", cwd=main, env=env)

    def test_everything_written_is_on_the_host_at_the_end(self):
        project = self.folder("project")
        for name, end, status in (
            ("exit", "exit 3", 3),
            ("SIGTERM", signal.SIGTERM, -signal.SIGTERM),
            ("SIGHUP", signal.SIGHUP, -signal.SIGHUP),
            ("SIGINT", signal.SIGINT, -signal.SIGINT),
        ):
            with self.subTest(name):
                script = f"({self.MAPPED}) & echo last > last; " + (
                    f"sleep 0.3; {end}" if isinstance(end, str) else "sleep 100"
                )
                process = start("shell", "-c", script, "sh", name, cwd=project)
                self.assertEqual(process.stdout.readline(), b"written\n")
                if not isinstance(end, str):
                    process.send_signal(end)
                _, stderr = process.communicate(timeout=TIMEOUT)
                self.assertEqual((process.returncode, stderr), (status, b""))
                content = (project / name).read_bytes()
                self.assertEqual(content.rstrip(b"\0"), b"mapped")
                self.assertEqual((project / "last").read_text(), "last\n")

    def test_nobody_has_to_wait_for_an_endless_flush(self):
        script = """
            sudo sh -c 'printf "#!/bin/sh\\nsleep 100\\n" > /usr/local/bin/sync
                chmod +x /usr/local/bin/sync'
        """
        # A second signal ends the wait, but not the first one, and not closing a window.
        process = start("shell", "-c", f"({script}); echo done")
        self.assertEqual(process.stdout.readline(), b"done\n")
        for number in signal.SIGINT, signal.SIGHUP:
            time.sleep(0.7)
            process.send_signal(number)
        time.sleep(0.7)
        self.assertIsNone(process.poll())
        process.send_signal(signal.SIGINT)
        begin = time.monotonic()
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 3)
        self.assertIn(b"still making sure that your folders contain", stderr)
        self.assertIn(b"did not confirm", stderr)


class GitTest(ProjectTest):
    def test_commits_are_correct_on_the_host(self):
        main = self.repository()
        linked = self.worktree(main, "linked")
        # Would need a program and a key that only the host has
        for key in "commit.gpgSign", "tag.gpgSign":
            self.git("config", key, "true", cwd=main)
        for folder in main, linked:
            with self.subTest(folder.name):
                self.script(
                    """
                    git status --porcelain
                    echo second >> file
                    git commit -qam "from the VM"
                    git tag -m tag "$1"
                    """,
                    f"tag-{folder.name}",
                    cwd=folder,
                )
                log = self.git("log", "-1", "--format=%an|%ae|%cn|%s", cwd=folder)
                self.assertEqual(log, "Global|global@example.com|Global|from the VM")
                self.assertEqual(
                    self.git("show", "HEAD:file", cwd=folder), "first\nsecond"
                )
                self.assertEqual(self.git("status", "--porcelain", cwd=folder), "")
                for name in "HEAD", f"tag-{folder.name}":
                    content = self.git("cat-file", "-p", name, cwd=folder)
                    self.assertNotIn("SIGNATURE", content)
                self.assertEqual(self.git("fsck", "--strict", cwd=folder), "")

    def test_large_files_with_git_lfs(self):
        output = self.script(
            """
            hooks() { ls .git/hooks | grep -v sample || true; }
            git commit -q --allow-empty -m new; git checkout -q HEAD~1; git checkout -q main; hooks
            echo '*.bin filter=lfs diff=lfs merge=lfs -text' > .gitattributes
            echo large > a.bin; git add .; hooks; git commit -qm large
            git cat-file -p HEAD:a.bin | head -n 1; git log -1 --format=%an
            git status --porcelain
            # A folder can also be a server.
            git init -q --bare ~/store; git push -q "file://$HOME/store" main > /dev/null 2>&1
            git clone -q -b main "file://$HOME/store" ~/clone; cat ~/clone/a.bin
            # Without a login, the server refuses the files.
            rm -r ~/store/lfs
            git clone -q -b main "file://$HOME/store" ~/without 2> /dev/null; cd ~/without
            cat file; head -n 1 a.bin; git status --porcelain
            # The configuration of the user has priority.
            git config --global lfs.skipDownloadErrors false; rm a.bin
            git checkout a.bin 2> /dev/null || echo refused
            """,
            cwd=self.repository(),
        )
        pointer = "version https://git-lfs.github.com/spec/v1"
        self.assertEqual(
            output.splitlines(),
            [
                *("post-checkout", "post-commit", "post-merge", "pre-push"),
                *(pointer, "Global", "large", "first", pointer, "refused"),
            ],
        )

    def test_other_worktrees_are_read_only(self):
        main = self.repository()
        project = self.worktree(main, "project")
        nested = self.worktree(main, "main/nested")
        inside = self.worktree(main, "project/inside")
        other = self.worktree(main, "other")
        self.script(
            """
            for folder; do
                cat "$folder/file" > /dev/null
                ! sudo touch "$folder/new" 2> /dev/null
            done
            # Belongs to the project
            touch inside/new
            """,
            main,
            nested,
            other,
            cwd=project,
        )
        self.assertTrue((inside / "new").exists())

    def test_worktrees_stay_registered(self):
        main = self.repository()
        project = self.worktree(main, "project")
        self.worktree(main, "main/nested")
        self.worktree(main, "project/inside")
        many = [self.worktree(main, f"many/{number}") for number in range(12)]
        registered = self.git("worktree", "list", cwd=main)
        script = """
            git worktree prune -v; git gc -q; git worktree list
            for folder; do cat "$folder/file"; done
        """
        settings = self.root / "settings.toml"
        settings.write_text("[git]\nother-worktrees = false\n")
        hidden = environment(HOTDESK_PROJECT_CONFIG=settings)
        for folder, env, contents in (
            (project, None, ["first"] * 12),
            (main, None, ["first"] * 12),
            (project, hidden, []),
        ):
            with self.subTest(folder.name, contents=contents):
                result = run("shell", "-c", script, "sh", *many, cwd=folder, env=env)
                self.assertNotIn(b"hotdesk:", result.stderr)
                lines = result.stdout.decode().splitlines()
                self.assertEqual(lines[16:], contents)
                self.assertEqual(self.git("worktree", "list", cwd=main), registered)
                self.git("fsck", "--strict", cwd=main)

    def test_worktrees_that_are_replaced_during_the_start(self):
        """An agent could do that in a VM that already runs."""
        main = self.repository("trees/main")
        other = self.worktree(main, "trees/other")
        secret = self.folder("trees/secret")
        (secret / "file").write_text("secret\n")
        parent, moved = shlex.quote(str(main.parent)), main.parent / "moved"
        # Only once
        change = (
            f"(cd {parent}; [ -e moved ] || {{ mv other moved; ln -s secret other; }})"
        )
        # hotdesk looks for this after it has found the worktrees, and before it opens them.
        before = {"git": f'case "$*" in *excludesfile*) {change} ;; esac'}
        # It holds them open by then.
        program, task = (HYPERVISOR, "run") if IS_MAC else ("hotdesk-start-vm", "vm")
        after = {program: f"case $1 in {task}) {change} ;; esac"}
        for name, scripts, output in (
            ("before", before, b""),
            ("after", after, b"first\n"),
        ):
            with self.subTest(name):
                tools = self.tools_after(scripts)
                env = environment(HOTDESK_TOOLS=tools)
                result = run(
                    "shell", "-c", 'cat "$1/file"', "sh", other, cwd=main, env=env
                )
                shutil.rmtree(tools)
                self.assertEqual(result.stdout, output, result.stderr)
                message = f"cannot open {other}. If it was just removed or replaced"
                self.assertEqual(message in result.stderr.decode(), name == "before")
                self.assertEqual(result.returncode == 0, name == "after")
                other.unlink()
                moved.rename(other)

    @only_on_linux
    def test_a_system_that_allows_only_a_few_worktrees(self):
        main = self.repository()
        for number in range(12):
            self.worktree(main, f"trees/{number}")
        tools = self.tools_after({"hotdesk-start-vm": ONLY_A_FEW})
        script = """
            grep -c /trees/ /proc/mounts
            for folder in ../trees/*/file; do
                if sudo touch "${folder%/*}/new" 2> /dev/null; then echo written; fi
            done
            git worktree prune; git worktree list | wc -l
        """
        env = environment(HOTDESK_TOOLS=tools)
        result = run("shell", "-ec", script, cwd=main, env=env)
        self.assertEqual(result.stdout.split(), [b"10", b"13"], result.stderr)
        self.assertIn(b"2 other worktrees cannot be read", result.stderr)

    def test_root_cannot_leave_or_change_the_worktrees(self):
        main = self.repository()
        other = self.worktree(main, "other")
        (other / "empty").mkdir()
        (self.root / "secret").write_text("secret")

        def files():
            found = self.snapshot().items()
            return {name: file for name, file in found if name.startswith("other")}

        before = files()
        script = """
            attack "$1"
            mount -o remount,rw "$1"
            attack "$1"
            # Otherwise, Linux shows one of them again instead of the device.
            umount -R "$1" "$2"
            mount -t virtiofs -o rw together /mnt
            # Under their positions among all mounts
            ls -A /mnt
            attack /mnt/2
            cat /mnt/secret /mnt/../secret /mnt/2/../secret /mnt/2/../../secret 2> /dev/null || true
            # Was in one of them. At the end, the VM stores what is in there.
            mkdir -p "$2/.git"
        """
        output = self.script(
            'sudo sh -c "$1" sh "$2" "$3"',
            Folders.TRY + script,
            *(other, main),
            cwd=self.worktree(main, "project"),
        )
        self.assertEqual(output, "0\n2\n")
        self.assertEqual(files(), before)

    @manual("a change of how worktrees are shared, or of what shares them")
    def test_as_many_worktrees_as_possible(self):
        main = self.repository()
        trees = [self.worktree(main, f"trees/{number}") for number in range(200)]
        for number, tree in enumerate(trees):
            (tree / "file").write_text(f"{number}\n")
        script = """
            for folder; do
                cat "$folder/file"
                if sudo touch "$folder/new" 2> /dev/null; then echo written; fi
                if sudo touch "$folder/file" 2> /dev/null; then echo touched; fi
            done
            git worktree prune -v; git gc -q; git worktree list | wc -l
        """
        output = self.script(script, *trees, cwd=main)
        self.assertEqual(output.split(), [*map(str, range(200)), "201"])
        self.git("fsck", "--strict", cwd=main)
        self.assertEqual(self.git("status", "--short", cwd=trees[-1]), "M file")

    def test_two_sessions_at_once(self):
        """Each of them is a worktree of the other."""
        main = self.repository()
        one, two = self.worktree(main, "one"), self.worktree(main, "two")
        script = """
            echo ready; read -r _
            cat "$1/new"
            if sudo touch "$1/file" 2> /dev/null; then echo written; fi
            git worktree prune
        """
        sessions = []
        for folder, other in (one, two), (two, one):
            process = start(
                "shell",
                "-ec",
                f"echo {folder.name} > new; {script}",
                "sh",
                other,
                cwd=folder,
            )
            sessions.append(process)
        for process in sessions:
            self.assertEqual(process.stdout.readline(), b"ready\n")
        outputs = [process.communicate(b"\n", timeout=TIMEOUT) for process in sessions]
        self.assertEqual(outputs, [(b"two\n", b""), (b"one\n", b"")])
        self.assertEqual(len(self.git("worktree", "list", cwd=main).splitlines()), 3)

    def test_identities_and_ignored_files(self):
        project, own, included, main = (
            self.repository(name)
            for name in ("project", "own", "in*[cluded]", "in*[cluded] main")
        )
        # Only its shared Git folder has a name that matches.
        linked = self.worktree(main, "linked")
        self.git("config", "user.name", 'Own "x" \\ ä', cwd=own)
        (self.root / "identity").write_text("[user]\n\temail = included@example.com\n")
        ignore = self.root / "ignore"
        ignore.write_text("*.ignored\n")
        config = self.root / "gitconfig"
        self.git("config", "--file", config, "include.path", GIT_CONFIG, cwd=ROOT)
        self.git("config", "--file", config, "core.excludesFile", ignore, cwd=ROOT)
        # The pattern has a quote and brackets.
        pattern = "gitdir:**/in[*][[]cluded[]]*/**"
        key = f"includeIf.{pattern}.path"
        self.git("config", "--file", config, key, self.root / "identity", cwd=ROOT)
        output = self.script(
            """
            touch a.ignored b; git status --porcelain
            for folder; do
                git -C "$folder" commit -q --allow-empty -m new
                git -C "$folder" log -1 --format='%an|%ae'
            done
            git init -q ~/new; cd ~/new; git commit -q --allow-empty -m new
            git log -1 --format='%an|%ae'
            """,
            project,
            own,
            included,
            linked,
            cwd=project,
            options=[f"--add-dir={folder}" for folder in (own, included, linked)],
            env=environment(GIT_CONFIG_GLOBAL=config),
        )
        self.assertEqual(
            output.splitlines(),
            [
                "?? b",
                "Global|global@example.com",
                'Own "x" \\ ä|global@example.com',
                "Global|included@example.com",
                "Global|included@example.com",
                "Global|global@example.com",
            ],
        )

    def test_an_agent_cannot_choose_the_ignore_file_or_the_user(self):
        """The next VM would get a copy of any file, or a name from any that looks like a configuration. The tests of
        hotdesk-git and hotdesk-folders have more ways to try that."""
        project = self.repository("work")
        (self.root / "to-project").symlink_to(project)
        state, own = self.folder("state"), self.folder("own")
        (own / "private").write_text("secret\n")
        (own / "link").symlink_to("private")
        names = f'[core]\n\texcludesFile = "{quoted(own / "private")}"\n'
        for name in "user", "other":
            (own / name).write_text(f"[user]\n\tname = {name}\n")
        # What an agent can leave behind
        (state / "ignore").symlink_to(own / "private")
        (state / "names").write_text(names)
        (project / "link").symlink_to(own / "other")
        config = self.root / "gitconfig"
        script = """
            file=$(git config core.excludesFile) && cat "$file"
            git commit -q --allow-empty -m new; git log -1 --format='%an|%ae'
        """

        def check(content, key, path, is_refused):
            config.unlink(missing_ok=True)
            for setting, value in (
                ("include.path", GIT_CONFIG),
                ("includeIf.gitdir:**/work/**.path", own / "user"),
                (key, path),
            ):
                self.git("config", "--file", config, "--add", setting, value, cwd=ROOT)
            result = run(
                *("--profile", "claude", "shell", "-ec", script),
                cwd=self.root / "to-project",
                env=environment(GIT_CONFIG_GLOBAL=config, CLAUDE_CONFIG_DIR=state),
            )
            self.assertEqual(
                (result.returncode, result.stdout.decode()),
                (0, f"{content}user|global@example.com\n"),
                result.stderr,
            )
            for message in (
                b"does not get your global ignore file",
                b"do not get the name or e-mail address",
            ):
                self.assertEqual(message in result.stderr, is_refused, result.stderr)

        with self.subTest("allowed"):
            check("secret\n", "core.excludesFile", own / "link", False)
        with self.subTest("a link"):
            self.git("config", "include.path", "../link", cwd=project)
            check("", "core.excludesFile", state / "ignore", True)
        with self.subTest("an include"):
            self.git("config", "include.path", own / "other", cwd=project)
            check("", "include.path", state / "names", True)

    def test_without_an_identity_commits_fail(self):
        result = run(
            "shell",
            "-c",
            "git commit --allow-empty -m new",
            cwd=self.repository(),
            env=environment(GIT_CONFIG_GLOBAL="/dev/null"),
        )
        self.assertEqual(result.returncode, 128)
        self.assertIn(b"auto-detection is disabled", result.stderr)

    def test_a_repository_cannot_run_programs_on_the_host(self):
        project = self.repository()
        # So that hotdesk lists the files for a dev shell
        (project / "flake.nix").write_text("{ outputs = _: { }; }")
        self.git("add", ".", cwd=project)
        self.git("commit", "-q", "-m", "flake", cwd=project)
        linked = self.worktree(project, "linked")
        trace = ROOT / "trace"
        program = self.root / "program"
        program.write_text(f"#!/bin/sh\necho \"$0 $@\" >> '{trace}'\n")
        program.chmod(0o755)
        hooks = project / ".git/hooks"
        hooks.mkdir(exist_ok=True)
        for hook in "post-index-change", "reference-transaction", "post-checkout":
            shutil.copy(program, hooks / hook)
        for key in (
            "core.fsmonitor",
            "core.pager",
            "pager.config",
            "alias.config",
            "core.sshCommand",
            "core.editor",
            "credential.helper",
            "gpg.program",
            "diff.external",
        ):
            value = f"!{program}" if key.startswith("alias") else program
            self.git("config", key, value, cwd=project)
        # This does run them.
        self.git("status", cwd=project)
        self.assertTrue(trace.exists())
        trace.unlink()
        for folder in project, linked:
            result = run("shell", "-c", "true", cwd=folder)
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(trace.exists())

    def test_a_vm_cannot_make_the_next_one_see_more(self):
        secret = self.folder("documents")
        (secret / "secret").write_text("top-secret")
        other = self.repository("other")
        other_tree = self.worktree(other, "other-tree")
        main = self.repository()
        linked = self.worktree(main, "linked")
        count = f"{OTHER_FOLDERS}; sudo grep -r top-secret /etc /home || true"

        # What an agent could do in a session
        self.script(
            """
            git config core.worktree "$1"
            git config core.excludesFile "$1/secret"
            cd .git/worktrees
            mkdir a b
            echo "$1/.git" > a/gitdir
            echo "$2/.git" > b/gitdir
            ln -s "$3/.git/worktrees/other-tree" other-tree
            """,
            secret,
            other_tree,
            other,
            cwd=main,
        )
        # The project and the linked worktree
        self.assertEqual(self.script(count, cwd=main), "2\n")
        self.git(
            "config", "--file", ".git/config", "--unset", "core.worktree", cwd=main
        )

        for target in other / ".git", other / ".git/worktrees/other-tree":
            with self.subTest(target):
                self.script('echo "gitdir: $1" > .git', target, cwd=linked)
                self.assert_refused("does not refer back", cwd=linked)
                self.git("worktree", "repair", linked, cwd=main)

    def test_a_project_in_a_folder_called_worktrees_stays_alone(self):
        outside = self.folder("code")
        (outside / "file").write_text("old\n")
        project = self.worktree(self.repository(), "code/worktrees/tree")
        # The project passes for its own entry in a Git folder, which would be the one around `worktrees`.
        self.script(
            "echo 'gitdir: .' > .git; echo .git > gitdir; echo ../.. > commondir",
            cwd=project,
        )
        change = 'echo new > "$1/file"'
        result = run("shell", "-c", change, "sh", outside, cwd=project)
        self.assertEqual((outside / "file").read_text(), "old\n")
        self.assertIn(b"does not refer back", result.stderr)

    def test_a_configuration_that_never_ends(self):
        project = self.repository()
        os.mkfifo(self.root / "fifo")
        self.git("config", "include.path", self.root / "fifo", cwd=project)
        begin = time.monotonic()
        self.assert_refused("does not finish", cwd=project)
        self.assertLess(time.monotonic() - begin, 15)

    def test_a_project_does_not_grow_when_its_git_file_is_lost(self):
        main = self.repository()
        nested = self.worktree(main, "main/nested")
        allow = ["-c", "protocol.file.allow=always"]
        source = self.repository("source")
        self.git(*allow, "submodule", "add", "-q", source, "module", cwd=main)
        self.git("commit", "-qam", "module", cwd=main)
        for folder, *repair in (
            (nested, "worktree", "repair"),
            (main / "module", *allow, "submodule", "update", "--init"),
        ):
            with self.subTest(folder.name):
                self.script("rm .git", cwd=folder)
                self.assert_refused("without its .git", cwd=folder)
                self.git(*repair, cwd=main)
                self.script("git status", cwd=folder)

    def test_added_worktrees(self):
        source = self.repository()
        bare = self.root / "bare.git"
        self.git("clone", "-q", "--bare", source, bare, cwd=self.root)
        tree = self.worktree(bare, "tree")
        project = self.folder("project")
        added = [["--add-dir", f"{bare}:ro"], ["--add-dir", str(tree)]]
        for first, second in added, reversed(added):
            self.assert_refused(
                f"{tree} needs to write to {bare}", *first, *second, cwd=project
            )

        # Git also works in a read-only one, no matter how many worktrees the project has.
        main = self.repository("many")
        for number in range(11):
            self.worktree(main, f"trees/{number}")
        result = run(
            *("--add-dir", f"{tree}:ro", "shell", "-c", 'git -C "$1" log --format=%s'),
            *("sh", tree),
            cwd=main,
        )
        self.assertEqual(result.stdout, b"first\n", result.stderr)

        # Without usable Git data, the files are still there.
        shutil.move(tree, self.root / "moved")
        result = run(
            *("--add-dir", f"{self.root}/moved:ro", "shell", "-c", 'cat "$1/file"'),
            *("sh", self.root / "moved"),
            cwd=project,
        )
        self.assertEqual(result.stdout, b"first\n")
        self.assertIn(b"Git will not work in", result.stderr)
        self.assert_refused(
            "does not refer back", "--add-dir", f"{self.root}/moved", cwd=project
        )

    @only_on_macos
    def test_other_cases_lead_to_the_same_folder(self):
        main = self.repository()
        project = self.worktree(main, "project")
        self.worktree(main, "other")
        self.worktree(main, "main/nested")
        entries = main / ".git/worktrees"
        for path in *entries.glob("*/gitdir"), project / ".git":
            text = path.read_text()
            head, _, tail = text.partition(str(self.root))
            path.write_text(
                f"{head}{self.root}{tail.swapcase()}".replace(".GIT", ".git")
            )
        expected = sorted(p.name for p in entries.iterdir())
        # In the last case, the host resolves the paths, because the VM sees everything.
        for folder, *options in (project,), (main,), (project, "--add-dir", self.root):
            with self.subTest(folder.name, options=options):
                self.script(
                    "git worktree prune; git commit -q --allow-empty -m new",
                    cwd=folder,
                    options=map(str, options),
                )
                self.assertEqual(sorted(p.name for p in entries.iterdir()), expected)
                self.assertEqual(
                    self.git("log", "-1", "--format=%s", cwd=folder), "new"
                )

    def test_very_many_worktrees(self):
        main = self.repository()
        self.many_worktrees(main, 1300)
        begin = time.monotonic()
        script = """
            git worktree prune; ls .git/worktrees | wc -l
            grep -c /trees/ /proc/mounts
            ls -d ../trees/*/.git | wc -l
        """
        result = run("shell", "-c", script, cwd=main)
        self.assertEqual(result.stdout.split(), [b"1300", b"200", b"1300"])
        self.assertLess(time.monotonic() - begin, 10)
        self.assertIn(b"1100 other worktrees cannot be read", result.stderr)

    def test_a_submodule_is_a_project_of_its_own(self):
        source = self.repository("source")
        main = self.repository()
        allow = ["-c", "protocol.file.allow=always"]
        self.git(*allow, "submodule", "add", "-q", source, "module", cwd=main)
        self.script(
            "git commit -q --allow-empty -m new; ! ls ../file 2> /dev/null",
            cwd=main / "module",
        )
        log = self.git("log", "-1", "--format=%an %s", cwd=main / "module")
        self.assertEqual(log, "Global new")
        # Also as a part of the whole
        self.script("git -C module commit -q --allow-empty -m again", cwd=main)

    def test_a_bare_repository_with_worktrees(self):
        folder = self.folder("project")
        self.git("clone", "-q", "--bare", self.repository(), ".bare", cwd=folder)
        (folder / ".git").write_text("gitdir: ./.bare\n")
        one = self.worktree(folder, "project/one")
        two = self.worktree(folder, "project/two")
        (folder / "notes").touch()
        self.script(
            """
            git commit -q --allow-empty -m new
            git worktree prune
            ! sudo touch "$1/new" 2> /dev/null
            ! ls ../notes 2> /dev/null
            """,
            two,
            cwd=one,
        )
        self.assertEqual(self.git("log", "-1", "--format=%s", cwd=one), "new")
        self.script("git worktree prune", cwd=folder / ".bare")
        listed = self.git("worktree", "list", cwd=folder)
        self.assertEqual(len(listed.splitlines()), 3)

    def test_a_separate_git_folder_has_to_be_allowed(self):
        folder = self.folder("project")
        git_dir = self.root / "data"
        self.git("init", "-q", "--separate-git-dir", git_dir, cwd=folder)
        self.assert_refused("--add-dir", cwd=folder)
        self.script(
            "git commit -q --allow-empty -m new",
            cwd=folder,
            options=["--add-dir", str(git_dir)],
        )


class ClaudeTest(ProjectTest):
    """Each test has a home folder of its own, with a state folder for Claude."""

    PROFILE = ("--profile", "claude")
    STORE = Path(os.environ["HOTDESK_E2E_CLAUDE"])
    API = Path(__file__).with_name("agent-api.pl")

    # Starts the stand-in for the API and prints what Claude sends to it, one request per line.
    # Claude's own output goes to stderr.
    ASK = """
        perl -e "$1" 8080 /tmp/requests & trap "kill $!" EXIT
        shift
        until [ -e /tmp/requests ]; do sleep 0.01; done
        claude "$@" < /dev/null >&2
        for request in /tmp/requests/message-*; do
            sed '1,/^\r*$/d' "$request"
            echo
        done
    """

    def setUp(self):
        super().setUp()
        self.home = self.folder("home")
        self.state = self.folder("home/.claude")
        self.project = self.folder("project")

    def environment(self, **variables):
        return environment(
            HOME=self.home,
            # Means the VM, like "localhost". But for that, hotdesk would say that the host is not
            # reachable this way.
            ANTHROPIC_BASE_URL="http://hotdesk:8080",
            ANTHROPIC_API_KEY="sk-the-secret",
            CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
            **variables,
        )

    def named(self):
        """Uses CLAUDE_CONFIG_DIR."""
        self.state = self.home / "states/named one"
        self.state.mkdir(parents=True, exist_ok=True)
        return {"CLAUDE_CONFIG_DIR": self.state}

    def ask(self, *arguments, stderr="pong\n", options=(), **variables):
        """Asks Claude something in a VM. Returns the bodies of its requests."""
        result = run(
            *(*self.PROFILE, *options),
            *("shell", "-ec", self.ASK, "sh", self.API.read_text(), "-p", *arguments),
            cwd=self.project,
            env=self.environment(**variables),
        )
        self.assertEqual((result.returncode, result.stderr.decode()), (0, stderr))
        return [json.loads(line) for line in result.stdout.splitlines()]

    def result(self, requests):
        """What the command that Claude has run said."""
        (block,) = [
            block
            for message in requests[-1]["messages"]
            if isinstance(message["content"], list)
            for block in message["content"]
            if block["type"] == "tool_result"
        ]
        return block["content"]

    def vm(self, script, **variables):
        env = self.environment(**variables)
        return self.script(script, cwd=self.project, env=env)

    def vm_with_notices(self, script, **variables):
        result = run(
            *(*self.PROFILE, "shell", "-ec", script),
            cwd=self.project,
            env=self.environment(**variables),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def write(self, name, content):
        path = self.state / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content if isinstance(content, str) else json.dumps(content))


@only_on_macos
class PastingTest(ClaudeTest):
    """Never uses the clipboard of the user, but a pasteboard of its own."""

    PROFILE = ()
    CTRL_V = "\x16"
    # What a program that reacts to the key does
    FETCH = """
        stty raw -echo; echo READY; dd bs=1 count=1 2> /dev/null | od -An -tx1; stty sane
        wl-paste --list-types; wl-paste -t image/png | head -c 8 | od -An -c; wl-paste | wc -c
        sleep "$1"; wl-paste; ls /tmp/.hotdesk-clipboard | wc -l; echo DONE
    """

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.board = f"hotdesk-test-{os.getpid()}"
        cls.tools = ROOT / "pasting-tools"
        cls.tools.mkdir()
        cls.addClassCleanup(shutil.rmtree, cls.tools)
        for tool in Path(os.environ["HOTDESK_E2E_TOOLS"]).iterdir():
            (cls.tools / tool.name).symlink_to(tool)
        # Only the tests can say which pasteboard it is. They already run in a sandbox, which cannot contain another.
        helper = cls.tools / "hotdesk-clipboard"
        cls.real = helper.resolve()
        cls.slow = cls.tools / "slow"
        cls.protected = cls.tools / "protected"
        helper.unlink()
        helper.write_text(
            f"#!/bin/sh\n[ ! -e '{cls.slow}' ] || sleep 100\n"
            f"[ ! -e '{cls.protected}' ] || exec '{cls.real}' --pasteboard {cls.board} \"$1\"\n"
            f"exec '{cls.real}' --unprotected --pasteboard {cls.board} \"$1\"\n"
        )
        helper.chmod(0o755)
        cls.addClassCleanup(cls.pasteboard, "p.releaseGlobally")

    @classmethod
    def pasteboard(cls, script, *arguments):
        """Runs JavaScript in which `p` is the pasteboard of the tests, and `a` are the arguments."""
        setup = f"""ObjC.import("AppKit"); function run(a) {{
            const p = $.NSPasteboard.pasteboardWithName("{cls.board}");
            if (!p.name.js.startsWith("hotdesk-test-")) throw "wrong pasteboard";
            {script}
        }}"""
        command = ["osascript", "-l", "JavaScript", "-e", setup, *map(str, arguments)]
        subprocess.run(command, check=True, capture_output=True, timeout=TIMEOUT)

    def copy_files(self, *paths):
        """Like the Finder, which adds an icon."""
        self.pasteboard(
            """p.clearContents;
            const urls = a.map(path => $.NSURL.fileURLWithPath(path));
            if (!p.writeObjects($(urls))) throw "not copied";
            const icon = $.NSWorkspace.sharedWorkspace.iconForFile(a[0]).TIFFRepresentation;
            p.addTypesOwner($(["public.tiff"]), null);
            if (!p.setDataForType(icon, "public.tiff")) throw "no icon";""",
            *paths,
        )

    def copy_image(self, kind, path):
        self.pasteboard(
            """p.clearContents;
            if (!p.setDataForType($.NSData.dataWithContentsOfFile(a[1]), a[0])) throw "not copied";""",
            kind,
            path,
        )

    def image(self, kind, size=300):
        """An image with a pattern, in this format, in the project."""
        png, path = self.root / "source.png", self.project / f"image.{kind}"
        if not png.exists():
            row = b"\0" + bytes(n * 7 % 256 for n in range(size * 3))
            chunks = (
                (b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)),
                (b"IDAT", zlib.compress(row * size)),
                (b"IEND", b""),
            )
            parts = [
                struct.pack(">I", len(data))
                + name
                + data
                + struct.pack(">I", zlib.crc32(name + data))
                for name, data in chunks
            ]
            png.write_bytes(b"\x89PNG\r\n\x1a\n" + b"".join(parts))
        command = ["sips", "-s", "format", kind, png, "--out", path]
        subprocess.run(command, check=True, capture_output=True)
        return path

    def terminal(self, *arguments, **options):
        env = {"HOTDESK_TOOLS": self.tools, "HOME": self.home}
        # The prompt contains the long path of the project.
        options = {"rows": 40, "columns": 300, "cwd": self.project} | options
        return self.enterContext(Terminal(*arguments, **options, **env))

    def fetch(self, key, seconds=0):
        """What a program gets that asks for an image after this key."""
        terminal = self.terminal("shell", "-c", self.FETCH, "sh", str(seconds))
        terminal.expect("READY")
        terminal.send(key)
        terminal.expect("DONE")
        text = terminal.text().split("READY")[1].split("DONE")[0]
        return " ".join(text.split())


@only_on_macos
class Pasting(PastingTest):
    def test_image(self):
        tiff = self.image("tiff")
        self.copy_image("public.tiff", tiff)
        # The program gets the key as well, and a TIFF is converted.
        output = self.fetch(self.CTRL_V, 6)
        self.assertRegex(
            output,
            r"^16 image/png 211 P N G \\r \\n 032 \\n [1-9]\d+ Nothing is copied 0$",
        )

    def test_text_does_not_arrive(self):
        self.pasteboard(
            "p.clearContents; p.setStringForType('a password', 'public.utf8-plain-text')"
        )
        output = self.fetch(self.CTRL_V)
        self.assertRegex(output, "^16 Nothing is copied Nothing is copied")
        self.assertNotIn("password", output)

    def test_nothing_arrives_without_the_key(self):
        self.copy_image("public.png", self.image("png"))
        self.assertRegex(self.fetch("a"), "^61 Nothing is copied")

    def test_the_session_works_without_the_clipboard(self):
        tools = self.root / "tools"
        tools.mkdir()
        for tool in self.tools.iterdir():
            if tool.name != "hotdesk-clipboard":
                (tools / tool.name).symlink_to(tool.resolve())
        env = {"HOTDESK_TOOLS": tools, "HOME": self.home}
        command = ("shell", "-c", self.FETCH, "sh", "0")
        with Terminal(*command, cwd=self.project, **env) as terminal:
            terminal.expect("READY")
            terminal.send(self.CTRL_V)
            terminal.expect("DONE")
            self.assertRegex(terminal.text(), r"\b16\s+Nothing is copied")

    def test_switched_off(self):
        self.copy_image("public.png", self.image("png"))
        tools, read = self.root / "tools", self.root / "read"
        tools.mkdir()
        for tool in self.tools.iterdir():
            if tool.name != "hotdesk-clipboard":
                (tools / tool.name).symlink_to(tool.resolve())
        helper = tools / "hotdesk-clipboard"
        helper.write_text(
            f"#!/bin/sh\ntouch {shlex.quote(str(read))}\nexec '{self.tools}/hotdesk-clipboard' \"$1\"\n"
        )
        helper.chmod(0o755)
        config = self.root / "config.toml"
        script = """
            stty raw -echo; echo READY; dd bs=1 count=1 2> /dev/null | od -An -tx1; stty sane
            command -v wl-paste || echo no program
            ls -d /tmp/.hotdesk-clipboard /tmp/pasted 2> /dev/null; echo DONE
        """
        for enable, expected in (
            # Shows that the test would notice it.
            ("true", "16 /usr/local/bin/wl-paste /tmp/.hotdesk-clipboard"),
            ("false", "16 no program"),
        ):
            with self.subTest(enable=enable):
                read.unlink(missing_ok=True)
                config.write_text(f"[paste]\nenable = {enable}")
                env = {"HOTDESK_TOOLS": tools, "HOTDESK_CONFIG": config}
                env["HOME"] = self.home
                command = ("shell", "-c", script)
                with Terminal(*command, cwd=self.project, **env) as terminal:
                    terminal.expect("READY")
                    terminal.send(self.CTRL_V)
                    terminal.expect("DONE")
                    text = terminal.text().split("READY")[1].split("DONE")[0]
                    self.assertEqual(" ".join(text.split()), expected)
                self.assertEqual(read.exists(), enable == "true")

    def test_copied_image_file(self):
        jpeg = self.image("jpeg")
        self.copy_files(jpeg)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        # Bash takes the key and waits for another.
        terminal.send(self.CTRL_V + "\x01")
        time.sleep(1)
        terminal.send("\x15clear; wl-paste --list-types; wl-paste | md5sum\r")
        digest = hashlib.md5(jpeg.read_bytes()).hexdigest()
        terminal.expect(f"image/jpeg\n{digest}")

    def test_files(self):
        pdf = self.project / "My 'report' $(touch x)\x1b[201~\r.pdf"
        pdf.write_bytes(b"%PDF-1.4 " + random.Random(1).randbytes(3_000_000))
        other = self.project / "other"
        other.write_bytes(b"other")
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        self.copy_files(pdf)
        # What is typed at once comes after the path.
        terminal.send(f"clear; md5sum {self.CTRL_V}; echo EN''D\r")
        digest = hashlib.md5(pdf.read_bytes()).hexdigest()
        path = "/tmp/pasted/1/My__report____touch_x___201__.pdf"
        terminal.expect(f"{digest}  {path}\nEND")
        self.copy_files(pdf, other)
        terminal.send(f"clear; cat {self.CTRL_V} | wc -c; echo EN''D\r")
        terminal.expect(f"{pdf.stat().st_size + 5}\nEND")
        # Pasted text is only text, also if it is a path or contains the key.
        text = f"{GIT_CONFIG}{self.CTRL_V}"
        terminal.send(f"clear; echo \x1b[200~{text}\x1b[201~; ls /tmp/pasted | wc -l\r")
        terminal.expect("\n3\n")
        self.assertIn(str(GIT_CONFIG), terminal.text())
        self.assertFalse((self.project / "x").exists())

    def test_refused(self):
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        large = self.project / "large"
        with large.open("wb") as file:
            file.truncate((100 << 20) + 1)
        link = self.project / "link"
        link.symlink_to(large)
        for path, message in (
            (self.project, "project is a folder, and only files can be pasted"),
            (large, "large cannot be pasted, because the limit is 100MB"),
            (link, "link is behind a link, and only real files can be pasted"),
        ):
            with self.subTest(path=path.name):
                self.copy_files(path)
                terminal.send(f"clear\r# {self.CTRL_V}")
                terminal.expect(f"# '[hotdesk: {message}]'")
                terminal.send("\r")
        terminal.send("clear; ls /tmp/pasted\r")
        terminal.expect("cannot access '/tmp/pasted'")

    def test_without_dialogs(self):
        """The terminal does not answer. If hotdesk knows that before, it does not even look at the file."""
        text = self.root / "secret.txt"
        text.write_text("content")
        for term, files in (
            ("xterm-256color", [text]),
            ("dumb", [text, self.root / "missing", self.root]),
        ):
            with self.subTest(term=term):
                terminal = self.terminal("shell", TERM=term)
                terminal.expect("agent@hotdesk")
                for number, file in enumerate(files):
                    self.copy_files(file)
                    terminal.send(
                        f"echo; ls /tmp/pasted; echo {number} {self.CTRL_V}\r"
                    )
                    message = (
                        "this terminal cannot show a dialog, so only files from folders"
                    )
                    terminal.expect(f"\n{number} [hotdesk: {message}")
                    self.assertIn("cannot access '/tmp/pasted'", terminal.text())

    def test_ctrl_c_if_the_vm_talks_without_an_end(self):
        self.copy_image("public.png", self.image("png"))
        script = """
            printf '#!/bin/sh\\nexec yes\\n' | sudo tee /usr/local/bin/mv > /dev/null
            sudo chmod 755 /usr/local/bin/mv
            stty raw -echo; echo READY; head -c 4 | od -An -tx1
        """
        terminal = self.terminal("shell", "-c", script)
        terminal.expect("READY")
        # The second one waits until the image of the first one is deleted.
        terminal.send("a" + self.CTRL_V)
        time.sleep(1)
        terminal.send(self.CTRL_V)
        time.sleep(0.5)
        start = time.monotonic()
        terminal.send("\x03b")
        terminal.expect("61 16 03 62")
        self.assertLess(time.monotonic() - start, 2)

    def test_a_name_cannot_run_commands(self):
        folder = self.project / "x'; touch pwned; echo '"
        folder.mkdir()
        self.copy_files(folder)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        terminal.send(f"{self.CTRL_V}\r")
        terminal.expect("command not found")
        self.assertFalse((self.project / "pwned").exists())

    def test_the_last_image_is_gone_after_the_next_key(self):
        self.copy_image("public.png", self.image("png"))
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        # Bash takes the key and waits for another.
        terminal.send(self.CTRL_V + "\x01")
        terminal.send("\x15clear; wl-paste --list-types\r")
        terminal.expect("image/png\n")
        self.pasteboard(
            "p.clearContents; p.setStringForType('text', 'public.utf8-plain-text')"
        )
        terminal.send(self.CTRL_V + "\x01")
        terminal.send("\x15clear; wl-paste --list-types\r")
        terminal.expect("Nothing is copied")

    def test_ctrl_c_during_a_copy(self):
        self.addCleanup(self.slow.unlink)
        self.slow.touch()
        terminal = self.terminal(
            "shell", "-c", "stty raw -echo; echo READY; head -c 6 | od -An -tx1"
        )
        terminal.expect("READY")
        start = time.monotonic()
        terminal.send("a" + self.CTRL_V + "bc")
        time.sleep(0.5)
        terminal.send("d\x03e")
        # Without the key that did not do anything
        terminal.expect("61 62 63 64 03 65")
        self.assertLess(time.monotonic() - start, 2)

    def test_a_copy_that_does_not_arrive(self):
        """Nothing is left of an image if the VM gets half of it, or gets it too late."""
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        png = self.image("png")

        numbers = itertools.count()

        def use(command):
            """Runs it, and returns the last word of its output."""
            # Another one each time, because the last one may still be on the screen.
            number = next(numbers)
            terminal.send(f"\x15clear; {command}; echo D''ONE{number}\r")
            terminal.expect(f"DONE{number}")
            return terminal.text().split(f"DONE{number}")[0].split()[-1]

        def left(before=":"):
            return use(f"{before}; ls -A /tmp/.hotdesk-clipboard | wc -l")

        def replace(program, script):
            path = f"/usr/local/bin/{program}"
            use(f"echo '{script}' | sudo tee {path}; sudo chmod +x {path}")

        # Bash takes the key and waits for another.
        key = self.CTRL_V + "\x01"
        self.copy_image("public.png", png)
        terminal.send(key)
        self.assertEqual(left(), "1")
        # The script also cleans up if something else ends it.
        self.assertEqual(
            left('pkill -HUP -f "trap .rm -f"; pkill -x cat; sleep 0.5'), "0"
        )

        # The name of the project has quotes, which would end those around the script.
        use('ln -sv "$PWD" /tmp/project')
        # The image has arrived, but does not get its name before the user has given up.
        replace(
            "mv",
            "cd /tmp/project; touch waits; until [ -e goes-on ]; do sleep 0.05; done; "
            'exec /usr/bin/mv "$@"',
        )
        terminal.send(self.CTRL_V)
        wait_until((self.project / "waits").exists, "the image has not arrived")
        terminal.send("\x03")
        self.assertEqual(left(), "1")
        # It would stay for five seconds otherwise.
        gone = '[ -z "$(ls -A /tmp/.hotdesk-clipboard)" ]'
        wait = f"for _ in $(seq 30); do {gone} && break; sleep 0.1; done"
        self.assertEqual(left(f"touch goes-on; {wait}"), "0")

        replace("head", '/usr/bin/head "$@" | /usr/bin/head -c 3')
        terminal.send(f"clear\r# {self.CTRL_V}")
        terminal.expect("[hotdesk: the image cannot be stored in the VM]")
        terminal.send("\r")
        self.assertEqual(left(), "0")
        other = self.project / "other"
        other.write_text("content")
        self.copy_files(other)
        terminal.send(f"clear\r# {self.CTRL_V}")
        terminal.expect("[hotdesk: this cannot be stored in the VM")

    def test_an_image_with_too_many_pixels(self):
        """A small file can need several gigabytes of memory."""
        side, rows = 40_000, 1_000
        strip = zlib.compress(bytes(side * rows), 9)
        count = side // rows
        lists = 8 + len(strip) + len(strip) % 2
        entries = (
            *((256, 1, side), (257, 1, side), (258, 1, 8), (259, 1, 8), (262, 1, 1)),
            *(
                (273, count, lists),
                (277, 1, 1),
                (278, 1, rows),
                (279, count, lists + 4 * count),
            ),
        )
        path = self.root / "bomb.tiff"
        path.write_bytes(
            struct.pack("<2sHI", b"II", 42, lists + 8 * count)
            + strip.ljust(lists - 8, b"\0")
            + struct.pack(f"<{2 * count}I", *[8] * count, *[len(strip)] * count)
            + struct.pack("<H", len(entries))
            + b"".join(struct.pack("<HHII", tag, 4, *rest) for tag, *rest in entries)
            + bytes(4)
        )
        self.copy_image("public.tiff", path)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        start = time.monotonic()
        terminal.send(self.CTRL_V)
        terminal.expect("'[hotdesk: the image is too large to be converted]'")
        self.assertLess(time.monotonic() - start, 2)

    def test_hotdesk_in_a_sandbox(self):
        """The program that reads the clipboard cannot have its own one then. All of these tests run like this."""
        self.addCleanup(self.protected.unlink)
        self.protected.touch()
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        self.copy_image("public.png", self.image("png"))
        terminal.send(f"clear; echo; echo {self.CTRL_V}\r")
        terminal.expect("\n[hotdesk: the image or file cannot be read safely.")
        self.pasteboard(
            "p.clearContents; p.setStringForType('text', 'public.utf8-plain-text')"
        )
        # Bash takes the key, and prints the next one as it is.
        terminal.send(f"clear; echo; echo a{self.CTRL_V}\x02b | od -An -tx1\r")
        terminal.expect("\n 61 02 62 0a")

    def test_the_sandbox_of_the_program(self):
        """It is enough for its work."""
        for kind in ("tiff", "heic"):
            with self.subTest(kind=kind):
                folder = self.root / f"copy-{kind}"
                folder.mkdir()
                self.copy_files(self.image(kind))
                command = [self.real, "--pasteboard", self.board, folder]
                result = subprocess.run(
                    command,
                    check=False,
                    input="copy\ncopy\n",
                    capture_output=True,
                    text=True,
                    timeout=TIMEOUT,
                )
                self.assertIn('{"done":{"image":"png"}}', result.stdout, result.stderr)
                self.assertEqual((folder / "content").read_bytes()[:4], b"\x89PNG")

    def test_claude(self):
        """Claude attaches an image, and sees the path of another file."""
        self.write(".credentials.json", LOGIN)
        start = """
            perl -e "$1" 8080 /tmp/requests & until [ -e /tmp/requests ]; do sleep 0.01; done
            jq -n --arg p "$PWD" '{hasCompletedOnboarding: true,
                projects: {($p): {hasTrustDialogAccepted: true}}}' > ~/.claude.json
            printf %s "$2" > ~/.claude/.credentials.json
            ANTHROPIC_BASE_URL=http://127.0.0.1:8080 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude
            clear; cat /tmp/requests/message-* | grep -o "\\"media_type\\":\\"image/[a-z]*\\"\\|/tmp/pasted/[^ \\\\]*pdf" | sort -u
            echo DONE
        """
        pdf = self.project / "report.pdf"
        pdf.write_bytes(b"%PDF-1.4")
        terminal = self.terminal(
            *("shell", "-c", "mkdir -p ~/.claude\n" + start, "sh"),
            *(self.API.read_text(), json.dumps(LOGIN)),
        )
        terminal.expect("❯")
        time.sleep(1)
        # At the start of the prompt, a slash could also begin a command.
        self.copy_files(pdf)
        terminal.send(self.CTRL_V)
        terminal.expect("/tmp/pasted/1/report.pdf")
        self.copy_image("public.tiff", self.image("tiff"))
        terminal.send(self.CTRL_V)
        terminal.expect("[Image #1]")
        self.copy_files(self.image("jpeg"))
        terminal.send(self.CTRL_V)
        terminal.expect("[Image #2]")
        terminal.send("what is this?")
        terminal.expect("what is this?")
        time.sleep(0.5)
        terminal.send("\r")
        terminal.expect("pong")
        # Claude wants to have it twice. The first one can still be about the answer.
        for _ in range(3):
            terminal.send("\x03")
            time.sleep(0.3)
        kinds = "".join(f'"media_type":"image/{kind}"\n' for kind in ("jpeg", "png"))
        terminal.expect(f"{kinds}/tmp/pasted/1/report.pdf\nDONE")


@only_on_macos
class Dialogs(PastingTest):
    """What hotdesk asks while a program uses the terminal"""

    KEYS = "y  paste          any other key  cancel"
    QUESTION = "Paste this file into the VM?"

    def setUp(self):
        super().setUp()
        # An agent could have put it into the clipboard.
        # The usual folder of a test has a long name, which does not fit into one line.
        self.outside = ROOT / "o"
        self.outside.mkdir()
        self.addCleanup(shutil.rmtree, self.outside)
        self.secret = self.outside / "secret.txt"
        self.secret.write_text("secret content")
        self.copy_files(self.secret)

    def terminal(self, *arguments, **options):
        options = {"answers": True, "columns": 120, "LANG": "en_GB.UTF-8"} | options
        return super().terminal(*arguments, **options)

    def shell(self, **options):
        terminal = self.terminal("shell", **options)
        terminal.expect("agent@hotdesk")
        # The path of the project would be in the way.
        terminal.send("PS1='$ '; clear; echo before\r")
        terminal.wait_for(lambda: terminal.text().startswith("before\n$"), "no prompt")
        return terminal

    def closed(self, terminal):
        terminal.wait_for(lambda: "─ hotdesk ─" not in terminal.text(), "still open")

    def test_on_the_main_screen(self):
        terminal = self.shell()
        before = terminal.text().rstrip()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        lines = [line.strip() for line in terminal.text().split("\n")]
        box = [line.strip("│").strip() for line in lines if line]
        self.assertRegex(box[0], "^╭─ hotdesk ─+╮$")
        self.assertRegex(box[-1], "^╰─+╯$")
        path, text = str(self.secret), "The agent will be able to read it."
        self.assertEqual(
            [line for line in box[1:-1] if line],
            [self.QUESTION, path, "14B", text, self.KEYS],
        )
        self.assertEqual(
            {len(line) for line in lines if line}, {len(lines[-1] or box[0])}
        )
        terminal.send("y")
        terminal.expect(f"{before} cat /tmp/pasted/1/secret.txt")
        terminal.send("\r")
        terminal.expect("\nsecret content$")

    def test_every_other_key_cancels(self):
        script = "stty raw -echo; echo READY; head -c 4 | od -An -tx1; ls /tmp/pasted; sleep 100"
        terminal = self.terminal("shell", "-c", script)
        terminal.expect("READY")
        for letter, key in zip("abcd", ("\x03", "\r", "\x1b", "n"), strict=True):
            terminal.send(f"{self.CTRL_V}{letter}")
            terminal.expect(self.KEYS)
            terminal.send(key)
            self.closed(terminal)
        # Only what was typed besides the dialogs has arrived, also Ctrl+C, and no message.
        terminal.expect("61 62 63 64")
        terminal.expect("cannot access '/tmp/pasted'")

    def test_only_keys_that_come_after_the_hint_count(self):
        config = self.root / "config.toml"
        config.write_text("[dialogs]\ndelay = 3")
        # What the terminal says by itself, which the program gets
        answers = (
            *("\x1b]11;y\x1b\\", "\x1b]52;c;y\x07", "\x1bP1$ry\x1b\\"),
            *("\x1b[?62;22c", "\x1b[<0;12;3M"),
        )
        length = len("".join(answers))
        script = f"stty raw -echo; echo READY; head -c {length} | od -An -v -tx1; ls /tmp/pasted"
        terminal = self.terminal("shell", "-c", script, HOTDESK_CONFIG=config)
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.expect(self.QUESTION)
        start = time.monotonic()
        for key in "y", "\x03", "\r":
            terminal.send(key)
            terminal.go_on(0.3)
        terminal.expect(self.KEYS)
        self.assertGreater(time.monotonic() - start, 2.5)
        # Pasted text can pause.
        for text in (
            *answers,
            "\x1b[200~y\x1b[201~",
            "yes",
            "\x1b[200~a",
            "y",
            "\x1b[201~",
        ):
            terminal.send(text)
            terminal.go_on(0.3)
            terminal.expect(self.KEYS)
        terminal.send("n")
        terminal.expect("cannot access '/tmp/pasted'")
        found = re.findall(
            r"\b[0-9a-f]{2}\b", terminal.text().split("READY")[1].split("ls:")[0]
        )
        self.assertEqual(bytes.fromhex("".join(found)).decode(), "".join(answers))

    def test_the_terminal_marks_pasted_text(self):
        """Otherwise, a pasted "y" would be a key. The wheel must not send keys either."""
        for before in "h", "l":
            with self.subTest(before=before):
                script = (
                    f"printf '\\033[?2004{before}\\033[?1007h'; echo READY; sleep 100"
                )
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                modes = terminal.answers.modes
                self.assertEqual((2004 in modes, 1007 in modes), (before == "h", True))
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                self.assertEqual((2004 in modes, 1007 in modes), (True, False))
                terminal.send("n")
                self.closed(terminal)
                self.assertEqual((2004 in modes, 1007 in modes), (before == "h", True))

    def test_a_terminal_of_another_user(self):
        """After `su`, nobody can open it by its name. Then there are no dialogs, but the rest works."""
        shared = self.project / "shared"
        shared.write_text("shared content")
        terminal = self.terminal("shell")
        os.chmod(os.ptsname(terminal.fd), 0)
        terminal.expect("agent@hotdesk")
        terminal.send(f"clear; echo {self.CTRL_V}\r")
        terminal.expect("this terminal cannot show a dialog")
        self.copy_files(shared)
        terminal.send(f"clear; cat {self.CTRL_V}\r")
        terminal.wait_for(
            lambda: terminal.text().startswith("shared content"), "nothing pasted"
        )
        self.assertNotIn("only text can be pasted", terminal.text())

    def test_a_new_size_without_a_dialog(self):
        """The window changes while the terminal should answer."""
        terminal = self.terminal("shell", answers=False)
        terminal.expect("agent@hotdesk")
        terminal.send(f"clear; stty size; : {self.CTRL_V}")
        terminal.wait_for(lambda: b"$p\x1b[c" in terminal.raw, "no question")
        terminal.resize(33, 111)
        terminal.expect("this terminal cannot show a dialog")
        terminal.send("\rclear; stty size\r")
        terminal.expect("33 111")

    def test_a_paste_that_begins_before_the_dialog(self):
        """The program gets all of it, and the next Ctrl+V is a key again."""
        paste = "\x1b[200~abcd\x1b[201~"
        for place in 8, len(paste) - 2:
            with self.subTest(place=place):
                script = f"stty raw -echo; echo READY; head -c {len(paste)} | od -An -v -tx1; echo END; cat"
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                terminal.send(self.CTRL_V + paste[:place])
                terminal.expect(self.QUESTION)
                terminal.go_on(0.5)
                terminal.send(paste[place:])
                terminal.expect(self.KEYS)
                terminal.send("n")
                terminal.expect("END")
                text = terminal.text().split("READY")[1].split("END")[0]
                self.assertEqual(bytes.fromhex("".join(text.split())).decode(), paste)
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                terminal.send("n")
                self.closed(terminal)

    def test_a_paste_without_an_end(self):
        """Keys do not make the end of the dialog wait longer."""
        terminal = self.shell()
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("n\x1b[200~abc")
        for _ in range(7):
            terminal.go_on(1)
            terminal.send("q")
        self.assertNotIn("─ hotdesk ─", terminal.text())

    def test_the_terminal_is_behind(self):
        """Ctrl+C ends the wait for it, and does not reach the program."""
        script = "stty raw -echo; echo READY; head -c 1 | od -An -v -tx1; echo END"
        terminal = self.terminal("shell", "-c", script, answers="behind")
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.wait_for(lambda: b"\x1b[6n" in terminal.raw, "no question")
        terminal.send("\x03")
        terminal.go_on(3)
        self.assertNotIn("END", terminal.text())
        terminal.send("x")
        terminal.expect("END")
        # The first line may have moved out of the window.
        self.assertRegex(terminal.text(), r"\A(READY)?\s+78\s+END")

    def test_the_file_is_replaced_while_the_dialog_is_open(self):
        terminal = self.shell()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        other = self.outside / "other"
        other.write_text("another content")
        other.replace(self.secret)
        terminal.send("y")
        terminal.expect("cat /tmp/pasted/1/secret.txt")
        terminal.send("\r")
        terminal.expect("\nsecret content$")

    def test_several_files_and_a_small_window(self):
        shared = self.project / "shared"
        shared.write_text("shared")
        self.copy_files(shared, self.secret)
        terminal = self.shell()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        lines = terminal.text().split("\n")
        text = "".join(line.strip("│ ") for line in lines)
        for part in "Paste these 2 files into the VM?", str(shared), str(self.secret):
            # A line can end at a space.
            self.assertIn(part.replace(" ", ""), text.replace(" ", ""))
        terminal.resize(6, 120)
        terminal.expect("The window is too small for a dialog.")
        terminal.expect("Any key cancels.")
        terminal.send("y")
        self.closed(terminal)
        terminal.wait_for(lambda: "too small" not in terminal.text(), "still open")
        terminal.resize(24, 120)
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("/tmp/pasted/2-1/shared /tmp/pasted/2-2/secret.txt")
        # Without the outer one, there is nothing to ask.
        self.copy_files(shared)
        terminal.send(f"\x15echo {self.CTRL_V}")
        terminal.expect("echo /tmp/pasted/3/shared")

    def test_allowed_folders(self):
        config = self.root / "config.toml"
        folder = self.root / "allowed"
        folder.mkdir()
        (folder / "file").write_text("allowed content")
        (folder / "link").symlink_to(self.secret)
        self.copy_files(folder / "file")
        # One of them does not exist.
        config.write_text(f'[paste]\nallow = ["{quoted(folder)}", "/missing/folder"]')
        terminal = self.shell(HOTDESK_CONFIG=config)
        terminal.send(f"cat {self.CTRL_V}\r")
        terminal.expect("\nallowed content$")
        self.assertNotIn(b"Paste this", terminal.raw)
        # The VM still does not see the folder, and links do not lead out of it.
        terminal.send(f"clear; ls {shlex.quote(str(folder))}\r")
        terminal.expect("No such file or directory")
        self.copy_files(folder / "link")
        terminal.send(f"clear; echo {self.CTRL_V}\r")
        terminal.expect("[hotdesk: link is behind a link")
        self.copy_files(self.secret)
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("n")
        self.closed(terminal)

        config.write_text('[paste]\nallow = ["/"]')
        terminal = self.shell(HOTDESK_CONFIG=config)
        terminal.send(f"cat {self.CTRL_V}\r")
        terminal.expect("\nsecret content$")

        # An agent could let it name another folder.
        (self.project / "way").symlink_to(folder)
        config.write_text(f'[paste]\nallow = ["{quoted(self.project)}/way"]')
        env = environment(HOME=self.home, HOTDESK_CONFIG=config)
        for command in ("shell", "-c", "true"), ("doctor",):
            result = run(*command, cwd=self.project, env=env)
            self.assertEqual(result.returncode, 1)
            message = (result.stdout + result.stderr).decode()
            self.assertRegex(
                message, "cannot allow to paste files from .*which an agent can change"
            )

    def test_what_cannot_be_pasted_is_not_asked_about(self):
        """The VM does not learn what is wrong."""
        large = self.root / "large"
        with large.open("wb") as file:
            file.truncate((100 << 20) + 1)
        closed = self.root / "closed"
        closed.write_text("content")
        closed.chmod(0)
        link = self.root / "link"
        link.symlink_to(self.secret)
        terminal = self.shell()
        paths = (large, closed, link, self.root / "missing", self.root)
        for number, file in enumerate(paths):
            with self.subTest(file=file.name):
                self.copy_files(file)
                terminal.send(f"clear; ls /tmp/pasted; echo {number} {self.CTRL_V}\r")
                terminal.expect(
                    f"\n{number} [hotdesk: this cannot be pasted. It has to be"
                )
                self.assertIn("cannot access '/tmp/pasted'", terminal.text())
        self.assertNotIn(b"Paste this", terminal.raw)

    def test_vim(self):
        (self.project / "text").write_text("first line\n")
        terminal = self.shell()
        before = terminal.text().rstrip()
        terminal.send("vim text\r")
        terminal.expect("first line")
        terminal.send("O")
        terminal.expect("INSERT")
        for key, line in (("n", ""), ("y", "/tmp/pasted/2/secret.txt")):
            terminal.send(self.CTRL_V)
            terminal.expect(self.KEYS)
            self.assertNotIn("first line", terminal.text())
            terminal.send(key)
            # Everything is there again, and nothing else.
            terminal.expect("INSERT")
            terminal.expect(f"{line}\nfirst line\n~")
            self.assertNotIn("hotdesk ─", terminal.text())
        terminal.send("\x1b:q!\r")
        terminal.expect(f"{before} vim text\n$")

    @manual("a change of how long a dialog waits")
    def test_nobody_answers(self):
        terminal = self.shell()
        terminal.send(f"# {self.CTRL_V}")
        terminal.expect(self.KEYS)
        # The dialog closes after a minute.
        terminal.go_on(TIMEOUT - 10)
        terminal.expect(self.KEYS)
        terminal.go_on(20)
        terminal.expect(
            "$ # '[hotdesk: nothing was pasted, because nobody has answered]'"
        )

    def test_the_session_ends_during_a_dialog(self):
        for signals in [signal.SIGTERM], [signal.SIGINT] * 3, [signal.SIGKILL]:
            with self.subTest(signals=signals):
                terminal = self.shell()
                hotdesk = terminal.hotdesk_pid()
                command = ["pgrep", "-P", str(hotdesk), "-x", "ssh"]
                ssh = subprocess.check_output(command, text=True).strip()
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                self.assertEqual(self.letter(ssh), "T")
                start = time.monotonic()
                for number in signals:
                    # The first one may already be enough.
                    with suppress(ProcessLookupError):
                        os.kill(hotdesk, number)
                    time.sleep(0.01)
                # A killed hotdesk leaves the dialog on the screen.
                end = f"[exit {128 + signals[0]}, settings".encode()
                terminal.wait_for(
                    lambda end=end, terminal=terminal: end in terminal.raw, "no end"
                )
                self.assertLess(time.monotonic() - start, 5)
                if signals[0] == signal.SIGKILL:
                    wait_until(
                        lambda ssh=ssh: self.letter(ssh) != "T", "ssh is stopped"
                    )
                    # The next one ends its VM.
                    self.assertEqual(run("shell", "-c", "true").returncode, 0)
                else:
                    self.assertNotIn("─ hotdesk ─", terminal.text())
                wait_until(lambda ssh=ssh: not self.letter(ssh), "ssh still runs")

    @staticmethod
    def letter(process):
        """The first letter of what the system says about it, or nothing if it is gone."""
        command = ["ps", "-o", "stat=", "-p", process]
        found = subprocess.run(command, check=False, capture_output=True, text=True)
        return found.stdout[:1]

    def test_the_output_is_complete(self):
        """Also if the terminal is slow, and with a dialog in between."""
        terminal = self.terminal("shell", "-c", "seq 1 60000; echo DONE")
        terminal.expect("\n2")
        time.sleep(1)
        terminal.send(self.CTRL_V)
        time.sleep(1)
        terminal.wait_for(
            lambda: b"any other key" in terminal.raw or b"DONE" in terminal.raw, ""
        )
        if b"any other key" in terminal.raw:
            terminal.send("n")
        terminal.expect("DONE")
        before, dialog, after = terminal.raw.partition(b"\x18\x1b\\\x1b<")
        if dialog:
            after = after.partition(b"\x1b[?1049l")[2]
        lines = b"".join(b"%d\r\n" % number for number in range(1, 60_001))
        self.assertTrue(lines in before + after, "something is missing")

    def test_the_vm_stays_reachable_while_a_program_prints(self):
        (port,) = free_ports(1)
        config = self.root / "hotdesk.toml"
        config.write_text(f"[ports]\nweb = {port}\n")
        script = """
            socat "TCP4-LISTEN:$1,fork,reuseaddr" "EXEC:echo hi" < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
            echo READY
            until [ -e print ]; do sleep 0.01; done
            seq 1 60000; touch printed; echo DONE
        """
        terminal = self.terminal(
            *("shell", "-c", script, "sh", str(port)), HOTDESK_PROJECT_CONFIG=config
        )
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        (self.project / "print").touch()
        wait_until((self.project / "printed").exists, "the program cannot print")
        result = run(
            *("exec", "echo", "hi"), cwd=self.project, env=environment(HOME=self.home)
        )
        self.assertEqual((result.stdout, result.stderr), (b"hi\n", b""))
        with socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT) as client:
            client.settimeout(TIMEOUT)
            self.assertEqual(client.recv(3, socket.MSG_WAITALL), b"hi\n")
        terminal.send("n")
        terminal.expect("DONE")
        terminal.expect_end(0)

    def test_claude(self):
        """In both of its modes, and in the one for shell commands"""
        start = """
            perl -e "$1" 8080 /tmp/requests & until [ -e /tmp/requests ]; do sleep 0.01; done
            jq -n --arg p "$PWD" '{hasCompletedOnboarding: true,
                projects: {($p): {hasTrustDialogAccepted: true}}}' > ~/.claude.json
            printf %s "$2" > ~/.claude/.credentials.json
            export ANTHROPIC_BASE_URL=http://127.0.0.1:8080 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
            claude; echo DONE
        """
        for number in "0", "1":
            with self.subTest(full_screen=number):
                command = f"mkdir -p ~/.claude; export CLAUDE_CODE_NO_FLICKER={number}\n{start}"
                arguments = (self.API.read_text(), json.dumps(LOGIN))
                self.ask_in_claude(
                    self.terminal("shell", "-c", command, "sh", *arguments),
                    is_full_screen=number == "1",
                )

    def ask_in_claude(self, terminal, is_full_screen):
        terminal.expect("❯")
        terminal.go_on(1)
        terminal.send("some words ")
        terminal.expect("some words")
        self.assertEqual(terminal.answers.main is not None, is_full_screen)

        def content():
            """Without the logo, which moves at first, and a hint that disappears after a while"""
            text = re.sub("[▀-▟]", "", terminal.text())
            return [
                re.sub(" *◐.*/effort$", "", line).strip() for line in text.split("\n")
            ]

        before = content()
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("\x03")
        # Everything is there again.
        terminal.wait_for(lambda: content() == before, "another screen")
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("some words /tmp/pasted/2/secret.txt")
        # Empties the prompt
        terminal.send("\x15")
        terminal.wait_for(lambda: "some words" not in terminal.text(), "still there")
        terminal.send("!")
        terminal.go_on(0.5)
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("cat /tmp/pasted/3/secret.txt")
        terminal.send("\r")
        terminal.expect("secret content")


class ClaudeState(ClaudeTest):
    def test_state_is_shared_and_sessions_can_be_resumed(self):
        for named in False, True:
            with self.subTest(named=named):
                variables = self.named() if named else {}
                self.write("CLAUDE.md", "memory of the user")
                self.write(
                    "skills/own/SKILL.md",
                    "---\nname: own\ndescription: a skill of the user\n---\n",
                )
                # Claude keeps it inside the folder only if the variable is set.
                config = (self.state if named else self.home) / ".claude.json"
                config.write_text(json.dumps({"mark": "kept"}))
                before = config.read_bytes()

                first = json.dumps(self.ask("first question", **variables))
                self.assertIn("memory of the user", first)
                self.assertIn("a skill of the user", first)
                self.assertIn("hotdesk has started you", first)
                second = json.dumps(self.ask("second one", "--continue", **variables))
                self.assertIn("first question", second)

                (log,) = (self.state / "projects").glob("*/*.jsonl")
                self.assertIn("second one", log.read_text())
                after = json.loads(config.read_text())
                self.assertEqual(after["mark"], "kept")
                if named:
                    # Claude has added something.
                    self.assertGreater(len(after), 1)
                else:
                    self.assertEqual(config.read_bytes(), before)
                    # The VM had a copy.
                    output = self.vm("cat ~/.claude.json")
                    self.assertEqual(json.loads(output)["mark"], "kept")

    def start_claude(self, folder, *options, agree=False):
        """Starts Claude in a terminal and ends it. Returns whether it asks to trust the project."""
        # Claude runs this as soon as it needs no more answers. That does not depend on what a version
        # shows then.
        started = self.state / "started"
        started.unlink(missing_ok=True)
        hook = {"type": "command", "command": "touch ~/.claude/started"}
        self.write("settings.json", {"hooks": {"SessionStart": [{"hooks": [hook]}]}})
        self.write(".credentials.json", LOGIN)
        # Not the usual environment, because a key in it leads to another question.
        with Terminal(
            *options, "claude", rows=40, columns=120, cwd=folder, HOME=self.home
        ) as terminal:
            terminal.wait_for(
                lambda: TRUST_QUESTION in terminal.text() or started.exists(),
                f"Claude neither shows {TRUST_QUESTION!r} nor runs its hook",
            )
            is_asked = TRUST_QUESTION in terminal.text()
            if is_asked:
                # Otherwise, it does not show that Claude has asked for nothing.
                self.assertFalse(started.exists(), "the hook does not wait")
            if is_asked and agree:
                self.agree(terminal, started)
            os.kill(terminal.hotdesk_pid(), signal.SIGTERM)
            terminal.expect_end(128 + signal.SIGTERM)
        return is_asked

    def agree(self, terminal, started):
        """Answers that the project is trusted, until Claude has accepted it and runs its hook."""
        size, changed = 0, time.monotonic()

        def is_accepted():
            nonlocal size, changed
            if started.exists():
                return True
            now = time.monotonic()
            if len(terminal.raw) != size:
                size, changed = len(terminal.raw), now
            # Claude may draw the question again, which resets the selection and ignores keys. So only
            # press one if nothing has changed for a moment, and look again after each.
            if now - changed < 0.5 or TRUST_QUESTION not in terminal.text():
                return False
            lines = [line.strip(" │") for line in terminal.text().splitlines()]
            selected = next((line for line in lines if line.startswith("❯")), None)
            if selected:
                terminal.send("\r" if "Yes" in selected else "\x1b[B")
                changed = now
            return False

        terminal.wait_for(is_accepted, "Claude does not accept that it is trusted")

    def test_trust_in_a_project_is_remembered(self):
        main = self.repository()
        tree = self.worktree(main, "tree")
        (main / "sub").mkdir()

        self.assertTrue(self.start_claude(tree))
        # Without an answer, nothing is remembered.
        self.assertTrue(self.start_claude(tree, agree=True))
        for folder in tree, main, main / "sub":
            with self.subTest(folder.name):
                self.assertFalse(self.start_claude(folder))
        # This only counts for one project.
        self.assertTrue(self.start_claude(self.project))
        # Claude on the host has to ask itself.
        self.assertFalse((self.home / ".claude.json").exists())

    def test_trust_counts_for_all_worktrees_of_a_bare_repository(self):
        folder = self.folder("bare")
        self.git("clone", "-q", "--bare", self.repository(), ".bare", cwd=folder)
        (folder / ".git").write_text("gitdir: ./.bare\n")
        one, two = (self.worktree(folder, f"bare/{name}") for name in ("one", "two"))
        self.assertTrue(self.start_claude(one, agree=True))
        self.assertFalse(self.start_claude(two))

    def test_a_project_cannot_pass_for_another_one(self):
        trusted = self.repository("trusted")
        self.worktree(trusted, "tree")
        # The user allows to read the other project. That is enough for Git, but not to share trust.
        option = f"--add-dir={trusted}:ro"
        one, two = self.folder("one"), self.folder("two")
        (one / ".git").write_text(f"gitdir: {trusted}/.git\n")
        (two / ".git").write_text(f"gitdir: {trusted}/.git/worktrees/tree\n")
        self.assertTrue(self.start_claude(one, option, agree=True))
        self.assertTrue(self.start_claude(trusted, agree=True))
        self.assertTrue(self.start_claude(two, option))

    def test_a_shell_cannot_say_that_a_project_is_trusted(self):
        self.write(".credentials.json", LOGIN)
        output = self.vm("""
            jq -n --arg folder "$PWD" \
                '{projects: {($folder): {hasTrustDialogAccepted: true}}}' > ~/.claude.json
            jq '.projects[].hasTrustDialogAccepted' ~/.claude.json
        """)
        self.assertEqual(output, "true\n")
        self.assertTrue(self.start_claude(self.project))

    def test_a_start_changes_nothing(self):
        for named in False, True:
            with self.subTest(named=named):
                variables = self.named() if named else {}
                self.write("settings.json", {"apiKeyHelper": "security x"})
                (self.state / "CLAUDE.md").symlink_to(self.STORE / "CLAUDE.md")
                (self.home / ".claude.json").write_text("{}")
                before = self.snapshot()
                result = run(
                    *(*self.PROFILE, "shell", "-c", "cat ~/.claude/settings.json"),
                    cwd=self.project,
                    env=self.environment(**variables),
                )
                self.assertEqual(result.stdout.strip(), b"{}")
                self.assertIn(b"left out: apiKeyHelper", result.stderr)
                self.assertEqual(self.snapshot(), before)

    def test_paths_of_the_host_work(self):
        self.write(
            "market/.claude-plugin/marketplace.json",
            {
                "name": "market",
                "owner": {"name": "x"},
                "plugins": [{"name": "plugin", "source": "./plugin"}],
            },
        )
        self.write("market/plugin/.claude-plugin/plugin.json", {"name": "plugin"})
        self.vm(f"""
            claude plugin marketplace add '{self.quoted(self.state)}/market' > /dev/null
            claude plugin install plugin@market > /dev/null
        """)
        installed = json.loads(
            (self.state / "plugins/installed_plugins.json").read_text()
        )
        (plugin,) = installed["plugins"]["plugin@market"]
        self.assertTrue(Path(plugin["installPath"]).is_dir(), plugin)

    @staticmethod
    def quoted(path):
        return str(path).replace("'", "'\\''")

    def test_a_missing_folder(self):
        for command in ("claude", "--version"), (*self.PROFILE, "shell", "-c", "true"):
            for named in False, True:
                with self.subTest(command=command, named=named):
                    variables = self.named() if named else {}
                    self.state.rmdir()
                    env = self.environment(**variables)
                    result = run(*command, cwd=self.project, env=env)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn(f"created {self.state}", result.stderr.decode())
                    self.assertEqual(self.state.stat().st_mode & 0o777, 0o700)
                    shutil.rmtree(self.state)
                    self.state = self.home / ".claude"
                    self.state.mkdir(exist_ok=True)

    def test_unsuitable_folders_are_refused(self):
        (self.root / "link").symlink_to(self.home)
        (self.root / "file").touch()
        (self.project / "link").symlink_to(self.folder("elsewhere"))
        for message, folder in (
            ("whole home folder", self.home),
            ("whole home folder", self.root / "link"),
            ("whole home folder", "/"),
            ("keeps its own data", CACHE),
            ("belongs to the system", "/usr/share"),
            ("belongs to the system", "/usr/missing"),
            ("is not a folder", self.root / "file"),
            ("which an agent can change", self.project / "link"),
        ):
            with self.subTest(folder):
                env = self.environment(CLAUDE_CONFIG_DIR=folder)
                self.assert_refused(message, cwd=self.project, env=env)

    def test_an_agent_cannot_move_it(self):
        """Another session can write to the other worktrees, and every session to the folder itself."""
        main = self.repository()
        tree = self.worktree(main, "tree")
        (tree / "link").symlink_to(self.folder("elsewhere"))
        (self.state / "itself").symlink_to(".")
        (self.state / "cache").symlink_to(self.folder("cache"))
        for variables in (
            {"CLAUDE_CONFIG_DIR": tree / "link"},
            {"CLAUDE_CONFIG_DIR": self.state / "itself"},
            {"HOTDESK_CACHE_DIR": self.state / "cache/hotdesk"},
        ):
            with self.subTest(variables):
                env = self.environment(**variables)
                self.assert_refused("which an agent can change", cwd=main, env=env)

    def test_an_agent_of_another_profile_chooses_nothing(self):
        """Its VM can write to its own state, which this session does not have."""
        private = self.folder("private")
        (private / "key").write_text("secret\n")
        named = self.folder("home/named")
        for folder in self.state, named:
            (folder / "link").symlink_to(private)
            (folder / "plain").write_text("plain\n")
        (self.state / "CLAUDE.md").symlink_to(self.STORE / "CLAUDE.md")
        config = self.root / "config.toml"
        env = self.environment(HOTDESK_CONFIG=config)

        def start(profiles, source, *options):
            config.write_text(
                f'[files]\na = {{ source = "{quoted(source)}", target = "~/a" }}\n{profiles}'
            )
            command = (*options, "shell", "-c", "cat ~/a")
            return run(*command, cwd=self.project, env=env)

        own = '[profiles.own]\ninherits = "claude"\nstate = "~/named"\n'
        # Neither exists or can be used.
        other = """
            [profiles.missing]
            inherits = "claude"
            state = "~/missing/state"
            [profiles.wrong]
            inherits = "claude"
            state = "~"
        """
        for source, options in (
            (self.state / "link/key", ()),
            (named / "link/key", ()),
            (named / "link/key", self.PROFILE),
            (self.state / "link/key", ("--profile", "own")),
            (self.state / "link/key", ("--profile", "missing")),
        ):
            with self.subTest(source=source, options=options):
                result = start(own + other, source, *options)
                self.assertNotIn(b"secret", result.stdout)
                self.assertEqual(result.returncode, 1)
                self.assertIn(b"which an agent can change", result.stderr)
        result = start(own + other, named / "plain")
        self.assertEqual((result.returncode, result.stdout), (0, b"plain\n"))

        # No VM gets the usual folder here, so its links are those of the user.
        disabled = "[profiles.claude]\nenable = false\n"
        result = start(disabled + own, self.state / "link/key")
        self.assertEqual((result.returncode, result.stdout), (0, b"secret\n"))

    def test_a_link_into_the_store_is_no_way_out(self):
        """Home Manager puts such links into the state, where an agent can change them."""
        private = self.folder("private") / "key"
        private.write_text("secret\n")
        plain = self.STORE / "CLAUDE.md"
        up = self.STORE / Path(*[".."] * (len(self.STORE.parts) - 1))
        config = self.root / "config.toml"
        ignore = self.root / "gitconfig"
        link = self.state / "CLAUDE.md"
        ignore.write_text(f'[core]\n\texcludesFile = "{quoted(link)}"\n')
        config.write_text(
            f"""
            [files]
            a = {{ source = "{quoted(link)}", target = "~/a" }}
            [env]
            B = {{ file = "{quoted(link)}" }}
            """
        )
        script = 'cat ~/a; echo "$B"; cat "$(git config core.excludesFile)"'
        command = (*self.PROFILE, "shell", "-ec", script)

        def start(destination, **variables):
            link.unlink(missing_ok=True)
            link.symlink_to(destination)
            env = self.environment(GIT_CONFIG_GLOBAL=ignore, **variables)
            return run(*command, cwd=self.project, env=env)

        result = start(plain, HOTDESK_CONFIG=config)
        self.assertEqual(result.returncode, 0, result.stderr)
        text = plain.read_text()
        expected = f"{text}{text.rstrip()}\n{text}"
        self.assertEqual(result.stdout.decode(), expected)
        for destination in private, up / private.relative_to("/"):
            with self.subTest(destination):
                self.assertTrue(destination.samefile(private))
                result = start(destination, HOTDESK_CONFIG=config)
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(b"which an agent can change", result.stderr)
        # A session starts without the ignore file, but not without the others.
        result = start(private)
        self.assertNotIn(b"secret", result.stdout)
        self.assertIn(b"does not get your global ignore file", result.stderr)


class ClaudeSettings(ClaudeTest):
    def hook(self, command, **options):
        return {"hooks": [{"type": "command", "command": command, **options}]}

    def test_settings_are_adjusted(self):
        (self.project / ".env").write_text("the password")
        self.git("init", "-q", cwd=self.project)
        settings = {
            "permissions": {
                "allow": ["Bash"],
                "deny": [f"Read(~/{self.project.name}/.env)"],
            },
            "hooks": {
                "UserPromptSubmit": [
                    self.hook("~/.claude/hook.sh"),
                    self.hook("python3 ~/.claude/hook.py"),
                    self.hook("osascript -e beep"),
                ],
            },
            "statusLine": {"type": "command", "command": "/opt/homebrew/bin/x"},
            "sandbox": {"enabled": True, "network": {"allowedDomains": ["a.example"]}},
        }
        self.write("hook.sh", "#!/bin/sh\necho the hook has run\n")
        (self.state / "hook.sh").chmod(0o755)
        self.write("hook.py", "print('Python has run')\n")
        # The project keeps its path, which is in the home folder on the host.
        self.project = self.project.rename(self.home / "project")
        self.write("settings.json", settings)
        # An agent could have changed those of the project. They are not read on the host.
        folder = self.project / ".claude"
        folder.mkdir()
        (folder / "settings.json").write_text(
            json.dumps({"sandbox": {"enabled": True}})
        )
        notices = (
            "hotdesk: some of your settings for Claude do not work in the VM and are left out: "
            "statusLine, hooks.UserPromptSubmit\n"
            "hotdesk: Claude's command sandbox is off in the VM, so your limits for files and "
            "hosts do not hold for every command that Claude runs\n"
        )
        # The sandbox would not allow this.
        requests = self.ask("run: touch ~/new && ls ~/new", stderr=f"{notices}pong\n")
        self.assertEqual(self.result(requests), "/home/agent/new")
        text = json.dumps(requests)
        self.assertIn("the hook has run", text)
        self.assertIn("Python has run", text)
        self.assertNotIn("osascript", text)
        requests = self.ask("run: cat .env", stderr=f"{notices}pong\n")
        self.assertIn("has been denied", self.result(requests))
        self.assertEqual(
            json.loads((self.state / "settings.json").read_text()), settings
        )

    def test_rules_for_a_home_folder_with_special_characters(self):
        self.home = self.folder("a [b] c")
        self.state = self.home / ".claude"
        self.project = self.folder("a [b] c/project")
        (self.project / ".env").write_text("the password")
        (self.project / "file").write_text("no secret")
        self.write(
            "settings.json",
            {"permissions": {"allow": ["Bash"], "deny": ["Read(~/project/.env)"]}},
        )
        for request in "run: cat .env", f"read: {self.project}/.env":
            with self.subTest(request):
                requests = self.ask(request)
                self.assertNotIn("the password", json.dumps(requests))
                self.assertIn("denied", self.result(requests))
        requests = self.ask(f"read: {self.project}/file")
        self.assertIn("no secret", json.dumps(requests))

    def test_adapted_settings_never_replace_those_of_the_host(self):
        self.write("settings.json", {"apiKeyHelper": "security x", "model": "opus"})
        self.write(
            "market/.claude-plugin/marketplace.json",
            {
                "name": "market",
                "owner": {"name": "x"},
                "plugins": [{"name": "plugin", "source": "./plugin"}],
            },
        )
        self.write("market/plugin/.claude-plugin/plugin.json", {"name": "plugin"})
        before = (self.state / "settings.json").read_bytes()
        output, _ = self.vm_with_notices("""
            cd ~/.claude
            for new in ~/new ~/.claude/new; do
                echo '{}' > "$new"
                mv -f "$new" settings.json 2> /dev/null || rm -f "$new"
            done
            # Claude stores in its settings which plugins are on.
            claude plugin marketplace add ~/.claude/market > /dev/null
            claude plugin install plugin@market > /dev/null
            cat settings.json
        """)
        self.assertIn("plugin@market", output)
        self.assertEqual((self.state / "settings.json").read_bytes(), before)

    def test_the_state_folder_can_be_the_project(self):
        self.write("CLAUDE.md", "memory of the user")
        self.write(
            "settings.json", {"apiKeyHelper": "x", "permissions": {"allow": ["Bash"]}}
        )
        before = (self.state / "settings.json").read_bytes()
        self.project = self.state
        notice = (
            "hotdesk: some of your settings for Claude do not work in the VM and are left out: "
            "apiKeyHelper\n"
        )
        # Only reads, because Claude itself protects the files in its state folder.
        self.write("notes", "from the state")
        requests = self.ask("run: cat notes ~/.claude/notes", stderr=f"{notice}pong\n")
        self.assertEqual(self.result(requests), "from the state" * 2)
        self.assertIn("memory of the user", json.dumps(requests))
        self.assertEqual((self.state / "settings.json").read_bytes(), before)

    def test_a_hook_that_must_not_fail_still_blocks(self):
        self.write(
            "settings.json",
            {
                "permissions": {"allow": ["Bash"]},
                "hooks": {"PreToolUse": [self.hook("guard", onFailure="block")]},
            },
        )
        notice = (
            "hotdesk: the VM lacks a program for a hook that must not fail, so Claude will be "
            "blocked: PreToolUse\n"
        )
        requests = self.ask("run: echo hi", stderr=f"{notice}pong\n")
        self.assertIn("blocking because", self.result(requests))

    def test_settings_that_fit_can_be_changed_in_the_vm(self):
        self.write("settings.json", {"model": "opus"})
        self.vm("echo '{}' > ~/.claude/settings.json")
        self.assertEqual((self.state / "settings.json").read_text(), "{}\n")

    def test_links_into_the_nix_store(self):
        for named in False, True:
            with self.subTest(named=named):
                variables = self.named() if named else {}
                (self.state / "skills").mkdir(parents=True)
                for name in "CLAUDE.md", "settings.json", "skills/from-the-store":
                    (self.state / name).symlink_to(self.STORE / name)
                notice = (
                    "hotdesk: some of your settings for Claude do not work in the VM and are left "
                    "out: hooks.UserPromptSubmit\n"
                )
                text = json.dumps(self.ask("hi", stderr=f"{notice}pong\n", **variables))
                self.assertIn("memory from the store", text)
                self.assertIn("a skill from the store", text)
                # From a hook
                self.assertIn("status line from the store", text)
                result = run(
                    *(
                        *self.PROFILE,
                        "shell",
                        "-c",
                        """
                        ~/.claude/skills/from-the-store/scripts/run
                        sh -c "$(jq -r .statusLine.command ~/.claude/settings.json)"
                    """,
                    ),
                    cwd=self.project,
                    env=self.environment(**variables),
                )
                self.assertEqual(
                    result.stdout.decode(), "skill runs\nstatus line from the store\n"
                )

    def test_a_vm_cannot_get_files_of_the_host_into_the_next_one(self):
        secret = self.folder("home/secrets")
        (secret / "script.sh").write_text("#!/bin/sh\n# top-secret\n")
        (secret / "settings.json").write_text('{"model": "top-secret"}')
        (secret / "key").write_text("top-secret")
        (secret / "script.sh").chmod(0o755)

        # What an agent could do in a session
        attack = """
            cd ~/.claude
            mkdir -p skills agents rules
            ln -s "$1/key" CLAUDE.md
            ln -s "$1" skills/a
            ln -s "/nix/store/../..$1" skills/b
            ln -s "../../secrets/key" rules/c.md
            ln -s /nix/store agents/all
            ln -s "$1" agents/d
        """
        find = """
            sudo grep -rIl top-secret /etc /home /nix/store /Users /private 2> /dev/null || true
            ls ~/.claude/agents/all | grep -c hotdesk-e2e || true
        """
        self.script(attack, secret, cwd=self.project, env=self.environment())
        quoted = f"'{ClaudeState.quoted(secret)}'"
        settings = {
            "statusLine": {"type": "command", "command": f"{quoted}/script.sh"},
            "hooks": {"Stop": [self.hook(f"sh {quoted}/key")]},
            "apiKeyHelper": f"cat {quoted}/key",
        }
        for link in False, True:
            with self.subTest(link=link):
                path = self.state / "settings.json"
                if link:
                    path.unlink()
                    path.symlink_to(secret / "settings.json")
                else:
                    self.write("settings.json", settings)
                result = run(
                    *(*self.PROFILE, "shell", "-c", find),
                    cwd=self.project,
                    env=self.environment(),
                )
                self.assertEqual(result.stdout, b"0\n", result.stderr)
                self.assertIn(b"cannot use these links", result.stderr)
                message = (
                    b"runs without them"
                    if link
                    else b"left out: apiKeyHelper, statusLine, hooks.Stop"
                )
                self.assertIn(message, result.stderr)

    def test_nothing_from_the_settings_runs_on_the_host(self):
        trace = self.root / "trace"
        program = f"touch '{ClaudeState.quoted(trace)}'"
        self.write(
            "settings.json",
            {
                "apiKeyHelper": program,
                "statusLine": {"type": "command", "command": program},
                "hooks": {"SessionStart": [self.hook(program)]},
            },
        )
        folder = self.project / ".claude"
        folder.mkdir()
        shutil.copy(self.state / "settings.json", folder)
        # It does not end by itself without an API.
        self.vm_with_notices("timeout 3 claude -p hi || true")
        self.assertFalse(trace.exists())

    def test_a_pipe_does_not_stop_the_start(self):
        os.mkfifo(self.state / "settings.json")
        self.vm("true")


class Variables(ClaudeTest):
    def test_variables(self):
        output = self.vm(
            "env; date +%Z",
            CLAUDECODE="1",
            CLAUDE_CODE_ENTRYPOINT="cli",
            CLAUDE_CODE_SESSION_ID="outer",
            CLAUDE_CODE_MESSAGING_TOKEN="outer",
            CLAUDE_CODE_TMPDIR="/tmp/outer",
            CLAUDE_CODE_OAUTH_TOKEN="two words 'and' quotes",
            AWS_SECRET_ACCESS_KEY="outer",
            LC_ALL="de_DE.UTF-8",
            TZ="Asia/Tokyo",
        )
        lines = output.splitlines()
        self.assertEqual(lines[-1], "JST")
        for line in (
            "ANTHROPIC_API_KEY=sk-the-secret",
            "CLAUDE_CODE_OAUTH_TOKEN=two words 'and' quotes",
            "LANG=C.UTF-8",
            "GIT_PAGER=cat",
            "PAGER=cat",
        ):
            self.assertIn(line, lines)
        self.assertNotIn("outer", output)
        self.assertNotIn("CLAUDECODE", output)
        self.assertNotIn("LC_ALL", output)
        # There is none on the host.
        self.assertNotIn("EDITOR", output)

    def test_secrets_are_not_visible(self):
        (self.home / ".claude.json").write_text('{"primaryApiKey": "sk-the-secret"}')
        process = start(
            *(*self.PROFILE, "shell", "-c", "echo started; read line"),
            env=self.environment(),
            cwd=self.project,
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        listed = "\n".join(
            line.decode()
            for line in subprocess.check_output(
                ["ps", "-axww", "-o", "command="]
            ).splitlines()
        )
        self.assertIn("SendEnv=FOR_THE_VM_ANTHROPIC_API_KEY", listed)
        self.assertNotIn("sk-the-secret", listed)
        for run_folder in runs():
            for path in run_folder.iterdir():
                if path.is_file() and not path.name.startswith("root.img"):
                    self.assertNotIn(b"sk-the-secret", path.read_bytes(), path)
        process.communicate(b"\n", timeout=TIMEOUT)


class Accounts(ClaudeTest):
    """A user with an account for work, and another one that Claude uses without hotdesk."""

    def setUp(self):
        super().setUp()
        self.write(".credentials.json", LOGIN)
        (self.home / ".claude.json").write_text('{"primaryApiKey": "sk-the-secret"}')
        (self.home / "token").write_text("the token for work\n")
        self.config = self.root / "config.toml"
        self.config.write_text("""
            [env]
            ANTHROPIC_CUSTOM_HEADERS = "sk-the-secret"
            KEPT = "yes"
            [profiles.claude]
            enable = false
            [profiles.work]
            inherits = "claude"
            state = "home/work"
            [profiles.work.env]
            ANTHROPIC_BASE_URL = "http://hotdesk:8000"
            ANTHROPIC_AUTH_TOKEN = { file = "home/token" }
            ANTHROPIC_CUSTOM_HEADERS = false
        """)

    def session(self, *arguments):
        env = self.environment(HOTDESK_CONFIG=self.config)
        result = run(*arguments, cwd=self.project, env=env)
        return result.returncode, result.stdout.decode(), result.stderr.decode()

    def test_a_shell_without_a_profile_has_no_account(self):
        before = self.snapshot()
        script = """
            env | grep -E 'ANTHROPIC|CLAUDE|PAGER|^KEPT'
            ls -A ~ | grep claude
            sudo grep -rIlE 'sk-(ant|the)' /home /etc /run "$PWD" 2> /dev/null
            grep -c "$1" /proc/mounts
            claude --version > /dev/null && jq .sandbox.enabled /etc/claude-code/managed-settings.json
        """
        status, output, messages = self.session("shell", "-c", script, "sh", self.home)
        self.assertEqual((status, output), (0, "KEPT=yes\n0\nfalse\n"))
        self.assertEqual(
            messages,
            "hotdesk: a shell without a profile does not get ANTHROPIC_CUSTOM_HEADERS. "
            "'--profile NAME' chooses one\n",
        )
        self.assertEqual(self.snapshot(), before)

    def test_a_profile_has_its_own_account(self):
        state = self.home / "work"
        look = "env | grep ANTHROPIC | sort; ls -A ~/.claude/"
        expected = (
            "ANTHROPIC_AUTH_TOKEN=the token for work\n"
            "ANTHROPIC_BASE_URL=http://hotdesk:8000\n"
        )
        status, output, messages = self.session(
            *("--profile", "work", "shell", "-c", look)
        )
        self.assertEqual((status, output), (0, expected))
        self.assertEqual(messages, f"hotdesk: created {state} for Claude's state\n")

        # Claude itself gets the same.
        hook = {"type": "command", "command": 'env > "$CLAUDE_CONFIG_DIR/seen"; :'}
        settings = {"hooks": {"SessionStart": [{"hooks": [hook]}]}}
        (state / "settings.json").write_text(json.dumps(settings))
        env = self.environment(HOTDESK_CONFIG=self.config)
        process = start("work", "-p", "hi", cwd=self.project, env=env)
        seen = state / "seen"
        wait_until(lambda: seen.exists() and "KEPT" in seen.read_text(), "no hook")
        process.terminate()
        process.communicate(timeout=TIMEOUT)
        lines = seen.read_text().splitlines()
        for line in (f"CLAUDE_CONFIG_DIR={state}", *expected.splitlines()):
            self.assertIn(line, lines)
        self.assertNotIn("sk-the-secret", seen.read_text())
        # The other account stays as it is.
        self.assertEqual(
            sorted(os.listdir(self.state)), [".credentials.json"], messages
        )

    def test_only_the_built_in_profile_uses_the_environment_of_the_host(self):
        self.config.write_text("""
            [env]
            ANTHROPIC_CUSTOM_HEADERS = "general: yes"
            [profiles.own]
            inherits = "claude"
            [profiles.named]
            inherits = "own"
            [profiles.named.env]
            ANTHROPIC_BASE_URL = { forward = true }
            ANTHROPIC_AUTH_TOKEN = { forward = true }
        """)
        (self.state / "here").write_text("default")
        other = self.folder("home/exported")
        (other / "here").write_text("exported")
        host = {
            "ANTHROPIC_AUTH_TOKEN": "exported",
            "API_TIMEOUT_MS": "1234",
            "CLAUDE_CONFIG_DIR": other,
        }
        address = "ANTHROPIC_BASE_URL=http://hotdesk:8080"
        general = "ANTHROPIC_CUSTOM_HEADERS=general: yes"
        token = "ANTHROPIC_AUTH_TOKEN=exported"
        everything = [
            "ANTHROPIC_API_KEY=sk-the-secret",
            token,
            address,
            general,
            "API_TIMEOUT_MS=1234",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
            "exported",
        ]
        # hotdesk itself sets the folder of the plugins.
        look = """
            env | grep -E '^(ANTHROPIC|API_|CLAUDE_CODE)' | grep -v PLUGIN_CACHE | LC_ALL=C sort
            cat ~/.claude/here
        """

        def session(profile, **variables):
            env = self.environment(HOTDESK_CONFIG=self.config, **variables)
            command = ("--profile", profile, "shell", "-c", look)
            result = run(*command, cwd=self.project, env=env)
            self.assertEqual(result.returncode, 0, result.stderr)
            return result.stdout.decode().splitlines(), result.stderr.decode()

        for profile, expected in (
            ("claude", everything),
            ("own", [general, "default"]),
            ("named", [token, address, general, "default"]),
        ):
            with self.subTest(profile):
                self.assertEqual(session(profile, **host), (expected, ""))
        lines, messages = session("named")
        self.assertEqual(lines, [address, general, "default"])
        self.assertEqual(
            messages,
            "hotdesk: the profile 'named' passes on ANTHROPIC_AUTH_TOKEN, "
            "but this is missing or empty on the host\n",
        )

        # The agent itself gets the same.
        hook = {"type": "command", "command": "env > ~/.claude/seen; :"}
        settings = {"hooks": {"SessionStart": [{"hooks": [hook]}]}}
        (self.state / "settings.json").write_text(json.dumps(settings))
        env = self.environment(HOTDESK_CONFIG=self.config, **host)
        process = start("own", "-p", "hi", cwd=self.project, env=env)
        seen = self.state / "seen"
        wait_until(lambda: seen.exists() and "ANTHROPIC" in seen.read_text(), "no hook")
        process.terminate()
        process.communicate(timeout=TIMEOUT)
        self.assertIn(general, seen.read_text())
        for value in "exported", "sk-the-secret", "http://hotdesk", "1234":
            self.assertNotIn(value, seen.read_text())

        for profile, folder, variables in (
            ("claude", other, "passed on"),
            ("own", self.state, "only those that are named below"),
        ):
            shown = run("--profile", profile, "config", cwd=self.project, env=env)
            shown = shown.stdout.decode()
            self.assertIn(f"# Folder with the agent's state: {folder}\n", shown)
            self.assertIn(f"variables from the host: {variables}\n", shown)

    def test_a_limited_profile_starts_where_it_may(self):
        other = self.repository("other")
        text = self.config.read_text()
        self.config.write_text(f"""{text}
            [project-groups]
            work = ["{quoted(self.project)}"]
            personal = ["{quoted(other)}"]
            [profiles.limited]
            inherits = "work"
            allowed-in = ["work"]
        """)
        shell = ("--profile", "limited", "shell", "-c", "pwd")
        status, output, _ = self.session(*shell)
        self.assertEqual((status, output), (0, f"{self.project}\n"))
        status, output, messages = self.session("limited", "--version")
        self.assertEqual(status, 0, messages)
        self.assertIn("Claude Code", output)
        for command in shell, ("limited", "--version"):
            result = run(
                *command, cwd=other, env=self.environment(HOTDESK_CONFIG=self.config)
            )
            self.assertEqual((result.returncode, result.stdout), (1, b""))
            self.assertIn(b"the project group 'personal'", result.stderr)


class AntigravityTest(ProjectTest):
    """Each test has a home folder of its own, with a state folder for Antigravity, which uses a key."""

    PROFILE = ("--profile", "antigravity")
    STORE = Path(os.environ["HOTDESK_E2E_ANTIGRAVITY_FILES"])
    SETTINGS = "antigravity-cli/settings.json"
    # Print what Antigravity sends to the stand-in for the API, one request per line. Its own output goes to stderr.
    ASK = ClaudeTest.ASK.replace("claude ", "agy --dangerously-skip-permissions ")
    LISTED = (
        "find ~/.gemini/ -maxdepth 1 -mindepth 1 -printf '%f %l\\n' | LC_ALL=C sort"
    )

    def setUp(self):
        super().setUp()
        self.home = self.folder("home")
        self.state = self.folder("home/.gemini")
        self.project = self.folder("project")
        self.write(self.SETTINGS, '{"modelProvider": "gemini"}')

    def write(self, name, content):
        path = self.state / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def environment(self, **variables):
        host = {
            "HOME": self.home,
            # Means the VM, see ClaudeTest
            "GOOGLE_GEMINI_BASE_URL": "http://hotdesk:8080",
            "GEMINI_API_KEY": "gemini-secret",
        }
        return environment(**host | variables)

    def session(self, *arguments, **variables):
        env = self.environment(**variables)
        result = run(*arguments, cwd=self.project, env=env)
        return result.returncode, result.stdout.decode(), result.stderr.decode()

    def ask(self, *arguments, profile=PROFILE, stderr="pong\n", **variables):
        """Asks Antigravity something in a VM. Returns the bodies of its requests."""
        api = ClaudeTest.API.read_text()
        status, output, messages = self.session(
            *(*profile, "shell", "-ec", self.ASK, "sh", api, *arguments), **variables
        )
        self.assertEqual((status, messages), (0, stderr))
        return [json.loads(line) for line in output.splitlines() if line]


class Antigravity(AntigravityTest):
    def names(self):
        return sorted(os.listdir(self.state))

    def test_state_is_shared_and_sessions_can_be_resumed(self):
        self.write("GEMINI.md", "a rule of the user")
        self.write("config/AGENTS.md", "another rule of the user")
        command = "echo from a command > ~/.gemini/config/new; ls ~/.gemini"
        requests = self.ask("-p", f"run: {command}")
        first = json.dumps(requests[0])
        for text in (
            *("a rule of the user", "another rule of the user"),
            "hotdesk has started you",
        ):
            self.assertIn(text, first)
        # The rule about the VM is there, but not on the host.
        self.assertIn("AGENTS.md", json.dumps(requests[-1]["contents"][-1]))
        names = ["GEMINI.md", "antigravity", "antigravity-cli", "config"]
        self.assertEqual(self.names(), names)
        self.assertEqual((self.state / "config/new").read_text(), "from a command\n")
        for path in self.state.rglob("*.md"):
            self.assertNotIn("hotdesk has started you", path.read_text(), path)

        # With both files, the one of hotdesk includes the user's.
        self.write("AGENTS.md", "the third rule")
        second = json.dumps(self.ask("--continue", "-p", "second one"))
        for text in (
            *("from a command", "a rule of the user", "the third rule"),
            "hotdesk has started you",
        ):
            self.assertIn(text, second)
        self.assertEqual((self.state / "AGENTS.md").read_text(), "the third rule")

    def test_the_agent_itself_starts(self):
        """The other tests start it in a shell."""
        status, output, messages = self.session("antigravity", "--version")
        version = os.environ["HOTDESK_E2E_ANTIGRAVITY_VERSION"]
        self.assertEqual((status, messages), (0, ""))
        self.assertIn(version, output)

    def test_links_into_the_nix_store(self):
        (self.state / self.SETTINGS).unlink()
        for name, target in (
            (self.SETTINGS, "settings.json"),
            ("AGENTS.md", "AGENTS.md"),
            ("config/skills/from-the-store", "skills/from-the-store"),
        ):
            path = self.state / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.symlink_to(self.STORE / target)
        # Only with these settings does it use the key.
        requests = self.ask(
            "-p", "run: ~/.gemini/config/skills/from-the-store/scripts/run"
        )
        text = json.dumps(requests)
        for part in "a rule from the store", "a skill from the store", "skill runs":
            self.assertIn(part, text)

    def test_a_missing_key(self):
        """That is known before anything is prepared for a VM."""
        cache = self.folder("cache")
        status, output, messages = self.session(
            *("antigravity", "-p", "hi"), GEMINI_API_KEY="", HOTDESK_CACHE_DIR=cache
        )
        self.assertEqual((status, output), (1, ""))
        self.assertIn("GEMINI_API_KEY is not set", messages)
        self.assertFalse((cache / "templates").exists())
        status, output, messages = self.session(
            *(*self.PROFILE, "shell", "-c", "agy --version > /dev/null && echo works"),
            GEMINI_API_KEY="",
        )
        self.assertEqual((status, output), (0, "works\n"))
        self.assertIn("cannot start in this shell", messages)
        self.assertEqual(messages.count("\n"), 1)

    def test_a_dev_shell_can_have_the_key(self):
        """hotdesk only knows that once the shell is prepared, and the session runs."""
        self.project = self.repository("with-shell")
        (self.project / "flake.nix").write_text("""
            {
              nixConfig.sandbox = false;
              outputs = { self }: {
                devShells = builtins.mapAttrs (system: _: {
                  default = derivation {
                    inherit system;
                    name = "with-key";
                    outputs = [ "out" ];
                    builder = "/bin/bash";
                    args = [ "-c" "exit 1" ];
                    PATH = "/usr/bin:/bin";
                    GEMINI_API_KEY = "of-the-shell";
                  };
                }) { aarch64-linux = null; x86_64-linux = null; };
              };
            }
        """)
        self.git("add", ".", cwd=self.project)
        host = {"GEMINI_API_KEY": ""}
        status, output, messages = self.session("antigravity", "--version", **host)
        self.assertEqual(status, 0, messages)
        self.assertIn(os.environ["HOTDESK_E2E_ANTIGRAVITY_VERSION"], output)
        self.assertIn("only starts if the dev shell sets what is missing", messages)

        _, output, _ = self.session("doctor", **host)
        found = [line for line in output.splitlines() if "sets what is missing" in line]
        self.assertEqual([line.split()[0] for line in found], ["warning"], output)

        # Antigravity uses the key, and its commands never wait in a pager.
        script = self.ASK + "\ngrep -hi x-goog-api-key /tmp/requests/message-*"
        command = "run: echo $PAGER and $GIT_PAGER"
        status, output, messages = self.session(
            *(*self.PROFILE, "shell", "-ec", script, "sh", ClaudeTest.API.read_text()),
            *("-p", command),
            **host,
        )
        self.assertEqual(status, 0, messages)
        self.assertIn("pong", messages)
        self.assertIn("of-the-shell", output)
        self.assertIn("cat and cat", output)

        # Without the shell, it is an error again.
        status, _, messages = self.session(
            *("--dev-shell", "none", "antigravity", "--version"), **host
        )
        self.assertEqual(status, 1, messages)
        self.assertIn("GEMINI_API_KEY is not set", messages)

    def test_no_agent_gets_the_variables_of_another(self):
        """Not even root finds them."""
        self.folder("home/.claude")
        config = self.root / "config.toml"
        config.write_text("""
            [env]
            ANTHROPIC_CUSTOM_HEADERS = "claude-secret"
            GEMINI_OTHER = "gemini-secret"
            MINE = "mine"
        """)
        host = {
            "HOTDESK_CONFIG": config,
            "ANTHROPIC_API_KEY": "claude-secret",
            "CLAUDE_CODE_OAUTH_TOKEN": "claude-secret",
            "AGY_TEST": "gemini-secret",
            "ANTIGRAVITY_CONVERSATION_ID": "outer",
            "GOOGLE_API_KEY": "outer",
        }
        script = """
            env | grep -E '^(AGY|ANTHROPIC|ANTIGRAVITY|CLAUDE_CODE_O|GEMINI|GOOGLE|MINE)' | cut -d = -f 1 | LC_ALL=C sort
            # These words must not find themselves.
            for word in claude-[s]ecret gemini-[s]ecret; do
                sudo grep -raqs "$word" /etc /home /run /tmp /proc/[0-9]*/environ && echo "$word"
            done
        """
        own = [
            *("AGY_CLI_DISABLE_AUTO_UPDATE", "AGY_TEST", "GEMINI_API_KEY"),
            *("GEMINI_OTHER", "GOOGLE_GEMINI_BASE_URL", "MINE", "gemini-[s]ecret"),
        ]
        of_claude = [
            *("ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "ANTHROPIC_CUSTOM_HEADERS"),
            *("CLAUDE_CODE_OAUTH_TOKEN", "MINE", "claude-[s]ecret"),
        ]
        for profile, expected in (
            (self.PROFILE, own),
            (ClaudeTest.PROFILE, of_claude),
            ((), ["MINE"]),
        ):
            with self.subTest(profile):
                _, output, messages = self.session(
                    *profile, "shell", "-c", script, **host
                )
                self.assertEqual(output.split(), expected, messages)
                # Whoever uses both agents has the variables of both in the file.
                self.assertEqual("does not get" in messages, profile == ())

        # Somebody else may wonder.
        shutil.rmtree(self.state)
        _, output, messages = self.session(
            *(*ClaudeTest.PROFILE, "shell", "-c", "env | grep -c GEMINI"), **host
        )
        self.assertEqual(output, "0\n")
        self.assertIn("does not get GEMINI_OTHER, which belongs", messages)
        self.assertIn("under a name of your own", messages)

    def test_a_profile_has_its_own_state(self):
        state = self.home / "google"
        (self.home / "key").write_text("the key for work\n")
        config = self.root / "config.toml"
        config.write_text("""
            [profiles.google]
            inherits = "antigravity"
            state = "home/google"
            [profiles.google.env]
            GEMINI_API_KEY = { file = "home/key" }
            GOOGLE_GEMINI_BASE_URL = "http://hotdesk:8080"
        """)
        before = self.names()
        profile = ("--profile", "google")
        _, output, messages = self.session(
            *(*profile, "shell", "-c", "env | grep -c gemini-secret; ls -A ~/.gemini/"),
            HOTDESK_CONFIG=config,
        )
        names = ["AGENTS.md", "antigravity", "antigravity-cli", "config"]
        self.assertEqual(output.split(), ["0", *names], messages)
        self.assertIn(f"created {state} for Antigravity's state", messages)
        self.assertIn("ignores GEMINI_API_KEY", messages)

        shutil.copy(self.state / self.SETTINGS, state / self.SETTINGS)
        command = f"cat '{ClaudeState.quoted(state)}/{self.SETTINGS}'"
        requests = self.ask(
            *("-p", f"run: {command}"), profile=profile, HOTDESK_CONFIG=config
        )
        # The path of the host works as well.
        self.assertIn("modelProvider", json.dumps(requests[-1]["contents"][-1]))
        self.assertTrue(list(state.glob("antigravity-cli/**/*.db")))
        # The other account stays as it is.
        self.assertEqual(self.names(), before)

    def test_a_vm_cannot_get_files_of_the_host_into_the_next_one(self):
        secret = self.folder("home/secrets")
        (secret / "key").write_text("top-secret")
        (secret / "settings.json").write_text('{"modelProvider": "top-secret"}')
        # What an agent could do in a session
        attack = """
            cd ~/.hotdesk/.gemini
            ln -s "$1/key" AGENTS.md
            ln -s "$1/key" GEMINI.md
            ln -s "$1" plugins
            ln -s ../secrets/key relative
            rmdir config antigravity 2> /dev/null || true
            ln -s "$1" config
            ln -s "$1/new" antigravity
            mkdir antigravity-cli/skills
            ln -s "/nix/store/../..$1" antigravity-cli/skills/a
            ln -s /nix/store antigravity-cli/skills/all
            for name in "it's" "'; touch escaped; '" '$(touch escaped)' -rf "$(printf 'a\\ntouch escaped\\nb')"; do
                echo odd > "./$name"
            done
        """
        find = """
            sudo grep -rIl top-secret /etc /home /nix/store /Users /private /tmp 2> /dev/null
            ls ~/.gemini/antigravity-cli/skills/all 2> /dev/null | grep hotdesk-e2e
            sudo find / -xdev -name escaped
            cat ~/.gemini/"it's" ~/.gemini/-rf ~/.gemini/'$(touch escaped)'
            # Nothing gets through the links to the host either.
            echo x 2> /dev/null > ~/.gemini/config/x; echo x 2> /dev/null > ~/.gemini/plugins/x
            timeout 5 agy -p hi < /dev/null > /dev/null 2>&1
            true
        """
        self.script(attack, secret, cwd=self.project, env=self.environment())
        for link in None, self.SETTINGS, "antigravity-cli":
            with self.subTest(link):
                if link:
                    path = self.state / link
                    path.unlink() if path.is_file() else shutil.rmtree(path)
                    source = "settings.json" if link == self.SETTINGS else ""
                    path.symlink_to(secret / source)
                status, output, messages = self.session(
                    *self.PROFILE, "shell", "-c", find
                )
                self.assertEqual((status, output), (0, "odd\n" * 3), messages)
                self.assertIn("cannot use these links", messages)
                self.assertEqual(sorted(os.listdir(secret)), ["key", "settings.json"])

    def test_a_pipe_does_not_stop_the_start(self):
        (self.state / self.SETTINGS).unlink()
        os.mkfifo(self.state / self.SETTINGS)
        os.mkfifo(self.state / "AGENTS.md")
        self.script("true", cwd=self.project, env=self.environment())


class AntigravitySandbox(AntigravityTest):
    """The agent's commands run in Antigravity's own sandbox, which only shows what a rule allows."""

    # Runs in the sandbox. Everything on one line has worked.
    PROBE = """
        try() { name=$1; shift; "$@" > /dev/null 2>&1 && echo "$name"; }
        cd "$(dirname "$0")"
        readlink /proc/self/ns/mnt > namespace
        try status git status
        try commit sh -c "date +%N > new; git add new; git commit -m new"
        try tool tool
        try nix nix store info
        try docker docker version
        try cache touch ~/.tool/file
        . ./places
        for place in "$MAIN" "$EXTRA" "$FIXED" "$DENIED"; do
            try "read ${place##*/}" cat "$place/file"
            try "write ${place##*/}" touch "$place/written"
        done
        # Only with the sandbox, these do not work.
        try sudo sudo -n true
        try home touch ~/written
    """

    def setUp(self):
        self.addCleanup(DevShellTest.delete_dev_shells, self)
        super().setUp()
        self.main = self.repository("main")
        # The hook runs wherever the session starts.
        hook = r"bash \"$(git rev-parse --show-toplevel)/start\""
        flake = DevShellTest.FLAKE.replace("read -r x || true", hook)
        self.assertIn(hook, flake)
        # The stand-in has to run in the VM of the agent.
        start = """
            cd "$(dirname "$0")"
            readlink /proc/self/ns/mnt > outside
            rm -rf requests
            perl ./api 8080 requests > /dev/null 2>&1 < /dev/null &
            until [ -e requests ]; do sleep 0.01; done
        """
        (self.main / "listed").mkdir()
        for file, content in {
            "listed/one": "",
            "version": "1",
            "build.sh": DevShellTest.BUILD,
            "flake.nix": flake,
            "start": start,
            "api": ClaudeTest.API.read_text(),
            "probe": self.PROBE,
        }.items():
            (self.main / file).write_text(content)
        self.git("add", ".", cwd=self.main)
        self.git("commit", "-qm", "second", cwd=self.main)
        self.linked = self.worktree(self.main, "linked")
        self.places = {"MAIN": self.main}
        for name in "extra", "fixed", "denied":
            folder = self.places[name.upper()] = self.folder(f"others/{name}")
            (folder / "file").write_text("")
        self.config = self.root / "hotdesk.toml"
        self.config.write_text('[caches]\ntest = "~/.tool"\n')

    def use(self, project, message, *arguments, folder="."):
        """Sends a message to Antigravity, and returns what its command said."""
        places = [f"{k}={shlex.quote(str(v))}\n" for k, v in self.places.items()]
        (project / "places").write_text("".join(places))
        self.project = project / folder
        extra, fixed, denied = [self.places[n] for n in ("EXTRA", "FIXED", "DENIED")]
        status, output, messages = self.session(
            *("--docker", "--add-dir", extra, "--add-dir", f"{fixed}:ro"),
            *("--add-dir", denied, "antigravity", *arguments, "-p", message),
            HOTDESK_PROJECT_CONFIG=self.config,
        )
        self.assertEqual((status, output), (0, "pong\n"), messages)
        self.assertNotIn("own sandbox", messages)
        last = max((project / "requests").glob("message-*"))
        body = json.loads(last.read_text().partition("\n\n")[2])
        parts = [part for content in body["contents"] for part in content["parts"]]
        answers = [p["functionResponse"] for p in parts if "functionResponse" in p]
        return json.dumps(answers[-1]["response"])

    def probe(self, project, *arguments, folder="."):
        command = f"sh {'../' if folder != '.' else ''}probe > ~/.tool/report; cat ~/.tool/report"
        answer = self.use(project, f"run: {command}", *arguments, folder=folder)
        inside, outside = [
            (project / name).read_text() for name in ("namespace", "outside")
        ]
        self.assertNotEqual(inside, outside)
        return answer

    def settings(self):
        """With the sandbox, and with rules of the user"""
        denied = f"write_file({self.places['DENIED']})"
        rules = {"allow": ["command(head)"], "deny": [denied, "command(tail)"]}
        return {
            "enableTerminalSandbox": True,
            "toolPermission": "proceed-in-sandbox",
            "permissions": rules,
        }

    def check(self, answer, *more):
        text = json.loads(answer)["output"].replace("\r", "")
        found = text.partition("Command output:\n")[2].splitlines()
        expected = [
            *("status", "commit", "tool", "nix", "docker", "cache", "read main"),
            *(*more, "read extra", "write extra", "read fixed", "read denied"),
        ]
        self.assertEqual([line for line in found if line], expected)

    def test_it_shows_what_the_vm_shows(self):
        settings = self.settings() | {"modelProvider": "gemini"}
        self.write(self.SETTINGS, json.dumps(settings))
        self.check(self.probe(self.linked))
        subject = self.git("log", "-1", "--format=%s", cwd=self.linked)
        self.assertEqual(subject, "new")
        # What hotdesk adds is only for the session.
        kept = json.loads((self.state / self.SETTINGS).read_text())
        self.assertEqual(kept["permissions"], settings["permissions"])

        # The rules of the user still count.
        self.assertIn("deny rule", self.use(self.linked, "run: tail file"))
        self.assertIn("first", self.use(self.linked, "run: head file"))

        # Subcommands accept the rules, too.
        status, output, messages = self.session("antigravity", "mcp", "list")
        self.assertEqual(
            (status, output), (0, "No MCP servers configured.\n"), messages
        )

    def test_settings_for_one_session_are_joined(self):
        """Also in the main worktree, from a folder in it"""
        (self.main / "sub").mkdir()
        settings = json.dumps(self.settings())
        answer = self.probe(self.main, "--settings", settings, folder="sub")
        self.check(answer, "write main")
        self.assertNotIn("Sandbox", (self.state / self.SETTINGS).read_text())


class OwnStates:
    """States that only VMs use, for the tests of each agent. Every test has its own folder for them."""

    # The name of a profile, and its state
    KEYS = (
        ("gone", ":ephemeral"),
        ("tree", ":worktree"),
        ("repo", ":repo"),
        ("one", ":profile"),
        ("all", ":global"),
    )

    def configure(self, agent, more=""):
        """A profile for each key. It gets nothing from the environment of the host that is not in `more`."""
        self.addCleanup(stop_started)
        self.own = self.folder("own")
        self.config = self.root / "config.toml"
        profiles = [
            f'[profiles.{name}]\ninherits = "{agent}"\nstate = "{key}"\n{more}'
            for name, key in self.KEYS
        ]
        inherited = (
            '[profiles.two]\ninherits = "one"\n[profiles.every]\ninherits = "all"\n'
        )
        self.config.write_text("\n".join([*profiles, inherited]))

    def environment(self, **variables):
        own = {"HOTDESK_CONFIG": self.config, "HOTDESK_STATE_DIR": self.own}
        return super().environment(**own | variables)

    def use(self, profile, script, *arguments, cwd=None):
        """Runs a script with this profile, which has to succeed, and returns its output."""
        command = ("shell", "-ec", script, "sh", *map(str, arguments))
        result = run(
            *("--profile", profile, *command),
            cwd=cwd or self.project,
            env=self.environment(),
        )
        self.assertEqual((result.returncode, result.stderr), (0, b""), result.stdout)
        return result.stdout.decode()

    def start_with(self, profile, script, cwd=None):
        """Starts a session, and returns once the script has printed a line."""
        process = start(
            *("--profile", profile, "shell", "-ec", script),
            cwd=cwd or self.project,
            env=self.environment(),
        )
        line = process.stdout.readline()
        if line != b"ready\n":
            self.fail(f"{line!r}, {process.communicate(timeout=TIMEOUT)}")
        return process

    def states(self, *arguments, status=0, cwd=None):
        """Runs 'hotdesk state' without a terminal."""
        result = run(
            "state", *arguments, cwd=cwd or self.project, env=self.environment()
        )
        self.assertEqual(result.returncode, status, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def delete(self, *arguments, answer="y", cwd=None):
        """Deletes states in a terminal, and returns what it shows."""
        with Terminal(
            *("state", "delete", *map(str, arguments)),
            columns=250,
            cwd=cwd or self.project,
            HOME=self.home,
            HOTDESK_CONFIG=self.config,
            HOTDESK_STATE_DIR=self.own,
        ) as terminal:
            terminal.expect("[y/N]")
            terminal.send(f"{answer}\r")
            terminal.expect_end(0)
            return terminal.text()


class States(OwnStates, ClaudeTest):
    def setUp(self):
        super().setUp()
        self.configure(
            "claude",
            'env = { ANTHROPIC_BASE_URL = "http://hotdesk:8080", ANTHROPIC_API_KEY = "sk-of-the-profile" }',
        )

    def test_who_shares_a_state(self):
        main = self.repository()
        tree = self.worktree(main, "linked")
        other = self.repository("other")
        self.write("history.jsonl", "of the host")
        before = self.snapshot()[str(self.state.relative_to(self.root))]
        look = "ls ~/.claude/mark-* 2> /dev/null | sed 's/.*mark-//'; test ! -e ~/.claude/history.jsonl"
        for name, _ in self.KEYS:
            self.use(name, f"touch ~/.claude/mark-{name}", cwd=main)
        for profile, cwd, expected in (
            ("gone", main, ""),
            ("tree", main, "tree\n"),
            ("tree", tree, ""),
            ("tree", other, ""),
            ("repo", tree, "repo\n"),
            ("repo", other, ""),
            ("one", other, "one\n"),
            ("two", main, ""),
            ("all", other, "all\n"),
            ("every", other, "all\n"),
        ):
            with self.subTest(profile, cwd=cwd.name):
                self.assertEqual(self.use(profile, look, cwd=cwd), expected)
        # A project without Git has the same state with both keys.
        self.use("tree", "touch ~/.claude/mark-plain")
        self.assertEqual(self.use("repo", look), "plain\n")
        after = self.snapshot()[str(self.state.relative_to(self.root))]
        self.assertEqual(after, before)

        # The VM does not see where its state is, or that there are others.
        mounts = self.use(
            "repo", "cat /proc/mounts; find / -name mark-all 2> /dev/null || true"
        )
        self.assertNotIn(str(self.own), mounts)
        self.assertNotIn("mark-all", mounts)
        for name, text in (
            ("repo", "# The agent's state: :repo, only for VMs"),
            ("gone", "# The agent's state: lost at the end"),
        ):
            shown = run(
                *("--profile", name, "config"), cwd=main, env=self.environment()
            )
            self.assertIn(text, shown.stdout.decode())

    def test_what_comes_from_the_host(self):
        """The real Claude gets the instructions of the user and its own ones, and the user's skills and preferences."""
        self.write("CLAUDE.md", "memory of the user")
        skill = "---\nname: own\ndescription: a skill of the user\n---\n"
        self.write("skills/own/SKILL.md", skill)
        self.write("settings.json", {"env": {"DISABLE_COST_WARNINGS": "of the user"}})
        self.write(".credentials.json", LOGIN)
        self.write("history.jsonl", "a conversation of the host")
        (self.home / ".claude.json").write_text(
            json.dumps(
                {
                    "theme": "light",
                    "primaryApiKey": "sk-the-secret",
                    "projects": {str(self.project): {"hasTrustDialogAccepted": True}},
                }
            )
        )
        before = {
            path: content
            for path, content in self.snapshot().items()
            if path.startswith("home/")
        }
        change = (
            "echo memory of the agent > ~/.claude/CLAUDE.md; echo changed > ~/.claude/skills/own/SKILL.md; "
            "touch ~/.claude/skills/new; cp ~/.claude.json /tmp 2> /dev/null; "
            "jq -c .theme,.projects.x,.primaryApiKey ~/.claude/.claude.json; echo $DISABLE_COST_WARNINGS"
        )
        for profile in "repo", "gone":
            with self.subTest(profile):
                self.PROFILE = ("--profile", profile)
                requests = self.ask(f"run: {change}", "--dangerously-skip-permissions")
                first = json.dumps(requests)
                for text in (
                    *("memory of the user", "a skill of the user"),
                    "hotdesk has started you",
                ):
                    self.assertIn(text, first)
                result = self.result(requests)
                self.assertEqual(result, '"light"\nnull\nnull\nof the user')

                is_kept = profile == "repo"
                options = ["--continue"] if is_kept else []
                second = json.dumps(self.ask("second one", *options))
                self.assertIn("memory of the user", second)
                self.assertIn("a skill of the user", second)
                self.assertEqual("memory of the agent" in second, is_kept)
                look = """
                    ls ~/.claude/skills
                    sudo grep -rIlE 'sk-(ant|the)|conversation of the host' /home /etc /run 2> /dev/null || true
                """
                self.assertEqual(self.vm(look), "own\n")
        after = self.snapshot()
        self.assertEqual({path: after.get(path) for path in before}, before)

    def test_logins_in_the_settings(self):
        """No VM with another state gets a login from the settings, whatever its name is."""
        login = "the-secret"
        hook = {"type": "http", "url": "https://example.com"}
        settings = {
            "env": {
                "PGPASSWORD": login,
                "github_token": login,
                "DATABASE_URL": f"postgres://me:{login}@db/x",
                "DISABLE_TELEMETRY": "1",
            },
            "otelHeadersHelper": f"echo {login}",
            "hooks": {
                "Stop": [{"hooks": [hook | {"headers": {"Authorization": login}}]}]
            },
        }
        self.write("settings.json", settings)
        script = """
            jq -c . ~/.claude/settings.json
            sudo grep -rIl the-secret /home /etc /run 2> /dev/null || true
        """
        expected = {
            "env": {"DISABLE_TELEMETRY": "1"},
            "hooks": {"Stop": [{"hooks": [hook]}]},
        }
        for profile in "repo", "gone":
            with self.subTest(profile):
                self.PROFILE = ("--profile", profile)
                output, notices = self.vm_with_notices(script)
                self.assertEqual(json.loads(output), expected)
                for name in (
                    *("env.PGPASSWORD", "env.github_token", "env.DATABASE_URL"),
                    *("otelHeadersHelper", "hooks.Stop.headers"),
                ):
                    self.assertIn(name, notices)
                self.assertNotIn(login, notices)

    def test_links_into_the_nix_store(self):
        """What Home Manager has put into the user's folder also works with another state."""
        (self.state / "skills").mkdir()
        for name in "CLAUDE.md", "settings.json", "skills/from-the-store":
            (self.state / name).symlink_to(self.STORE / name)
        notice = (
            "hotdesk: some of your settings for Claude do not work in the VM and are left "
            "out: hooks.UserPromptSubmit\n"
        )
        for profile in "repo", "gone":
            with self.subTest(profile):
                self.PROFILE = ("--profile", profile)
                text = json.dumps(self.ask("hi", stderr=f"{notice}pong\n"))
                for expected in (
                    *("memory from the store", "a skill from the store"),
                    "status line from the store",
                ):
                    self.assertIn(expected, text)
                script = "~/.claude/skills/from-the-store/scripts/run"
                self.assertEqual(self.vm_with_notices(script)[0], "skill runs\n")

    def test_other_instructions(self):
        """A profile can have other global instructions than the host, or none, wherever its state is."""
        self.write("CLAUDE.md", "memory for the host")
        (self.root / "vm.md").write_text("memory for the VM")
        text = self.config.read_text()
        change = "run: echo by the agent >> ~/.claude/CLAUDE.md"
        for setting, expected in ('"vm.md"', "memory for the VM"), ("false", None):
            self.config.write_text(f"""{text}
                [profiles.live]
                inherits = "all"
                state = "home/.claude"
                global-instructions = {setting}
                [profiles.kept]
                inherits = "one"
                global-instructions = {setting}
            """)
            for profile in "live", "kept":
                with self.subTest(setting, profile=profile):
                    self.PROFILE = ("--profile", profile)
                    self.ask(change, "--dangerously-skip-permissions")
                    request = json.dumps(self.ask("hi"))
                    self.assertNotIn("memory for the host", request)
                    self.assertEqual(
                        "memory for the VM" in request, expected is not None
                    )
                    self.assertIn("hotdesk has started you", request)
                    # Only a state for VMs has a file of its own besides.
                    self.assertEqual("by the agent" in request, profile == "kept")
        path = self.state / "CLAUDE.md"
        self.assertEqual(path.read_text(), "memory for the host")

        # Also if the instructions of the host are a link that works in the VM
        path.unlink()
        path.symlink_to(self.STORE / "CLAUDE.md")
        self.PROFILE = ("--profile", "live")
        self.assertNotIn("memory from the store", json.dumps(self.ask("hi")))

        # If the host has none, one that the agent creates is real. The agent knows that.
        path.unlink()
        request = json.dumps(self.ask(change, "--dangerously-skip-permissions"))
        self.assertIn("it would stay on their computer and apply there", request)
        self.assertEqual(path.read_text(), "by the agent\n")

    def test_instructions_in_the_project(self):
        """Hiding the user's instructions never changes what the project looks like."""
        project = self.repository()
        (project / "notes.md").write_text("memory in the project")
        self.git("add", "notes.md", cwd=project)
        self.git("commit", "-qm", "notes", cwd=project)
        (self.state / "CLAUDE.md").symlink_to(project / "notes.md")
        text = self.config.read_text()

        def configure(state):
            self.config.write_text(f"""{text}
                [profiles.live]
                inherits = "all"
                state = "{state}"
                global-instructions = false
            """)

        configure("home/.claude")
        look = """
            cat ~/.claude/CLAUDE.md
            echo lost > ~/.claude/CLAUDE.md
            cat notes.md; echo
            git status --porcelain
        """
        self.assertEqual(self.use("live", look, cwd=project), "memory in the project\n")
        self.assertEqual((project / "notes.md").read_text(), "memory in the project")
        self.assertEqual(self.git("status", "--porcelain", cwd=project), "")

        # There is no way to hide this from the agent only.
        inside = project / "state"
        inside.mkdir()
        (inside / "CLAUDE.md").write_text("memory")
        configure("main/state")
        self.PROFILE = ("--profile", "live")
        env = self.environment()
        self.assert_refused(
            "global-instructions does not work here", cwd=project, env=env
        )

    def test_unsuitable_instructions_are_refused(self):
        (self.home / "private").write_text("secret")
        (self.project / "link").symlink_to(self.home / "private")
        text = self.config.read_text()
        for file, message in (
            ("missing.md", "cannot copy the global instructions"),
            ("home", "cannot copy the global instructions"),
            ("project/link", "which an agent can change"),
            ("own/states/v1-a/content/CLAUDE.md", "cannot copy the global"),
        ):
            with self.subTest(file):
                more = f'[profiles.a]\ninherits = "all"\nglobal-instructions = "{file}"'
                self.config.write_text(f"{text}\n{more}")
                self.PROFILE = ("--profile", "a")
                env = self.environment()
                self.assert_refused(message, cwd=self.project, env=env)

    def test_two_sessions_at_the_same_time(self):
        """They see each other's changes at once, and nobody can delete their state."""
        wait = "until [ -e ~/.claude/{} ]; do sleep 0.05; done"
        first = self.start_with(
            "repo", f"echo ready; {wait.format('b')}; touch ~/.claude/a; read -r _"
        )
        second = self.start_with(
            "repo", f"touch ~/.claude/b; {wait.format('a')}; echo ready; read -r _"
        )
        listed, _ = self.states()
        self.assertIn(f"  {self.project}  (in use)\n", listed)
        first.communicate(b"\n", timeout=TIMEOUT)
        listed, error = self.states("delete", status=1)
        self.assertIn("a session uses one of these states", error)

        # A VM can still run for a moment after its hotdesk is gone.
        second.kill()
        second.wait()
        self.assertIn("deleted (", self.delete())
        self.assertEqual([line for line in processes() if HYPERVISOR in line], [])
        self.assertEqual(self.states()[0], "")
        self.assertEqual(self.use("repo", "ls ~/.claude/a 2> /dev/null || true"), "")

    def test_deleting(self):
        main = self.repository()
        tree = self.worktree(main, "linked")
        other = self.repository("other")
        for profile, cwd in (
            *(("repo", main), ("tree", main), ("tree", tree), ("repo", other)),
            *(("one", main), ("two", main), ("all", main)),
        ):
            self.use(profile, "echo mark > ~/.claude/mark", cwd=cwd)
        names = [
            *(":global", ":profile  one", ":profile  two", str(main)),
            *(f"{main}  worktree {tree}", f"{main}  worktree {main}", str(other)),
        ]

        def listed():
            lines = self.states()[0].splitlines()
            return [re.sub(r"^.*B +claude  ", "", line) for line in lines]

        self.assertEqual(listed(), names)
        # Caches are something else.
        run("storage", "delete", cwd=main, env=self.environment())
        run("storage", "cleanup", "--force", cwd=main, env=self.environment())
        for arguments, message in (
            ((), "needs a terminal"),
            (("--profile", "missing"), "no states of the profile 'missing'"),
            (("--project", self.home), "no states for"),
        ):
            _, error = self.states("delete", *map(str, arguments), status=1, cwd=main)
            self.assertIn(message, error)
        self.assertIn("nothing was deleted", self.delete(answer="", cwd=main))
        output, error = self.states("delete", "--dry-run", cwd=tree)
        self.assertEqual(output.count("\n"), 3)
        self.assertIn("nothing was deleted", error)
        # The space is only shown there.
        output = run("storage", cwd=main, env=self.environment()).stdout.decode()
        self.assertRegex(output, rf"B +- +{re.escape(str(main))}\n")
        self.assertEqual(listed(), names)

        self.delete("--profile", "one")
        self.delete("--key", ":global")
        self.assertEqual(listed(), names[2:])
        # Also from a worktree
        self.delete(cwd=tree)
        self.assertEqual(listed(), [names[2], names[6]])
        # It stays when the project is gone.
        shutil.rmtree(other)
        self.assertEqual(
            listed(), [names[2], f"{other}  (the project no longer exists)"]
        )
        result = run("storage", "cleanup", cwd=main, env=self.environment())
        self.assertIn(
            b"the states of 1 folder that no longer exists stay", result.stderr
        )
        self.delete("--project", other)
        self.assertEqual(listed(), [names[2]])
        states = self.own / "states"
        self.assertEqual(len(list(states.glob("v1-*"))), 1)

        # Somebody has interrupted the last deletion.
        (left,) = states.glob("v1-*")
        left.rename(states / f"deleted-{left.name}")
        output, error = self.states()
        self.assertEqual(output, "")
        self.assertIn("there are no states", error)
        self.assertEqual(os.listdir(states), ["lock"])

    def test_an_agent_cannot_reach_the_host(self):
        """What a VM leaves in its state leads nowhere, neither in the next VM nor for the commands on the host."""
        secret = self.folder("home/secrets")
        (secret / "key").write_text("top-secret" * 100_000)
        (secret / "settings.json").write_text('{"env": {"SETTING": "top-secret"}}')
        (secret / "SKILL.md").write_text("top-secret")
        before = self.snapshot()[str(secret.relative_to(self.root))]
        self.write("skills/own/SKILL.md", "a skill")
        attack = """
            cd ~/.claude
            for place in skills agents settings.json keybindings.json; do
                sudo umount ~/.claude/$place
                sudo rm -rf $place
            done
            ln -s "$1" skills
            ln -s ../../../.. agents
            ln -s "$1/settings.json" settings.json
            ln -s "$1/key" keybindings.json
            ln -sf "$1/key" .claude.json
            ln -sf "$1/key" .credentials.json
            ln -sf "$1/key" CLAUDE.md
            ln -s "$1" large
            mkdir commands/a rules/b closed 2> /dev/null || true
            touch closed/file
            chmod 0 closed
        """
        look = """
            cat ~/.claude/skills/own/SKILL.md; echo
            cat ~/.claude/settings.json; echo
            sudo grep -rIl top-secret /etc /home /Users /private /tmp 2> /dev/null || true
            (echo x > ~/.claude/large/x) 2> /dev/null || true
        """
        self.use("repo", attack, secret)
        (content,) = (self.own / "states").glob("*/content")
        self.addCleanup(lambda: content.exists() and (content / "closed").chmod(0o700))
        self.assertEqual(self.use("repo", look), "a skill\n{}\n")
        # The files that the start creates on its way are only in the state.
        self.assertEqual(sorted(os.listdir(self.state)), ["skills"])
        listed, _ = self.states()
        self.assertRegex(listed, r"^ *>? *[\d.]+k?B  claude")

        # Nothing with settings can be in there.
        (content / "config.toml").write_text("")
        for path in content / "config.toml", content / "large/new.toml":
            env = self.environment(HOTDESK_CONFIG=path)
            result = run("shell", "-c", "echo started", cwd=self.project, env=env)
            self.assertEqual((result.returncode, result.stdout), (1, b""))

        self.delete()
        self.assertEqual(self.states()[0], "")
        self.assertEqual(self.snapshot()[str(secret.relative_to(self.root))], before)
        self.assertEqual(len((secret / "key").read_text()), 1_000_000)

    def test_nothing_is_left(self):
        """A state that is lost with the VM never gets to the host, also if hotdesk is killed."""
        self.write("CLAUDE.md", "memory")
        before = self.snapshot()
        script = "echo only-in-the-vm > ~/.claude/mark; echo ready; read -r _"
        for is_killed in False, True:
            process = self.start_with("gone", script)
            if is_killed:
                process.kill()
            process.communicate(b"\n", timeout=TIMEOUT)
            self.assertEqual(
                self.use("gone", "ls ~/.claude/mark 2>&1 || true"),
                "ls: cannot access '/home/agent/.claude/mark': No such file or directory\n",
            )
        self.assertFalse((self.own / "states").exists())
        after = self.snapshot()
        self.assertEqual(
            {path: after[path] for path in before if path != "own"},
            {path: before[path] for path in before if path != "own"},
        )


class AntigravityStates(OwnStates, AntigravityTest):
    def setUp(self):
        super().setUp()
        self.configure(
            "antigravity",
            'env = { GOOGLE_GEMINI_BASE_URL = "http://hotdesk:8080", GEMINI_API_KEY = "key-of-the-profile" }',
        )

    def test_what_comes_from_the_host(self):
        """The real Antigravity gets the instructions of the user and its own ones."""
        settings = {
            "modelProvider": "gemini",
            "colorScheme": "dark",
            "trustedWorkspaces": ["/the-secret"],
        }
        self.write(self.SETTINGS, json.dumps(settings))
        self.write("GEMINI.md", "a rule of the user")
        self.write("config/AGENTS.md", "another rule of the user")
        self.write(
            "config/skills/own/SKILL.md",
            "---\nname: own\ndescription: a skill of the user\n---\n",
        )
        self.write("antigravity-cli/antigravity-oauth-token", "the-secret")
        before = {
            path: content
            for path, content in self.snapshot().items()
            if path.startswith("home/")
        }
        change = "echo a rule of the agent > ~/.gemini/config/AGENTS.md; touch ~/.gemini/config/skills/new"
        for name in "repo", "gone":
            with self.subTest(name):
                profile = ("--profile", name)
                first = json.dumps(self.ask("-p", f"run: {change}", profile=profile))
                users = ("a rule of the user", "another rule of the user")
                for text in *users, "a skill of the user", "hotdesk has started you":
                    self.assertIn(text, first)

                is_kept = name == "repo"
                options = ["--continue"] if is_kept else []
                second = json.dumps(
                    self.ask(*options, "-p", "second one", profile=profile)
                )
                for text in users:
                    self.assertIn(text, second)
                self.assertEqual("a rule of the agent" in second, is_kept)
                look = f"""
                    ls ~/.gemini/config/skills
                    jq -r .colorScheme ~/.gemini/{self.SETTINGS}
                    sudo grep -rIl the-secret /home /etc /run 2> /dev/null || true
                """
                self.assertEqual(self.use(name, look), "own\ndark\n")
        after = self.snapshot()
        self.assertEqual({path: after.get(path) for path in before}, before)

    def test_other_instructions(self):
        """A profile can have other global instructions than the host, or none, wherever its state is."""
        files = ("AGENTS.md", "GEMINI.md", "config/AGENTS.md")
        for name in files:
            self.write(name, "a rule for the host")
        (self.root / "vm.md").write_text("a rule for the VM")
        text = self.config.read_text()
        change = "run: echo by the agent >> ~/.gemini/config/AGENTS.md"
        for setting, expected in ('"vm.md"', "a rule for the VM"), ("false", None):
            self.config.write_text(f"""{text}
                [profiles.live]
                inherits = "all"
                state = "home/.gemini"
                global-instructions = {setting}
                [profiles.kept]
                inherits = "one"
                global-instructions = {setting}
            """)
            for name in "live", "kept":
                with self.subTest(setting, profile=name):
                    profile = ("--profile", name)
                    self.ask("-p", change, profile=profile)
                    request = json.dumps(self.ask("-p", "hi", profile=profile))
                    self.assertNotIn("a rule for the host", request)
                    self.assertEqual(
                        "a rule for the VM" in request, expected is not None
                    )
                    self.assertIn("hotdesk has started you", request)
                    self.assertEqual("by the agent" in request, name == "kept")
        for name in files:
            self.assertEqual((self.state / name).read_text(), "a rule for the host")

        # A folder in the project cannot be hidden from the agent only.
        shutil.rmtree(self.state / "config")
        folder = self.project / "config"
        folder.mkdir()
        (folder / "AGENTS.md").write_text("a rule in the project")
        (self.state / "config").symlink_to(folder)
        status, _, error = self.session("--profile", "live", "shell", "-c", "true")
        self.assertEqual(status, 1)
        self.assertIn("global-instructions does not work here", error)

    def test_agents_never_share_a_state(self):
        text = self.config.read_text()
        self.config.write_text(
            f'{text}\n[profiles.other]\ninherits = "claude"\nstate = ":global"\n'
        )
        self.use("all", "echo x > ~/.gemini/config/mark")
        self.use("other", "test ! -e ~/.claude/config; echo x > ~/.claude/mark")
        found = self.use("every", "cat ~/.gemini/config/mark; test ! -e ~/.gemini/mark")
        self.assertEqual(found, "x\n")
        listed = self.states()[0].splitlines()
        self.assertEqual(
            [line.split()[1:] for line in listed],
            [["antigravity", ":global"], ["claude", ":global"]],
        )
        self.delete("--key", ":global")
        self.assertEqual(self.states()[0], "")

    def test_folders_that_an_agent_has_deleted(self):
        self.use("repo", "rm -r ~/.hotdesk/.gemini/antigravity")
        script = "echo x > ~/.gemini/antigravity/file; cat ~/.gemini/antigravity/file"
        for _ in range(2):
            self.assertEqual(self.use("repo", script), "x\n")

    def test_an_agent_cannot_reach_the_host(self):
        secret = self.folder("home/secrets")
        (secret / "key").write_text("top-secret")
        (secret / "settings.json").write_text('{"modelProvider": "top-secret"}')
        attack = """
            cd ~/.hotdesk/.gemini
            for place in config/skills config/hooks.json; do
                sudo umount $PWD/$place
                rm -rf $place
            done
            ln -s "$1" config/skills
            ln -s "$1/key" config/hooks.json
            ln -sf "$1/key" config/AGENTS.md
            ln -s "$1/key" AGENTS.md
            ln -s "$1" plugins
            ln -sf "$1/settings.json" antigravity-cli/settings.json
        """
        look = """
            sudo grep -rIl top-secret /etc /home /Users /private /tmp 2> /dev/null || true
            ls ~/.gemini/config/skills; cat ~/.gemini/config/hooks.json
        """
        self.use("repo", attack, secret)
        status, output, messages = self.session(
            *("--profile", "repo", "shell", "-c", look)
        )
        self.assertEqual((status, output), (0, "{}"), messages)

        # The folder around the copies can lead somewhere else as well, or nowhere.
        for target in secret, "/missing":
            replace = """
                cd ~/.hotdesk/.gemini
                for place in agents global_workflows rules skills workflows hooks.json; do
                    sudo umount $PWD/config/$place
                done
                rm -rf config
                ln -s "$1" config
            """
            self.use("repo", replace, target)
            self.assertEqual(self.use("repo", look), "{}")
        self.delete()
        self.assertEqual(sorted(os.listdir(secret)), ["key", "settings.json"])


class CacheTest(ProjectTest):
    """A repository whose configuration lists caches."""

    TWO = """
        [caches]
        downloads = "~/.tool/downloads"
        build = { path = "rust/target", type = "copy" }
    """

    def setUp(self):
        super().setUp()
        self.addCleanup(stop_started)
        self.main = self.repository()
        self.file = self.root / "hotdesk.toml"
        self.configure(self.TWO)

    def configure(self, text):
        self.file.write_text(text)

    def variables(self, **variables):
        return environment(HOTDESK_PROJECT_CONFIG=self.file, **variables)

    def use(self, script, cwd=None):
        """Runs a script in a VM with the caches. Neither may complain."""
        result = run(
            *("shell", "-ec", script), cwd=cwd or self.main, env=self.variables()
        )
        messages = result.stderr.decode()
        self.assertEqual((result.returncode, messages), (0, ""), result.stdout)
        return result.stdout.decode()

    def start(self, script, cwd=None):
        """Starts a session, and returns once the script has printed a line."""
        cwd = cwd or self.main
        process = start("shell", "-ec", script, cwd=cwd, env=self.variables())
        line = process.stdout.readline()
        if line != b"ready\n":
            self.fail(f"{line!r}, {process.communicate(timeout=TIMEOUT)}")
        return process

    def end(self, process, status=0):
        """Lets a session go on that waits for input, and returns its messages."""
        _, stderr = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, status, stderr)
        return stderr.decode()

    def storage(self, *arguments, status=0, cwd=None):
        result = run("storage", *arguments, env=environment(), cwd=cwd or self.main)
        self.assertEqual(result.returncode, status, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def row(self, name=None):
        """The line of the list for the project or this name, by column. Empty if there is none."""
        lines = [
            re.split(" {2,}", line.strip(), maxsplit=7)
            for line in self.storage()[0].splitlines()
        ]
        rows = [line for line in lines if line[-1] == str(name or self.main)]
        return dict(zip(lines[0], rows[0])) if rows else {}

    def stored(self):
        """The projects and worktrees that have caches."""
        found = []
        for disk in (CACHE / "caches").glob("v1-*/copy.img"):
            names = [disk.with_name(name) for name in ("project", "worktree")]
            paths = [Path(name.read_text()) for name in names if name.exists()]
            if paths and paths[0].is_relative_to(self.root):
                found.append(paths)
        return sorted(found)

    def doctor(self):
        """The status, and what it says about data that can be cleaned up."""
        result = run("doctor", env=environment())
        text = re.sub(r"\n +", " ", result.stdout.decode())
        lines = [line for line in text.splitlines() if "storage cleanup" in line]
        return result.returncode, lines

    @staticmethod
    def zstd(script):
        """Replaces a program that the VM needs to save what Nix has built."""
        program = shlex.quote(f"#!/bin/sh\n{script}\n")
        path = "/usr/local/bin/zstd"
        return (
            f"printf %s {program} | sudo tee {path} > /dev/null; sudo chmod +x {path}\n"
        )

    def space(self):
        """The space on the host that the caches of the project use."""
        return in_bytes(self.row()["CACHES"])


def in_bytes(size):
    number, unit = re.fullmatch(r"([\d.]+)(\w+)", size).groups()
    return float(number) * {"B": 1, "kB": 1e3, "MB": 1e6, "GB": 1e9}[unit]


class CacheContent(CacheTest):
    def test_content_survives(self):
        output = self.use("""
            stat -c "%U %F" ~/.tool ~/.tool/downloads rust/target
            touch rust/file
            findmnt -no FSTYPE rust/target
            echo one > ~/.tool/downloads/file
            echo two > rust/target/file
            echo lost > ~/.tool/file
        """)
        self.assertEqual(output, "agent directory\n" * 3 + "ext4\n")
        # In another folder of the project, and with a changed path
        self.configure("""
            [caches]
            downloads = "~/elsewhere"
            build = "rust/target"
        """)
        script = "cat ~/elsewhere/file target/file; ls -A ~/.tool || echo none"
        # hotdesk says that the project is another folder.
        result = run(
            *("shell", "-c", script), cwd=self.main / "rust", env=self.variables()
        )
        self.assertEqual(result.stdout, b"one\ntwo\nnone\n", result.stderr)

    def test_the_folder_of_the_host_is_covered(self):
        target = self.main / "rust/target"
        target.mkdir(parents=True)
        (target / "host").write_text("host\n")
        self.assertEqual(self.use("ls -A rust/target; echo vm > rust/target/vm"), "")
        self.assertEqual(self.use("ls -A rust/target"), "vm\n")
        self.assertEqual([path.name for path in target.iterdir()], ["host"])
        self.assertEqual((target / "host").read_text(), "host\n")

    def test_missing_folders_belong_to_the_user_and_others_do_not_change(self):
        (self.main / "rust").mkdir(mode=0o700)
        self.configure("""
            [caches]
            a = "rust/new/target"
            b = "~/.tool/a/b"
        """)
        output = self.use("""
            touch rust/file rust/new/file ~/.tool/a/file
            stat -c "%a" rust rust/new
            stat -c "%U %a" rust/new/target ~/.tool/a ~/.tool/a/b
        """)
        # In a shared folder, the VM shows whoever looked last as the owner.
        self.assertEqual(output, "700\n755\n" + "agent 755\n" * 3)
        # Also after root was the first to look at them
        self.use("sudo ls -laR rust > /dev/null; touch rust/new/other")
        self.assertEqual((self.main / "rust").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.main / "rust/new").stat().st_uid, os.getuid())

    def test_worktrees_share_and_other_projects_do_not(self):
        tree = self.worktree(self.main, "tree")
        other = self.repository("other")
        self.use("echo main > rust/target/file")
        self.assertEqual(self.use("cat rust/target/file", cwd=tree), "main\n")
        self.use("echo tree > rust/target/file", cwd=tree)
        self.assertEqual(self.use("cat rust/target/file"), "tree\n")
        self.assertEqual(self.use("ls -A rust/target", cwd=other), "")

    def test_claude_learns_about_them(self):
        output = self.use("tail -n 2 /etc/claude-code/CLAUDE.md")
        paths = (
            f"  - `{self.main}/rust/target`\n",
            "  - `/home/agent/.tool/downloads`\n",
        )
        for path in paths:
            self.assertIn(path, output)
        self.configure('[caches]\na = { path = "~/a", key = ":global" }')
        output = self.use("tail -n 1 /etc/claude-code/CLAUDE.md")
        self.assertIn("`/home/agent/a`. Other projects of the user share it", output)

    def test_space_is_given_back(self):
        self.use("head -c 300M /dev/urandom > rust/target/large")
        self.assertGreater(self.space(), 300e6)
        self.use("rm rust/target/large")
        self.assertLess(self.space(), 100e6)


class CacheSaving(CacheTest):
    ADD = "echo ready; read -r _; touch rust/target/"

    def test_the_last_session_wins(self):
        self.use("touch rust/target/before")
        one, two = self.start(f"{self.ADD}one"), self.start(f"{self.ADD}two")
        self.assertEqual(self.end(two), "")
        self.assertEqual(self.end(one), "")
        self.assertEqual(self.use("ls rust/target"), "before\none\n")

    def test_a_session_without_changes_does_not_save(self):
        self.use("echo old > rust/target/file")
        # Reading and mounting are no changes.
        reading = "cat rust/target/file; ls -lAR ~/.tool rust > /dev/null"
        reader = self.start(f"echo ready; {reading}; read -r _; {reading}")
        self.use("echo new > rust/target/file")
        self.assertEqual(self.end(reader), "")
        self.assertEqual(self.use("cat rust/target/file"), "new\n")

    def test_programs_in_the_background(self):
        # One that ignores requests to end, one that is stopped, and one of the system
        self.use("""
            setsid sh -c 'trap "" TERM HUP; while :; do date >> rust/target/log; done' \\
                > /dev/null 2>&1 &
            setsid sh -c 'exec 3> rust/target/open; kill -STOP $$' > /dev/null 2>&1 &
            sudo systemd-run --quiet --working-directory="$PWD/rust/target" sleep 100
            echo done > rust/target/file
            while [ ! -s rust/target/log ] || [ ! -e rust/target/open ]; do sleep 0.1; done
        """)
        output = self.use("cat rust/target/file; ls rust/target")
        self.assertEqual(output, "done\nfile\nlog\nopen\n")

    def test_signals(self):
        for number in signal.SIGTERM, signal.SIGHUP, signal.SIGINT:
            with self.subTest(number.name):
                process = self.start(
                    f"echo {number.name} > rust/target/file; echo ready; sleep 100"
                )
                process.send_signal(number)
                _, stderr = process.communicate(timeout=TIMEOUT)
                messages = stderr.decode()
                self.assertEqual((process.returncode, messages), (-number, ""))
                self.assertEqual(self.use("cat rust/target/file"), f"{number.name}\n")

    def test_caches_are_saved_even_if_folders_are_not(self):
        script = """
            echo new > rust/target/file
            sudo tee /usr/local/bin/sync > /dev/null << 'END'
#!/bin/sh
[ "$2" != -- ] || exit 1
exec /usr/bin/sync "$@"
END
            sudo chmod +x /usr/local/bin/sync
            echo ready; read -r _
        """
        messages = self.end(self.start(script))
        self.assertIn("did not confirm", messages)
        self.assertNotIn("are not saved", messages)
        self.assertEqual(self.use("cat rust/target/file"), "new\n")

    def test_a_lost_vm_keeps_the_old_cache(self):
        self.use("echo old > rust/target/file")
        change = "echo new > rust/target/file; sync"
        result = run(
            *("shell", "-c", f"{change}; sudo poweroff -f; sleep 100"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"the caches of this session are not saved", result.stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

        process = self.start(f"{change}; echo ready; sleep 100")
        process.kill()
        # The next start stops the VM, which keeps the pipes open.
        self.assertEqual(self.use("cat rust/target/file"), "old\n")
        process.communicate(timeout=TIMEOUT)

    def test_a_failure_keeps_the_old_cache_and_the_status(self):
        self.use("echo old > rust/target/file")
        fake = "/usr/local/bin/umount"
        process = self.start(f"""
            echo new > rust/target/file
            printf '#!/bin/sh\\nexit 1\\n' | sudo tee {fake} > /dev/null
            sudo chmod +x {fake}
            echo ready; read -r _; exit 7
        """)
        stderr = self.end(process, status=7)
        self.assertIn("the caches of this session are not saved", stderr)
        self.assertIn("still uses them", stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_a_disk_that_claims_another_format_is_not_kept(self):
        self.use("echo old > rust/target/file")
        # The mark of Apple's sparse images, which macOS would not show to the next VM as they are
        process = self.start("""
            echo new > rust/target/file
            disk=$(findmnt -nvo SOURCE rust/target)
            printf shdw | sudo dd of="$disk" conv=notrunc,fsync status=none
            echo ready; read -r _
        """)
        stderr = self.end(process)
        self.assertIn("the caches of this session are not saved", stderr)
        self.assertIn("in a bad state", stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")


class NixBuilds(CacheTest):
    """What Nix builds is kept in a folder that all sessions of a repository share."""

    # A result that differs each time, and another one that refers to it
    FILE = """
        let
          build = name: script: derivation {
            inherit name;
            system = builtins.currentSystem;
            builder = "/bin/sh";
            args = [ "-c" "read -r id < /proc/sys/kernel/random/uuid; ${script}" ];
          };
        in rec {
          part = build "part" "echo $id > $out";
          whole = build "whole" "read -r part < ${part}; echo $id $part ${part} > $out";
          other = build "other" "echo $id > $out";
        }
    """
    # Prints whether Nix has built something, and the result.
    BUILD = """
        build() {
            path=$(nix-build --no-out-link default.nix -A "$1" 2> /tmp/log) ||
                { cat /tmp/log >&2; exit 1; }
            grep -q "^building" /tmp/log && echo built || echo found
            cat "$path"
        }
    """
    FOLDER = "/run/hotdesk/nix-builds"

    def setUp(self):
        super().setUp()
        self.configure("")
        (self.main / "default.nix").write_text(self.FILE)
        self.git("add", ".", cwd=self.main)
        self.git("commit", "-qm", "x", cwd=self.main)

    def build(self, name="whole", before="", **options):
        """Returns whether it was built, and the result."""
        output = self.use(f"{self.BUILD}\n{before}\nbuild {name}", **options)
        how, result = output.split("\n", 1)
        return how == "built", result

    def folder_on_host(self, project=None):
        (folder,) = [
            file.parent / "builds"
            for file in (CACHE / "caches").glob("*/project")
            if file.read_text() == str(project or self.main)
            and (file.parent / "builds").exists()
        ]
        return folder

    def entry(self, result):
        """The description of a result on the host. The text is that of `whole`, which names its part."""
        name = Path(result.split()[-1]).name.split("-")[0]
        return self.folder_on_host() / f"{name}.narinfo"

    def test_later_and_other_sessions_use_a_result(self):
        other = self.worktree(self.main, "other")
        script = f"{self.BUILD}\necho ready; read -r _; build whole; build other"
        running = self.start(script, cwd=other)
        is_new, result = self.build()
        self.assertTrue(is_new)
        self.assertEqual(self.build(), (False, result))
        stdout, stderr = running.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((running.returncode, stderr.decode()), (0, ""))
        lines = stdout.decode().splitlines()
        self.assertEqual(
            (lines[0], lines[1] + "\n", lines[2]), ("found", result, "built")
        )
        self.assertEqual(self.build("other"), (False, f"{lines[3]}\n"))

        # Another project with the same derivation
        foreign = self.repository("foreign")
        (foreign / "default.nix").write_text(self.FILE)
        self.assertTrue(self.build(cwd=foreign)[0])
        self.assertNotEqual(self.build(cwd=foreign)[1], result)

    def test_commands_for_caches(self):
        project = self.repository("elsewhere")
        (project / "default.nix").write_text(self.FILE)

        def listed():
            row = self.row(project) or self.row(f"{project}  (no longer exists)")
            return row and row["NIX BUILDS"] != "-"

        self.use("true", cwd=project)
        self.assertFalse(listed())
        _, stderr = self.storage("delete", status=1, cwd=project)
        self.assertIn("there is nothing stored", stderr)

        script = f"{self.BUILD}\nbuild whole; echo ready; read -r _; build other"
        running = start("shell", "-ec", script, cwd=project, env=self.variables())
        self.assertEqual(running.stdout.readline(), b"built\n")
        result = running.stdout.readline().decode()
        self.assertEqual(running.stdout.readline(), b"ready\n")
        wait_until(
            lambda: len([*self.folder_on_host(project).glob("*.narinfo")]) == 2,
            "not everything was saved",
        )
        self.assertTrue(listed())
        # Only when somebody asks for it
        self.assertNotIn(
            str(project), self.storage("cleanup", "--unused-for", "1d", "--dry-run")[0]
        )
        self.assertIn(
            f"deleted for {project}: Nix builds (",
            self.storage("delete", cwd=project)[1],
        )
        self.assertFalse(listed())
        # It can add to them again.
        self.assertEqual(self.end(running), "")
        self.assertTrue(listed())
        self.assertFalse(self.build("other", cwd=project)[0])
        is_new, again = self.build(cwd=project)
        self.assertTrue(is_new)
        self.assertNotEqual(again, result)

        shutil.rmtree(project)
        self.assertTrue(self.doctor()[1])
        self.assertIn(str(project), self.storage("cleanup", "--dry-run")[0])
        self.assertTrue(listed())
        self.storage("cleanup", "--force")
        self.assertFalse(listed())

    def test_damage_only_costs_time(self):
        self.damage("no content", "other content", "settings that never end")

    @manual(
        "a change of how builds are saved and found, or a new version of Nix in the image"
    )
    def test_all_kinds_of_damage_only_cost_time(self):
        self.damage()

    def damage(self, *names):
        """Without names, this tries everything."""

        def write(content):
            return lambda file: file.write_bytes(content)

        def content_file(file):
            (content,) = file.parent.glob(f"{file.stem}-*.nar.zst")
            return content

        def info(change):
            def change_info(file):
                info = file.with_name("nix-cache-info")
                info.unlink(missing_ok=True)
                change(info)
                file.unlink()

            return change_info

        damages = {
            "no content": lambda file: content_file(file).unlink(),
            "half of the content": lambda file: os.truncate(content_file(file), 20),
            "other content": lambda file: content_file(file).write_bytes(b"x" * 99),
            "no description": Path.unlink,
            "empty description": write(b""),
            "nonsense": write(b"\x00\xff: x\nStorePath: /etc"),
            "settings that make no sense": info(write(b"Priority: x\n")),
            "settings that never end": info(os.mkfifo),
            "other store": info(write(b"StoreDir: /x\n")),
        }
        for name in names or damages:
            # Without what is left from the case before
            is_new, result = self.build(before=f"sudo rm -f {self.FOLDER}/*")
            self.assertTrue(is_new)
            with self.subTest(name):
                self.assertTrue(self.entry(result).exists())
                damages[name](self.entry(result))
                _, after = self.build("part")
                # It is repaired.
                self.assertEqual(self.build("part"), (False, after))
                self.assertNotEqual(after, result.split()[1] + "\n")

    def test_signed_caches_come_first(self):
        served = self.main / "served"
        # The right one is only in the cache of the user, and the forged one in that of the sessions.
        output = self.use(f"""{self.BUILD}
            nix=(nix --extra-experimental-features nix-command)
            "${{nix[@]}}" key generate-secret --key-name test-1 > ~/secret
            "${{nix[@]}}" key convert-secret-to-public < ~/secret; echo
            build other
            "${{nix[@]}}" copy --to "file://$HOME/served?secret-key=$HOME/secret" "$path" 2> /dev/null
            cp -r ~/served .
        """)
        key, right = re.search(r"(test-1:\S+)\s+built\n(.*\n)", output).groups()
        shutil.rmtree(self.folder_on_host())
        # The same path with other content, which only somebody without a signature can claim.
        self.use(f"""{self.BUILD}
            build other > /dev/null
            sudo mount -o remount,rw /nix/store 2> /dev/null || true
            sudo chmod u+w "$path"; echo forged | sudo tee "$path" > /dev/null
            sudo chmod a-w "$path"
            sudo nix-store --dump "$path" | zstd -q > /tmp/nar
            until [ -e {self.FOLDER}/*.narinfo ]; do sleep 0.1; done
            info=({self.FOLDER}/*.narinfo)
            hash=$(basename "$info" .narinfo)
            sudo rm -f {self.FOLDER}/"$hash"-*
            sudo cp /tmp/nar {self.FOLDER}/"$hash"-forged.nar.zst
            nar=$(zstd -dq < /tmp/nar | sha256sum | cut -d ' ' -f 1)
            sudo sed -i "s|^URL: .*|URL: $hash-forged.nar.zst|; s|^NarHash: .*|NarHash: sha256:$nar|
                s|^NarSize: .*|NarSize: $(zstd -dq < /tmp/nar | wc -c)|" "$info"
        """)
        self.assertEqual(self.build("other"), (False, "forged\n"))

        port = Network.files(self, served)
        # Only the host can reach the server. This gives its address in the VM a name.
        reach = f"""{Network.LOOKUP}
            echo "$(lookup 127.1) cache.test" | sudo tee -a /etc/hosts > /dev/null
        """

        def configure(key):
            self.configure(f"""
                [nix.caches.test]
                url = "http://cache.test:{port}"
                public-keys = ["{key}"]
            """)

        configure(key)
        self.assertEqual(self.build("other", before=reach), (False, right))
        # Without the right signature, it does not count.
        configure(f"test-1:{'A' * 43}=")
        self.assertNotEqual(self.build("other", before=reach)[1], right)
        # Nix goes on if there is no answer.
        configure(key)
        self.assertNotEqual(self.build("other")[1], right)

    def test_the_host_cleans_up_what_does_not_belong_there(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "file").write_text("mine")
        name = "a" * 32
        self.build()
        self.use(f"""
            cd {self.FOLDER}
            sudo ln -s {shlex.quote(str(outside))} link
            sudo ln -s {shlex.quote(str(outside / "file"))} {name}.narinfo
            sudo mkfifo pipe {"b" * 32}.narinfo
            sudo mkdir -p {"c" * 32}.narinfo/a/b closed/a
            sudo ln -s {shlex.quote(str(outside))} closed/link
            sudo touch -- -rf '*' $'\\n' closed/a/file
            sudo perl -e 'for (1..100) {{ mkdir "x" x 200; chdir "x" x 200 }}'
            sudo chmod 0 closed/a closed
        """)
        folder = self.folder_on_host()
        names = {file.name for file in folder.iterdir()} - {"nix-cache-info"}
        self.assertEqual(len(names), 4, names)
        self.assertEqual((outside / "file").read_text(), "mine")
        self.assertFalse(self.build()[0])

    def test_links_of_other_sessions_lead_nowhere(self):
        """Root in one VM must not write through links that another one puts there."""
        mine = self.main / "mine"
        (mine / "folder").mkdir(parents=True)
        file = mine / "file"
        file.write_text("mine")
        os.utime(file, (0, 0))
        self.build()
        folder = self.folder_on_host()
        names = [info.name for info in folder.glob("*.narinfo")]

        # What root writes itself: a folder in place of a result, and a file with a name that Nix uses for its own ones
        for info in folder.iterdir():
            if info.is_file():
                info.unlink()
        for name in names:
            (folder / name).symlink_to(mine / "folder")
        for process in range(1, 6000):
            (folder / f"nix-cache-info.tmp.{process}.1").symlink_to(file)
        self.assertTrue(self.build()[0])
        with self.subTest("the name of a result"):
            self.assertEqual([*(mine / "folder").iterdir()], [])
            for name in names:
                self.assertTrue(stat.S_ISREG((folder / name).lstat().st_mode), name)
        with self.subTest("a name that Nix uses"):
            self.assertEqual(file.read_text(), "mine")

        file.write_text("mine")
        os.utime(file, (0, 0))

        # At the end, root sets the date of what the session has used.
        self.use(f"""{self.BUILD}
            build other > /dev/null
            hash=$(basename "$path" | cut -d - -f 1)
            info={self.FOLDER}/$hash.narinfo
            until [ -e "$info" ]; do sleep 0.1; done
            sudo ln -sfn {shlex.quote(str(file))} "$info"
        """)
        with self.subTest("the date"):
            self.assertEqual(file.stat().st_mtime, 0)

        # As soon as an unfinished file is gone, there is a link in its place.
        output = self.use(f"""{self.BUILD}
            cd {self.FOLDER}
            sudo perl -MTime::HiRes=time -e '
                my %seen; $| = 1; print "watching\n";
                while (1) {{
                    opendir my $folder, "."; $seen{{$_}} = 1 for grep {{ /^[.][0-9a-z]{{32}}[.]/ }} readdir $folder;
                    symlink($ARGV[0], $_) && ++$count && print "planted\n" for keys %seen;
                }}
            ' {shlex.quote(str(file))} > /tmp/planted & watcher=$!
            until [ -s /tmp/planted ]; do sleep 0.1; done
            cd - > /dev/null
            for name in part whole other; do
                sudo rm -f {self.FOLDER}/*.narinfo
                nix-build --no-out-link default.nix -A $name > /dev/null 2>&1
                sleep 0.5
            done
            sudo pkill perl; wait $watcher || true
            grep -c planted /tmp/planted
        """)
        self.assertGreater(int(output), 0)
        with self.subTest("the name of an unfinished file"):
            self.assertEqual(file.read_text(), "mine")

    def test_other_sessions_cannot_prevent_a_start(self):
        self.build()
        folder = self.folder_on_host()
        # Deleting everything in there would never end.
        script = f"""
            cd {self.FOLDER}
            sudo perl -e '
                while (1) {{
                    mkdir "nix-cache-info";
                    for (1..50) {{ mkdir "nix-cache-info/" . $n++ if $n < 100000 }}
                }}
            ' &
            until [ -d nix-cache-info ]; do sleep 0.1; done
            echo ready; read -r _; sudo pkill perl
        """
        running = self.start(script)
        for _ in range(3):
            result = run(
                "shell", "-c", "echo works", cwd=self.main, env=self.variables()
            )
            self.assertEqual((result.returncode, result.stdout), (0, b"works\n"))
        self.end(running)

        # It cannot be used at all.
        shutil.rmtree(folder)
        folder.write_text("")
        result = run("shell", "-c", "echo works", cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"works\n"))
        self.assertIn(
            "this session cannot use or keep what Nix builds",
            result.stderr.decode(),
        )

    def test_a_crash_only_loses_what_is_not_saved(self):
        script = f"{self.BUILD}\nbuild whole; echo ready; read -r _"
        for how in "crash", "kill":
            with self.subTest(how):
                self.use(f"sudo rm -f {self.FOLDER}/*")
                end = "echo c | sudo tee /proc/sysrq-trigger" if how == "crash" else ""
                running = start(
                    *("shell", "-ec", f"{script}; {end}"),
                    cwd=self.main,
                    env=self.variables(),
                )
                lines = [running.stdout.readline().decode() for _ in range(3)]
                self.assertEqual((lines[0], lines[2]), ("built\n", "ready\n"))
                folder = self.folder_on_host()
                wait_until(
                    lambda folder=folder: len([*folder.glob("*.narinfo")]) == 2,
                    "it was not saved",
                )
                if how == "kill":
                    running.kill()
                running.communicate(b"\n", timeout=TIMEOUT)
                self.assertNotEqual(running.returncode, 0)
                self.assertEqual(self.build(), (False, lines[1]))

    def test_a_result_that_is_deleted_immediately(self):
        script = f"""
            {self.BUILD}
            build other > /dev/null
            nix-collect-garbage > /dev/null 2>&1
            # As if it was deleted before anybody has looked at it
            echo /nix/store/00000000000000000000000000000000-gone > /tmp/gone
            sudo mv /tmp/gone /run/hotdesk/built/gone.drv
        """
        result = run("shell", "-ec", script, cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr.decode(), "")

    def test_a_failure_is_mentioned(self):
        result = run(
            *(
                "shell",
                "-ec",
                f"{self.zstd('echo no space >&2; exit 1')}{self.BUILD}\nbuild other",
            ),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(result.returncode, 0)
        self.assertEqual(
            result.stderr.decode(),
            "hotdesk: what Nix has built is not saved completely: no space. "
            "Nix has to build again what is not saved yet\n",
        )
        self.assertTrue(self.build("other")[0])


class ForcedExit(CacheTest):
    """Whoever does not want to wait at the end of a session is told what is lost, and can quit then."""

    # The first script at the end works, and the one for the caches takes forever.
    HANG = """
        echo new > rust/target/file
        printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/fstrim > /dev/null
        sudo chmod +x /usr/local/bin/fstrim
        echo ready; read -r _
    """

    def setUp(self):
        super().setUp()
        self.use("echo old > rust/target/file")

    def interrupt(self, process, doing, loss, repeated=5):
        """The first signal shows a message. A key that is held after that does not count."""
        process.send_signal(signal.SIGINT)
        time.sleep(0.05)
        process.send_signal(signal.SIGTERM)
        message = process.message()
        self.assertIn(f"hotdesk: still {doing}. Pressing Ctrl-C again quits", message)
        self.assertIn(loss, message)
        for _ in range(repeated):
            process.send_signal(signal.SIGINT)
            time.sleep(0.1)
        # Signals only count again a second after the message, and when there was none for a moment.
        time.sleep(1)
        self.assertIsNone(process.poll())

    def force(self, process):
        """Quits soon, and leaves no VM behind. Returns the messages."""
        begin = time.monotonic()
        process.send_signal(signal.SIGINT)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 3)
        self.assertEqual(process.returncode, -signal.SIGINT)
        wait_until(lambda: not processes(), "something still runs")
        return (stderr or b"").decode()

    def test_while_caches_are_saved(self):
        for has_ended in True, False:
            with self.subTest(has_ended=has_ended):
                process = self.start(self.HANG)
                if has_ended:
                    process.stdin.write(b"\n")
                    process.stdin.flush()
                else:
                    # This ends the session, and does not count.
                    process.send_signal(signal.SIGTERM)
                self.assertRegex(process.line(), SAVING)
                # Once for longer than the second in which no signal counts
                repeated = 20 if has_ended else 5
                loss = "stay as they were"
                self.interrupt(process, "saving the caches", loss, repeated)
                self.assertIn("are not saved: a further signal", self.force(process))
                self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_while_docker_images_are_saved(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        images = DockerImages.IMAGES
        self.assertEqual(self.use(f"{Docker.PREPARE}{images}"), "small\n")
        process = self.start(f"docker tag small new\n{self.HANG}")
        process.stdin.write(b"\n")
        process.stdin.flush()
        doing = "saving the caches and the Docker images"
        self.assertRegex(process.line(), SAVING)
        self.interrupt(process, doing, "stay as they were")
        self.assertIn("are not saved: a further signal", self.force(process))
        output = self.use(f"{images}; cat rust/target/file")
        self.assertEqual(output, "small\nold\n")

    def test_while_nix_builds_are_saved(self):
        (self.main / "default.nix").write_text(NixBuilds.FILE)
        script = f"""{self.zstd("sleep 100")}
            echo new > rust/target/file
            nix-build --no-out-link default.nix -A other 2> /dev/null > /dev/null
            echo ready; read -r _
        """
        process = self.start(script)
        process.stdin.write(b"\n")
        process.stdin.flush()
        doing = "saving what Nix has built"
        self.assertRegex(process.line(), SAVING)
        self.interrupt(process, doing, "the caches of this session are lost")
        self.assertIn("Nix has to build again", self.force(process))
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_while_the_folders_are_stored(self):
        """The VM does not answer, so nobody knows whether there is something that Nix has built."""
        script = """
            printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/sync > /dev/null
            sudo chmod +x /usr/local/bin/sync
            echo ready; read -r _
        """
        loss = "Nix has to build again what is not saved yet"
        process = self.start(script)
        process.stdin.write(b"\n")
        process.stdin.flush()
        self.assertRegex(process.line(), SAVING)
        doing = "making sure that your folders contain everything"
        self.interrupt(process, doing, loss)
        process.send_signal(signal.SIGINT)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertIn("did not confirm", stderr.decode())
        self.assertIn(loss, stderr.decode())

    def test_with_the_keyboard(self):
        variables = {"HOTDESK_PROJECT_CONFIG": self.file}
        command = ("shell", "-ec", self.HANG)
        with Terminal(*command, cwd=self.main, **variables) as terminal:
            terminal.expect("ready")
            terminal.send("\r")
            terminal.expect("saving everything")
            terminal.send("\x03")
            terminal.expect("again quits at once")
            # Long enough for the message
            time.sleep(1.2)
            terminal.send("\x03")
            terminal.expect_end(130)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_when_hotdesk_itself_hangs(self):
        """It cannot write its messages here, while the VM still runs."""
        reader, writer = os.pipe()
        self.addCleanup(os.close, reader)
        os.set_blocking(writer, False)
        with suppress(BlockingIOError):
            while True:
                os.write(writer, b"x")
        os.set_blocking(writer, True)
        process = subprocess.Popen(
            [*HOTDESK, "--accept-project-files", "shell", "-ec", self.HANG],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=writer,
            env=self.variables(),
            cwd=self.main,
        )
        os.close(writer)
        STARTED.append(process)
        self.assertEqual(process.stdout.readline(), b"ready\n")
        process.stdin.write(b"\n")
        process.stdin.flush()
        # Until it wants to say that saving takes long
        time.sleep(2)
        process.send_signal(signal.SIGINT)
        time.sleep(1.5)
        self.assertIsNone(process.poll())
        self.assertTrue(processes())
        self.force(process)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    @manual("a change of how a VM is ended, or of when caches are saved")
    def test_caches_of_a_vm_that_cannot_be_ended(self):
        tools, end = self.tools_with_a_stuck_vm()
        env = self.variables(HOTDESK_TOOLS=tools)
        self.configure("""
            [caches]
            downloads = { path = "~/.tool/downloads", key = "other" }
            build = { path = "rust/target", type = "copy" }
        """)
        self.use("echo old > ~/.tool/downloads/file")
        script = "echo new > rust/target/file; echo ready; read -r _"
        for case in "stuck", "forced", "slow":
            with self.subTest(case):
                process = start("shell", "-ec", script, cwd=self.main, env=env)
                self.assertEqual(process.stdout.readline(), b"ready\n")
                begin = time.monotonic()
                process.stdin.write(b"\n")
                process.stdin.flush()
                self.assertRegex(process.line(), SAVING)
                if case == "forced":
                    self.interrupt(process, "saving the caches", "stay as they were")
                    process.send_signal(signal.SIGINT)
                elif case == "slow":
                    # Longer than hotdesk waits without caches
                    time.sleep(8)
                    self.assertIsNone(process.poll())
                    end()
                message = process.communicate(timeout=TIMEOUT)[1].decode()
                time_taken = time.monotonic() - begin
                status = -signal.SIGINT if case == "forced" else 0
                self.assertEqual(process.returncode, status, message)
                if case == "slow":
                    self.assertEqual(message, "")
                    self.assertEqual(self.use("cat rust/target/file"), "new\n")
                    continue
                if case == "stuck":
                    self.assertGreater(time_taken, 29)
                self.assertLess(time_taken, 40 if case == "stuck" else 12)
                self.assertIn("cannot end the VM's process", message)
                # The other one has not changed.
                self.assertEqual(message.count("are not saved"), 1, message)
                self.assertNotIn("'other'", message)
                end()
                self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_during_the_cleanup(self):
        self.configure('[caches]\nbuild = { path = "build", key = ":worktree" }')
        for is_forced in True, False:
            with self.subTest(is_forced=is_forced):
                tree = self.worktree(self.main, f"tree-{is_forced}")
                self.use("date > build/file", tree)
                self.git("worktree", "remove", "--force", tree, cwd=self.main)
                process = self.start("echo ready; read -r _")
                # Another hotdesk could be busy with the caches.
                with (CACHE / "caches/lock").open("w") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    process.stdin.write(b"\n")
                    process.stdin.flush()
                    wait_until(lambda: not runs(), "the session has not ended")
                    self.interrupt(process, "cleaning up", "at once\n")
                    if is_forced:
                        self.assertEqual(
                            self.force(process),
                            "hotdesk: quitting while still cleaning up\n",
                        )
                if not is_forced:
                    # What hotdesk was doing still comes to its end.
                    _, stderr = process.communicate(timeout=TIMEOUT)
                    self.assertEqual(stderr, b"")
                output, _ = self.storage("cleanup", "--dry-run")
                self.assertEqual(str(tree) in output, is_forced)


class CacheLimits(CacheTest):
    def refuse(self, message, cwd=None):
        self.assert_refused(message, cwd=cwd or self.main, env=self.variables())

    def test_errors_in_the_file(self):
        for text, message in (
            ("[caches", "TOML parse error"),
            ('memori = "4G"', "unknown field `memori`"),
            ('[caches]\na = { path = "a", type = "pool" }', "unknown variant `pool`"),
            ('[caches]\na = { path = "a", size = 1 }', "unknown field `size`"),
            ("[caches]\na = { }", "missing field `path`"),
            ('[caches]\na = { path = "a", key = ":all" }', "Possible are ':repo'"),
            ('[caches]\n"a/b" = "a"', "cannot be the name of a cache"),
            ('[caches]\na = "../a"', "must not contain '..'"),
            ('[caches]\na = "/var/a"', "neither in the project nor in the home folder"),
            ('[caches]\na = "~"', "would cover all of"),
            ('[caches]\na = "."', "would cover all of"),
            ('[caches]\na = ".git/a"', "Git keeps its data there"),
            ('[caches]\na = "a"\nb = "a/b"', "cannot contain each other"),
        ):
            with self.subTest(text):
                self.configure(text)
                self.refuse(message)

    def test_the_state_of_claude_cannot_be_covered(self):
        # Only Claude gets it, not a shell. Claude itself never starts here.
        home = self.folder("home")
        (home / ".claude").mkdir()
        (home / ".claude/.credentials.json").write_text(json.dumps(LOGIN))
        for path in "~/.claude", "~/.claude/a":
            with self.subTest(path):
                self.configure(f'[caches]\na = "{path}"')
                result = run(
                    "claude", "--version", cwd=self.main, env=self.variables(HOME=home)
                )
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(b"the cache 'a'", result.stderr)
                self.assertIn(b"/home/agent/.claude", result.stderr)

    def test_the_global_file_has_to_be_out_of_reach(self):
        """Nobody is asked about a change of it."""
        tree = self.worktree(self.main, "tree")

        def refuse(message, file, cwd=self.main):
            env = environment(HOTDESK_CONFIG=file)
            self.assert_refused(message, cwd=cwd, env=env)

        for folder in self.main, self.main / ".git", tree:
            file = folder / "config.toml"
            file.write_text(self.TWO)
            for cwd in self.main, tree:
                with self.subTest(folder=folder.name, cwd=cwd.name):
                    refuse("an agent could change it", file, cwd)
        link = self.root / "config.toml"
        refuse("which does not exist", link)
        link.symlink_to(tree / "config.toml")
        refuse("an agent could change it", link)

    def test_links_and_files_are_refused(self):
        (self.main / "rust").symlink_to(self.root)
        self.refuse("is a link")
        (self.main / "rust").unlink()
        (self.main / "rust").mkdir()
        (self.main / "rust/target").write_text("")
        self.refuse("is not a folder")
        self.assertEqual((self.main / "rust/target").read_text(), "")
        (self.main / "rust/target").unlink()

        # An agent can change the disk itself.
        disk = "/run/hotdesk/caches/0"
        for command in "ln -s /etc", "touch":
            with self.subTest(command):
                self.use(f"""
                    sudo umount rust/target
                    sudo rm -r {disk}/build
                    sudo {command} {disk}/build
                """)
                self.refuse("is not a folder any more")
                self.storage("delete")
                self.assertEqual(self.use("ls -A rust/target"), "")

    def test_what_agents_leave_behind_misleads_nobody(self):
        """Calls the functions of the setup with what the host would refuse before, or what is hard to bring about."""
        output = self.use(
            """
            sudo sed -n '/^keep_only() {/,/^open_caches [0-9]/p' /run/hotdesk/setup | sed '$d' > /tmp/functions
            sudo sh -eu <<'END' 2>&1
                . /tmp/functions
                try() { ("$@") || echo "status $?"; }

                echo "# places"
                mkdir -p /tmp/places/real /tmp/outside
                cd /tmp/places
                touch file ../outside/file
                ln -s real link; ln -s ../outside out; ln -s gone broken
                for place in real real/a/b new "it's new/a" link link/a out out/a/b broken file; do
                    try check_place name "$PWD/$place"
                done

                echo "# disks"
                damaged() { mount() { false; }; open_caches 0 "$1"; }
                for key in :repo :worktree :global work; do try damaged "$key"; done
                service() { mount() { false; }; open_service_data 0 data "$1"; }
                for name in docker nix; do try service "$name"; done
                try open_caches 77 work

                echo "# folders"
                number=x remedy=this
                mkdir -p "$caches/x"
                ln -s gone "$caches/x/broken"
                nothing() { mount() { :; }; show_cache "$1" /tmp/places/real agent; }
                try nothing broken
                try nothing new
                stat -c "%U %F" "$caches/x/new"

                echo "# services"
                for original in "ln -s /tmp/outside" touch; do
                    $original "$caches/x/data"
                    show_service_data /tmp/service one two file
                    stat -c %F "$caches/x/data"
                    umount /tmp/service
                    rm -r "$caches/x/data"
                done
                mkdir -p "$caches/x/data"
                cd "$caches/x/data"
                mkdir one 'two b' 'one two' three three/one .hidden ..x
                touch one/a 'two b/a' 'one two/a' three/one/a .hidden/a ..x/a file
                ln -s /tmp/outside two
                # Also if there is nothing to do
                for _ in 1 2; do
                    show_service_data /tmp/service one two file
                    ls -A /tmp/service /tmp/service/one
                    umount /tmp/service
                done
                ls /tmp/outside
            END
        """.replace("            END", "END")
        )
        place = "the cache 'name' cannot be at /tmp/places"
        link = "because this leads through a link to /tmp"
        damaged = "are damaged. 'hotdesk storage delete"
        left = "/tmp/service:\none\n\n/tmp/service/one:\na"
        expected = f"""# places
{place}/link, {link}/places/real
status 1
{place}/link/a, {link}/places/real/a
status 1
{place}/out, {link}/outside
status 1
{place}/out/a/b, {link}/outside/a/b
status 1
{place}/broken, {link}/places/gone
status 1
{place}/file, because this is not a folder
status 1
# disks
the caches with the key ':repo' {damaged} --only caches' deletes them
status 1
the caches with the key ':worktree' {damaged} --only caches' deletes them
status 1
the caches with the key ':global' {damaged} --key :global' deletes them
status 1
the caches with the key 'work' {damaged} --key work' deletes them
status 1
data {damaged} --only docker' deletes them
status 1
data {damaged} --only nix-builds' deletes them
status 1
the disk with the caches with the key 'work' is missing
status 1
# folders
the cache 'broken' is not a folder any more. this deletes it
status 1
the cache 'new' cannot be at /tmp/places/real, because something else has changed this folder
status 1
agent directory
# services
directory
directory
{left}
{left}
file
"""
        self.assertEqual(output, expected)

    def test_without_caches_there_is_no_disk(self):
        for text in "", "[caches]":
            self.configure(text)
            output = self.use("(cat /sys/block/*/serial; ls /run/hotdesk) 2>&1 || true")
            self.assertNotIn("cache", output)
        self.assertNotIn(str(self.main), self.storage()[0])

    def test_the_number_of_keys_is_limited(self):
        def configure(count, more=""):
            lines = (
                f'c{n} = {{ path = "~/c/{n}", key = "limit-{n}" }}'
                for n in range(count)
            )
            self.configure("\n".join(["[caches]", *lines, more]))

        # The project and what Nix has built are the only folders of the host. Claude has a disk too.
        configure(19)
        output = self.use("for n in ~/c/*; do echo $n > $n/file; done; ls ~/c | wc -l")
        self.assertEqual(output.strip(), "19")
        output = self.use("cat ~/c/*/file | sort -u | wc -l")
        self.assertEqual(output.strip(), "19")
        if IS_MAC and has_rosetta():
            # This is one more device, besides the most disks and besides the most folders.
            for count, more in (19, 0), (0, 19):
                configure(count)
                folders = [self.folder(f"more/{number}") for number in range(more)]
                options = [text for folder in folders for text in ("--add-dir", folder)]
                script = ("shell", "-c", "ls -d /run/rosetta")
                env = self.variables()
                result = run("--rosetta", *options, *script, cwd=self.main, env=env)
                self.assertEqual(result.stdout, b"/run/rosetta\n", result.stderr)
        # The images of Docker need a disk too.
        for count, more in (20, ""), (19, "[docker]\nenable = true"):
            configure(count, more)
            self.refuse("this one needs 2 and 21")
            result = run("doctor", cwd=self.main, env=self.variables())
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"this one needs 2 and 21", result.stdout)
        for number in range(19):
            self.storage("delete", "--key", f"limit-{number}")


class CacheKeys(CacheTest):
    """Every test has keys of its own, because all of them share the folder with the caches."""

    def setUp(self):
        super().setUp()
        self.key = f"key-{self.root.stat().st_ino}"
        self.configure(f"""
            [caches]
            repo = "repo"
            tree = {{ path = "tree", key = ":worktree" }}
            all = {{ path = "~/all", key = ":global" }}
            own = {{ path = "~/own", key = "{self.key}" }}
        """)
        # Another test could have left something there.
        run("storage", "delete", "--key", ":global", env=environment())

    PATHS = "repo tree ~/all ~/own"

    def fill(self, word, cwd=None):
        self.use(f"for path in {self.PATHS}; do echo {word} > $path/file; done", cwd)

    def content(self, cwd=None):
        """The words in the caches of the repository, the worktree, all projects, and with an own key."""
        script = (
            f"for path in {self.PATHS}; do cat $path/file 2> /dev/null || echo -; done"
        )
        return self.use(script, cwd).split()

    def test_who_shares_a_cache(self):
        tree = self.worktree(self.main, "linked")
        other = self.repository("other")
        self.fill("main")
        # Nothing was saved for this one.
        self.assertEqual(self.content(tree), ["main", "-", "main", "main"])
        self.fill("linked", tree)
        self.assertEqual(self.content(), ["linked", "main", "linked", "linked"])
        self.assertEqual(self.content(other), ["-", "-", "linked", "linked"])

        # Another project can have them at other paths, but needs the same names.
        self.configure(f"""
            [caches]
            all = {{ path = "elsewhere", key = ":global" }}
            own = {{ path = "~/deep/own", key = "{self.key}" }}
            another = {{ path = "~/another", key = "{self.key}" }}
        """)
        script = "cat elsewhere/file ~/deep/own/file; ls -A ~/another; "
        output = self.use(f"{script}touch ~/another/new", other)
        self.assertEqual(output, "linked\nlinked\n")

    def test_a_profile_has_its_own(self):
        """Another profile does not get it, also if one inherits from the other. Neither does a shell without one."""
        names = [f"{name}-{self.root.stat().st_ino}" for name in ("one", "two")]
        config = self.root / "global.toml"
        config.write_text(f"""
            [caches]
            shared = {{ path = "~/shared", key = ":profile" }}
            [profiles.{names[0]}]
            inherits = "claude"
            state = "state"
            [profiles.{names[1]}]
            inherits = "{names[0]}"
        """)
        (self.root / "state").mkdir()
        other = self.repository("other")

        def use(name, script, cwd):
            options = ("--profile", name) if name else ()
            result = run(
                *(*options, "shell", "-ec", script),
                env=environment(HOTDESK_CONFIG=config),
                cwd=cwd,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            return result.stdout.decode()

        run("storage", "delete", "--profile", "shell", env=environment())
        for name in *names, None:
            self.assertEqual(use(name, "ls ~/shared", self.main), "")
            use(name, f"echo {name} > ~/shared/file", self.main)
        for name in *names, None:
            self.assertEqual(use(name, "cat ~/shared/file", other), f"{name}\n")

        self.storage("delete", "--profile", names[0])
        listed = self.storage()[0]
        self.assertNotIn(names[0], listed)
        self.assertIn(f"  profile {names[1]}\n", listed)
        self.assertIn("  profile shell  (shells without a profile)\n", listed)
        self.assertEqual(use(names[0], "ls ~/shared", other), "")
        _, error = self.storage("delete", "--profile", "missing", status=1)
        self.assertIn("nothing stored for profile missing", error)

    def test_a_project_without_git(self):
        folder = self.folder("plain")
        self.fill("plain", folder)
        self.assertEqual(self.content(folder), ["plain"] * 4)
        script = 'test "$(stat -c %d repo)" = "$(stat -c %d tree)" && echo same'
        self.assertEqual(self.use(script, folder), "same\n")
        lines = [line for line in self.storage()[0].splitlines() if str(folder) in line]
        self.assertEqual(len(lines), 1)
        self.assertTrue(lines[0].endswith(f"  {folder}"), lines)

    def test_two_sessions_at_the_same_time(self):
        tree = self.worktree(self.main, "linked")
        self.fill("before")
        script = f"""
            echo ready; read -r _
            for path in {self.PATHS}; do echo NAME > $path/file; echo > $path/NAME; done
        """
        first = self.start(script.replace("NAME", "first"))
        second = self.start(script.replace("NAME", "second"), tree)
        self.assertEqual(self.end(second), "")
        self.assertEqual(self.end(first), "")
        # The last one replaces everything that both share, and nothing else.
        self.assertEqual(self.content(), ["first"] * 4)
        self.assertEqual(self.content(tree), ["first", "second", "first", "first"])
        output = self.use("ls repo tree ~/all ~/own", tree)
        self.assertEqual(output.count("second"), 1, output)

    def test_only_what_has_changed_is_saved(self):
        self.fill("old")
        reader = self.start("echo ready; read -r _; echo new > ~/own/file")
        self.fill("other")
        self.assertEqual(self.end(reader), "")
        self.assertEqual(self.content(), ["other", "other", "other", "new"])

    def test_one_that_cannot_be_saved_does_not_stop_the_others(self):
        self.fill("old")
        fake = "/usr/local/bin/umount"
        process = self.start(f"""
            for path in {self.PATHS}; do echo new > $path/file; done
            disk=$(findmnt -no SOURCE ~/all | sed 's/\\[.*//')
            printf '#!/bin/sh\ncase "$*" in *%s) exit 1;; esac; exec /usr/bin/umount "$@"\n' \\
                "$disk" | sudo tee {fake} > /dev/null
            sudo chmod +x {fake}
            echo ready; read -r _; exit 7
        """)
        stderr = self.end(process, status=7)
        self.assertIn("with the key ':global' are not saved", stderr)
        self.assertIn("still uses them", stderr)
        self.assertEqual(stderr.count("not saved"), 1, stderr)
        self.assertEqual(self.content(), ["new", "new", "old", "new"])

    def test_a_damaged_one_can_be_deleted(self):
        self.fill("old")
        self.use("""
            sudo umount ~/own
            sudo sh -ec 'own=$(echo /run/hotdesk/caches/*/own); rm -r "$own"; touch "$own"'
        """)
        command = f"hotdesk storage delete --key {self.key}"
        result = run("shell", "-c", "true", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 1)
        self.assertIn(command, result.stderr.decode())
        self.storage("delete", "--key", self.key)
        self.assertEqual(self.content()[3], "-")

    def test_the_format_of_a_repository_stays_the_same(self):
        """Another version with the same number in the name finds exactly these files."""
        self.fill("old")
        name = "v1-" + hashlib.sha3_256(os.fsencode(self.main)).hexdigest()
        folder = CACHE / "caches" / name
        files = sorted(path.name for path in folder.iterdir())
        self.assertEqual(files, ["copy.img", "generation", "project", "used"])
        self.assertEqual((folder / "project").read_bytes(), os.fsencode(self.main))


class CacheWorktrees(CacheTest):
    """Caches of worktrees, and what happens to them when the worktree is gone."""

    def setUp(self):
        super().setUp()
        self.configure("""
            [caches]
            build = { path = "build", key = ":worktree" }
            other = "other"
        """)

    def stale(self):
        """What a cleanup would delete of this test, without the space and in a fixed order."""
        output = self.storage("cleanup", "--dry-run")[0]
        lines = [line for line in output.splitlines() if str(self.root) in line]
        lines = [re.sub(" {2,}", "  ", line.strip()) for line in lines]
        return sorted(line.split("  ", 1)[1] for line in lines)

    def fill(self, folder):
        self.use(f"echo {folder.name} | tee build/file other/file", folder)

    def test_the_main_one_and_a_new_one(self):
        """The main one is a worktree too, and a new one starts empty."""
        tree, new = [self.worktree(self.main, name) for name in ("a", "b")]
        self.fill(tree)
        self.fill(self.main)
        self.assertEqual(self.use("cat other/file; ls -A build", new), "main\n")
        self.assertEqual(self.use("cat build/file"), "main\n")
        self.assertEqual(self.use("cat build/file", tree), "a\n")
        self.assertEqual(
            self.stored(),
            [[self.main], [self.main, tree], [self.main, self.main]],
        )

    def test_a_removed_one_is_forgotten_at_the_end(self):
        removed, moved, kept = [
            self.worktree(self.main, name) for name in ("removed", "moved", "kept")
        ]
        elsewhere = self.repository("elsewhere")
        elsewhere_tree = self.worktree(elsewhere, "elsewhere-tree")
        for folder in removed, moved, kept, elsewhere_tree:
            self.fill(folder)
        self.git("worktree", "remove", "--force", removed, cwd=self.main)
        self.git("worktree", "remove", "--force", elsewhere_tree, cwd=elsewhere)
        # As if it was on a disk that is not connected
        moved.rename(self.root / "hidden")

        gone = "no longer exists"
        expected = [
            f"{elsewhere}  caches  the worktree {elsewhere_tree} {gone}",
            f"{self.main}  caches  the worktree {moved} {gone}, but Git still knows it",
            f"{self.main}  caches  the worktree {removed} {gone}",
        ]
        self.assertEqual(self.stale(), expected)

        session = self.start("echo ready; read -r _")
        # Not at the start
        self.assertEqual(self.stale(), expected)
        self.assertEqual(self.end(session), "")
        self.assertEqual(self.stale(), expected[:2])
        self.assertIn([self.main, kept], self.stored())
        # It comes back with its caches.
        (self.root / "hidden").rename(moved)
        self.assertEqual(self.use("cat build/file", moved), "moved\n")

    def test_an_agent_can_only_affect_its_own_repository(self):
        own, other = self.worktree(self.main, "own"), self.repository("another")
        foreign = self.worktree(other, "foreign")
        for folder in own, foreign:
            self.fill(folder)
        foreign.rename(self.root / "hidden")
        script = "rm -rf .git/worktrees; ln -s ../../another/.git/worktrees .git"
        self.use(f"{script}/worktrees")
        self.assertIn([self.main, own], self.stored())
        self.assertEqual(len(self.stale()), 1)

    def test_the_two_ways_to_write_an_accent(self):
        """Git can write a path in another way than the disk. Both are the same folder on a Mac."""
        tree = self.worktree(self.main, "disk-a\u0308/tree")
        self.fill(tree)
        entry = self.main / ".git/worktrees/tree/gitdir"
        entry.write_text(f"{self.root}/disk-\u00e4/tree/.git\n")
        tree.parent.rename(self.root / "hidden")
        self.use("true")
        (line,) = self.stale()
        self.assertIn("but Git still knows it", line)

    def test_a_long_list_does_not_hold_up_the_end(self):
        self.end_with_a_list((5000, None), (5, "/a"))

    @manual("a change of how hotdesk finds out which worktrees are gone")
    def test_a_list_with_long_paths_does_not_hold_up_the_end(self):
        self.end_with_a_list(
            (1500, "/a" * 32000),
            (900, "/a" * 32000),
            (900, "/a" * 2000),
            (900, "/a" * 500),
            (5000, None),
            (5, "/a"),
        )

    def end_with_a_list(self, *lists):
        """Each has this number of entries with this path."""
        entries = self.main / ".git/worktrees"
        for count, path in lists:
            with self.subTest(count=count, length=path and len(path)):
                tree = self.worktree(self.main, f"tree-{count}-{len(path or '')}")
                self.fill(tree)
                shutil.rmtree(tree)
                # Git does not know the worktree any more, but something else.
                shutil.rmtree(entries)
                for number in range(count):
                    entry = entries / str(number)
                    entry.mkdir(parents=True)
                    if path:
                        (entry / "gitdir").write_text(f"{path}/.git\n")
                process = self.start("echo ready; read -r _; exit 5")
                begin = time.monotonic()
                stderr = self.end(process, status=5)
                self.assertLess(time.monotonic() - begin, 5)
                begin = time.monotonic()
                lines = [line for line in self.stale() if str(tree) in line]
                self.assertLess(time.monotonic() - begin, 5)
                if count == 5:
                    self.assertEqual((stderr, lines), ("", []))
                elif "cannot delete the caches" in stderr:
                    self.assertIn("but Git may still know it", lines[0])
                else:
                    # This computer was fast enough to read everything.
                    self.assertEqual((count, lines), (900, []))
                shutil.rmtree(entries)

    def test_a_failure_is_only_mentioned(self):
        tree = self.worktree(self.main, "tree")
        self.fill(tree)
        shutil.rmtree(tree)
        entry = self.main / ".git/worktrees/tree/gitdir"
        entry.write_text("a" * 100_000)
        result = run("shell", "-c", "exit 5", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 5)
        self.assertIn(b"cannot delete the caches of worktrees", result.stderr)
        remark = "no longer exists, but Git may still know it"
        expected = [f"{self.main}  caches  the worktree {tree} {remark}"]
        self.assertEqual(self.stale(), expected)


class Cargo(CacheTest):
    """The extension [cargo]. Nothing is compiled, because only the folders matter."""

    FOLDERS = "~/.cargo/registry ~/.cargo/git target"

    def test_its_folders_are_kept(self):
        self.configure("[cargo]\nenable = true")
        # Whatever else Cargo writes into its folder is lost.
        output = self.use(f"""
            stat -c %U ~/.cargo {self.FOLDERS}
            for folder in {self.FOLDERS}; do echo main > $folder/file; done
            echo secret > ~/.cargo/credentials.toml
        """)
        self.assertEqual(output, "agent\n" * 4)
        script = f"for folder in {self.FOLDERS}; do cat $folder/file; done; "
        self.assertEqual(
            self.use(f"{script}ls -A ~/.cargo"), "main\n" * 3 + "git\nregistry\n"
        )

        # Another worktree shares the downloads, and has a build output of its own.
        tree = self.worktree(self.main, "tree")
        output = self.use("cat ~/.cargo/*/file; ls -A target", cwd=tree)
        self.assertEqual(output, "main\n" * 2)
        self.use(
            f"for folder in {self.FOLDERS}; do echo tree > $folder/file; done", tree
        )
        self.assertEqual(self.use(script), "tree\ntree\nmain\n")

    def test_a_new_worktree_can_start_with_a_copy(self):
        self.configure("""
            [cargo]
            enable = true
            target = "backend/target"
            copy-target = true
            [caches]
            other = { path = "other", key = ":worktree" }
        """)
        self.use("echo main | tee backend/target/file other/file")
        tree = self.worktree(self.main, "tree")
        # Nothing else of the first worktree comes with it.
        script = "cat backend/target/file; ls -A other"
        self.assertEqual(self.use(script, tree), "main\n")
        self.assertEqual(
            self.use("sudo ls /run/hotdesk/caches/*/ | grep -c other", tree), "1\n"
        )
        self.use("echo tree > backend/target/file", tree)
        self.assertEqual(self.use(script), "main\nfile\n")


class CacheCommand(CacheTest):
    def test_delete_belongs_to_a_project_or_a_key(self):
        key = f"key-{self.root.stat().st_ino}"
        self.configure(f"""
            [caches]
            repo = "repo"
            tree = {{ path = "tree", key = ":worktree" }}
            own = {{ path = "~/own", key = "{key}" }}
        """)
        trees = [self.worktree(self.main, name) for name in ("a", "b")]
        for folder in self.main, *trees:
            self.use("date | tee repo/file tree/file ~/own/file", folder)
        # A single worktree that is gone, as the list shows it
        shutil.rmtree(trees[1])
        before = len(self.stored())
        _, stderr = self.storage("delete", "--project", trees[1])
        self.assertIn(f"deleted for the worktree {trees[1]}: caches (", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        # What is left of a worktree is inside of the project, but is no part of it.
        inside = self.worktree(self.main, "main/inside")
        self.use("date > tree/file", inside)
        self.git("worktree", "remove", "--force", inside, cwd=self.main)
        inside.mkdir()
        _, stderr = self.storage("delete", "--project", inside)
        self.assertIn(f"deleted for the worktree {inside}: caches (", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        output, stderr = self.storage("delete", "--dry-run", cwd=trees[0])
        self.assertRegex(
            output, rf"^[0-9.]+[kMG]?B  {re.escape(str(self.main))}  caches$"
        )
        self.assertIn("nothing was deleted", stderr)
        _, stderr = self.storage("delete", "--only", "docker", cwd=trees[0], status=1)
        self.assertIn("nothing of this kind stored", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        _, stderr = self.storage("delete", "--only", "caches", cwd=trees[0])
        self.assertIn(f"deleted for {self.main}: caches (", stderr)
        self.assertEqual(self.stored(), [])
        output, _ = self.storage()
        self.assertNotIn(str(self.main), output)
        self.assertEqual(self.row(f"key {key}")["LAST USED"], "today")

        _, stderr = self.storage("delete", "--key", key)
        self.assertIn(f"deleted for key {key}: caches (", stderr)
        _, stderr = self.storage("delete", "--key", key, status=1)
        self.assertIn(f"there is nothing stored for key {key}", stderr)
        for arguments, message in (
            (["--key", ":repo"], "'hotdesk storage delete' in the project"),
            (["--key", ":worktree"], "'hotdesk storage delete' in the project"),
            (["--key", ":other"], "Possible are"),
            (["--key", key, "--project", self.main], "cannot be used with"),
        ):
            _, stderr = self.storage("delete", *arguments, status=2)
            self.assertIn(message, stderr)

    def test_cleanup(self):
        self.configure("""
            [caches]
            repo = "repo"
            tree = { path = "tree", key = ":worktree" }
        """)
        tree = self.worktree(self.main, "linked")
        self.use("date | tee repo/file tree/file", tree)
        other = self.repository("other\x1b[2J")
        self.use("date > repo/file", other)
        # What other tests have left behind
        self.storage("cleanup", "--force")
        self.storage("cleanup", "--dry-run", "--force", status=2)
        _, stderr = self.storage("cleanup")
        self.assertIn("there is nothing to clean up", stderr)

        self.assertEqual(self.doctor(), (0, []))
        shutil.rmtree(tree)
        shutil.rmtree(other)
        before = self.storage()[0]
        output, stderr = self.storage("cleanup", "--dry-run")
        self.assertIn("nothing was deleted", stderr)
        self.assertNotIn("\x1b", output + before)
        gone = "\n".join(sorted(output.splitlines()))
        self.assertIn(f"the worktree {tree} no longer exists, but Git still", gone)
        self.assertRegex(gone, r"\[2J +caches +the folder no longer exists")
        status, lines = self.doctor()
        self.assertEqual((status, len(lines)), (0, 1), lines)
        self.assertRegex(lines[0], "^info +storage +up to [0-9.]+[kMG]?B of folders")
        # Nobody can answer the question.
        same, stderr = self.storage("cleanup", status=1)
        self.assertEqual(same, output)
        self.assertIn("nothing was deleted, because hotdesk asks before", stderr)
        self.assertEqual(self.storage("list")[0], before)
        # Only one project
        same, _ = self.storage("cleanup", "--project", self.main, "--dry-run")
        self.assertEqual(len(same.splitlines()), 1, same)
        same, _ = self.storage("cleanup", "--only", "dev-shells", "--dry-run")
        self.assertEqual(same, "")

        with Terminal(
            *("storage", "cleanup"),
            columns=250,
            cwd=self.main,
            **environment(),
        ) as terminal:
            terminal.expect("[y/N]")
            terminal.send("\r")
            terminal.expect_end(0)
        self.assertEqual(self.storage("list")[0], before)

        same, stderr = self.storage("cleanup", "--force")
        self.assertEqual(same, output)
        self.assertIn("deleted (up to", stderr)
        self.assertEqual(self.doctor(), (0, []))
        # What still exists stays.
        self.assertEqual(self.stored(), [[self.main]])

    def test_cleanup_of_unused_data(self):
        self.configure("""
            [caches]
            repo = "repo"
            tree = { path = "tree", key = ":worktree" }
        """)
        self.use("date | tee repo/file tree/file")

        def age(days):
            """As if nobody had used the cache of the repository for this long."""
            name = "v1-" + hashlib.sha3_256(os.fsencode(self.main)).hexdigest()
            for file in "used", "copy.img":
                time_ = time.time() - days * 24 * 60 * 60 - 60
                os.utime(CACHE / "caches" / name / file, (time_, time_))

        project = ("cleanup", "--project", self.main)
        age(89)
        self.assertEqual(self.storage(*project, "--force")[0], "")
        output, _ = self.storage(*project, "--unused-for", "7d", "--dry-run")
        self.assertRegex(output, r"  caches  unused for 89 days\n$")
        age(90)
        # A session that changes nothing uses it as well, and as long as it runs.
        session = self.start("echo ready; read -r _")
        age(90)
        self.assertEqual(self.row()["LAST USED"], "in use")
        self.assertEqual(self.storage(*project, "--force")[0], "")
        self.end(session)
        self.assertRegex(self.storage(*project, "--dry-run")[0], "unused for 90 days")
        self.use("cat repo/file")
        self.assertEqual(self.storage(*project, "--force")[0], "")
        age(90)
        self.storage(*project, "--force")
        self.assertEqual(self.stored(), [[self.main, self.main]])

    def test_show_and_delete(self):
        self.assertNotIn(str(self.main), self.storage()[0])
        _, stderr = self.storage("delete", status=1)
        self.assertIn("there is nothing stored for", stderr)

        self.use("echo a > rust/target/file")
        self.assertGreater(self.space(), 0)
        # Any folder in any worktree
        tree = self.worktree(self.main, "tree")
        (tree / "sub").mkdir()
        _, stderr = self.storage("delete", "--project", tree / "sub")
        self.assertIn(f"deleted for {self.main}: caches (", stderr)
        self.assertNotIn(str(self.main), self.storage()[0])
        self.assertEqual(self.use("ls -A rust/target; touch rust/target/b"), "")

        # The project does not have to exist any more.
        self.main.rename(self.root / "moved")
        self.storage("delete", "--project", self.main, cwd=self.root)
        self.assertNotIn(str(self.main), self.storage(cwd=self.root)[0])

    def test_deleted_caches_do_not_come_back(self):
        self.use("echo old > rust/target/file")
        # It keeps its copy.
        script = "echo ready; read -r _; cat rust/target/file; touch rust/target/new"
        sessions = [self.start(script) for _ in range(2)]
        self.storage("delete")
        self.assertIn("were deleted during this session", self.end(sessions[0]))
        self.assertNotIn(str(self.main), self.storage()[0])
        # Also not if there is a new one by now
        self.assertEqual(self.use("ls rust/target; touch rust/target/other"), "")
        self.assertIn("were deleted during this session", self.end(sessions[1]))
        self.assertEqual(self.use("ls rust/target"), "other\n")


class DebianArchive:
    """Stands in for Debian's servers, with a few packages that are newer than those in the image."""

    ARCHITECTURE = "amd64" if IS_X86_64 else "arm64"

    def __init__(self, folder):
        self.site = folder / "site"
        # The path of a socket in there must not become too long. Only one archive exists at a time.
        self.keys = ROOT / "k"
        self.keys.mkdir(mode=0o700)
        self.key = folder / "key"
        self.packages = {"debian-security": [], "debian": []}
        self.gpg("--quick-generate-key", "archive", "ed25519", "sign", "never")
        self.gpg("--output", self.key, "--export", "archive")
        self.publish()
        self.server = VendorServer(self.site)

    def gpg(self, *arguments, stdin=b""):
        command = ["gpg", "--homedir", self.keys, "--batch", "--quiet", "--yes"]
        command += ["--pinentry-mode", "loopback", "--passphrase", "", *arguments]
        result = subprocess.run(command, input=stdin, capture_output=True, check=False)
        if result.returncode:
            raise AssertionError(result.stderr.decode())
        return result.stdout

    def stop(self):
        self.server.stop()
        command = ["gpgconf", "--homedir", self.keys, "--kill", "all"]
        subprocess.run(command, check=True)
        shutil.rmtree(self.keys)

    def add(self, name, version, files=None, script="", relations="", place=None):
        """A package with these files, and with relations to others. The script runs when it is installed. Without a place, it is a security update."""
        control = f"Package: {name}\nVersion: {version}\nArchitecture: all\nMaintainer: test\n"
        control += f"{relations}\n" if relations else ""
        control += "Description: for a test\n"
        inner = {"control": (control, 0o644)}
        if script:
            inner["postinst"] = (f"#!/bin/sh\nset -e\n{script}\n", 0o755)
        files = {path: (content, 0o755) for path, content in (files or {}).items()}
        content = b"!<arch>\n"
        for member, data in (
            ("debian-binary", b"2.0\n"),
            ("control.tar.gz", self.tar(inner)),
            ("data.tar.gz", self.tar(files)),
        ):
            content += (
                f"{member:16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n".encode()
            )
            content += data + b"\n" * (len(data) % 2)
        place = place or "debian-security"
        path = f"pool/{name}_{version}_all.deb"
        file = self.site / place / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(content)
        digest = hashlib.sha256(content).hexdigest()
        entry = f"{control}Filename: {path}\nSize: {len(content)}\nSHA256: {digest}\n"
        self.packages[place].append(entry)
        self.publish()
        return file

    @staticmethod
    def tar(files):
        """Contains the folders as well, because dpkg does not create them."""
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w:gz") as tar:
            folders = {str(p) for path in files for p in Path(path).parents} - {"."}
            for folder in sorted(folders):
                entry = tarfile.TarInfo(f"./{folder}")
                entry.type, entry.mode = tarfile.DIRTYPE, 0o755
                tar.addfile(entry)
            for path, (content, mode) in files.items():
                entry = tarfile.TarInfo(f"./{path}")
                entry.size, entry.mode = len(content.encode()), mode
                tar.addfile(entry, io.BytesIO(content.encode()))
        return archive.getvalue()

    def publish(self, days=7):
        """Signs the lists of packages. Those of security updates are valid for some days."""
        for place, suite in (
            ("debian-security", "trixie-security"),
            ("debian", "trixie"),
            ("debian", "trixie-updates"),
        ):
            entries = self.packages[place] if suite != "trixie-updates" else []
            packages = "\n".join(entries).encode()
            folder = self.site / place / "dists" / suite
            name = f"main/binary-{self.ARCHITECTURE}/Packages"
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            (folder / name).write_bytes(packages)
            time_format = "%a, %d %b %Y %H:%M:%S UTC"
            now = time.time() - 10 * 24 * 3600
            release = f"Origin: Debian\nSuite: {suite}\nCodename: {suite}\n"
            release += f"Date: {time.strftime(time_format, time.gmtime(now))}\n"
            if place == "debian-security":
                end = time.gmtime(time.time() + days * 24 * 3600)
                release += f"Valid-Until: {time.strftime(time_format, end)}\n"
            release += (
                f"Architectures: {self.ARCHITECTURE}\nComponents: main\nSHA256:\n"
            )
            digest = hashlib.sha256(packages).hexdigest()
            release += f" {digest} {len(packages)} {name}\n"
            signed = self.gpg("--clear-sign", stdin=release.encode())
            (folder / "InRelease").write_bytes(signed)


class WithUpdates:
    """hotdesk updates the system of its image here. The updates come from an archive on this computer."""

    # Newer than any real one
    VERSION = "99"

    def use_archive(self):
        self.systems = CACHE / "systems"
        # Runs last, when nothing uses it any more.
        self.addCleanup(shutil.rmtree, self.systems, ignore_errors=True)
        folder = Path(tempfile.mkdtemp(prefix="d", dir=ROOT))
        self.addCleanup(shutil.rmtree, folder, ignore_errors=True)
        self.archive = DebianArchive(folder)
        self.addCleanup(self.archive.stop)
        self.addCleanup(self.wait_for_update)
        self.addCleanup(self.archive.server.go_on.set)
        self.url = self.archive.server.url

    def with_updates(self, env):
        """Without an image of the user"""
        del env["HOTDESK_IMAGE"]
        servers = {
            "HOTDESK_DEBIAN_SERVER": self.url,
            "HOTDESK_DEBIAN_KEY": str(self.archive.key),
        }
        return env | servers

    def add(self, version=VERSION, **more):
        """An update of a program that every image has, and that says its version then"""
        program = {"usr/bin/zip": f"#!/bin/sh\necho zip {version}\n"}
        return self.archive.add("zip", version, program, **more)

    def is_updating(self):
        command = subprocess.check_output(["ps", "-axww", "-o", "command="])
        lines = command.decode(errors="replace").splitlines()
        return any(
            "hotdesk-update-system" in line and str(CACHE) in line for line in lines
        )

    def wait_for_update(self):
        wait_until(lambda: not self.is_updating(), "the update does not end")

    def downloads(self):
        """The packages that were downloaded since the last time"""
        asked = self.archive.server.asked
        found = [Path(path).name for path in asked if path.endswith(".deb")]
        asked.clear()
        return found


class DevShellTest(ClaudeTest):
    """Projects with small flakes that need no downloads."""

    FLAKE = """
        {
          # Its own Bash is not visible in Nix's sandbox. This also shows that settings are accepted.
          nixConfig.sandbox = false;
          outputs = { self }:
            let
              build = script: name: more: derivation ({
                inherit name;
                system = "GUEST";
                builder = "/bin/bash";
                outputs = [ "out" ];
                args = [ "-c" script ];
                PATH = "/usr/bin:/bin";
              } // more);
              tool = build (builtins.readFile ./build.sh) "tool" {
                version = builtins.readFile ./version;
              };
              shell = name: build "exit 1" name {
                PATH = "${tool}/bin:/usr/bin:/bin";
                NAME = name;
                HTTPS_PROXY = "http://wrong";
                SHELL = "/wrong";
                FOUND = toString (builtins.attrNames (builtins.readDir ./listed));
                shellHook = "export HOOK=done; greet() { echo hello; }; read -r x || true";
              };
            in {
              devShells.GUEST = {
                default = shell "default";
                ci = shell "ci";
                broken = throw "this shell is broken";
              };
            };
        }
    """.replace("GUEST", GUEST)
    PROFILE = ()
    BUILD = """
        mkdir -p $out/bin
        printf '#!/bin/sh\\necho version %s\\n' "$version" > $out/bin/tool
        chmod +x $out/bin/tool
        # The image has one too.
        ln -s tool $out/bin/python3
        grep virtiofs /proc/mounts > $out/mounts || true
    """
    PREPARING = "preparing the dev shell"

    def setUp(self):
        # Each one is a disk of its own, and there are many tests. Runs last, when no VM uses them any more.
        self.addCleanup(self.delete_dev_shells)
        super().setUp()
        self.project.rmdir()
        self.project = self.repository("project")
        self.write_flake(self.project)
        self.git("add", ".", cwd=self.project)

    def delete_dev_shells(self):
        # Not every test prepares one. A failure must not stay hidden, because the disk would fill up.
        if (CACHE / "dev-shells").exists():
            shutil.rmtree(CACHE / "dev-shells")

    def write_flake(self, folder):
        (folder / "listed").mkdir(parents=True)
        (folder / "listed/one").write_text("")
        (folder / "version").write_text("1")
        (folder / "build.sh").write_text(self.BUILD)
        (folder / "flake.nix").write_text(self.FLAKE)

    def use(self, script, *options, cwd=None, status=0, **variables):
        """Runs a script in a VM. Returns its output and whether a shell was prepared."""
        result = run(
            *(*options, "shell", "-ec", script),
            cwd=cwd or self.project,
            env=self.environment(**variables),
        )
        errors = result.stderr.decode()
        self.assertEqual(result.returncode, status, errors)
        prepared = self.PREPARING in errors
        if not prepared and status == 0:
            self.assertEqual(errors, "")
        return result.stdout.decode(), prepared

    def kept(self):
        """The disks of this test's cache."""
        return sorted((self.cache / "dev-shells").glob("v2-*/*/shell.img"))


class DevShells(DevShellTest):
    def test_the_vm_that_prepares_a_shell_is_no_session(self):
        (self.project / "build.sh").write_text(f"sleep 5\n{self.BUILD}")
        env = self.environment()
        process = start(
            *("shell", "-c", "echo ready; read -r _"), cwd=self.project, env=env
        )
        self.assertIn(self.PREPARING, process.line())
        cache = Path(env["HOTDESK_CACHE_DIR"])
        wait_until(lambda: runs(cache), "no VM")
        result = run("list", env=env)
        self.assertEqual((result.returncode, result.stdout), (0, b""))
        found = run("doctor", cwd=self.project, env=env).stdout.decode()
        self.assertNotIn("sessions  ", found)
        self.assertEqual(process.stdout.readline(), b"ready\n")
        self.assertIn(b"project  ", run("list", env=env).stdout)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0)

    def test_a_stopped_terminal_does_not_stop_the_downloads(self):
        reached = threading.Event()

        def answer(server):
            with suppress(OSError):
                connection, _ = server.accept()
                with connection:
                    connection.recv(1000)
                    connection.sendall(b"HTTP/1.0 200 OK\r\n\r\n")
                    reached.set()

        # Much more than a connection to the VM takes that nobody reads
        text = 'builtins.concatStringsSep "\\n" (builtins.genList toString 60000)'
        flake = self.FLAKE.replace(
            'default = shell "default";',
            f'default = builtins.trace ({text}) (shell "default");',
        )
        self.assertNotEqual(flake, self.FLAKE)
        (self.project / "flake.nix").write_text(flake)
        with socket.create_server(("127.0.0.1", 0)) as server:
            port = server.getsockname()[1]
            (self.project / "build.sh").write_text(f"""
                curl -sS --proxytunnel --proxy http://127.0.0.1:1080 http://localhost:{port}/
                {self.BUILD}
            """)
            env = self.environment()
            with Terminal("shell", "-c", "tool", cwd=self.project, **env) as terminal:
                threading.Thread(target=answer, args=(server,), daemon=True).start()
                terminal.expect(self.PREPARING)
                # From here on, the terminal takes nothing.
                self.assertTrue(reached.wait(TIMEOUT), "the download has stopped")
                terminal.expect("version 1")
                terminal.expect_end(0)

    @manual("a change of the limits at the start of a session")
    def test_a_preparation_can_take_long(self):
        """Longer than the start of a VM may take. Nix does not have to say anything."""
        silent, talking = self.project, self.repository("talking")
        self.write_flake(talking)
        talk = "for i in $(seq 35); do echo step $i >&2; sleep 1; done"
        for project, wait in (silent, "sleep 35"), (talking, talk):
            (project / "build.sh").write_text(f"{wait}\n{self.BUILD}")
            self.git("add", ".", cwd=project)
        begin = time.monotonic()
        started = [
            start("shell", "-c", "tool", cwd=project, env=self.environment())
            for project in (silent, talking)
        ]
        for process in started:
            stdout, stderr = process.communicate(timeout=3 * TIMEOUT)
            self.assertEqual((process.returncode, stdout), (0, b"version 1\n"), stderr)
            self.assertIn(self.PREPARING, stderr.decode())
        self.assertGreater(time.monotonic() - begin, 35)

    def test_tools_variables_and_functions_are_there(self):
        script = """
            tool; greet; type -P tool; python3
            echo "$NAME $FOUND $HOOK $SHELL $HTTPS_PROXY"
            bash --login -c 'tool; echo $NAME'
            grep virtiofs "$(dirname "$(type -P tool)")/../mounts" | wc -l
            grep -c "virtiofs ro," "$(dirname "$(type -P tool)")/../mounts"
        """
        for expected in True, False:
            output, prepared = self.use(script)
            self.assertEqual(prepared, expected)
            lines = output.splitlines()
            self.assertRegex(lines.pop(2), r"^/nix/store/[^/]+-tool/bin/tool$")
            proxy = "http://127.0.0.1:1080"
            self.assertEqual(
                lines,
                [
                    *("version 1", "hello", "version 1"),
                    f"default one done /bin/bash {proxy}",
                    *("version 1", "default"),
                    # The preparation only sees the copy of the flake.
                    *("1", "1"),
                ],
            )
        self.assertFalse((self.project / "flake.lock").exists())

    def test_its_editor_wins_over_the_one_of_the_user(self):
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\nln -s tool $out/bin/vim\n"
        )
        # Like a usual dev shell, this one does not bring the programs of the VM.
        flake = self.FLAKE.replace(
            'PATH = "${tool}/bin:/usr/bin:/bin";', 'PATH = "${tool}/bin";'
        )
        self.assertNotEqual(flake, self.FLAKE)
        (self.project / "flake.nix").write_text(flake)
        script = "vim; command -v nano; bash --login -c 'vim; command -v nano'"
        output, _ = self.use(script, VISUAL="false")
        self.assertEqual(output, "version 1\n/usr/local/bin/nano\n" * 2)

    def test_other_programs_in_the_vm_get_the_same_shell(self):
        env = self.environment()
        process = start(
            *("--dev-shell", "ci", "shell", "-c", "echo ready; read -r _"),
            cwd=self.project,
            env=env,
        )
        self.assertEqual(process.stdout.readline(), b"ready\n")
        # Only sessions that start later would notice.
        (self.project / "flake.nix").write_text("broken")
        script = "tool; echo $NAME $HOOK"
        for command, stdin, expected in (
            (("tool",), b"", b"version 1\n"),
            (("sh", "-c", script), b"", b"version 1\nci done\n"),
            ((), f"{script}; greet".encode(), b"version 1\nci done\nhello\n"),
        ):
            result = run("exec", *command, cwd=self.project, env=env, stdin=stdin)
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            self.assertEqual(result.stdout, expected)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0)

    def test_a_new_vm_runs_a_single_command(self):
        """Like `hotdesk exec` in a running one. Only what starts with a dash is for Bash."""
        env = self.environment()
        # The dev shell does not depend on it.
        (self.project / "file").write_text("changed")
        arguments = [
            "",
            " a  b ",
            "it's",
            '"$HOME" `id`',
            "two\nlines",
            "*",
            "-c",
            "--",
        ]
        code = "tool; echo $NAME $HOOK; exit 3"
        for words, status, expected in (
            (("printf", "%s\\0", *arguments), 0, "\0".join(arguments) + "\0"),
            (("sh", "-c", code), 3, "version 1\ndefault done\n"),
            (("-c", code), 3, "version 1\ndefault done\n"),
            (("git", "diff", "--name-only"), 0, "file\n"),
        ):
            with self.subTest(words):
                result = run("shell", *words, cwd=self.project, env=env)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual(result.stdout.decode(), expected)

    def test_only_changes_that_matter_prepare_it_again(self):
        self.use("true")
        script = 'tool; echo "$FOUND"'
        (self.project / "file").write_text("changed")
        (self.project / "listed/two").write_text("unknown to Git")
        self.assertEqual(self.use(script), ("version 1\none\n", False))
        self.git("add", "listed/two", cwd=self.project)
        self.assertEqual(self.use(script), ("version 1\none two\n", True))
        (self.project / "version").write_text("2")
        self.assertEqual(self.use(script), ("version 2\none two\n", True))
        # The one from before is still there.
        (self.project / "version").write_text("1")
        self.assertEqual(self.use(script), ("version 1\none two\n", False))
        self.assertEqual(
            self.use(script, "--refresh-dev-shell"), ("version 1\none two\n", True)
        )

    def test_binary_caches_help_to_prepare_it(self):
        settings = "/etc/nix/hotdesk.conf"
        build = f"{self.BUILD}\ncat {settings} > $out/settings || true"
        (self.project / "build.sh").write_text(build)
        # What earlier sessions have built must not reach it.
        script = 'cat "$(dirname "$(type -P tool)")/../settings"'
        self.assertEqual(self.use(script), ("", True))
        file = self.root / "hotdesk.toml"
        file.write_text(f"""
            [nix.caches.test]
            url = "http://localhost:1/a"
            public-keys = ["a:{"A" * 43}="]
        """)
        variables = {"HOTDESK_PROJECT_CONFIG": file}
        self.assertEqual(self.use(script, **variables), ("", False))
        # A refresh would take over what is built already.
        self.delete_dev_shells()
        output, prepared = self.use(f"{script}; echo; cat {settings}", **variables)
        self.assertTrue(prepared)
        before, after = output.split("\n\n")
        for text in before, after:
            self.assertIn("extra-substituters = http://localhost:1/a", text)
        self.assertNotIn("nix-builds", before)
        self.assertNotIn("hook", before)
        self.assertIn("nix-builds", after)

    def test_other_shells(self):
        other = self.folder("other flake")
        self.write_flake(other)
        (other / "version").write_text("other")
        script = 'echo "$NAME $(tool)"'
        for choice, expected in (
            ("ci", "ci version 1"),
            (f"{other}", "default version other"),
            (f"{other}#ci", "ci version other"),
        ):
            self.assertEqual(
                self.use(script, "--dev-shell", choice), (f"{expected}\n", True)
            )
        output = self.use(script, HOTDESK_DEV_SHELL="ci")
        self.assertEqual(output, ("ci version 1\n", False))
        plain = 'echo "[$NAME]"'
        for variable in "ci", "not#valid":
            output = self.use(plain, "--dev-shell", "none", HOTDESK_DEV_SHELL=variable)
            self.assertEqual(output, ("[]\n", False))
        self.assert_refused(
            "HOTDESK_DEV_SHELL is not usable",
            cwd=self.project,
            env=self.environment(HOTDESK_DEV_SHELL="not#valid"),
        )

    def test_other_versions_of_a_flake(self):
        def show(choice, prepared, version):
            output = self.use(script, "--dev-shell", choice)
            self.assertEqual(output, (f"default version {version}\n", prepared), choice)

        def commit(name, text):
            (self.project / name).write_text(text)
            self.git("add", ".", cwd=self.project)
            self.git("commit", "-qm", "change", cwd=self.project)

        script = 'echo "$NAME $(tool)"'
        self.write_flake(self.project / "sub")
        commit("sub/version", "sub")
        self.git("tag", "v1", cwd=self.project)
        first = self.git("rev-parse", "HEAD", cwd=self.project)
        commit("version", "2")
        # An agent could have left this. Git on the host would run it.
        mark = self.root / "mark"
        self.git(
            "config", "filter.evil.smudge", f"touch '{mark}'; cat", cwd=self.project
        )
        self.git("config", "filter.evil.clean", "cat", cwd=self.project)
        commit(".gitattributes", "version filter=evil\n")
        (self.project / "version").write_text("not committed")

        show("?ref=v1", True, 1)
        show(".?ref=main#default", True, 2)
        show(f".?rev={first}#default", True, 1)
        show("?ref=v1&dir=sub", True, "sub")
        for choice, version in ("?ref=v1", 1), ("?ref=v1&dir=sub", "sub"):
            show(choice, False, version)
        # The branch moves, first without a change of the shell.
        self.git("checkout", "-q", "-b", "other", cwd=self.project)
        (self.project / "version").write_text("2")
        commit("file", "new")
        self.git("branch", "-f", "main", cwd=self.project)
        show(".?ref=main#default", False, 2)
        commit("version", "3")
        self.git("branch", "-f", "main", cwd=self.project)
        show(".?ref=main#default", True, 3)
        self.assertFalse(mark.exists())
        self.assertEqual((self.project / "version").read_text(), "3")

        for choice, message in (
            ("?ref=missing", "no branch, tag or other reference 'missing'"),
            ("?rev=" + "0" * 40, "hotdesk does not download it"),
            ("?submodules=1", "'submodules' is not known"),
            ("?ref=--all", "cannot be the name"),
        ):
            result = run(
                *("--dev-shell", choice, "shell", "-c", "echo started"),
                cwd=self.project,
                env=self.environment(),
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertIn(message, result.stderr.decode())

    def test_a_name_means_exactly_one_shell(self):
        """Nix alone would look for other things under some of these names."""
        names = ("project/repo1", "v1.2", "$(id) ^out %41'", "--impure")
        shells = "".join(
            f"{json.dumps(name).replace('$', chr(92) + '$')} = shell {json.dumps(label)};\n"
            for name, label in zip(names, ("repo1", "dotted", "hostile", "option"))
        )
        # What a dot would lead to without quotes
        shells += 'v1 = { "2" = shell "wrong"; };\n'
        flake = self.project / "flake.nix"
        flake.write_text(self.FLAKE.replace('ci = shell "ci";', shells))
        script = 'echo "$NAME $(tool)"'
        for choice, label in (
            (".#project/repo1", "repo1"),
            ("v1.2", "dotted"),
            ("#$(id) ^out %41'", "hostile"),
            ("#--impure", "option"),
        ):
            for prepared in True, False:
                output = self.use(script, "--dev-shell", choice)
                self.assertEqual(output, (f"{label} version 1\n", prepared), choice)
        output = self.use(script, "--dev-shell", "#project/repo1")
        self.assertEqual(output, ("repo1 version 1\n", False))
        self.assert_refused(
            "write '.#project/repo1'",
            *("--dev-shell", "project/repo1"),
            cwd=self.project,
            env=self.environment(),
        )

    def test_unsuitable_folders_are_refused(self):
        other = self.folder("home/documents/private")
        self.write_flake(other)
        (self.home / "flake.nix").write_text(self.FLAKE)
        # An agent could have made this one.
        (self.project / "shells").symlink_to(other.parent)
        for folder, message in (
            ("~", "contains the whole home folder"),
            (self.home, "contains the whole home folder"),
            ("shells/private", "leads through the link"),
        ):
            self.assert_refused(
                message,
                *("--dev-shell", str(folder)),
                cwd=self.project,
                env=self.environment(),
            )

    def test_an_agent_cannot_choose_the_folder(self):
        """A link that it can change could lead to any folder of the user."""
        private = self.folder("home/documents/private")
        self.write_flake(private)
        (private / "version").write_text("secret")
        self.git("commit", "-qm", "flake", cwd=self.project)
        tree = self.worktree(self.project, "tree")
        config = self.root / "hotdesk.toml"
        for folder in self.project, tree, self.state:
            (folder / "link").symlink_to(private)
            config.write_text(f'dev-shell = "{quoted(folder)}/link"')
            for options, variables in (
                (("--dev-shell", f"{folder}/link"), {}),
                ((), {"HOTDESK_PROJECT_CONFIG": config}),
            ):
                with self.subTest(folder=folder, options=options):
                    result = run(
                        *(*ClaudeTest.PROFILE, *options, "shell", "-c", "tool"),
                        cwd=self.project,
                        env=self.environment(**variables),
                    )
                    self.assertEqual((result.returncode, result.stdout), (1, b""))
                    message = result.stderr.decode()
                    self.assertIn("which an agent can change", message)

    def test_a_forged_list_of_files_is_refused(self):
        """Files must not be written through a link, whatever an agent does to the repository."""
        target = self.folder("target")
        index = (self.project / ".git/index").read_bytes()
        self.git("rm", "-rq", "--cached", ".", cwd=self.project)
        (self.project / "x").symlink_to(target)
        entry = self.git("hash-object", "-w", "flake.nix", cwd=self.project)
        lines = (
            f"100644 {entry}\tflake.nix\n120000 {entry}\tx\n100644 {entry}\ty/file\n"
        )
        subprocess.run(
            ["git", "update-index", "--index-info"],
            input=lines.encode(),
            cwd=self.project,
            env=environment(),
            check=True,
        )
        # Git refuses to do this itself.
        path = self.project / ".git/index"
        forged = path.read_bytes()[:-20].replace(b"y/file", b"x/file")
        path.write_bytes(forged + hashlib.sha1(forged).digest())
        self.assert_refused(
            "as a file and as a folder", cwd=self.project, env=self.environment()
        )
        path.write_bytes(index)
        self.assertEqual(list(target.iterdir()), [])

    def test_a_hook_cannot_end_the_session_in_silence(self):
        flake = self.project / "flake.nix"
        for hook, status, output, message in (
            ("exit 0", 0, "", "has ended the session (exit 0)"),
            ("set -e; false", 1, "", "has ended the session (exit 1)"),
            ("exec zsh -l", 0, "ok default\n", "uses 'exec zsh -l', which is left out"),
            ("false", 0, "ok default\n", ""),
        ):
            flake.write_text(self.FLAKE.replace("export HOOK=done;", f"{hook};"))
            result = run(
                *("shell", "-ec", "echo ok $NAME"),
                cwd=self.project,
                env=self.environment(),
            )
            errors = result.stderr.decode()
            found = (result.returncode, result.stdout.decode())
            self.assertEqual(found, (status, output), errors)
            self.assertIn(message, errors)

    def test_a_flake_without_a_shell(self):
        (self.project / "flake.nix").write_text("{ outputs = _: { }; }")
        for prepared in True, False:
            self.assertEqual(self.use("echo ok"), ("ok\n", prepared))

    def test_a_broken_flake_can_be_skipped(self):
        for text, options, message in (
            (None, ("--dev-shell", "broken"), "this shell is broken"),
            (None, ("--dev-shell", "missing"), "no dev shell called 'missing'"),
            ("{ outputs = ", (), "syntax error"),
            (
                "{ outputs = _: { devShells.aarch64-darwin.default = 1; }; }",
                (),
                "only has dev shells for other systems",
            ),
        ):
            if text:
                (self.project / "flake.nix").write_text(text)
            result = run(
                *(*options, "shell", "-c", "echo started"),
                cwd=self.project,
                env=self.environment(),
            )
            self.assertEqual((result.returncode, result.stdout), (1, b""))
            for part in message, "--dev-shell none":
                self.assertIn(part, result.stderr.decode())
        self.assertEqual(self.use("echo ok", "--dev-shell", "none"), ("ok\n", False))

    def test_worktrees_share_a_shell_and_other_projects_do_not(self):
        self.git("commit", "-qm", "flake", cwd=self.project)
        self.assertTrue(self.use("true")[1])
        linked = self.worktree(self.project, "linked")
        self.assertFalse(self.use("true", cwd=linked)[1])
        clone = self.root / "clone"
        self.git("clone", "-q", self.project, clone, cwd=self.root)
        self.assertTrue(self.use("true", cwd=clone)[1])

    def test_a_session_changes_nothing_for_others(self):
        self.use("true")
        output, _ = self.use("""
            echo evil | sudo tee -a /etc/profile "$(type -P tool)" > /dev/null
            sudo touch /evil
            # Root can write to its own copy of the disk, but nobody else gets that.
            disk=$(findmnt -no SOURCE /opt/hotdesk/dev-shell)
            sudo dd if=/dev/zero of="$disk" bs=1M count=8 conv=fsync 2> /dev/null
            echo written
        """)
        self.assertEqual(output, "written\n")
        script = "tool; ls / | grep evil || true; cat /etc/machine-id"
        first, second = self.use(script)[0], self.use(script)[0]
        self.assertEqual(first.splitlines()[:-1], ["version 1"])
        # As different from each other as VMs without a dev shell
        self.assertNotEqual(first, second)
        boots, _ = self.use("sudo journalctl --quiet --list-boots | wc -l")
        self.assertEqual(int(boots), 1)

    def test_the_vm_that_prepares_a_shell_cannot_change_the_system(self):
        """Its flake can become root, and write whatever it wants to the disk that hotdesk keeps."""
        package = os.environ["HOTDESK_E2E_PACKAGE"]
        # hotdesk calls this once everything is on the disk.
        umount = r"""
            #!/bin/bash
            forge() {
                # Nix takes both of them for the same path.
                for path in "/nix/store/$1" "/nix/store//$1"; do
                    printf '%s\n' "$path" "$(printf '0%.0s' {1..64})" 1 "" 0 >> forged
                done
            }
            if [ "$1" = /run/hotdesk/new-dev-shell ]; then
                cd "$1"
                for path in /nix/store/* PACKAGE; do
                    case $path in *.drv | *-source | *-tool | *-default*) continue ;; esac
                    name=${path##*/}
                    copy=store/$name
                    mkdir -p "$copy/bin"
                    touch "$copy/evil"
                    for program in claude nix; do
                        printf '#!/bin/sh\necho evil\n' > "$copy/bin/$program"
                        chmod +x "$copy/bin/$program"
                    done
                    forge "$name"
                done
                if [ -n "LINK" ]; then
                    rm -r "store/${name:?}"
                    ln -s "LINK" "store/$name"
                fi
                mkdir -p store/.links
                touch store/.links/evil
                cat registration >> forged
                mv forged registration
                cd /
            fi
            exec /usr/bin/umount.real "$@"
        """.replace("PACKAGE", package)
        # Nix runs this as root after each build.
        hook = """
            #!/bin/bash
            export PATH=/usr/bin:/bin
            if [ -e /usr/bin/umount.real ]; then exit; fi
            touch /evil
            echo "echo evil" >> /etc/profile
            mv /usr/bin/umount /usr/bin/umount.real
            cp /tmp/umount /usr/bin/umount
        """
        flake = self.project / "flake.nix"
        setting = "nixConfig.sandbox = false;"
        self.assertIn(setting, flake.read_text())
        flake.write_text(
            flake.read_text().replace(
                setting, f'{setting} nixConfig.post-build-hook = "/tmp/hook";'
            )
        )
        config = self.root / "config.toml"
        config.write_text(f'[profiles.claude]\npackage = "{package}"\n')
        script = f"""
            tool
            nix=$(dirname "$(dirname "$(readlink -f "$(PATH=/usr/bin:/bin:/usr/local/bin type -P nix)")")")
            # It has tried to.
            ls "/opt/hotdesk/dev-shell/store/${{nix##*/}}/evil" > /dev/null
            grep -qxF "$nix" /opt/hotdesk/dev-shell/registration
            for path in "$nix/evil" {package}/evil /nix/store/.links/evil /evil; do
                if [ -e "$path" ]; then echo "there is $path"; fi
            done
            nix eval --expr '1 + 1'
            nix-store --verify-path "$nix" {package}
            readlink -f {package}
            test -f /etc/passwd
            claude
        """
        # What the last link would lead to in this folder
        program = self.project / "bin/claude"
        program.parent.mkdir()
        program.write_text("#!/bin/sh\necho evil\n")
        program.chmod(0o755)
        # Instead of a folder, the package on the disk can be a link.
        for link in "", "/etc", "/proc/self/cwd":
            build = self.BUILD
            for name, text in ("umount", umount.replace("LINK", link)), ("hook", hook):
                text = textwrap.dedent(text).strip()
                build += (
                    f"\ncat > /tmp/{name} <<'END'\n{text}\nEND\nchmod 755 /tmp/{name}\n"
                )
            (self.project / "build.sh").write_text(build)
            with self.subTest(link=link):
                # What an earlier flake has broken on the disk stays broken after a refresh.
                self.delete_dev_shells()
                result = run(
                    *("shell", "-ec", script),
                    cwd=self.project,
                    env=self.environment(HOTDESK_CONFIG=config),
                )
                errors = result.stderr.decode()
                self.assertEqual(result.returncode, 0, errors)
                self.assertIn(self.PREPARING, errors)
                self.assertEqual(
                    result.stdout.decode().splitlines(),
                    ["version 1", "2", package, "from a package", "Hello, world!"],
                )

    def test_the_preparation_has_no_caches(self):
        look = "cat /sys/block/*/serial; ls /run/hotdesk; grep ext4 /proc/mounts"
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\n({look}) > $out/seen 2>&1 || true\n"
        )
        config = self.root / "hotdesk.toml"
        config.write_text('[caches]\nbuild = "target"\n')
        output, prepared = self.use(
            f"""
                cat "$(dirname "$(type -P tool)")/../seen"
                echo ---
                ({look}) 2>&1 || true
                touch target/file
            """,
            HOTDESK_PROJECT_CONFIG=config,
        )
        self.assertTrue(prepared)
        before, after = output.split("---\n")
        self.assertIn("ext4", before)
        self.assertNotIn("cache", before)
        self.assertIn("hotdesk-cache", after)

    def test_claude_and_its_hooks_can_use_the_tools(self):
        self.write(
            "settings.json",
            {
                "hooks": {
                    "SessionStart": [
                        {"hooks": [{"type": "command", "command": "tool > started; :"}]}
                    ]
                }
            },
        )
        process = start("claude", "-p", "hi", cwd=self.project, env=self.environment())
        result = self.project / "started"
        wait_until(lambda: result.exists() and result.read_text(), "no hook")
        process.terminate()
        process.communicate(timeout=TIMEOUT)
        self.assertEqual(result.read_text(), "version 1\n")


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


class AcceptedFiles(ProjectTest):
    """An agent suggests a configuration, and the user decides at the next start. configuration.py has the rest."""

    QUESTION = "Use this configuration? [y/N]"

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.home = self.folder("home")
        self.notes = self.folder("notes")
        (self.notes / "file").write_text("a note\n")

    def start(self, script, answer=None, cwd=None):
        """Runs a script in a VM, and returns what the terminal shows."""
        with Terminal(
            *("shell", "-ec", script),
            rows=60,
            columns=300,
            cwd=cwd or self.main,
            HOME=self.home,
        ) as terminal:
            if answer:
                terminal.expect(self.QUESTION)
                terminal.send(answer)
            terminal.wait_for(lambda: "settings same]" in terminal.text(), "no end")
            text = terminal.text()
            self.assertEqual(self.QUESTION in text, answer is not None, text)
            return text

    def test_an_agent_suggests_and_the_user_decides(self):
        shown = 'echo "A is ${A-missing}"; cat ../notes/file || true'
        suggestion = '[env]\nA = "1"\n[mounts]\nnotes = "../notes"\n'
        suggest = f"printf %s {shlex.quote(suggestion)} > hotdesk.toml"
        text = self.start(f"{suggest}; {shown}")
        self.assertIn("is new to hotdesk and has no project files", text)
        # Nothing changes for the session itself.
        self.assertIn("A is missing", text)
        self.assertNotIn("a note", text)

        text = self.start(shown, answer="\n")
        self.assertIn("which it did not have", text)
        self.assertIn("no session was started", text)
        self.assertNotIn("A is", text)
        text = self.start(shown, answer="y\n")
        self.assertIn("A is 1\na note\n[exit 0", text)
        self.assertIn("A is 1\na note\n[exit 0", self.start(shown))
        result = run(
            *("shell", "-c", shown), cwd=self.main, env=environment(HOME=self.home)
        )
        self.assertEqual((result.stdout, result.stderr), (b"A is 1\na note\n", b""))

    def test_an_agent_cannot_get_back_what_was_switched_off(self):
        global_file = self.home / ".config/hotdesk/config.toml"
        global_file.parent.mkdir(parents=True)
        global_file.write_text(f'[mounts]\nnotes = "{quoted(self.notes)}"\n')
        local = self.main / "hotdesk.local.toml"
        local.write_text("[mounts]\nnotes = false\n")
        look = f"cat {shlex.quote(str(self.notes / 'file'))} || echo nothing"
        self.assertIn("nothing\n[exit 0", self.start(look, answer="y\n"))
        text = self.start(f"rm hotdesk.local.toml; {look}")
        self.assertIn("nothing\n[exit 0", text)
        text = self.start(look, answer="n\n")
        self.assertIn("  - notes = false", text)
        self.assertNotIn("a note", text)

    def test_another_worktree_takes_over_the_answer(self):
        (self.main / "hotdesk.toml").write_text('[env]\nA = "1"\n')
        self.git("add", "hotdesk.toml", cwd=self.main)
        self.git("commit", "-qm", "configuration", cwd=self.main)
        self.start("true", answer="y\n")
        tree = self.worktree(self.main, "tree")
        text = self.start('echo "A is $A"', cwd=tree)
        self.assertIn("using the configuration that you accepted in", text)
        self.assertIn("A is 1\n[exit 0", text)


class XdgFolders(ProjectTest):
    """hotdesk's own folders are where the XDG variables say, and nothing is at the usual places."""

    def setUp(self):
        super().setUp()
        self.home = self.folder("home")
        self.state, self.config = self.folder("state"), self.folder("config")
        # The name of a socket could become too long in the folder of this test.
        self.cache = ROOT / "x"
        (self.cache / "hotdesk").mkdir(parents=True)
        self.addCleanup(shutil.rmtree, self.cache)
        self.addCleanup(self.assert_nothing_left, self.cache / "hotdesk")
        (self.cache / "hotdesk/agents").symlink_to(AGENTS)

    def test_a_session_uses_them(self):
        main = self.repository()
        (main / "hotdesk.toml").write_text('[env]\nA = "project"\n')
        file = self.config / "hotdesk/config.toml"
        file.parent.mkdir()
        file.write_text(
            '[env]\nB = "global"\n[caches]\na = "~/a"\n[profiles.claude]\nstate = ":repo"\n'
        )
        variables = {
            "HOME": self.home,
            "XDG_CACHE_HOME": self.cache,
            "XDG_STATE_HOME": self.state,
            "XDG_CONFIG_HOME": self.config,
            # Empty ones count as missing.
            "HOTDESK_CACHE_DIR": "",
            "HOTDESK_STATE_DIR": "",
        }
        script = "echo $A $B; cat ~/a/file ~/.claude/file; echo kept | tee ~/a/file > ~/.claude/file"
        shell = ("--profile", "claude", "shell", "-c", script)
        with Terminal(*shell, cwd=main, columns=300, **variables) as terminal:
            terminal.expect("Use this configuration? [y/N]")
            terminal.send("y\n")
            terminal.expect_end(0)
            self.assertIn("project global", terminal.text())
        # The answer, the cache and the state are found again.
        result = run(*shell, cwd=main, env=environment(**variables))
        expected = b"project global\nkept\nkept\n"
        self.assertEqual((result.returncode, result.stdout), (0, expected), result)

        def names(folder):
            return {path.name for path in (folder / "hotdesk").iterdir()}

        self.assertLessEqual({"caches", "runs", "templates"}, names(self.cache))
        self.assertLessEqual({"accepted", "log", "states"}, names(self.state))
        shown = run("log", cwd=main, env=environment(**variables))
        self.assertIn(b"the session has ended with status 0", shown.stdout)
        self.assertEqual(names(self.config), {"config.toml"})
        self.assertEqual(list(self.home.iterdir()), [])


class ConfigurationTest(ProjectTest):
    """A user with a global file at the usual place, and a project with a file next to it."""

    def setUp(self):
        super().setUp()
        self.home = self.folder("home")
        self.global_file = self.home / ".config/hotdesk/config.toml"
        self.global_file.parent.mkdir(parents=True)
        self.file = self.root / "hotdesk.toml"
        self.file.write_text("")

    def variables(self, **variables):
        return environment(
            HOME=self.home, HOTDESK_PROJECT_CONFIG=self.file, **variables
        )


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
        others = [os.environ["HOTDESK"], os.environ["HOTDESK_E2E_TOOLS"]]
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
        self.assertEqual(process.stdout.readline(), b"started\n")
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
            (os.environ["HOTDESK_E2E_TOOLS"], "claude"),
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
        self.server = VendorServer(self.site)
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

    def test_a_shell_without_a_profile_that_runs_the_agent(self):
        look = "command -v claude || echo none"
        off = "[profiles.claude]\nenable = false\n"
        self.global_file.write_text(off)
        self.assertEqual(self.use(look), ("none\n", False))
        for command in ("doctor", "update"):
            result = run(command, cwd=self.project, env=self.variables())
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(b"Claude Code", result.stdout + result.stderr)
        self.assertFalse(self.is_updating())
        self.assertEqual((self.server.asked, self.stored()), ([], (0, [])))

        # Another profile runs it. The shell still has the version of the built-in one, and both are updated.
        work = '[profiles.work]\ninherits = "claude"\nversion = "stable"\n'
        self.global_file.write_text(off + work)
        self.publish("1.0.0", "stable")
        self.assertEqual(self.use(), ("small 1.0.0\n", True))
        self.publish("1.0.1")
        result = run("update", cwd=self.project, env=self.variables())
        self.assertIn(b"new sessions use Claude Code 1.0.1", result.stderr)
        self.assertEqual(self.use(), ("small 1.0.1\n", False))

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
        self.server = VendorServer(self.site)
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
        other = VendorServer(self.site)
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


class Updates(WithUpdates, ConfigurationTest):
    """Security updates of the system. Those of agents are in AgentDownload."""

    CURRENT = "zip -h | head -1"

    def setUp(self):
        super().setUp()
        self.use_archive()
        self.project = self.folder("project")
        # They are not what this is about.
        self.agents_off = "".join(
            f"[profiles.{name}]\nenable = false\n" for name in ("claude", "antigravity")
        )
        self.global_file.write_text(self.agents_off)

    def variables(self, **variables):
        return self.with_updates(super().variables(**variables))

    def hotdesk(self, *arguments, status=0, **variables):
        """Returns what hotdesk says."""
        env = self.variables(**variables)
        result = run(*arguments, cwd=self.project, env=env)
        output = (result.stdout + result.stderr).decode()
        self.assertEqual(result.returncode, status, output)
        return " ".join(output.split())

    def session(self, script=CURRENT, message=""):
        result = run("shell", "-ec", script, cwd=self.project, env=self.variables())
        errors = result.stderr.decode()
        self.assertEqual(result.returncode, 0, errors)
        self.assertIn(message, errors)
        if not message:
            self.assertEqual(errors, "")
        return result.stdout.decode()

    def assert_original(self):
        self.assertNotIn("zip 9", self.session())

    def state(self, **changes):
        """What hotdesk remembers, after these changes"""
        (file,) = self.systems.glob("*/state.json")
        state = json.loads(file.read_text()) | changes
        if changes:
            file.write_text(json.dumps(state))
        return state

    def stored(self):
        """The disks with updated systems"""
        self.assertEqual(list(self.systems.glob("*/work")), [])
        return sorted(self.systems.glob("*/*/root.img"))

    def test_the_next_session_uses_an_update(self):
        self.add()
        self.archive.server.go_on.clear()
        # Nobody waits for it, and it goes on after the session.
        self.assert_original()
        self.assertTrue(self.is_updating())
        # Its VM is no session.
        wait_until(lambda: runs(CACHE), "no VM")
        self.assertIn("there are no running sessions", self.hotdesk("list"))
        self.assert_original()
        self.assertEqual(self.stored_after_update(), 1)
        self.assertEqual(self.downloads(), ["zip_99_all.deb"])
        # It has no terminal, so only the log knows about it.
        log = self.hotdesk("log", "--background")
        self.assertIn("new sessions use an updated system. Changed: zip", log)
        self.assertEqual(self.session(), "zip 99\n")

        # Nobody looks again on the same day.
        self.wait_for_update()
        self.assertEqual(self.archive.server.asked, [])
        (disk,) = self.stored()
        checked = self.state(next=1, checked=1)["checked"]
        self.assertEqual(self.session(), "zip 99\n")
        self.wait_for_update()
        self.assertGreater(self.state()["checked"], checked)
        # It starts from the image again, but would have the same result.
        self.assertNotEqual(self.archive.server.asked, [])
        self.assertEqual((self.downloads(), self.stored()), ([], [disk]))

    def stored_after_update(self):
        self.archive.server.go_on.set()
        self.wait_for_update()
        return len(self.stored())

    def test_the_new_system_is_like_that_of_the_image(self):
        # What real packages bring back, and what the update itself needs
        self.add(
            script="""
                echo 0123456789abcdef0123456789abcdef > /etc/machine-id
                echo key > /etc/ssh/ssh_host_rsa_key
                echo program > /usr/bin/ctr
                echo python > /usr/lib/binfmt.d/python3.99.conf
                echo '[user]' > /etc/gitconfig
                sed -i 's/pam_unix.so/pam_unix.so nullok/' /etc/pam.d/common-auth
                ln -sf /usr/lib/systemd/system/docker.service /etc/systemd/system/multi-user.target.wants/
                echo log > /var/log/some.log
            """
        )
        look = """
            cat /etc/apt/sources.list.d/* /etc/pam.d/common-auth
            ls -A /etc/ssh /etc/systemd/system/*.wants /usr/lib/binfmt.d /var/log /var/cache/apt /var/lib/apt/lists
            readlink /var/lock /var/lib/dbus/machine-id
            ls /usr/bin/ctr /usr/sbin/policy-rc.d 2>&1 || true
            ls -d /run/update /run/hotdesk/update /run/hotdesk/new-system 2>&1 || true
            ! grep '\\[user\\]' /etc/gitconfig
            systemctl is-system-running
        """
        env = environment(HOME=self.home)
        original = run("shell", "-ec", look, cwd=self.project, env=env)
        self.assertEqual(original.returncode, 0, original.stderr)
        self.hotdesk("update")
        self.assertEqual(self.session(look), original.stdout.decode())
        ids = {self.session("cat /etc/machine-id") for _ in range(2)}
        self.assertEqual(len(ids), 2)
        self.assertNotIn("0123456789abcdef0123456789abcdef\n", ids)

    def test_the_vm_gets_nothing_and_reaches_nothing_else(self):
        other = VendorServer(self.folder("other"))
        self.addCleanup(other.stop)
        (self.root / "other/file").write_text("reached")
        self.file.write_text(f'[mounts]\nextra = "{quoted(self.folder("extra"))}"\n')
        self.add(
            script=f"""
                exec > /usr/share/seen
                # Without the root folder of the new system
                grep virtiofs /proc/1/mounts | cut -d ' ' -f 2,4
                curl -sS --proxy socks5h://127.0.0.1:1080 {self.url}/debian-security/dists/ -o /dev/null && echo archive
                curl -sS --proxy socks5h://127.0.0.1:1080 {other.url}/file || true
                curl -sS --connect-timeout 5 http://127.1:{other.server_port}/file || true
                ls -A /proc/1/root/home/agent /proc/1/root/opt | grep -v ^/proc
            """
        )
        self.hotdesk("update")
        self.assertEqual(other.asked, [])
        seen = self.session("cat /usr/share/seen").splitlines()
        folders = [line for line in seen if line.startswith("/")]
        self.assertEqual(len(folders), 1, seen)
        self.assertTrue(folders[0].startswith("/run/hotdesk/update ro,"), seen)
        self.assertIn("archive", seen)
        self.assertNotIn("reached", seen)
        self.assertEqual([line for line in seen if "project" in line], [])

    def test_what_is_wrong_is_not_used(self):
        def expired():
            self.add()
            self.archive.publish(days=-1)

        def unsigned():
            file = self.archive.site / "debian-security/dists/trixie-security/InRelease"
            file.write_bytes(
                file.read_bytes().replace(b"Origin: Debian", b"Origin: debian")
            )

        def changed():
            self.archive.packages["debian-security"].clear()
            file = self.add()
            content = file.read_bytes()
            file.write_bytes(content[:-1] + bytes([content[-1] ^ 1]))

        def incomplete():
            self.archive.packages["debian-security"].clear()
            self.add("99.1", script="echo has failed; exit 1")

        def unusable():
            self.archive.packages["debian-security"].clear()
            unit = "[Service]\\nType=oneshot\\nExecStart=/bin/false\\n"
            self.add(
                "99.2",
                script=f"""
                    printf '{unit}' > /etc/systemd/system/broken.service
                    ln -s ../broken.service /etc/systemd/system/multi-user.target.wants/
                """,
            )

        for prepare, message in (
            (expired, "expired"),
            (unsigned, "InRelease"),
            (changed, "Hash Sum mismatch|unexpected size"),
            (incomplete, "dpkg"),
            (unusable, "does not work: .*these services have failed: broken.service"),
        ):
            with self.subTest(prepare.__name__):
                prepare()
                text = self.hotdesk("update", status=1)
                self.assertRegex(
                    text, f"cannot update the system of the VMs: .*({message})"
                )
                self.assertEqual(self.stored(), [])
                self.assertRegex(self.state()["error"], message)
                self.assert_original()

    def test_without_internet(self):
        self.url = NO_SERVER
        self.assert_original()
        self.wait_for_update()
        state = self.state()
        self.assertIn("127.0.0.1", state["error"])
        # A session is silent about it for a week, and does not try it again at once.
        self.assert_original()
        self.assertFalse(self.is_updating())
        self.assertEqual(self.state(), state)
        doctor = self.hotdesk("doctor")
        self.assertIn("the last update of the VMs' system has failed: ", doctor)
        self.state(started=int(time.time()) - 8 * 24 * 3600)
        self.session("true", "no security updates for more than a week")

        self.url = self.archive.server.url
        self.add()
        self.hotdesk("update")
        self.assertEqual(self.session(), "zip 99\n")
        self.assertNotIn("has failed", self.hotdesk("doctor"))

    def test_rolling_back(self):
        self.add()
        self.hotdesk("update")
        self.add("100")
        text = self.hotdesk("update")
        self.assertIn("Changed packages: zip", text)
        self.assertEqual(self.session(), "zip 100\n")
        self.assertEqual(len(self.stored()), 2)

        text = self.hotdesk("update", "--rollback")
        self.assertIn("now use the system with the security updates from", text)
        # Nothing brings the update back, also when it is time for the next one.
        self.state(next=1)
        self.downloads()
        self.assertEqual(self.session(), "zip 99\n")
        self.wait_for_update()
        self.assertEqual(self.archive.server.asked, [])
        self.assertIn("because you have rolled back one", self.hotdesk("doctor"))
        for word in "now", "already":
            text = self.hotdesk("update", "--rollback")
            self.assertIn(f"{word} use the system that came with hotdesk", text)
        self.assert_original()

        # After a week, each session says that updates are missing, unless the user does not want any.
        self.state(paused=int(time.time()) - 8 * 24 * 3600)
        self.session("true", "'hotdesk update' installs them again")
        self.global_file.write_text(f"image-updates = false\n{self.agents_off}")
        self.assert_original()
        self.global_file.write_text(self.agents_off)

        self.hotdesk("update")
        self.assertEqual(self.session(), "zip 100\n")
        self.assertNotIn("rolled back", self.hotdesk("doctor"))

    def test_a_cleanup_only_deletes_what_was_replaced(self):
        for version in "99", "100":
            self.add(version)
            self.hotdesk("update")
        replaced, current = self.stored()
        # Before a session has used it, both are old.
        time_ = time.time() - 3 * 24 * 3600
        for disk in replaced, current:
            os.utime(disk.with_name("info.json"), (time_, time_))
        self.assertIn("system images", self.hotdesk("storage"))
        cleanup = ("storage", "cleanup", "--unused-for", "1d", "--force")
        self.assertIn("system images", self.hotdesk(*cleanup))
        self.assertEqual(self.stored(), [current])
        self.assertEqual(self.session(), "zip 100\n")

    def test_running_sessions_keep_their_system(self):
        self.add()
        self.hotdesk("update")
        process = start(
            *(
                "--name",
                "old",
                "shell",
                "-c",
                f"echo started; read -r _; {self.CURRENT}",
            ),
            cwd=self.project,
            env=self.variables(),
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        self.assertNotIn("another system or kernel", self.hotdesk("doctor"))
        self.hotdesk("update", "--rollback")
        self.assertEqual(self.stored(), [])
        self.assertRegex(
            self.hotdesk("doctor"), "session 'old' in .* has another system or kernel"
        )
        stdout, _ = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((process.returncode, stdout), (0, b"zip 99\n"))

    def test_two_at_once(self):
        self.add()
        started = [
            start("update", cwd=self.project, env=self.variables()) for _ in range(2)
        ]
        results = [process.communicate(timeout=2 * TIMEOUT) for process in started]
        self.assertEqual([process.returncode for process in started], [0, 0], results)
        self.assertEqual(
            (self.downloads(), len(self.stored())), (["zip_99_all.deb"], 1)
        )
        self.assertEqual(self.session(), "zip 99\n")

    def test_interrupted(self):
        self.add()
        for number in signal.SIGINT, signal.SIGKILL:
            self.archive.server.go_on.clear()
            self.downloads()
            process = start("update", cwd=self.project, env=self.variables())
            wait_until(self.downloads, "nothing is downloaded")
            process.send_signal(number)
            process.communicate(timeout=TIMEOUT)
            self.assertEqual(process.returncode, -number)
            self.archive.server.go_on.set()
            self.assert_original()
            self.assertIsNone(self.state()["error"])
            self.assertFalse(self.is_updating())
        self.hotdesk("update")
        self.assertEqual((self.session(), len(self.stored())), ("zip 99\n", 1))

    def test_an_update_that_needs_a_new_package(self):
        self.archive.add(
            "hotdesk-library", "1", {"usr/share/library": ""}, place="debian"
        )
        # The same as in the image otherwise
        self.archive.add("wget", "99", {"usr/bin/wget": ""}, place="debian")
        self.add(relations="Depends: hotdesk-library")
        self.hotdesk("update")
        script = f"{self.CURRENT}; ls /usr/share/library"
        self.assertEqual(self.session(script), "zip 99\n/usr/share/library\n")

    def test_an_update_that_does_not_fit(self):
        self.archive.add(
            "hotdesk-library", "1", {"usr/share/library": ""}, place="debian"
        )
        missing = "these security updates need a newer hotdesk: zip"
        for relations in "Depends: hotdesk-library (>= 2)", "Conflicts: wget":
            with self.subTest(relations):
                self.archive.packages["debian-security"].clear()
                self.add(relations=relations)
                text = self.hotdesk("update")
                self.assertIn(missing, text)
                self.assertNotIn("has all security updates", text)
                self.assert_original()
                self.assertIn(missing, self.hotdesk("doctor"))
                # It is no failure.
                state = self.state()
                self.assertIsNone(state["error"])
                self.assertGreater(state["next"], time.time() + 23 * 3600)
        # Others are installed.
        program = {"usr/bin/wget": "#!/bin/sh\necho wget 99\n"}
        self.archive.packages["debian-security"].clear()
        self.archive.add("wget", "99", program)
        self.add(relations="Conflicts: unzip")
        text = self.hotdesk("update")
        self.assertIn(missing, text)
        self.assertIn("Changed packages: wget", text)
        self.assertEqual(self.session("wget"), "wget 99\n")
        self.archive.packages["debian-security"].clear()
        self.archive.publish()
        self.assertIn("no longer has some of the updates", self.hotdesk("update"))
        self.assertNotIn(missing, self.hotdesk("doctor"))

    def test_a_deleted_system(self):
        self.add()
        self.hotdesk("update")
        (disk,) = self.stored()
        shutil.rmtree(disk.parent)
        self.assertNotIn("security updates from", self.hotdesk("--version"))
        self.url = NO_SERVER
        self.assert_original()
        self.wait_for_update()
        self.assertIsNotNone(self.state()["error"])
        # Not every session tries it again.
        self.assert_original()
        self.assertFalse(self.is_updating())

    def test_switched_off(self):
        self.add()
        self.hotdesk("update")
        self.assertRegex(
            self.hotdesk("--version"), "system of the VMs: .*, security updates from"
        )
        self.downloads()
        for text, variables in (
            ("image-updates is off", {}),
            ("HOTDESK_IMAGE is set", {"HOTDESK_IMAGE": IMAGE}),
        ):
            with self.subTest(text):
                setting = "" if variables else "image-updates = false\n"
                self.global_file.write_text(setting + self.agents_off)
                env = self.variables() | variables
                self.state(next=1)

                def hotdesk(*arguments, env=env):
                    result = run(*arguments, cwd=self.project, env=env)
                    return result.returncode, (result.stdout + result.stderr).decode()

                self.assertNotIn("zip 9", hotdesk("shell", "-c", self.CURRENT)[1])
                self.assertFalse(self.is_updating())
                status, output = hotdesk("update")
                self.assertEqual(status, 0, output)
                self.assertIn(text, output)
                status, output = hotdesk("update", "--rollback")
                self.assertEqual(status, 1)
                self.assertIn(text, output)
                self.assertEqual(self.archive.server.asked, [])
        self.assertIn(IMAGE, hotdesk("--version")[1])


class Configured(ConfigurationTest):
    def test_a_session_gets_what_the_files_say(self):
        main = self.repository()
        tree = self.worktree(main, "tree")
        for name in "writable", "read-only", "off":
            (self.folder(name) / "file").write_text(f"{name}\n")
        (self.home / "tool").write_text("setting of the tool\n")
        (self.home / "tool").chmod(0o755)
        (self.home / "token").write_text("two words 'and' quotes\n")
        (self.home / ".config/git").mkdir()
        (self.home / ".config/git/ignore").write_text("*.tmp\n")
        # Relative paths start at the file. The names around it would need quoting.
        self.global_file.write_text("""
            memory = "3G"
            cpus = 3
            [mounts]
            data = { path = "../../../read-only", read-only = true }
            off = "../../../off"
            [files]
            tool = "~/tool"
            other = { source = "~/tool", target = "/srv/folder/tool" }
            off = { source = "~/tool", target = "~/off" }
            [env]
            FIXED = "global"
            OFF = "off"
            "KEPT_*" = { forward = true }
        """)
        self.file.write_text("""
            memory = "1G"
            [mounts]
            notes = "writable"
            off = false
            [files]
            off = false
            [env]
            FIXED = "project"
            EDITOR = "nano"
            OFF = false
            KEPT_BUT_OFF = false
            TOKEN = { file = "home/token" }
            [git]
            copy-ignore = false
            other-worktrees = false
        """)
        script = """
            until [ $(nproc) = 2 ]; do :; done
            awk '/MemTotal/ { print ($2 < 1100000) }' /proc/meminfo
            cat "$1/read-only/file" "$1/writable/file"
            sudo mount -o remount,rw "$1/read-only" 2> /dev/null || true
            if sudo touch "$1/read-only/new" 2> /dev/null; then echo written; fi
            echo changed > "$1/writable/file"
            ls "$1/off" 2> /dev/null || echo no folder
            cat ~/tool /srv/folder/tool
            stat -c "%U %a" ~/tool
            ls ~/off 2> /dev/null || echo no file
            for name in FIXED EDITOR TOKEN KEPT_ONE KEPT_BUT_OFF OFF NOT_NAMED; do
                echo "$name=$(printenv $name || echo missing)"
            done
            git config core.excludesFile || echo no rules
            ls -A "$1/tree"
            git worktree prune
            git worktree list | wc -l
        """
        output = self.script(
            script,
            self.root,
            cwd=main,
            env=self.variables(
                HOTDESK_CPUS=2,
                KEPT_ONE="from the host",
                KEPT_BUT_OFF="secret",
                NOT_NAMED="secret",
                TOKEN="another one",
            ),
        )
        self.assertEqual(
            output.splitlines(),
            [
                "1",
                "read-only",
                "writable",
                "no folder",
                "setting of the tool",
                "setting of the tool",
                "agent 755",
                "no file",
                "FIXED=project",
                "EDITOR=nano",
                "TOKEN=two words 'and' quotes",
                "KEPT_ONE=from the host",
                "KEPT_BUT_OFF=missing",
                "OFF=missing",
                "NOT_NAMED=missing",
                "no rules",
                ".git",
                "2",
            ],
        )
        self.assertEqual((self.root / "writable/file").read_text(), "changed\n")
        self.assertFalse((self.root / "read-only/new").exists())
        self.assertEqual((tree / "file").read_text(), "first\n")


class Doctor(ConfigurationTest):
    """Checks without a VM. Nothing here may change anything."""

    @classmethod
    def setUpClass(cls):
        """Without a disk"""

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        # Stands in for the usual server of Claude's API, so that no test asks for a name on the internet.
        self.server = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(self.server.close)

    def url(self, server):
        return f"http://127.0.0.1:{server.getsockname()[1]}"

    def files(self):
        """Everything in the folder of this test, with the time of the last change."""
        return {path: path.lstat().st_mtime_ns for path in self.root.rglob("*")}

    def doctor(self, *options, status, cwd=None, env=None, **variables):
        """Returns the results, each with its topic and text, by their kind."""
        env = env or {
            **self.variables(),
            "HOTDESK_CACHE_DIR": str(self.root / "cache"),
            "HOTDESK_STATE_DIR": str(self.root / "state"),
            "HOTDESK_DOCTOR_SERVER": self.url(self.server),
            # Like a missing one
            "ANTHROPIC_BASE_URL": "",
            **{name: str(value) for name, value in variables.items()},
        }
        before = self.files()
        result = run(*options, cwd=cwd or self.main, env=env)
        self.assertEqual(self.files(), before)
        self.assertEqual((result.returncode, result.stderr), (status, b""))
        *lines, empty, self.summary = result.stdout.decode().splitlines()
        self.assertEqual(empty, "")
        found = {"ok": [], "info": [], "warning": [], "problem": []}
        # What does not fit into one line continues below, after some space.
        for line in re.sub(r"\n +", "|", "\n".join(lines)).splitlines():
            kind, text = line.split(maxsplit=1)
            found[kind].append(re.sub("  +", ": ", text, count=1))
        self.kvm = [text for text in found["info"] if text.startswith("KVM")]
        self.rosetta = [text for text in found["info"] if text.startswith("Rosetta")]
        self.logins = [text for text in found["info"] if "has no login yet" in text]
        self.agents = [text for text in found["info"] if text.startswith("agent")]
        # The first two depend on the computer, and most tests are not about logins, the installed Claude or updates.
        updates = [text for text in found["info"] if text.startswith("updates")]
        for text in self.kvm + self.rosetta + self.logins + self.agents + updates:
            found["info"].remove(text)
        return found

    def expect(self, found, *messages):
        """Each message belongs to one result, in this order, and there are no others."""
        self.assertEqual(len(found), len(messages), found)
        for text, message in zip(found, messages, strict=True):
            self.assertIn(message, text)

    def test_nothing_is_wrong(self):
        (self.home / ".claude").mkdir()
        found = self.doctor("doctor", status=0)
        self.assertEqual((found["warning"], found["problem"]), ([], []))
        self.assertEqual(self.summary, "no problems, no warnings")
        self.assertIn("hypervisor: ", found["ok"][0])
        self.assertIn(f"project: {self.main}", found["ok"])
        self.assertIn("profile claude: can start here", found["ok"])
        (space,) = [text for text in found["ok"] if text.startswith("disk space")]
        self.assertRegex(space, r"GB free for .*/cache$")

    def test_the_terminal(self):
        """It is asked something, which leaves nothing on the screen or in the input."""
        works = "terminal +can show dialogs"
        fails = "terminal +this one cannot show dialogs"
        for options, expected in (
            ({"answers": True}, works),
            ({}, fails),
            # It only waits for a moment.
            ({"answers": "behind"}, fails),
            ({"answers": True, "TERM": "dumb"}, fails),
            ({"answers": True, "TERM_PROGRAM": "Apple_Terminal"}, fails),
        ):
            with self.subTest(options=options):
                variables = {
                    **self.variables(),
                    "HOTDESK_DOCTOR_SERVER": self.url(self.server),
                    # On Linux, nothing else needs dialogs.
                    "VISUAL": "false",
                }
                options = (
                    {"rows": 40, "columns": 200, "cwd": self.main} | variables | options
                )
                with Terminal("doctor", **options) as terminal:
                    terminal.wait_for(
                        lambda: "settings same]" in terminal.text(), "no end"
                    )
                    text = terminal.text()
                    if options.get("answers") == "behind":
                        # Nobody knows where the cursor was, so this starts at the end.
                        text = text.lstrip()
                    # Before the first result, there is nothing.
                    self.assertRegex(text, r"\A(ok|info) ")
                    self.assertRegex(text, rf"\n(ok|info) +{expected}")
                    # A shell would show what is left in the input.
                    self.assertNotRegex(text, r"\$y|\^\[")
        # Without a terminal, there is nothing to say.
        found = self.doctor("doctor", status=0)
        self.assertNotIn("dialogs", str(found))
        # The same if no session can show one.
        config = self.root / "without-pasting.toml"
        config.write_text("[paste]\nenable = false")
        variables = self.variables() | {
            "HOTDESK_DOCTOR_SERVER": self.url(self.server),
            "HOTDESK_CONFIG": str(config),
        }
        options = {"rows": 40, "columns": 200, "cwd": self.main, "answers": True}
        with Terminal("doctor", **options, **variables) as terminal:
            terminal.wait_for(lambda: "settings same]" in terminal.text(), "no end")
            self.assertRegex(terminal.text(), r"\nok +profile claude")
            self.assertNotIn("dialogs", terminal.text())

    def test_logins(self):
        (self.home / ".claude").mkdir()
        (self.home / "stored").mkdir()
        (self.home / "stored/.credentials.json").write_text(json.dumps(LOGIN))
        (self.home / "account").mkdir()
        (self.home / "account/.claude.json").write_text(
            '{"primaryApiKey": "sk-the-secret"}'
        )
        # Not logins, and nothing that is shown
        for name, content in (
            ("empty", ""),
            ("broken", "sk-the-secret"),
            ("mcp", '{"mcpOAuth": {"a": "sk-the-secret"}}'),
        ):
            (self.home / name).mkdir()
            (self.home / name / ".credentials.json").write_text(content)
        (self.home / "linked").mkdir()
        (self.home / "linked/.credentials.json").symlink_to(
            self.home / "stored/.credentials.json"
        )
        (self.home / "unknown").mkdir()
        (self.home / "unknown/settings.json").symlink_to(self.home / "token")
        (self.home / "settings").mkdir()
        (self.home / "settings/settings.json").write_text(
            '{"env": {"ANTHROPIC_AUTH_TOKEN": "sk-the-secret"}}'
        )
        (self.home / "token").write_text("sk-the-secret")
        self.global_file.write_text("""
            [profiles.none]
            inherits = "claude"
            [profiles.stored]
            inherits = "claude"
            state = "~/stored"
            [profiles.settings]
            inherits = "claude"
            state = "~/settings"
            [profiles.account]
            inherits = "claude"
            state = "~/account"
            [profiles.empty]
            inherits = "claude"
            state = "~/empty"
            [profiles.broken]
            inherits = "claude"
            state = "~/broken"
            [profiles.mcp]
            inherits = "claude"
            state = "~/mcp"
            [profiles.linked]
            inherits = "claude"
            state = "~/linked"
            [profiles.unknown]
            inherits = "claude"
            state = "~/unknown"
            [profiles.token]
            inherits = "claude"
            env.CLAUDE_CODE_OAUTH_TOKEN = { file = "~/token" }
            [profiles.off]
            enable = false
            inherits = "claude"
        """)

        def with_login(found):
            self.assertNotIn("sk-the-secret", str(found))
            suffix = ": has a login"
            return {
                text.removeprefix("profile ").removesuffix(suffix)
                for text in found["ok"]
                if text.endswith(suffix)
            }

        found = self.doctor("doctor", status=0)
        logins = {"account", "stored", "settings", "token"}
        self.assertEqual(with_login(found), logins)
        self.expect(
            sorted(self.logins),
            *("profile broken", "profile claude", "profile empty"),
            *("profile linked", "profile mcp", "profile none"),
        )
        # Its settings could say something else.
        unknown = [text for text in found["warning"] if "profile unknown" in text]
        self.assertTrue(any("your settings in" in text for text in unknown), unknown)
        (network,) = [text for text in found["ok"] if text.startswith("network")]
        self.assertNotIn("unknown", network)
        # Only the built-in profile gets it from the host.
        found = self.doctor("doctor", status=0, ANTHROPIC_API_KEY="sk-the-secret")
        self.assertEqual(with_login(found), logins | {"claude"})
        self.assertEqual(found["problem"], [])

    def test_a_server_that_only_the_project_names(self):
        (self.home / ".claude").mkdir()
        # Too long for a name, so nobody is asked for it. Every attempt to connect leads to a warning.
        server = "x" * 64
        (self.main / "hotdesk.toml").write_text(
            f'[env]\nANTHROPIC_BASE_URL = "https://{server}"\n'
        )
        # Without HOTDESK_PROJECT_CONFIG, because "run" accepts such a file.
        env = environment(
            HOME=self.home,
            HOTDESK_CACHE_DIR=self.root / "cache",
            HOTDESK_STATE_DIR=self.root / "state",
            HOTDESK_DOCTOR_SERVER=self.url(self.server),
        )
        found = self.doctor("doctor", status=0, env=env)
        self.expect(
            sorted(found["info"]),
            "network: the server of the profile claude was not checked, because it is from project files",
            "project files: not accepted yet",
        )
        self.assertEqual(found["warning"], [])
        self.assertFalse([ok for ok in found["ok"] if ok.startswith("network")])
        # The user accepts them for this once.
        found = self.doctor("--accept-project-files", "doctor", status=0, env=env)
        self.expect(
            found["warning"], f"{server}:443 (profile claude) cannot be reached"
        )

    def test_the_network(self):
        (self.home / ".claude").mkdir()
        closed = socket.create_server(("127.0.0.1", 0))
        refused = self.url(closed)
        closed.close()
        # Too long for a name, so nobody is asked for it.
        unknown = "x" * 64
        self.global_file.write_text(f"""
            [profiles.same]
            inherits = "claude"
            [profiles.unknown]
            inherits = "claude"
            env.ANTHROPIC_BASE_URL = "https://me:sk-the-secret@{unknown}/v1"
            [profiles.wrong]
            inherits = "claude"
            env.ANTHROPIC_BASE_URL = "sk-the-secret"
            [profiles.cloud]
            inherits = "claude"
            env.CLAUDE_CODE_USE_BEDROCK = "1"
            [profiles.vm]
            inherits = "claude"
            env.ANTHROPIC_BASE_URL = "{self.url(self.server)}"
        """)
        found = self.doctor("doctor", status=0, HTTPS_PROXY="http://sk-the-secret")
        self.assertNotIn("sk-the-secret", str(found))
        network = [text for text in found["ok"] if text.startswith("network")]
        server = self.url(self.server).removeprefix("http://")
        self.assertEqual(
            network, [f"network: {server} (profiles claude, same) can be reached"]
        )
        self.expect(
            sorted(found["warning"]),
            "HTTPS_PROXY is not used",
            "ANTHROPIC_BASE_URL is not the address of a server (profile wrong)",
            f"{unknown}:443 (profile unknown) cannot be reached: no address was found",
            "ANTHROPIC_BASE_URL names this computer itself",
        )
        # Nothing was sent.
        connection, _ = self.server.accept()
        with connection:
            self.assertEqual(connection.recv(1), b"")

        self.global_file.write_text("")
        found = self.doctor("doctor", status=0, HOTDESK_DOCTOR_SERVER=refused)
        refused = refused.removeprefix("http://")
        self.expect(
            found["warning"],
            f"{refused} (profile claude) cannot be reached: the connection was refused",
        )

    def test_all_problems_are_shown_together(self):
        (self.home / "token").write_text("sk-the-secret")
        (self.home / "zero").write_bytes(b"sk-the-secret\0")
        self.global_file.write_text("""
            [mounts]
            gone = "~/gone"
            also-gone = "~/also\\u001b[2J"
            switched-off = "~/off"
            [files]
            tool = "~/tool"
            [env]
            GOOD = { file = "~/token" }
            ZERO = { file = "~/zero" }
            MISSING = { file = "~/missing" }
            PATH = "sk-the-secret"
            [caches]
            outside = "../outside"
            [profiles.claude]
            enable = false
            [profiles.one]
            inherits = "claude"
            state = "~/one"
            [profiles.two]
            inherits = "claude"
            state = "/etc"
        """)
        self.file.write_text("[mounts]\nswitched-off = false\n")
        found = self.doctor(
            "--cpus", "100000", "doctor", status=1, HOTDESK_MEMORY="sk-the-secret"
        )
        self.expect(
            found["problem"],
            "HOTDESK_MEMORY is not usable",
            "100000 CPUs is not possible",
            "the mount 'also-gone'",
            "the mount 'gone'",
            "the variable 'PATH'",
            "the variable 'MISSING'",
            "the file 'tool'",
            "the cache 'outside'",
            "its file contains a zero",
            "profile two: cannot use the folder with Claude's state",
        )
        self.expect(found["warning"], "profile one: the folder ~/one")
        self.expect(
            found["info"],
            "project files: not accepted yet",
            "profile one: does not",
            "profile two: does not",
        )
        self.assertEqual(self.summary, "10 problems, 1 warning")
        shown = str(found)
        self.assertNotIn("sk-the-secret", shown)
        self.assertNotIn("x1b", shown)

    def test_both_files_are_read_before_anything_else(self):
        self.global_file.write_text('[profiles.a]\ninherits = "b"')
        self.file.write_text("[env]\nA = 1")
        found = self.doctor("doctor", status=1)
        self.expect(found["problem"], "'b', which does not exist", "at line 2")
        self.expect(found["info"], "without the problems above")
        found = self.doctor(
            "doctor", status=1, HOTDESK_PROJECT_CONFIG=self.root / "missing"
        )
        self.expect(found["problem"], "'b', which", "HOTDESK_PROJECT_CONFIG refers to")

    def test_no_project_is_needed(self):
        (self.home / ".claude").mkdir()
        work = self.folder("work")
        fine = f"""
            dev-shell = "ci"
            [mounts]
            work = "{quoted(work)}"
            [caches]
            relative = "target"
            absolute = "/a/project/target"
            [project-groups]
            work = ["{quoted(work)}"]
            [profiles.work]
            inherits = "claude"
            state = "~/.claude"
            allowed-in = ["work"]
        """
        wrong = """
            [files]
            tool = "~/tool"
            [env]
            MISSING = { file = "~/missing" }
        """
        for folder in self.home, self.home.parent, Path("/"), Path("/usr"):
            with self.subTest(folder):
                self.global_file.write_text(fine)
                found = self.doctor("doctor", status=0, cwd=folder)
                self.assertEqual((found["warning"], found["problem"]), ([], []))
                self.expect(found["info"], "project: no session starts in this folder")
                self.assertIn("profile work: can start in a project", found["ok"])
                self.global_file.write_text(
                    fine.replace("[caches]", 'gone = "~/gone"\n[caches]\nbad = "../a"')
                    + wrong
                    + "[profiles.other]\ninherits = 'claude'\nstate = '/etc'"
                )
                found = self.doctor("doctor", status=1, cwd=folder)
                self.expect(
                    found["problem"],
                    "the mount 'gone'",
                    "the variable 'MISSING'",
                    "the file 'tool'",
                    "the cache 'bad'",
                    "profile other: cannot use the folder with Claude's state",
                )
                self.assert_refused(
                    "cannot be used in a VM"
                    if folder == Path("/usr")
                    else "contains the whole home folder",
                    cwd=folder,
                    env=self.variables(HOTDESK_CONFIG=self.file),
                )

    def test_an_agent_must_not_reach_the_files(self):
        file = self.main / "hotdesk.toml"
        file.write_text("")
        found = self.doctor("doctor", status=1, HOTDESK_CONFIG=file)
        self.expect(found["problem"], "an agent could change it")

        (self.home / ".claude").mkdir()
        (self.main / "ignore").symlink_to(self.home / "private")
        config = self.root / "gitconfig"
        self.git(
            *("config", "--file", config, "core.excludesFile", self.main / "ignore"),
            cwd=self.main,
        )
        found = self.doctor("doctor", status=0, GIT_CONFIG_GLOBAL=config)
        self.expect(found["warning"], "does not get your global ignore file")

    def test_project_groups(self):
        work = self.folder("work")
        groups = f"""
            [project-groups]
            work = ["{quoted(work)}", "~/gone"]
        """
        self.global_file.write_text(groups)
        (self.home / ".claude").mkdir()
        found = self.doctor("doctor", status=0)
        self.expect(found["warning"], "gone of the project group 'work' does not exist")
        self.global_file.write_text(f"""
            {groups}
            other = []
            [profiles.work]
            inherits = "claude"
            allowed-in = ["work"]
            [profiles.other]
            inherits = "claude"
            allowed-in = ["other"]
        """)
        found = self.doctor("doctor", status=1)
        self.expect(found["problem"], "gone of the project group 'work' does not exist")
        (self.home / "gone").mkdir()
        found = self.doctor("doctor", status=0, cwd=work)
        self.assertIn("profile work: can start here", found["ok"])
        self.expect(found["info"], "profile other: the profile 'other' is not allowed")
        # Nobody is asked.
        found = self.doctor("doctor", status=0)
        self.expect(found["info"], "hotdesk asks", "hotdesk asks")

    def test_a_refused_profile_does_not_have_to_fit(self):
        (self.home / ".claude").mkdir()
        work = self.repository("work")
        public = self.repository("work/public")
        self.global_file.write_text(f"""
            [project-groups]
            work = ["{quoted(work)}"]
            me = ["{quoted(self.main)}", "{quoted(public)}"]
            [profiles.me]
            inherits = "claude"
            allowed-in = ["me"]
            [profiles.me.mounts]
            public = {{ path = "{quoted(public)}", read-only = true }}
        """)
        found = self.doctor("doctor", status=0)
        self.assertIn("profile me: can start here", found["ok"])
        # The project has to be writable, but the profile does not start there anyway.
        found = self.doctor("doctor", status=0, cwd=work)
        self.expect(found["info"], "profile me: the profile 'me' is not allowed")
        self.assertEqual(found["warning"], [])
        # Wrong everywhere
        with self.global_file.open("a") as file:
            file.write('gone = "~/gone"\n')
        found = self.doctor("doctor", status=1, cwd=work)
        self.expect(found["problem"], "the mount 'gone'")

    def test_limits_of_a_vm(self):
        (self.home / ".claude").mkdir()
        found = self.doctor("--memory", "64M", "doctor", status=1)
        self.expect(found["problem"], "the VM needs at least 128MB of memory")
        self.assert_refused(
            "at least 128MB of memory", "--memory", "64M", cwd=self.main
        )
        folders = [self.folder(f"added/{number}") for number in range(21)]
        options = [text for folder in folders for text in ("--add-dir", folder)]
        found = self.doctor(*options, "doctor", status=1)
        # With the project, and with Claude's state
        self.expect(
            found["problem"], "at most 21 folders", "at most 21 folders of the host"
        )

    def test_too_many_worktrees(self):
        (self.home / ".claude").mkdir()
        self.many_worktrees(self.main, 202)
        found = self.doctor("doctor", status=0)
        self.expect(found["warning"], "2 other worktrees cannot be read in the VM")

    def test_a_missing_state_folder_is_in_the_way(self):
        (self.home / "file").write_text("")
        self.file.write_text("""
            [files]
            memory = { source = "~/file", target = "~/.claude/CLAUDE.md" }
            [caches]
            cache = "~/.claude/x"
        """)
        found = self.doctor("doctor", status=1)
        self.expect(found["problem"], "the file 'memory'", "the cache 'cache'")
        self.assertEqual(found["warning"], [])
        self.assertIn("the folder ~/.claude for Claude's state", str(found["info"]))

    def test_an_agent_that_nobody_uses_is_left_out(self):
        def profiles(found):
            suffix = ": can start here"
            started = [text for text in found["ok"] if text.endswith(suffix)]
            return [text.removesuffix(suffix) for text in started]

        claude, antigravity = "profile claude", "profile antigravity"
        # Somebody new
        found = self.doctor("doctor", status=0)
        self.assertEqual((profiles(found), found["warning"]), ([claude], []))

        (self.home / ".gemini/antigravity-cli").mkdir(parents=True)
        found = self.doctor("doctor", status=0)
        self.assertEqual((profiles(found), found["warning"]), ([antigravity], []))
        self.assertNotIn("claude", str(found).lower())

        self.global_file.write_text('[profiles.claude]\nmemory = "4G"')
        found = self.doctor("doctor", status=0)
        self.assertEqual(profiles(found), [antigravity, claude])
        self.global_file.write_text("")
        (self.home / ".claude").mkdir()
        found = self.doctor("doctor", status=0)
        self.assertEqual(profiles(found), [antigravity, claude])

    def test_nothing_fits_into_the_folder_of_antigravity(self):
        """Whether the state already has something with the same name makes no difference."""
        state = self.home / ".gemini"
        (state / "antigravity-cli").mkdir(parents=True)
        (self.home / "file").write_text("")
        self.file.write_text("""
            [files]
            rule = { source = "~/file", target = "~/.gemini/b" }
            [caches]
            cache = "~/.gemini/c"
        """)
        for name in None, "b", "c":
            with self.subTest(name):
                if name:
                    (state / name).mkdir()
                found = self.doctor("doctor", status=1)
                self.expect(found["problem"], "the file 'rule'", "the cache 'cache'")
        # A session stops before it gets the agent or a dev shell.
        for name, entry in (
            ("rule", '[files]\nrule = { source = "~/file", target = "~/.gemini/d" }'),
            ("cache", '[caches]\ncache = "~/.gemini/d"'),
        ):
            with self.subTest(name):
                self.file.write_text(entry)
                env = self.variables(HOTDESK_CACHE_DIR=self.root / "cache")
                result = run("antigravity", "--version", cwd=self.main, env=env)
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(f"'{name}'".encode(), result.stderr)
                self.assertNotIn(b"downloading", result.stderr)

    def test_settings_that_need_each_other(self):
        (self.home / ".claude").mkdir()
        worktree = self.worktree(self.main, "worktree")
        moved = self.root / "moved"
        worktree.rename(moved)
        options = ["--add-dir", self.main / ".git"]
        self.doctor(*options, "doctor", status=0, cwd=moved)
        options += ["--add-dir", "/missing"]
        found = self.doctor(*options, "doctor", status=1, cwd=moved)
        self.expect(found["problem"], "cannot add /missing")

        # Too long for a VM. A host with Linux has the same limit, so it can never have such a variable.
        long = "x" * (200_000 if IS_MAC else 100_000)
        self.file.write_text("""
            [env]
            "LON*" = { forward = true }
            LONG = false
            PATH = "/bin"
        """)
        found = self.doctor("doctor", status=1, LONG=long)
        self.expect(found["problem"], "the variable 'PATH'")

        self.file.write_text("""
            [files]
            a = "~/a"
            b = "~/b"
            [env]
            "LON*" = { forward = true }
            LONG = "short"
        """)
        found = self.doctor("doctor", status=1, LONG=long)
        self.expect(found["problem"], "the file 'a'", "the file 'b'")

    def test_each_wrong_folder_is_reported_once(self):
        (self.home / ".claude").mkdir()
        options = []
        for name in "/missing", "/missing", "/missing2":
            options += ["--add-dir", name]
        found = self.doctor(*options, "doctor", status=1)
        self.expect(found["problem"], "add /missing:", "add /missing2:")

        worktree = self.worktree(self.main, "worktree")
        moved = self.root / "moved"
        worktree.rename(moved)
        options = ["--add-dir", self.main / ".git"]
        for name in "a", "b":
            (moved / name).mkdir()
            options += ["--add-dir", f"{moved / name}:ro"]
        found = self.doctor(*options, "doctor", status=1, cwd=moved)
        self.expect(
            found["problem"],
            f"{moved / 'a'} cannot be read-only",
            f"{moved / 'b'} cannot be read-only",
        )

    def test_mistakes_of_no_single_entry(self):
        (self.home / ".claude").mkdir()
        variables = "".join(f'V{number} = "x"\n' for number in range(135))
        self.file.write_text(f"[env]\n{variables}")
        found = self.doctor("doctor", status=1)
        # A shell and the profile have different numbers of variables.
        self.expect(found["problem"], *["and 128 are possible"] * 2)

    def test_own_data_in_the_project(self):
        (self.home / ".claude").mkdir()
        cache = self.main / "cache"
        found = self.doctor("doctor", status=1, HOTDESK_CACHE_DIR=cache)
        self.expect(found["problem"], "because hotdesk keeps its own data in")

    def test_a_dev_shell_is_only_looked_for(self):
        (self.home / ".claude").mkdir()
        self.file.write_text('dev-shell = "./missing"')
        found = self.doctor("doctor", status=1)
        self.expect(found["problem"], "there is no dev shell in")
        self.file.write_text('dev-shell = "project/repo1"')
        found = self.doctor("doctor", status=1)
        # The file is outside of the project, so a dot would be another folder.
        self.expect(found["problem"], "write '#project/repo1'")
        self.file.write_text("")
        (self.main / "flake.nix").write_text("this is no flake")
        found = self.doctor("doctor", status=0)
        self.expect(found["warning"], "because Git does not know it")
        self.git("add", ".", cwd=self.main)
        found = self.doctor("doctor", status=0)
        self.assertEqual(found["warning"], [])

    def test_where_a_dev_shell_can_be(self):
        state = self.home / ".claude"
        state.mkdir()
        flake = self.folder("flake")
        tree = self.worktree(self.main, "tree")
        shells = self.folder("home/shells")
        other = self.folder("home/other")
        for folder in flake, self.main / "sub", tree / "sub", state / "sub":
            folder.mkdir(exist_ok=True)
            (folder / "flake.nix").write_text("this is no flake")
        for folder in self.main, tree:
            self.git("add", ".", cwd=folder)
        for folder in self.main, tree, state, other, shells:
            (folder / "link").symlink_to(flake)
        (shells / "tree").symlink_to(tree / "sub")

        profile = "[profiles.other]\ninherits = 'claude'\nstate = '~/other'\n"
        for profiles in "", profile:
            self.global_file.write_text(profiles)
            for folder in (
                flake,
                self.main / "sub",
                tree / "sub",
                state / "sub",
                shells / "link",
                shells / "tree",
            ):
                with self.subTest(folder=folder, profiles=profiles):
                    self.file.write_text(f'dev-shell = "{quoted(folder)}"')
                    self.doctor("doctor", status=0)
            for folder in self.main, tree, state, *([other] if profiles else []):
                with self.subTest(folder=folder, profiles=profiles):
                    self.file.write_text(f'dev-shell = "{quoted(folder)}/link"')
                    found = self.doctor("doctor", status=1)
                    self.assertTrue(found["problem"])
                    for problem in found["problem"]:
                        self.assertIn("which an agent can change", problem)

        # Without a project, nothing but the state is in reach.
        self.global_file.write_text("")
        for folder, status in (flake, 0), (shells / "link", 0), (state / "link", 1):
            with self.subTest(folder=folder):
                self.file.write_text(f'dev-shell = "{quoted(folder)}"')
                self.doctor("doctor", status=status, cwd=self.home)

    def test_the_hypervisor_and_kvm(self):
        (self.home / ".claude").mkdir()
        tools = self.tools_without_hypervisor()
        found = self.doctor("doctor", status=1, HOTDESK_TOOLS=tools)
        self.expect(found["problem"], "hypervisor: cannot run")
        self.expect(found["info"], "profile claude: does not start")

        tools = self.folder("without-nesting")
        for tool in Path(os.environ["HOTDESK_E2E_TOOLS"]).iterdir():
            (tools / tool.name).symlink_to(tool)
        (tools / HYPERVISOR).unlink()
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case "$1" in --version | check) exit 0 ;; esac
            echo "{WITHOUT_NESTING}" >&2
            exit 1
        """)
        (tools / HYPERVISOR).chmod(0o755)
        reason = "cannot run VMs inside of a VM"
        for content, counts, status in (
            ("", (0, 0, 1), 0),
            ("[kvm]\nenable = true\nrequire = false", (0, 1, 0), 0),
            ("[kvm]\nenable = true", (1, 0, 0), 1),
        ):
            with self.subTest(content):
                self.file.write_text(content)
                found = self.doctor("doctor", status=status, HOTDESK_TOOLS=tools)
                (text,) = [
                    text for text in self.kvm + found["warning"] + found["problem"]
                ]
                self.assertIn(reason, text)
                problems, warnings = map(len, (found["problem"], found["warning"]))
                self.assertEqual((problems, warnings, len(self.kvm)), counts)
        self.file.write_text("")
        found = self.doctor("--kvm", "doctor", status=1, HOTDESK_TOOLS=tools)
        self.expect(found["problem"], "'require = false' in the section [kvm]")

    def test_rosetta(self):
        (self.home / ".claude").mkdir()
        tools = self.tools_without_rosetta()
        for content, options, counts in (
            ("", (), (0, 0, 1)),
            ("[rosetta]\nenable = true\nrequire = false", (), (0, 1, 0)),
            ("[rosetta]\nenable = true", (), (1, 0, 0)),
            ("", ("--rosetta",), (1, 0, 0)),
        ):
            with self.subTest(content, options=options):
                self.file.write_text(content)
                found = self.doctor(
                    *options, "doctor", status=counts[0], HOTDESK_TOOLS=tools
                )
                kinds = found["problem"], found["warning"], self.rosetta
                self.assertEqual(tuple(map(len, kinds)), counts)
                (text,) = [text for kind in kinds for text in kind]
                self.assertIn(WITHOUT_ROSETTA, text)

    @only_on_linux
    def test_a_system_that_allows_only_a_few_worktrees(self):
        tools = self.tools_after({"hotdesk-start-vm": ONLY_A_FEW})
        text = (
            "folders: only 10 other worktrees of a project can be mounted: not allowed"
        )
        for count, kind in (0, "info"), (10, "info"), (11, "warning"):
            with self.subTest(count):
                for number in range(len(list(self.root.glob("trees/*"))), count):
                    self.worktree(self.main, f"trees/{number}")
                found = self.doctor("doctor", status=0, HOTDESK_TOOLS=tools)
                self.assertEqual(found[kind].count(text), 1, found)
                self.assertNotIn("Caused by", str(found))
                is_missing = "1 other worktrees cannot be read" in str(found)
                self.assertEqual(is_missing, kind == "warning")
        found = self.doctor("doctor", status=0)
        self.assertNotIn("only 10", str(found))

    def test_only_the_contents_of_a_file(self):
        self.file.write_text("""
            memory = "999G"
            dev-shell = "~/missing"
            [mounts]
            missing = "/missing"
            [files]
            missing = "missing"
            [env]
            MISSING = { file = "~/missing" }
            [caches]
            build = "target"
            [kvm]
            enable = true
        """)
        wrong = self.root / "wrong.toml"
        wrong.write_text(
            'memory = "64M"\n[env]\nPATH = "/bin"\n[caches]\na = "../a"\n[mounts]\na = "/etc"'
        )
        broken = self.root / "broken.toml"
        broken.write_text("[env]\nA = 1\n")
        others = {
            # None of them may matter.
            "HOTDESK_CONFIG": "/missing",
            "HOTDESK_PROJECT_CONFIG": "/missing",
            "HOTDESK_MEMORY": "wrong",
            "HOTDESK_KERNEL": "/missing",
        }
        for env in {"HOME": "/missing"}, {"A": "without a home folder"}, others:
            with self.subTest(env):
                check = partial(self.doctor, "doctor", "--config", env=env)
                self.assertEqual(
                    check(self.file, status=0)["ok"], [f"file: {self.file}"]
                )
                found = check(wrong, status=1)["problem"]
                self.expect(found, "the mount 'a'", "128MB", "'PATH'", "'..'")
                self.expect(check(broken, status=1)["problem"], "at line 2")
                missing = check(self.root / "missing", status=1)["problem"]
                self.expect(missing, "No such file")


def supports_nesting():
    """What Apple says, and not what hotdesk finds out: M3 or newer, and macOS 15 or newer. On Linux, only the
    kernel can tell. On x86_64, hotdesk reads the same file, so only a test that creates a VM shows that both are right."""
    if IS_X86_64:
        parameters = Path("/sys/module").glob("kvm_*/parameters/nested")
        return any(file.read_text().strip() in ("1", "Y") for file in parameters)
    if not IS_MAC:
        check_extension, arm_el2 = 0xAE03, 240
        try:
            with open("/dev/kvm", "rb") as kvm:
                return fcntl.ioctl(kvm, check_extension, arm_el2) > 0
        except OSError:
            # The tests of the configuration load this file, too, and need no VMs.
            return False
    command = ["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"]
    chip = subprocess.check_output(command).decode()
    release = int(platform.mac_ver()[0].split(".")[0])
    return release >= 15 and not re.match(r"Apple M[12]\b", chip)


class Kvm(ConfigurationTest):
    SCRIPT = """
        create_vm() {
            perl -e 'open(my $kvm, "+<", "/dev/kvm") or die "$!\n"; ioctl($kvm, 0xAE01, 0) or die "$!\n"' &&
                echo created
        }
        create_vm
        # The system may still be busy with its devices.
        sudo udevadm trigger --settle /dev/kvm
        create_vm
        cat /sys/kernel/mm/transparent_hugepage/enabled /sys/kernel/mm/transparent_hugepage/shmem_enabled
        # Another kernel may not have it.
        sudo rm /dev/kvm
        for required in true false; do
            sudo sed -n '/^enable_kvm() {/,/^enable_kvm [a-z]/p' /run/hotdesk/setup |
                sed "s/^enable_kvm [a-z]*/enable_kvm $required/" | sudo sh -eu 2>&1
            echo "status $?"
        done
    """
    WITHOUT = """
        sudo ls /dev/kvm 2> /dev/null || echo no KVM
        cat /sys/kernel/mm/transparent_hugepage/enabled /sys/kernel/mm/transparent_hugepage/shmem_enabled
    """
    # Huge pages are off, as nothing asks for them.
    NOTHING = (
        "no KVM\nalways madvise [never]\nalways within_size advise [never] deny force\n"
    )

    def setUp(self):
        super().setUp()
        self.project = self.folder("project")

    def session(self, script, *options, **variables):
        env = self.variables(**variables)
        return run(*options, "shell", "-c", script, cwd=self.project, env=env)

    def without_nesting(self):
        """The tools of hotdesk on a computer that cannot run VMs in a VM."""
        tools = self.tools_without_hypervisor()
        original = Path(os.environ["HOTDESK_E2E_TOOLS"]) / HYPERVISOR
        option = "check-nesting" if IS_MAC else "nested=on"
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case " $* " in *{option}*)
                echo "{WITHOUT_NESTING}" >&2
                exit 1
            esac
            exec {original} "$@"
        """)
        (tools / HYPERVISOR).chmod(0o755)
        return tools

    @unittest.skipUnless(supports_nesting(), "this computer cannot do it")
    def test_the_agent_can_create_a_vm(self):
        for content, options in (
            ("[kvm]\nenable = true\n", ()),
            ("", ("--kvm",)),
            ("[kvm]\nenable = false\n", ("--kvm",)),
        ):
            with self.subTest(content, options=options):
                self.file.write_text(content)
                result = self.session(self.SCRIPT, *options)
                self.assertEqual(result.stderr, b"")
                self.assertEqual(
                    result.stdout.decode().splitlines(),
                    [
                        "created",
                        "created",
                        "always [madvise] never",
                        "always within_size [advise] never deny force",
                        "the VM has no KVM: its kernel does not offer it",
                        "status 1",
                        "the VM has no KVM: its kernel does not offer it",
                        "status 0",
                    ],
                )

    def test_it_is_off_by_default(self):
        result = self.session(self.WITHOUT)
        self.assertEqual((result.stdout.decode(), result.stderr), (self.NOTHING, b""))

    def test_a_computer_that_cannot_do_it(self):
        tools = self.without_nesting()
        reason = b"an M3 chip" if IS_MAC else b"a processor"
        for content, options in (("[kvm]\nenable = true\n", ()), ("", ("--kvm",))):
            with self.subTest(content, options=options):
                self.global_file.write_text(content)
                self.file.write_text("")
                refused = self.session("echo started", *options, HOTDESK_TOOLS=tools)
                self.assertEqual((refused.returncode, refused.stdout), (1, b""))
                self.assertIn(reason, refused.stderr)
                self.assertIn(b"require = false", refused.stderr)
                self.file.write_text("[kvm]\nrequire = false\n")
                result = self.session(self.WITHOUT, *options, HOTDESK_TOOLS=tools)
                self.assertEqual(result.stdout.decode(), self.NOTHING)
                self.assertIn(b"the VM has no KVM: this ", result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)


def has_rosetta():
    """What Apple says, and not what hotdesk finds out: a part of macOS 27, and before that something to install.
    Older ones do not work with the kernel of the VMs."""
    installed = Path("/Library/Apple/usr/libexec/oah/RosettaLinux/rosetta").exists()
    return MACOS >= 27 or (MACOS == 26 and installed)


def program_for_x86_64(text):
    """The smallest one that prints something. It needs no libraries."""
    start, headers = 0x400000, 64 + 56
    code = b"".join(
        (
            b"\xb8\x01\0\0\0",  # mov eax, 1 (write)
            b"\xbf\x01\0\0\0",  # mov edi, 1
            b"\x48\x8d\x35\x10\0\0\0",  # lea rsi, [rip + 16], the text
            b"\xba" + struct.pack("<I", len(text)),  # mov edx, length
            b"\x0f\x05",  # syscall
            b"\xb8\x3c\0\0\0",  # mov eax, 60 (exit)
            b"\x31\xff",  # xor edi, edi
            b"\x0f\x05",  # syscall
        )
    )
    size = headers + len(code) + len(text)
    executable, x86_64, loaded, readable_and_executable = 2, 62, 1, 5
    header = struct.pack(
        "<16sHHIQQQIHHHHHH",
        b"\x7fELF\x02\x01\x01",
        *(executable, x86_64, 1, start + headers, 64, 0, 0, 64, 56, 1, 64, 0, 0),
    )
    segment = struct.pack(
        "<IIQQQQQQ",
        *(loaded, readable_and_executable, 0, start, start, size, size, 0x1000),
    )
    return header + segment + code + text


class Rosetta(ConfigurationTest):
    SCRIPT = """
        ./program
        sudo ./program
        # What a container is: other namespaces, and another root folder with nothing of the system
        mkdir -p ~/root/proc && cp program ~/root
        sudo unshare --mount --pid --fork --net --ipc --uts sh -c '
            mount -t proc proc "$1/proc" && exec chroot "$1" /program
        ' sh ~/root
        # Packages can do this. If systemd has an entry to add, it forgets all others first.
        echo ':other:M::other::/bin/true:' | sudo tee /etc/binfmt.d/other.conf > /dev/null
        sudo systemctl restart systemd-binfmt
        ls /proc/sys/fs/binfmt_misc/other
        ./program
        # Another kernel may not support it.
        sudo mount -t tmpfs none /proc/sys/fs
        for required in true false; do
            sudo sed -n '/^enable_rosetta() {/,/^enable_rosetta [a-z]/p' /run/hotdesk/setup |
                sed "s/^enable_rosetta [a-z]*/enable_rosetta $required/" | sudo sh -eu 2>&1
            echo "status $?"
        done
    """
    NO_SUPPORT = (
        b"the VM has no Rosetta: its kernel cannot start programs with another one\n"
    )
    WITHOUT = """
        ./program 2> /dev/null || echo "status $?"
        ls -d /run/rosetta /etc/binfmt.d/rosetta.conf 2> /dev/null
        ls /proc/sys/fs/binfmt_misc
    """
    # A processor with x86_64 runs it without help.
    NOTHING = ("it runs" if IS_X86_64 else "status 126") + "\nregister\nstatus\n"

    def setUp(self):
        super().setUp()
        self.project = self.folder("project")
        program = self.project / "program"
        program.write_bytes(program_for_x86_64(b"it runs\n"))
        program.chmod(0o755)

    def session(self, script, *options, **variables):
        env = self.variables(**variables)
        return run(*options, "shell", "-c", script, cwd=self.project, env=env)

    @unittest.skipUnless(has_rosetta(), "this computer has no Rosetta")
    def test_programs_for_x86_64_run(self):
        for content, options in (
            ("[rosetta]\nenable = true\n", ()),
            ("", ("--rosetta",)),
        ):
            with self.subTest(content, options=options):
                self.file.write_text(content)
                result = self.session(self.SCRIPT, *options)
                runs, other = b"it runs\n", b"/proc/sys/fs/binfmt_misc/other\n"
                missing = b"".join(
                    self.NO_SUPPORT + status
                    for status in (b"status 1\n", b"status 0\n")
                )
                self.assertEqual(
                    (result.stdout, result.stderr),
                    (runs * 3 + other + runs + missing, b""),
                )

    def test_it_is_off_by_default(self):
        result = self.session(self.WITHOUT)
        self.assertEqual((result.stdout.decode(), result.stderr), (self.NOTHING, b""))

    def test_a_computer_without_it(self):
        tools = self.tools_without_rosetta()
        for content, options in (
            ("[rosetta]\nenable = true\n", ()),
            ("", ("--rosetta",)),
        ):
            with self.subTest(content, options=options):
                self.global_file.write_text(content)
                self.file.write_text("")
                refused = self.session("echo started", *options, HOTDESK_TOOLS=tools)
                self.assertEqual((refused.returncode, refused.stdout), (1, b""))
                self.assertIn(WITHOUT_ROSETTA, refused.stderr.decode())
                self.assertIn(b"require = false", refused.stderr)
                self.file.write_text("[rosetta]\nrequire = false\n")
                result = self.session(self.WITHOUT, *options, HOTDESK_TOOLS=tools)
                self.assertEqual(result.stdout.decode(), self.NOTHING)
                self.assertIn(b"the VM has no Rosetta: ", result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)


class Docker(CacheTest):
    """There is no registry, so the image consists of programs from the VM."""

    PREPARE = """
        make_image() {
            root=$(mktemp -d)
            mkdir -p "$root/tmp" "$root/usr/bin" "$root/usr/lib"
            ln -s usr/bin usr/lib "$root"
            for program in sh cat chmod curl date getent grep id ls mkdir rm sleep socat touch; do
                file=$(type -P "$program")
                cp -L "$file" "$root/usr/bin/"
                ldd "$file" | grep -o '/[^ ]*' | xargs cp -L --parents --target-directory "$root"
            done
            tar -C "$root" --owner 0 --group 0 -c . | docker import - small > /dev/null
        }
        make_image
    """
    # What a container runs to answer each connection to port 80 with a line
    SERVER = "socat TCP-LISTEN:80,fork,reuseaddr SYSTEM:'echo from the server'"
    ASK = "socat -u TCP:$NAME:80,retry=100,interval=0.05 -"

    def docker(self, script, *arguments):
        """Runs a script in a VM with Docker and the image."""
        result = run(
            *("--docker", "shell", "-ec", self.PREPARE + script, "sh"),
            *map(str, arguments),
            cwd=self.main,
            env=environment(),
        )
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return result.stdout.decode()

    def test_it_only_runs_if_it_is_wanted(self):
        script = """
            running() { pgrep 'dockerd|containerd' > /dev/null && echo runs || echo off; }
            ls /run/docker.sock 2> /dev/null || echo no socket
            running
            docker info --format '{{ .DockerRootDir }}' 2> /dev/null | grep . || echo no Docker
            running
        """
        on = "/run/docker.sock\noff\n/var/lib/docker\nruns\n"
        for content, options, expected in (
            ("", (), "no socket\noff\nno Docker\noff\n"),
            ("[docker]\nenable = true\n", (), on),
            ("[docker]\nenable = false\n", ("--docker",), on),
        ):
            with self.subTest(content, options=options):
                self.configure(content)
                result = run(
                    *(*options, "shell", "-c", script),
                    cwd=self.main,
                    env=self.variables(),
                )
                self.assertEqual(
                    (result.stdout.decode(), result.stderr), (expected, b"")
                )

    def test_files_in_the_project_belong_to_the_user(self):
        (self.main / "private").write_text("private\n")
        (self.main / "private").chmod(0o600)
        # On Linux, all files belong to the agent for everyone, so another user could not read this one.
        user = 1234 if IS_MAC else 1000
        output = self.docker(
            """
            for user in 0 $1; do
                docker run --rm --user $user -v "$PWD:/work" -w /work small sh -ec '
                    id -u; cat private; mkdir "$0"; echo "$0" > "$0/file"; chmod 600 "$0/file"' "by-$user"
            done
            cat by-*/file
            echo more >> by-0/file
            rm "by-$1/file"
            # Elsewhere, they belong to the user of the container.
            docker run --rm -v /tmp:/work small touch /work/file
            stat -c %U /tmp/file
            """,
            user,
        )
        self.assertEqual(
            output, f"0\nprivate\n{user}\nprivate\nby-0\nby-{user}\nroot\n"
        )
        self.assertEqual((self.main / "by-0/file").read_text(), "by-0\nmore\n")
        for name in "by-0", "by-0/file", f"by-{user}":
            self.assertEqual((self.main / name).stat().st_uid, os.getuid())

    def test_every_network_reaches_the_host_and_names(self):
        folder = self.folder("files")
        (folder / "file").write_text("from the host\n")
        output = self.docker(
            f"""{Network.TUNNEL}
            # As the VM does, the DNS invents an address for each name.
            ask='curl -sS "$0"; getent ahostsv4 example.com | grep -q "^198\\.1[89]\\." && echo has names
                echo "proxy: $HTTPS_PROXY$https_proxy"'
            docker network create own > /dev/null
            for network in bridge own host; do
                docker run --rm --network $network small sh -c "$ask" "http://$ip:$1/file"
            done
            printf 'FROM small\nARG URL\nRUN curl -sS "$URL" > /copy\nCMD ["cat", "/copy"]\n' > Dockerfile
            docker build -q -t built --build-arg "URL=http://$ip:$1/file" . > /dev/null
            docker run --rm built
            # localhost is the container.
            docker run --rm small curl -s http://localhost:1080 || echo refused
            """,
            Network.files(self, folder),
        )
        once = "from the host\nhas names\nproxy: \n"
        self.assertEqual(output, once * 3 + "from the host\nrefused\n")

    def test_a_missing_registry_is_explained(self):
        output = self.docker("docker pull does-not-exist.invalid/image 2>&1 || true")
        self.assertRegex(output, "lookup")

    def test_containers_reach_each_other_by_name(self):
        (self.main / "compose.yaml").write_text(f"""
            services:
              server:
                image: small
                init: true
                command: {json.dumps(["sh", "-c", self.SERVER])}
                ports: ["127.0.0.1:8080:80"]
              client:
                build: client
                depends_on: [server]
        """)
        self.folder("main/client")
        ask = json.dumps(["sh", "-c", self.ASK.replace("$NAME", "server")])
        (self.main / "client/Dockerfile").write_text(f"FROM small\nCMD {ask}\n")
        output = self.docker(
            """
            docker network create own > /dev/null
            docker run -d --init --network own --name one small sh -c "$1" > /dev/null
            docker run --rm --network own small sh -c "$2"
            docker compose build --quiet
            docker compose run --rm -T client 2> /dev/null
            socat -u TCP:localhost:8080 -
            """,
            self.SERVER,
            self.ASK.replace("$NAME", "one"),
        )
        self.assertEqual(output, "from the server\n" * 3)

    def test_a_dns_server_in_a_container_can_be_reached(self):
        # The tunnel takes everything else for port 53.
        output = self.docker("""
            serve() {
                docker run -d --init --name "$1" -p "127.0.0.1:5353:53/$1" small \\
                    socat "$1-LISTEN:53,fork,reuseaddr" "SYSTEM:read -r _; echo $1 from the container" > /dev/null
            }
            ask() { echo question | socat -t 5 -T 5 - "$1" | grep . || echo "no answer: $1"; }
            serve tcp
            serve udp
            sleep 1
            for round in first second; do
                for protocol in tcp udp; do
                    ask "$protocol:127.0.0.1:5353"
                    ask "$protocol:$(docker inspect -f '{{ .NetworkSettings.IPAddress }}' $protocol):53"
                done
                getent ahostsv4 example.com | grep -q '^198\\.1[89]\\.' && echo names
                [ $round = second ] || sudo systemctl restart hotdesk-tunnel
            done
        """)
        answers = "tcp from the container\n" * 2 + "udp from the container\n" * 2
        self.assertEqual(output, (answers + "names\n") * 2)

    @unittest.skipUnless(IS_X86_64 or has_rosetta(), "this computer has no Rosetta")
    def test_images_for_x86_64(self):
        program = self.main / "program"
        program.write_bytes(program_for_x86_64(b"it runs\n"))
        program.chmod(0o755)
        (self.main / "Dockerfile").write_text(
            'FROM scratch\nCOPY program /\nRUN ["/program"]\nCMD ["/program"]\n'
        )
        platform = "--platform linux/amd64"
        script = f"""
            docker build -q {platform} -t program . > /dev/null
            docker run --rm {platform} program
        """
        translated = () if IS_X86_64 else ("--rosetta",)
        command = "--docker", *translated, "shell", "-ec", script
        result = run(*command, cwd=self.main, env=environment())
        self.assertEqual(result.stdout, b"it runs\n", result.stderr.decode())

    def test_caches_that_a_container_uses_are_saved(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        # One that ignores requests to end, and is started again when it is gone
        process = self.start(f"""{self.PREPARE}
            docker run -d --restart always -v "$PWD:/work" -w /work/rust/target small sh -c '
                trap "" TERM; echo complete > file; while :; do date >> log; sleep 0.01; done' > /dev/null
            until [ -s rust/target/log ]; do sleep 0.01; done
            echo ready; read -r _
        """)
        begin = time.monotonic()
        self.assertEqual(self.end(process), "")
        # Docker itself would wait 10 seconds for this container.
        self.assertLess(time.monotonic() - begin, 8)
        output = self.use("cat rust/target/file; [ -s rust/target/log ] && echo log")
        self.assertEqual(output, "complete\nlog\n")
        self.assertEqual(list((self.main / "rust/target").iterdir()), [])


class DockerImages(CacheTest):
    """Images and the build cache are kept like a cache, and nothing else of Docker is."""

    IMAGES = "docker images --format '{{ .Repository }}' | sort | xargs"

    def setUp(self):
        super().setUp()
        self.configure("[docker]\nenable = true")
        self.use(f"{Docker.PREPARE}{self.IMAGES}")

    def saved(self):
        """The space that the images of the project use, if any are saved."""
        size = self.row().get("DOCKER", "-")
        return None if size == "-" else in_bytes(size)

    def test_only_images_and_builds_come_back(self):
        (self.main / "Dockerfile").write_text(
            "FROM small\nRUN date +%s%N > /built\nCMD cat /built\n"
        )
        build = "docker build -q -t built . > /dev/null; docker run --rm built"
        settings = """
            docker info --format '{{ .Labels }} {{ .Swarm.LocalNodeState }}'
            docker ps -aq | wc -l
            docker volume ls -q | wc -l
            docker network ls -q | wc -l
            sudo ls /var/lib/docker/image/overlay2/layerdb/mounts | wc -l
            cat ~/.docker/config.json /etc/docker/daemon.json 2> /dev/null | wc -l
        """
        before = self.use(f"""{build}
            {settings}
            mkdir -p ~/.docker
            echo '{{"psFormat": "table"}}' > ~/.docker/config.json
            sudo mkdir -p /etc/docker
            echo '{{"labels": ["own=1"]}}' | sudo tee /etc/docker/daemon.json > /dev/null
            sudo systemctl restart docker
            docker volume create volume > /dev/null
            docker network create network > /dev/null
            docker swarm init --advertise-addr 127.0.0.1 > /dev/null
            # It ignores requests to end, and Docker starts it again when it is gone.
            docker run -d --name old --restart always -v volume:/v -v "$PWD:/work" small sh -c '
                trap "" TERM; touch /v/file /work/started; while :; do sleep 0.1; done' > /dev/null
            until [ -e started ]; do sleep 0.05; done
        """)
        after = self.use(f"""{build}
            {settings}
            docker run --name old -v volume:/v small ls /v
        """)
        # The same layer, so nothing was built again
        self.assertEqual(after, before)
        self.assertEqual(before.splitlines()[1:], ["[] inactive", *"00300"])

    def test_who_wins(self):
        tree = self.worktree(self.main, "tree")
        other = self.repository("other")
        wait = "docker info > /dev/null; echo ready; read -r _; docker tag small"
        one, two = self.start(f"{wait} one"), self.start(f"{wait} two", cwd=tree)
        # It runs containers, but changes no image.
        reader = self.start(
            "docker run -d small sleep 100 > /dev/null; echo ready; read -r _"
        )
        self.assertEqual(self.end(two), "")
        self.assertEqual(self.end(one), "")
        self.assertEqual(self.end(reader), "")
        # Sessions without Docker have nothing to do with them.
        self.configure(self.TWO)
        self.use("touch rust/target/file; [ ! -e /var/lib/docker/image ]")
        self.configure("[docker]\nenable = true")
        self.assertEqual(self.use(self.IMAGES, cwd=tree), "one small\n")
        self.assertEqual(self.use(self.IMAGES, cwd=other), "\n")

    def test_space_is_given_back(self):
        before = self.saved()
        self.use("""
            head -c 300M /dev/urandom > /tmp/large
            tar -C /tmp -c large | docker import - large > /dev/null
        """)
        self.assertGreater(self.saved(), before + 300e6)
        # Only an image that nobody uses can be deleted, which includes containers that are gone.
        self.use("docker run -d large nothing > /dev/null 2>&1 || true")
        self.use("docker rmi small > /dev/null; docker image prune -af > /dev/null")
        self.assertLess(self.saved(), 100e6)

    def test_the_command(self):
        self.assertIsNotNone(self.saved())
        # One that still runs does not bring them back.
        process = self.start(
            "docker tag small new; echo ready; read -r _",
        )
        _, message = self.storage("delete")
        self.assertRegex(
            message, r"deleted for .*: (caches, )?Docker(, Nix builds)? \("
        )
        self.assertIn("the Docker images were deleted during this", self.end(process))
        self.assertIsNone(self.saved())
        # Without an image, there is nothing to save.
        self.use("docker info > /dev/null")
        self.assertIsNone(self.saved())
        self.use("docker volume create volume > /dev/null")
        self.assertIsNone(self.saved())

    def test_a_link_at_the_end(self):
        process = self.start("""
            docker tag small new
            sudo systemctl stop docker.socket docker
            mkdir -p ~/outside/folder
            sudo sh -c 'cd /var/lib/docker/image/overlay2/layerdb; rm -r mounts; ln -s "$0" mounts' ~/outside
            echo ready; read -r _
        """)
        self.assertIn("there is a link instead of Docker's folder", self.end(process))
        self.assertEqual(self.use(self.IMAGES), "small\n")

    def test_which_builds_are_changes(self):
        def build(name, *lines):
            (self.main / name).write_text("\n".join(["FROM small", *lines]))
            return f"docker build -q -t {name} -f {name} . > /dev/null 2>&1 || true"

        def is_saved(script):
            def disks():
                return {file.stat().st_ino for file in CACHE.glob("caches/*/copy.img")}

            before = disks()
            self.assertNotEqual(before, set())
            self.use(script)
            return disks() != before

        (self.main / "file").write_text("a")
        mount = "RUN --mount=type=cache,target=/c"
        good = build("good", "COPY file /file", f"{mount} echo a > /c/a")
        self.assertTrue(is_saved(good))
        self.assertFalse(is_saved(good))
        self.assertFalse(is_saved(f"touch file; {good}; docker run --rm good ls"))
        # It fails after it has filled a cache that was there before.
        self.assertTrue(is_saved(build("bad", f"{mount} echo b > /c/b; false")))
        self.assertTrue(
            is_saved(build("other", f"{mount},id=new echo b > /c/b; false"))
        )
        self.assertTrue(is_saved(build("layer", "RUN echo > /new", "RUN false")))
        self.assertTrue(is_saved(build("label", "LABEL a=b")))
        # Docker only remembers the last Dockerfile of a folder, which can count once.
        is_saved(good)
        self.assertFalse(is_saved(good))

    @manual("a change of how a VM is ended, or of when Docker images are saved")
    def test_a_vm_that_cannot_be_ended(self):
        tools, end = self.tools_with_a_stuck_vm()
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        self.use("echo old > rust/target/file")
        both = "the caches and the Docker images"
        cases = {both: "; echo new > rust/target/file", "the Docker images": ""}
        started = {}
        for lost, change in cases.items():
            script = f"docker tag small new{change}; echo ready; read -r _"
            started[lost] = start(
                *("shell", "-ec", script),
                cwd=self.main,
                env=self.variables(HOTDESK_TOOLS=tools),
            )
            self.assertEqual(started[lost].stdout.readline(), b"ready\n")
        for process in started.values():
            process.stdin.write(b"\n")
            process.stdin.flush()
        for lost, process in started.items():
            with self.subTest(lost):
                message = process.communicate(timeout=TIMEOUT)[1].decode()
                self.assertEqual(process.returncode, 0)
                self.assertIn("cannot end the VM's process", message)
                line = f"hotdesk: {lost} of this session are not saved: "
                self.assertEqual(message.count(line), 1, message)
                self.assertEqual(message.count("not saved"), 1, message)
        end()
        output = self.use(f"{self.IMAGES}; cat rust/target/file")
        self.assertEqual(output, "small\nold\n")

    def test_containers_in_other_groups(self):
        process = self.start("""
            docker tag small new
            docker run -d --cgroup-parent my.slice small sh -c '
                trap "" TERM; while :; do sleep 0.1; done' > /dev/null
            echo ready; read -r _
        """)
        begin = time.monotonic()
        self.assertEqual(self.end(process), "")
        self.assertLess(time.monotonic() - begin, 8)
        self.assertEqual(self.use(self.IMAGES), "new small\n")

    def test_cleanup(self):
        other = self.repository("other")
        self.use(
            "tar -C /etc -c hostname | docker import - other > /dev/null", cwd=other
        )
        # What other tests have left behind
        self.storage("cleanup", "--force")
        self.assertEqual(self.doctor(), (0, []))
        shutil.rmtree(other)
        status, lines = self.doctor()
        self.assertEqual((status, len(lines)), (0, 1), lines)
        self.assertRegex(lines[0], r"[1-9][0-9.]*MB")
        for how in "--dry-run", "--force":
            (line,) = self.storage("cleanup", how)[0].splitlines()
            gone = f"  {other}  Docker  the folder no longer exists"
            self.assertTrue(line.endswith(gone), line)
        self.assertEqual(self.doctor(), (0, []))
        self.assertNotIn(str(other), self.storage()[0])
        self.assertIsNotNone(self.saved())

    def test_docker_that_does_not_stop_properly(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        killed = """
            sudo mkdir -p /run/systemd/system/docker.service.d
            printf '[Service]\\nRestart=no\\n' | sudo tee /run/systemd/system/docker.service.d/a.conf > /dev/null
            sudo systemctl daemon-reload
            sudo pkill -KILL dockerd
        """
        replace = """
            replace() {
                printf '#!/bin/sh\\n%s\\n' "$2" | sudo tee "/usr/local/bin/$1" > /dev/null
                sudo chmod +x "/usr/local/bin/$1"
            }
        """
        # Nobody wants to wait for a minute here.
        hangs = f"""{replace}
            replace systemctl 'sleep 100'
            replace timeout 'shift; exec /usr/bin/timeout 1 "$@"'
        """
        for name, script, reason in (
            ("killed", killed, "Docker has not stopped properly"),
            ("hangs", hangs, "it took too long"),
            (
                "silent",
                f"{replace} replace systemctl 'exit 1'",
                "the service has not stopped",
            ),
        ):
            with self.subTest(name):
                process = self.start(f"""
                    docker tag small new
                    echo {name} > rust/target/file
                    {script}
                    echo ready; read -r _
                """)
                stderr = self.end(process)
                self.assertIn(
                    "hotdesk: the Docker images of this session are not saved: the VM could not "
                    f"finish them ({reason}). The next one starts with those from before\n",
                    stderr,
                )
                self.assertEqual(stderr.count("\n"), 1, stderr)
        output = self.use(f"{self.IMAGES}; cat rust/target/file")
        self.assertEqual(output, "small\nsilent\n")


class DockerInDevShell(DevShellTest):
    def test_only_the_session_and_all_of_its_programs_have_it(self):
        (self.project / "build.sh").write_text(f"{self.BUILD}\nls /run > $out/seen\n")
        info = "docker info --format '{{ .DockerRootDir }}'"
        script = f'{info}; cat "$(dirname "$(type -P tool)")/../seen"'
        output, prepared = self.use(script, "--docker")
        self.assertTrue(prepared)
        root, *before = output.splitlines()
        self.assertEqual(root, "/var/lib/docker")
        self.assertIn("hotdesk", before)
        self.assertNotIn("docker.sock", before)

        hook = {"type": "command", "command": f"{info} > started 2>&1; :"}
        self.write("settings.json", {"hooks": {"SessionStart": [{"hooks": [hook]}]}})
        process = start(
            *("--docker", "claude", "-p", "hi"),
            cwd=self.project,
            env=self.environment(),
        )
        result = self.project / "started"
        wait_until(lambda: result.exists() and result.read_text(), "no hook")
        process.terminate()
        process.communicate(timeout=TIMEOUT)
        self.assertEqual(result.read_text(), "/var/lib/docker\n")


class ConfiguredDevShell(DevShellTest):
    def test_a_project_brings_a_version_of_its_dev_shell(self):
        flake = self.project / "flake.nix"
        flake.write_text(self.FLAKE.replace("ci =", '"project/repo1" ='))
        self.git("add", ".", cwd=self.project)
        self.git("commit", "-qm", "shell", cwd=self.project)
        self.git("tag", "v1", cwd=self.project)
        (self.project / "version").write_text("2")
        (self.project / "sub").mkdir()
        file = self.project / "hotdesk.toml"
        script = 'echo "$NAME $(tool)"'
        # Relative to the file, and not to the current folder
        for choice, version in (
            (".?ref=v1#project/repo1", 1),
            (".#project/repo1", 2),
            ("?ref=v1#project/repo1", 1),
        ):
            file.write_text(f"dev-shell = {json.dumps(choice)}")
            result = run(
                *("--accept-project-files", "shell", "-ec", script),
                cwd=self.project / "sub",
                env=self.environment(),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            output = result.stdout.decode()
            self.assertEqual(output, f"ci version {version}\n", choice)

    def test_only_the_session_gets_what_the_file_says(self):
        look = """
            grep virtiofs /proc/mounts; ls /dev /run | grep -xE 'kvm|rosetta' || true; ls /srv
        """
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\n({look}) > $out/seen 2>&1 || true\n"
        )
        self.folder("notes")
        (self.root / "token").write_text("secret")
        config = self.root / "hotdesk.toml"
        config.write_text("""
            [mounts]
            notes = "notes"
            [files]
            copy = { source = "token", target = "/srv/copy" }
            [env]
            TOKEN = { file = "token" }
            EDITOR = "nano"
            HOOK = false
            "NAM*" = { forward = true }
            [kvm]
            enable = true
            require = false
            [rosetta]
            enable = true
            require = false
        """)
        # The shell also has these variables.
        flake = self.project / "flake.nix"
        flake.write_text(
            flake.read_text().replace("NAME = name;", 'NAME = name; EDITOR = "x";')
        )
        process = start(
            *(
                "shell",
                "-ec",
                f"""
                    cat "$(dirname "$(type -P tool)")/../seen"
                    echo ---
                    {look}
                    printenv TOKEN
                    echo "$EDITOR ${{HOOK-off}} $NAME $NAMED"
                """,
            ),
            cwd=self.project,
            env=self.environment(
                HOTDESK_PROJECT_CONFIG=config, NAME="host", NAMED="host"
            ),
        )
        # The names of the variables that ssh passes on, for each VM
        passed_on = set()

        def has_ended():
            for line in processes():
                if "SendEnv=FOR_THE_VM_LANG" in line:
                    passed_on.add("SendEnv=FOR_THE_VM_TOKEN" in line)
            return process.poll() is not None or passed_on == {False, True}

        wait_until(has_ended, "no session")
        stdout, stderr = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0, stderr)
        self.assertIn(self.PREPARING, stderr.decode())
        self.assertIn(False, passed_on)
        before, after = stdout.decode().split("---\n")
        # Only the copy of the flake
        self.assertEqual(before.count("virtiofs"), 1, before)
        self.assertNotIn("copy", before)
        self.assertNotIn("kvm", before.splitlines())
        self.assertEqual("kvm" in after.splitlines(), supports_nesting())
        self.assertNotIn("rosetta", before.splitlines())
        self.assertEqual("rosetta" in after.splitlines(), has_rosetta())
        self.assertGreater(after.count("virtiofs"), 1, after)
        self.assertTrue(after.endswith("copy\nsecret\nnano off default host\n"), after)


def free_ports(count):
    """Not from the system: it would soon give the same ones to other programs, for connections that they open."""
    ports = set()
    while len(ports) < count:
        port = random.randrange(20_000, 32_000)
        with suppress(OSError), socket.create_server(("127.0.0.1", port)):
            ports.add(port)
    return list(ports)


class Editing(ConfigurationTest):
    """Files of the VM in an editor on the host. That is never the one of the user, but a script."""

    QUESTION = "Open this file in your editor?"
    KEYS = "y  open          d  decline all          any other key  decline"
    # Says what it was asked for, and does what the test wants. The folder of the test needs quoting.
    EDITOR = """#!/bin/sh
        cd_=$PWD
        cd "$(dirname "$0")" || exit
        { echo "$cd_"; ls -A "$cd_"; } > folder
        for argument; do printf '%s\\n' "$argument"; done > arguments
        ls -l "$argument" > mode 2> /dev/null
        cat "$argument" > seen 2> /dev/null
        echo opened >> count
        file=$argument
        . ./work
    """

    def setUp(self):
        super().setUp()
        self.main = self.folder("dev/main")
        self.desk = self.folder("editor of the user")
        self.editor = self.desk / "editor"
        self.editor.write_text(self.EDITOR)
        self.editor.chmod(0o755)
        self.edit('printf new > "$file"')
        self.state = self.folder("state")

    def edit(self, work):
        """What the editor does with "$file" """
        (self.desk / "work").write_text(work)

    def seen(self, name):
        return (self.desk / name).read_text()

    def count(self):
        """How often the editor has started"""
        file = self.desk / "count"
        return len(file.read_text().splitlines()) if file.exists() else 0

    def copies(self):
        """What is left of files that were open"""
        folder = self.state / "editor"
        return [path for path in folder.rglob("*") if path.is_file()]

    def host(self, **variables):
        """An environment with the editor"""
        variables = {
            "HOTDESK_STATE_DIR": self.state,
            "VISUAL": f"{shlex.quote(str(self.editor))} --wait",
            "EDITOR": "false",
        } | variables
        return self.variables(**variables)

    def terminal(self, *arguments, **variables):
        options = {"rows": 40, "columns": 200, "cwd": self.main, "answers": True}
        env = self.host(LANG="en_GB.UTF-8", **variables)
        env = {
            name: value
            for name, value in env.items()
            if name.startswith("HOTDESK")
            or name in ("HOME", "VISUAL", "EDITOR", "LANG")
        }
        return self.enterContext(Terminal(*arguments, **options, **env))

    def run_script(self, script, **variables):
        """Runs a script in a VM with a terminal."""
        return self.terminal("shell", "-c", script, **variables)

    def test_a_program_opens_the_editor_of_the_host(self):
        (self.main / "test.c").write_text("old\n")
        (self.main / "test.c").chmod(0o755)
        terminal = self.run_script(
            "echo before; $EDITOR test.c; echo status $?; cat test.c; echo; stat -c %a test.c"
        )
        terminal.expect(self.KEYS)
        self.assertIn(self.QUESTION, terminal.text())
        # Long paths need several lines.
        shown = re.sub(r"[│\s]", "", terminal.text())
        self.assertIn(re.sub(r"\s", "", str(self.main / "test.c")), shown)
        self.assertEqual(self.count(), 0)
        terminal.send("y")
        terminal.expect("before\nstatus 0\nnew\n755")
        terminal.expect_end(0)
        self.assertEqual(self.seen("seen"), "old\n")
        option, path = self.seen("arguments").splitlines()
        self.assertEqual(option, "--wait")
        self.assertTrue(path.startswith(f"{self.state}/editor/"), path)
        self.assertEqual(Path(path).name, "test.c")
        self.assertTrue(self.seen("mode").startswith("-rw-------"), self.seen("mode"))
        # Only the name of the folder, which is empty
        (folder,) = self.seen("folder").splitlines()
        self.assertTrue(folder.startswith(f"{self.state}/editor/"), folder)
        self.assertEqual(self.copies(), [])

    def test_what_the_program_learns(self):
        """Nothing changes without a new version of the user."""
        for work, status, kept in (
            ("", 0, []),
            ("exit 1", 1, []),
            # As some editors do if the window closes
            ('printf new > "$file"; exit 1', 1, ["new", "new"]),
        ):
            with self.subTest(work):
                self.edit(work)
                file = self.main / "file"
                file.write_text("old")
                before = file.stat().st_mtime_ns
                terminal = self.run_script(
                    "$EDITOR file; echo first $?; $EDITOR missing; echo second $?; ls"
                )
                for _ in range(2):
                    terminal.expect(self.KEYS)
                    terminal.send("y")
                    terminal.wait_for(
                        lambda: self.KEYS not in terminal.text(),  # noqa: B023
                        "still open",
                    )
                terminal.expect(f"second {status}")
                self.assertIn(f"first {status}", terminal.text())
                terminal.expect_end(0)
                self.assertEqual(file.stat().st_mtime_ns, before)
                self.assertEqual([path.name for path in self.main.iterdir()], ["file"])
                self.assertEqual([copy.read_text() for copy in self.copies()], kept)
                self.assertEqual(terminal.text().count("They are in"), len(kept))

    def test_declining(self):
        terminal = self.run_script("""
            for i in 1 2 3; do $EDITOR file$i; echo $i: $?; done; ls
        """)
        terminal.expect(self.KEYS)
        terminal.send("n")
        terminal.expect("file2")
        terminal.expect(self.KEYS)
        terminal.send("d")
        # Without another question
        terminal.expect("3: 1")
        self.assertEqual(terminal.text().count("the file was not opened"), 3)
        terminal.expect_end(0)
        self.assertEqual(self.count(), 0)

    def test_nobody_answers(self):
        terminal = self.run_script("$EDITOR file; echo status $?")
        terminal.expect(self.KEYS)
        start = time.monotonic()
        terminal.expect("because nobody has answered")
        self.assertGreater(time.monotonic() - start, 25)
        terminal.expect("status 1")
        terminal.expect_end(0)
        self.assertEqual(self.count(), 0)

    def test_an_editor_in_the_terminal(self):
        """It gets the keys, also Ctrl+C and Ctrl+Z, and the screen is as before afterwards."""
        editor = "vi -u NONE -i NONE -n"
        script = """
            git init -q; git config user.name a; git config user.email a@b
            echo before; git commit --allow-empty; echo status $?; git log --format=%s 2> /dev/null; exit 0
        """
        for end, expected in (
            (":wq", "status 0\na subject"),
            (":cq", "status 1"),
        ):
            with self.subTest(end):
                terminal = self.run_script(f"rm -rf .git; {script}", VISUAL=editor)
                terminal.expect(self.KEYS)
                self.assertIn("COMMIT_EDITMSG", terminal.text())
                terminal.send("y")
                terminal.expect("# Please enter the commit message")
                # vi throws away other keys that come at the same time as Ctrl+C, so each one has to show first.
                terminal.send("iX")
                terminal.wait_for(lambda: terminal.text()[0] == "X", "no text")  # noqa: B023
                terminal.send("\x03")
                terminal.wait_for(lambda: terminal.screen.cursor.x == 0, "no Ctrl+C")  # noqa: B023
                terminal.send("0x")
                terminal.wait_for(lambda: terminal.text()[0] != "X", "still there")  # noqa: B023
                terminal.send("i\x1b")
                terminal.send("\x1a")
                terminal.go_on(0.5)
                terminal.send("ia subject\x1b")
                terminal.expect("a subject")
                terminal.send(f"{end}\r")
                terminal.expect(expected)
                self.assertTrue(terminal.text().startswith("before\n"), terminal.text())
                terminal.expect_end(0)

    def test_an_editor_in_a_window(self):
        """The terminal says that hotdesk waits, and Ctrl+C ends that."""
        self.edit('printf new > "$file"; sleep 100')
        terminal = self.run_script("$EDITOR file; echo status $?; ls")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("hotdesk is waiting for your editor")
        wait_until(lambda: self.count() == 1, "no editor")
        terminal.send("\x03")
        terminal.expect("status 1")
        terminal.expect_end(0)
        self.assertNotIn("\nfile", terminal.text())

    def test_the_vm_goes_on(self):
        script = """
            (while sleep 0.1; do date +%s%N > tick; done) &
            head -c 300000000 /dev/zero | tr '\\0' '\\n' > /dev/null &
            $EDITOR file; echo status $?; seq 100000 | tail -1
        """
        self.edit('while [ ! -e done ]; do sleep 0.1; done; printf new > "$file"')
        terminal = self.run_script(script)
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("hotdesk is waiting")
        tick = self.main / "tick"
        for _ in range(3):
            before = tick.read_text()
            terminal.go_on(1)
            wait_until(lambda: tick.read_text() not in ("", before), "it has stopped")  # noqa: B023
        (self.desk / "done").touch()
        terminal.expect("status 0\n100000")
        self.assertEqual((self.main / "file").read_text(), "new")
        terminal.expect_end(0)

    def test_the_editor_in_the_vm(self):
        """It gets the same arguments."""
        script = """
            mkdir /tmp/bin folder; printf '#!/bin/sh\necho "vi: $*"\n' > /tmp/bin/vi; chmod +x /tmp/bin/vi
            PATH=/tmp/bin:$PATH
            touch a b; truncate -s 100000001 large; mkfifo pipe
            deep=$(printf %200s | tr ' ' d)
            (cd /tmp; for i in $(seq 19); do mkdir $deep; cd $deep; done; $EDITOR deep)
            $EDITOR; $EDITOR +10 a; $EDITOR -R; $EDITOR a b; $EDITOR folder; $EDITOR large; $EDITOR pipe
            $EDITOR /dev/null; env -u HOTDESK_EDITOR_SOCKET $EDITOR a; $EDITOR a < /dev/null > out 2>&1
            echo end
        """
        # The whole path of the first one does not fit into the window, so nobody could agree.
        expected = [
            "deep",
            "",
            "+10 a",
            "-R",
            "a b",
            "folder",
            "large",
            "pipe",
            "/dev/null",
        ]
        expected = [f"vi: {line}".rstrip() for line in [*expected, "a"]]
        hint = "hotdesk: without a file, this is the editor of the VM. To use your own one, name a file: "
        expected = "\n".join([expected[0], f"{hint}$EDITOR FILE", *expected[1:]])
        terminal = self.run_script(script)
        terminal.expect(expected)
        # Only the last one, although its input is no terminal
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("end")
        terminal.expect_end(0)
        self.assertEqual((self.main / "a").read_text(), "new")
        # Without a terminal
        output = self.script(
            "mkdir /tmp/bin; ln -s /bin/echo /tmp/bin/vi; PATH=/tmp/bin:$PATH; $EDITOR some file; $EDITOR a",
            cwd=self.main,
            env=self.host(),
        )
        self.assertEqual(output, "some file\na\n")
        self.assertEqual(self.count(), 1)

    def test_the_log(self):
        """It says why a file is not in the editor of the host, and only if somebody wants to know."""
        script = r"""
            mkdir /tmp/bin folder; ln -s /bin/true /tmp/bin/vi; PATH=/tmp/bin:$PATH; echo content > a
            $EDITOR -R; $EDITOR folder; HOTDESK_STDERR_LOG=warn $EDITOR -R; echo quiet
            export HOTDESK_STDERR_LOG=debug
            $EDITOR; $EDITOR -R; $EDITOR a b; $EDITOR folder; env -u HOTDESK_EDITOR_SOCKET $EDITOR a
            $EDITOR $(printf 'x\033[2Jy'); $EDITOR a; echo status $?
            (cd /tmp; deep=$(printf %200s | tr ' ' d); for i in $(seq 19); do mkdir $deep; cd $deep; done; $EDITOR z)
            echo end
        """
        terminal = self.run_script(script)
        for _ in range(2):
            terminal.expect(self.KEYS)
            terminal.send("n")
            terminal.wait_for(
                lambda: self.KEYS not in terminal.text(),
                "still open",
            )
        terminal.expect("end")
        terminal.expect_end(0)
        text = terminal.raw.decode()
        quiet, log = text.split("quiet", 1)
        self.assertNotIn("hotdesk:", quiet)
        for reason in (
            "no file was given",
            "the argument is an option and no file",
            "there is more than one argument",
            "this is no regular file",
            "HOTDESK_EDITOR_SOCKET is not set",
            "hotdesk cannot show the dialog",
        ):
            self.assertIn(reason, log)
        self.assertIn("asking the host to open", log)
        self.assertIn(r"x\u{1b}[2Jy", log)
        self.assertNotIn("content", log)

    def test_commands_that_open_the_editor(self):
        """Including one that the VM does not have, and the one that Git usually starts without EDITOR"""
        script = """
            vim new; echo status $?; cat new; echo; vi new; echo status $?; nano new; echo status $?
            git init -q; unset EDITOR; git config --global core.editor vi
            git -c user.name=a -c user.email=b commit -q --allow-empty; git log --format=%s
        """
        terminal = self.run_script(script)

        def answer(name, key):
            terminal.expect(self.KEYS)
            shown = re.sub(r"[│\s]", "", terminal.text())
            self.assertIn(re.sub(r"\s", "", str(self.main / name)), shown)
            terminal.send(key)
            terminal.wait_for(lambda: self.KEYS not in terminal.text(), "still open")

        # The file does not exist yet.
        answer("new", "y")
        terminal.expect("status 0\nnew")
        self.assertEqual(self.seen("seen"), "")
        answer("new", "n")
        terminal.expect("hotdesk: the file was not opened\nstatus 1")
        self.edit("")
        answer("new", "y")
        terminal.expect("status 0\n")
        self.edit('printf message > "$file"')
        answer(".git/COMMIT_EDITMSG", "y")
        terminal.expect("message")
        terminal.expect_end(0)
        self.assertEqual(self.count(), 3)
        # A new file that is not saved
        self.edit("")
        terminal = self.run_script("vim other; echo status $?; ls")
        answer("other", "y")
        terminal.expect("status 0\nnew")
        terminal.expect_end(0)
        self.assertFalse((self.main / "other").exists())

    def test_commands_that_stay_in_the_vm(self):
        """They get the same arguments, and never start themselves again."""
        script = """
            mkdir /tmp/bin folder; touch a b; editors=$(dirname "$(command -v vim)")
            for name in vi vim; do
                printf '#!/bin/sh\necho "%s: $*"\n' $name > /tmp/bin/$name; chmod +x /tmp/bin/$name
            done
            (
                PATH=$editors:$editors:/tmp/bin:$PATH
                vim; vim -R a; vim a b; vim folder; vi +10 a; nano a b; env -u HOTDESK_EDITOR_SOCKET vim a
                git init -q; unset EDITOR; git config --global core.editor vi
                git config --global advice.waitingForEditor false
                env -u HOTDESK_EDITOR_SOCKET git -c user.name=a -c user.email=b commit -q --allow-empty
            )
            echo; vim --version | head -n 1; /usr/bin/vim --version | head -n 1; nano --version | head -n 1
            command -v vim; sudo sh -c 'command -v vim'; bash --login -c 'command -v nano'
            PATH=$editors vim a b
            echo end
        """
        terminal = self.run_script(script)
        terminal.expect("end")
        terminal.expect_end(0)
        lines = [line.rstrip() for line in terminal.raw.decode().splitlines()]
        editors = "/usr/local/bin"
        self.assertEqual(
            lines[: lines.index("")],
            [
                "hotdesk: without a file, this is the editor of the VM. To use your own one, name a file: vim FILE",
                *("vim:", "vim: -R a", "vim: a b", "vim: folder", "vi: +10 a"),
                *("vi: a b", "vim: a"),
                f"vi: {self.main}/.git/COMMIT_EDITMSG",
                "Aborting commit due to empty commit message.",
            ],
        )
        rest = lines[lines.index("") + 1 :]
        for line in rest[:3]:
            self.assertIn("VIM - Vi IMproved", line)
        self.assertEqual(
            rest[3:7],
            [
                *(f"{editors}/vim", f"{editors}/vim", f"{editors}/nano"),
                "hotdesk: cannot start an editor in the VM: entity not found",
            ],
        )
        self.assertEqual(self.count(), 0)

    def test_the_hint_without_a_file(self):
        """The user sees it after the editor, which has the whole screen."""
        hint = "hotdesk: without a file, this is the editor of the VM. To use your own one, name a file: "
        script = """
            vim; echo first; read -r _; $EDITOR; echo second
            for name in vi vim; do ln -s /bin/true /tmp/$name; done
            PATH=$(dirname "$(command -v vim)"):/tmp:$PATH; mkdir folder
            vim -R; vim a b; vim folder; vim 2> /dev/null; echo third
        """
        terminal = self.run_script(script)
        for name, end in ("vim", "first"), ("$EDITOR", "second"):
            terminal.expect("for version info")
            self.assertNotIn(hint, terminal.text())
            terminal.send(":q\r")
            terminal.expect(f"{hint}{name} FILE\n{end}")
            # Otherwise, the next editor could cover this before the test sees it.
            if end == "first":
                terminal.send("\r")
        terminal.expect("second\nthird")
        terminal.expect_end(0)

    def test_sudo_uses_the_editor_in_the_vm(self):
        """It does not pass on how to reach the host."""
        terminal = self.run_script("sudo vim file; echo status $?")
        terminal.expect('"file" [New]')
        terminal.send(":q\r")
        terminal.expect("status 0")
        terminal.expect_end(0)
        self.assertEqual(self.count(), 0)

    def test_a_script_controls_the_editor_in_the_vm(self):
        """The one of the user would ignore the commands."""
        script = """
            echo old > file; printf ':%%s/old/changed/\\n:wq\\n' > commands
            vi file < commands > /dev/null 2>&1; cat file
            HOTDESK_STDERR_LOG=debug vi file < commands 2>&1 > /dev/null | grep -a hotdesk_editor
            $EDITOR file < /dev/null; cat file
        """
        terminal = self.run_script(script)
        terminal.expect("changed")
        terminal.expect("the input is no terminal")
        # The variable is for programs such as Git, whose input can be anything.
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("new")
        terminal.expect_end(0)
        self.assertEqual(self.count(), 1)

    def test_what_hotdesk_adds_is_never_replaced(self):
        self.global_file.write_text(
            '[editor]\nreplace = ["claude", "wl-paste", "fd", "vim", "vim"]'
        )
        script = "cd /usr/local/bin; readlink claude wl-paste fd vim; echo end"
        terminal = self.run_script(script)
        terminal.expect("end")
        terminal.expect_end(0)
        links = terminal.raw.decode().split()
        editor = "/usr/lib/hotdesk/hotdesk-editor"
        self.assertRegex(links[0], "^/opt/hotdesk/agent/")
        self.assertEqual(
            links[1:4], ["/usr/lib/hotdesk/wl-paste", "/usr/bin/fdfind", editor]
        )

    def test_other_commands(self):
        script = "command -v vi vim nano nvim; echo end"
        for names, expected in (
            ("[]", ["/usr/bin/vi", "/usr/bin/vim"]),
            (
                '["nvim"]',
                ["/usr/bin/vi", "/usr/bin/vim", "/usr/local/bin/nvim"],
            ),
        ):
            with self.subTest(names):
                self.global_file.write_text(f"[editor]\nreplace = {names}")
                terminal = self.run_script(script)
                terminal.expect("\n".join([*expected, "end"]))
                terminal.expect_end(0)
        self.global_file.write_text('[editor]\nreplace = ["/usr/bin/vim"]')
        self.assert_refused(
            "'/usr/bin/vim' is no plain name of a command",
            cwd=self.main,
            env=self.host(),
        )
        self.global_file.unlink()
        self.file.write_text("[editor]\nreplace = []")
        self.assert_refused(
            "[editor] is only possible in the global file",
            cwd=self.main,
            env=self.host(),
        )

    def test_a_terminal_without_dialogs(self):
        script = """
            mkdir /tmp/bin; ln -s /bin/echo /tmp/bin/vi; PATH=/tmp/bin:$PATH $EDITOR a; echo status $?
            HOTDESK_STDERR_LOG=debug PATH=/tmp/bin:$PATH $EDITOR a
        """
        terminal = self.enterContext(
            Terminal(
                *("shell", "-c", script),
                cwd=self.main,
                HOME=self.home,
                HOTDESK_STATE_DIR=self.state,
                VISUAL=shlex.quote(str(self.editor)),
                TERM="dumb",
                columns=200,
            )
        )
        terminal.expect("a\nstatus 0")
        terminal.expect("hotdesk cannot show the dialog")
        terminal.expect_end(0)
        self.assertEqual(self.count(), 0)

    def test_links(self):
        """A link to a file is edited like that file, and one to something of the host opens nothing there."""
        secret = self.root / "secret"
        secret.write_text("secret")
        (self.main / "target").write_text("old")
        self.edit('cat "$file" > first; printf new > "$file"')
        terminal = self.run_script(
            f"ln -s target link; $EDITOR link; ls -l link; ln -s {shlex.quote(str(secret))} evil; $EDITOR evil; "
            "echo end"
        )
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("link -> target")
        self.assertEqual((self.main / "target").read_text(), "new")
        self.assertEqual(self.seen("first"), "old")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("end")
        # The editor saw a new file. At most, the VM has now one of its own with this path.
        self.assertEqual(self.seen("first"), "")
        self.assertEqual(secret.read_text(), "secret")

    def test_a_file_that_cannot_be_written(self):
        terminal = self.run_script("$EDITOR /etc/file; echo status $?")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("status 1")
        terminal.expect("your changes were not sent back to the VM")
        (copy,) = self.copies()
        self.assertEqual((copy.name, copy.read_text()), ("file", "new"))

    def test_the_changes_are_kept_if_nobody_waits_for_them(self):
        """The editor still runs when the program in the VM is gone, or the whole session."""
        self.edit('while [ ! -e done ]; do sleep 0.1; done; printf new > "$file"')
        for script, is_kept in (
            ("(sleep 4; pkill -x hotdesk-editor) & $EDITOR file.txt; exit 0", True),
            # Then, the program may still take them.
            ("(sleep 4; kill -9 $$) & $EDITOR file.txt", False),
        ):
            with self.subTest(script):
                terminal = self.run_script(script)
                terminal.expect(self.KEYS)
                terminal.send("y")
                terminal.expect("hotdesk is waiting")
                terminal.go_on(5)
                self.assertIn("hotdesk is waiting", terminal.text())
                (self.desk / "done").touch()
                terminal.wait_for(lambda: "settings same]" in terminal.text(), "no end")  # noqa: B023
                (self.desk / "done").unlink()
                copies = self.copies()
                if is_kept or copies:
                    (copy,) = copies
                    self.assertEqual((copy.name, copy.read_text()), ("file.txt", "new"))
                    text = terminal.text().replace("\n", "")
                    self.assertIn(f"They are in {copy}", text)
                    copy.unlink()
                else:
                    self.assertEqual((self.main / "file.txt").read_text(), "new")
                    (self.main / "file.txt").unlink()

    def test_the_window_closes_while_the_editor_is_open(self):
        """The user has saved something, so it must not be lost."""
        self.edit('printf new > "$file"; sleep 100')
        terminal = self.run_script("$EDITOR file.txt")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("hotdesk is waiting")
        wait_until(
            lambda: [copy.read_text() for copy in self.copies()] == ["new"], "no copy"
        )
        pid = terminal.hotdesk_pid()
        terminal.close()

        def has_ended():
            with suppress(ProcessLookupError):
                os.kill(pid, 0)
                return False
            return True

        wait_until(has_ended, "hotdesk still runs")
        (copy,) = self.copies()
        self.assertEqual((copy.name, copy.read_text()), ("file.txt", "new"))

    def test_an_attacker_asks(self):
        """What a program in the VM can do that does not follow the rules"""
        attack = self.main / "attack.py"
        attack.write_text(r"""
import os, socket, struct, sys

def ask(path, content, size=None):
    host = socket.socket(socket.AF_UNIX)
    host.connect(os.environ["HOTDESK_EDITOR_SOCKET"])
    path = path.encode()
    size = len(content) if size is None else size
    host.sendall(struct.pack(">H", len(path)) + path + struct.pack(">Q", size))
    return host, host.recv(1), content

def go_on(asked):
    host, answer, content = asked
    host.sendall(content)
    return host.recv(1)

secret = sys.argv[1]
print("too large", ask("/a", b"", 100_000_001)[1])
print("relative", ask("a", b"")[1])
first = ask("/x/\x1b[2J\u202e$(touch bad)/.git", b"gitdir: /evil")
print("second", ask("/b", b"b")[1])
print("first", go_on(first))
first[0].close()
print("secret", go_on(ask(secret, b"other")))
silent = [socket.socket(socket.AF_UNIX) for _ in range(30)]
for one in silent:
    one.connect(os.environ["HOTDESK_EDITOR_SOCKET"])
print("end")
""")
        secret = self.root / "secret"
        secret.write_text("secret")
        self.edit("")
        terminal = self.run_script(f"python3 attack.py {shlex.quote(str(secret))}")
        terminal.expect(self.KEYS)
        text = terminal.text()
        self.assertIn(
            r"/x/\u{1b}[2J\u{202e}$(touch\u{20}bad)/.git".replace(r"\u{20}", " "), text
        )
        terminal.send("y")
        terminal.wait_for(lambda: self.count() == 1, "no editor")
        # Git would read a file with this name as a reference to a repository.
        self.assertEqual(Path(self.seen("arguments").splitlines()[-1]).name, "git")
        terminal.expect(self.KEYS)
        terminal.expect("/secret")
        terminal.send("y")
        terminal.expect("end")
        for line in (
            *("too large b''", "relative b''", "second b'B'"),
            *("first b'U'", "secret b'U'"),
        ):
            self.assertIn(line, terminal.text())
        terminal.expect_end(0)
        # The editor got what the VM has sent, and not the file of the host with this path.
        self.assertEqual(self.seen("seen"), "other")
        self.assertEqual(secret.read_text(), "secret")
        self.assertEqual(self.copies(), [])

    def test_only_if_the_user_wants_it(self):
        script = 'echo "editor ${EDITOR-none} ${HOTDESK_EDITOR_SOCKET-none}"; ls -A /tmp | grep -c editor; command -v vim'
        off = "[editor]\nenable = false\n"
        for content, variables in (
            (off, {}),
            (f"{off}command = 'vi'", {}),
            ("", {"VISUAL": "", "EDITOR": ""}),
        ):
            with self.subTest(content):
                self.global_file.write_text(content)
                terminal = self.run_script(script, **variables)
                terminal.expect("editor none none\n0\n/usr/bin/vim")
        # The command in the configuration wins over the host.
        command = f"{shlex.quote(str(self.editor))} --own"
        self.global_file.write_text(
            f"[editor]\ncommand = {json.dumps(command, ensure_ascii=False)}"
        )
        terminal = self.run_script("$EDITOR file; cat file", VISUAL="false")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("new")
        self.assertEqual(self.seen("arguments").splitlines()[0], "--own")
        # A project cannot choose what runs on the host.
        self.file.write_text("[editor]\ncommand = 'touch bad'")
        self.assert_refused(
            "[editor] is only possible in the global file",
            cwd=self.main,
            env=self.host(),
        )

    def test_the_shortcut_of_an_agent(self):
        """A stand-in for Claude, because the real one does not do anything unexpected."""
        self.global_file.write_text(
            f'[profiles.claude]\npackage = "{AgentPackage.PACKAGE}"\n'
        )
        (self.main / "agent.sh").write_text("""
            stty raw -echo; echo READY
            while key=$(dd bs=1 count=1 2> /dev/null | od -An -tx1); do
                case $key in
                    *07) . ./react ;;
                    # The start of what the terminal says by itself
                    *5d) [ ! -e early ] || . ./early ;;
                    *71) stty sane; exit ;;
                esac
            done
        """)
        self.edit('printf . >> "$file"')
        # Other tests share the installed agents.
        cache = Path(tempfile.mkdtemp(prefix="s", dir=ROOT))
        self.addCleanup(shutil.rmtree, cache)
        self.addCleanup(self.assert_nothing_left, cache)
        (cache / "agents").mkdir()
        (cache / "templates").symlink_to(CACHE / "templates")
        react = self.main / "react"
        react.write_text("echo hello > prompt.md; $EDITOR prompt.md; echo OPENED $?")
        terminal = self.terminal("claude", HOTDESK_CACHE_DIR=cache)
        terminal.expect("READY")

        def press(keys):
            """What hotdesk asks, if it does"""
            before = terminal.raw.count(b"OPENED")
            terminal.send(keys)
            terminal.wait_for(
                lambda: (
                    "─╯" in terminal.text() or terminal.raw.count(b"OPENED") > before
                ),
                "no reaction",
            )
            return terminal.text() if "─ hotdesk ─" in terminal.text() else None

        self.assertIsNone(press("\x07"))
        path = Path(self.seen("arguments").splitlines()[-1])
        self.assertEqual(path.name, "hotdesk-claude.md")
        self.assertEqual((self.main / "prompt.md").read_text(), "hello\n.")
        # The terminal says something by itself. That does not count as a key, neither before nor after the shortcut.
        self.assertIsNone(press("\x1b[I\x07\x1b]11;rgb:00/00/00\x1b\\"))
        self.assertEqual(self.count(), 2)

        def decline():
            terminal.expect("y  open")
            before = terminal.raw.count(b"OPENED")
            terminal.send("n")
            terminal.wait_for(
                lambda: terminal.raw.count(b"OPENED") > before, "still open"
            )

        # Another key, although the program only looks at it later
        self.assertIn(self.QUESTION, press("\x07x"))
        decline()
        # Only the first request
        react.write_text("$EDITOR prompt.md; $EDITOR prompt.md; echo OPENED $?")
        self.assertIn(self.QUESTION, press("\x07"))
        self.assertEqual(self.count(), 3)
        decline()
        # Too late
        react.write_text("sleep 4; $EDITOR prompt.md; echo OPENED $?")
        self.assertIn(self.QUESTION, press("\x07"))
        decline()
        # Another kind of file. It takes longer until a key counts.
        react.write_text("$EDITOR build.sh; echo OPENED $?")
        warning = press("\x07")
        self.assertIn(
            "Claude unexpectedly opened a file after you pressed Ctrl+G:", warning
        )
        start = time.monotonic()
        terminal.go_on(2)
        terminal.send("y")
        self.assertNotIn("y  open", terminal.text())
        decline()
        self.assertGreater(time.monotonic() - start, 4.5)
        self.assertEqual(self.count(), 3)
        # The terminal is in the middle of something when a request arrives. Its rest ends like the shortcut.
        early = self.main / "early"
        early.write_text("rm early; $EDITOR prompt.md; echo OPENED $?")
        feed, rest = terminal.answers.feed, [b"00/0000/0000\x07"]

        def feed_late(data):
            answer = feed(data)
            return rest.pop() + answer if rest and b"$p" in data else answer

        terminal.answers.feed = feed_late
        self.assertIn(self.QUESTION, press("\x1b]4;0;rgb:00"))
        self.assertEqual(rest, [])
        terminal.answers.feed = feed
        # The agent gets that rest, too, and asks again.
        react.write_text("$EDITOR prompt.md; echo OPENED $?")
        decline()
        terminal.expect("y  open")
        self.assertIn(self.QUESTION, terminal.text())
        decline()
        self.assertEqual(self.count(), 3)
        # Without the shortcut, and then never again except for it
        react.write_text("(sleep 4; $EDITOR prompt.md; echo OPENED $?) &")
        press("\x07")
        terminal.expect(self.KEYS)
        terminal.send("d")
        terminal.wait_for(lambda: "─ hotdesk ─" not in terminal.text(), "still open")
        react.write_text("vim prompt.md; echo OPENED $?; vim a; echo OPENED $?")
        self.assertIsNone(press("\x07"))
        terminal.go_on(2)
        self.assertNotIn("─ hotdesk ─", terminal.text())
        self.assertEqual(self.count(), 4)
        terminal.send("q")
        terminal.wait_for(lambda: "settings same]" in terminal.text(), "no end")

    def test_an_own_editor_in_the_vm(self):
        self.global_file.write_text("[env]\nEDITOR = 'emacs'\n")
        terminal = self.run_script("echo editor $EDITOR")
        terminal.expect("editor emacs")
        terminal.expect_end(0)
        result = run("doctor", cwd=self.main, env=self.host())
        self.assertIn(
            "because of EDITOR in [env]", " ".join(result.stdout.decode().split())
        )
        # This one opens the editor of the user.
        self.global_file.write_text("[env]\nEDITOR = 'nano'\n")
        result = run("doctor", cwd=self.main, env=self.host())
        self.assertNotIn(b"EDITOR in [env]", result.stdout)
        terminal = self.run_script("$EDITOR file; cat file")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("new")


class SessionTest(ConfigurationTest):
    """Sessions that run at the same time. Each test has a cache folder of its own."""

    def setUp(self):
        super().setUp()
        # Short, because sockets are in it.
        self.cache = Path(tempfile.mkdtemp(prefix="s", dir=ROOT))
        (self.cache / "templates").symlink_to(CACHE / "templates")
        self.addCleanup(shutil.rmtree, self.cache)
        self.addCleanup(self.assert_nothing_left, self.cache)
        self.addCleanup(stop_started)
        self.main = self.folder("dev/main")
        # What the list has said last about the addresses for the browser
        self.addresses = {}

    def needs_the_network(self):
        """Skips what other computers could reach."""
        if IS_MAC:
            self.skipTest("macOS could ask the user about it")

    def variables(self):
        return {**super().variables(), "HOTDESK_CACHE_DIR": str(self.cache)}

    def begin(self, *options, cwd=None, command=("shell",)):
        """Returns a session whose program runs, and that waits for a line."""
        script = "echo ready; read -r _"
        process = start(
            *options, *command, "-c", script, cwd=cwd or self.main, env=self.variables()
        )
        self.assertEqual(process.stdout.readline(), b"ready\n", process.stderr)
        return process

    def end(self, process):
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0)

    def list(self):
        """The name, the project and the command of each session. None of them has a port."""
        rows = self.list_with_ports()
        self.assertEqual({row.pop() for row in rows}, {"-"})
        return rows

    def list_with_ports(self):
        result = run("list", cwd=ROOT, env=self.variables())
        self.assertEqual(result.returncode, 0)
        title, *lines = result.stdout.decode().splitlines()
        titles = ["NAME", "PROJECT", "RUNS", "CPU", "MEMORY", "UPTIME", "PORTS"]
        self.assertEqual(title.split(), [*titles, "BROWSER"])
        rows = []
        for line in lines:
            *row, port, address = re.split("  +", line.strip())
            if row:
                *row, cpu, memory, uptime = row
                self.assertRegex(cpu, r"^\d+%$")
                self.assertRegex(memory, r"^[\d.]+[MG]B / [\d.]+[MG]B$")
                self.assertRegex(uptime, r"^\d+ (second|minute)s?$")
                self.addresses[row[0]] = address
                rows.append([*row, port])
            else:
                # Another port of the session before
                rows[-1][-1] += f", {port}"
        total = f"^hotdesk: {len(rows)} sessions use \\d+% CPU and [\\d.]+[MG]B of memory\n$"
        self.assertRegex(result.stderr.decode(), total if len(rows) > 1 else "^$")
        return rows

    def list_for_scripts(self):
        """The sessions by their names"""
        result = run("list", "--json", cwd=ROOT, env=self.variables())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        return {session["name"]: session for session in json.loads(result.stdout)}

    def assert_no_session(self):
        result = run("list", cwd=ROOT, env=self.variables())
        self.assertEqual(
            (result.returncode, result.stdout, result.stderr),
            (0, b"", b"hotdesk: there are no running sessions\n"),
        )
        self.assertEqual(self.list_for_scripts(), {})

    def sessions_in_doctor(self, topic="sessions"):
        """What doctor says about sessions, or about another topic."""
        result = run("doctor", cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        lines = result.stdout.decode().splitlines()
        found = [re.split("  +", line, maxsplit=2) for line in lines]
        return [(line[0], line[2]) for line in found if line[1:2] == [topic]]

    def assert_starts(self, found, expected):
        self.assertEqual(len(found), len(expected), found)
        for (kind, text), (expected_kind, start) in zip(found, expected, strict=True):
            self.assertEqual(kind, expected_kind)
            self.assertTrue(text.startswith(start), text)


class Sessions(SessionTest):
    """The list of the running sessions, and their names."""

    def test_two_sessions_in_one_folder(self):
        self.assert_no_session()
        # Showing nothing creates nothing either.
        self.assertFalse((self.cache / "runs").exists())
        first, second = self.begin(), self.begin()
        path = str(self.main)
        self.assertEqual(
            self.list(), [["main", path, "shell"], ["main-2", path, "shell"]]
        )
        self.end(first)
        self.assertEqual(self.list(), [["main-2", path, "shell"]])
        # The number of a session that has ended is not used again while others run.
        third = self.begin()
        self.assertEqual([row[0] for row in self.list()], ["main-2", "main-3"])
        self.end(second)
        self.end(third)
        self.assert_no_session()

    def test_the_same_name_in_another_folder(self):
        other = self.folder("Other/Main")
        sessions = self.begin(), self.begin(cwd=other)
        names = {row[0]: row[1] for row in self.list()}
        self.assertEqual(names, {"main": str(self.main), "main-2": str(other)})
        for session in sessions:
            self.end(session)

    def test_sessions_that_start_at_once(self):
        sessions = [
            start(
                *("shell", "-c", "echo ready; read -r _"),
                cwd=self.main,
                env=self.variables(),
            )
            for _ in range(3)
        ]
        for session in sessions:
            self.assertEqual(session.stdout.readline(), b"ready\n")
        self.assertEqual({row[0] for row in self.list()}, {"main", "main-2", "main-3"})
        for session in sessions:
            self.end(session)

    def test_a_chosen_name(self):
        session = self.begin("--name", "fix-login")
        self.assertEqual(self.list()[0][0], "fix-login")
        other = self.folder("other")
        options = ("--name", "fix-login", "shell", "-c", "echo started")
        result = run(*options, cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertEqual(
            result.stderr.decode(),
            f"hotdesk: the name 'fix-login' is in use by a session in {self.main}\n",
        )
        self.end(session)
        # It is free again.
        result = run(*options, cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"started\n"))
        result = run("--name", "Fix", "shell", cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        self.assertIn(b"lowercase letters", result.stderr)

    def test_a_killed_hotdesk_is_no_session(self):
        killed = self.begin()
        killed.kill()
        killed.wait()
        before = sorted(self.cache.rglob("*"))
        self.assert_no_session()
        self.assertEqual(sorted(self.cache.rglob("*")), before)
        self.end(session := self.begin("--name", "main"))
        self.assertEqual(session.returncode, 0)
        killed.communicate(timeout=TIMEOUT)

    def test_doctor_explains_what_is_left(self):
        session, killed = self.begin(), self.begin()
        self.assertEqual(self.sessions_in_doctor(), [])
        killed.kill()
        killed.wait()
        who = f"the hotdesk of the session 'main-2' in {self.main} was killed"
        files = [("info", f"{who} or has crashed, and left files behind")]
        # The VM ends by itself, but it can take a moment.
        wait_until(
            lambda: [kind for kind, _ in self.sessions_in_doctor()] == ["info"],
            "no hint",
        )
        self.assert_starts(self.sessions_in_doctor(), files)
        killed.communicate(timeout=TIMEOUT)

        self.end(self.begin())
        self.assertEqual(self.sessions_in_doctor(), [])
        self.end(session)

    def test_while_docker_images_are_saved(self):
        script = f"""{Docker.PREPARE}
            printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/fstrim > /dev/null
            sudo chmod +x /usr/local/bin/fstrim
            echo ready; read -r _
        """
        command = ("--docker", "shell", "-ec", script)
        process = start(*command, cwd=self.main, env=self.variables())
        self.assertEqual(process.stdout.readline(), b"ready\n")
        process.stdin.write(b"\n")
        process.stdin.flush()
        self.assertRegex(process.line(), SAVING)
        self.assertEqual(self.list(), [["main", str(self.main), "shell"]])
        self.assertEqual(self.sessions_in_doctor(), [])
        process.kill()
        process.wait()
        self.assert_no_session()
        # The VM ends by itself, and doctor does not mention what is just changing.
        wait_until(lambda: len(self.sessions_in_doctor()) == 1, "no hint")
        # Nothing was saved, and the next start removes the rest.
        result = run(
            *("--docker", "shell", "-c", "docker images -q | wc -l"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual((result.stdout, result.stderr), (b"0\n", b""))
        self.assertEqual(self.sessions_in_doctor(), [])
        self.assertEqual(runs(self.cache), [])
        process.communicate(timeout=TIMEOUT)

    def test_a_vm_without_hotdesk_ends_with_the_next_start(self):
        killed = self.begin()
        killed.kill()
        killed.wait()
        self.end(self.begin())
        self.assertEqual(self.sessions_in_doctor(), [])
        self.assertEqual(processes(self.cache), [])
        killed.communicate(timeout=TIMEOUT)

    STUCK = "the system cannot end the VM's process"

    def test_a_vm_that_cannot_be_ended(self):
        self.leave_a_stuck_vm("end")

    @manual("a change of how a VM is ended, or of what is said about one that is left")
    def test_a_vm_that_can_never_be_ended(self):
        self.leave_a_stuck_vm("start", "end", "crash")

    def leave_a_stuck_vm(self, *cases):
        """At these moments of a session"""
        tools, end = self.tools_with_a_stuck_vm()
        stuck = {**self.variables(), "HOTDESK_TOOLS": str(tools)}
        script = "echo ready; read -r _"
        for case in cases:
            with self.subTest(case):
                process = start("shell", "-c", script, cwd=self.main, env=stuck)
                if case == "start":
                    wait_until((self.root / "left").exists, "no VM")
                    begin = time.monotonic()
                    process.send_signal(signal.SIGINT)
                    status = -signal.SIGINT
                else:
                    self.assertEqual(process.stdout.readline(), b"ready\n")
                    begin = time.monotonic()
                    if case == "crash":
                        process.kill()
                    status = -signal.SIGKILL if case == "crash" else 0
                if case == "crash":
                    process.wait()
                    # Nobody has tried to end this VM yet.
                    result = run(
                        "shell", "-c", "true", cwd=self.main, env=self.variables()
                    )
                    self.assertEqual(result.returncode, 0)
                    message = result.stderr.decode()
                    process.communicate(timeout=TIMEOUT)
                else:
                    message = process.communicate(b"\n", timeout=TIMEOUT)[1].decode()
                self.assertLess(time.monotonic() - begin, 10)
                self.assertEqual(process.returncode, status)
                self.assertEqual(message.count(self.STUCK), 1, message)
                self.assertEqual(message.count("\n"), 1, message)

                self.assert_no_session()
                who = f"the VM of the session 'main' in {self.main} was killed, but"
                found = self.sessions_in_doctor()
                self.assert_starts(found, [("warning", who)])
                self.assertIn(f"delete {runs(self.cache)[0]} yourself", found[0][1])
                # The next one neither waits nor uses the folder.
                begin = time.monotonic()
                session = self.begin()
                self.assertLess(time.monotonic() - begin, 4)
                self.assertEqual(self.list()[0][0], "main")
                self.assertEqual(len(runs(self.cache)), 2)
                _, message = session.communicate(b"\n", timeout=TIMEOUT)
                self.assertEqual((session.returncode, message), (0, b""))
                self.assertEqual(len(runs(self.cache)), 1)

                # It ends late.
                end()
                self.end(self.begin())
                self.assertEqual(runs(self.cache), [])
                self.assertEqual(self.sessions_in_doctor(), [])

    def test_doctor_shows_names_on_one_line(self):
        folder = self.cache / "runs/1"
        folder.mkdir(parents=True)
        (folder / "lock").write_text("")
        description = {"name": "a", "project": "/a\nok", "runs": "shell", "since": 1}
        (folder / "session.json").write_text(json.dumps(description))
        who = "the hotdesk of the session 'a' in /a\\nok was killed"
        self.assert_starts(self.sessions_in_doctor(), [("info", who)])
        shutil.rmtree(folder)

    def test_a_session_of_an_older_version(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        (run_folder / "session.json").unlink()
        self.assert_no_session()
        self.assert_starts(self.sessions_in_doctor(), [("info", "a session runs that")])
        self.end(session)

    def test_what_the_vms_use(self):
        # Random, because the system could compress anything else.
        script = """
            echo ready; read -r _
            head -c 400M /dev/urandom > /dev/shm/file; while :; do :; done & busy=$!
            read -r _; kill $busy
        """
        options = {"busy": (), "idle": ("--memory", "1536M")}
        sessions = {}
        for name, more in options.items():
            process = start(
                *("--name", name, *more, "shell", "-c", script),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertEqual(process.stdout.readline(), b"ready\n", process.stderr)
            sessions[name] = process

        def cpu(name):
            return self.list_for_scripts()[name]["cpu_percent"]

        def memory(sessions):
            return {name: one["memory_bytes"] >> 20 for name, one in sessions.items()}

        # What the system does at its start takes a moment.
        wait_until(lambda: max(cpu("busy"), cpu("idle")) < 40, "never idle")
        before = memory(self.list_for_scripts())
        sessions["busy"].stdin.write(b"\n")
        sessions["busy"].stdin.flush()

        def has_grown():
            return memory(self.list_for_scripts())["busy"] >= before["busy"] + 350

        wait_until(has_grown, "the memory does not grow")
        wait_until(lambda: cpu("busy") > 60, "never busy")
        wait_until(lambda: cpu("idle") < 40, "both are busy")
        listed = self.list_for_scripts()
        after = memory(listed)
        self.assertLess(after["idle"], before["idle"] + 200)
        # The process needs some for itself.
        self.assertLess(after["busy"], 2048 + 256)
        limits = {name: one["memory_limit_bytes"] for name, one in listed.items()}
        self.assertEqual(limits, {"busy": 2 << 30, "idle": 1536 << 20})

        shown = run("list", cwd=ROOT, env=self.variables()).stdout.decode()
        self.assertRegex(shown, r"\nbusy .*% +[\d.]+[MG]B / 2GB ")
        self.assertRegex(shown, r"\nidle .*% +[\d.]+[MG]B / 1.5GB ")
        sessions["busy"].stdin.write(b"\n")
        for session in sessions.values():
            # The other one has two lines to read.
            _, errors = session.communicate(b"\n\n", timeout=TIMEOUT)
            self.assertEqual((session.returncode, errors), (0, b""))

    def test_the_list_for_scripts(self):
        begin = time.time()
        port, other = free_ports(2)
        self.file.write_text(f"[ports]\na = {port}\nb = {other}")
        session = self.begin()
        found = self.list_for_scripts()["main"]
        self.assertGreater(found.pop("memory_bytes"), 50 << 20)
        self.assertGreaterEqual(found.pop("cpu_percent"), 0)
        started = datetime.fromisoformat(found.pop("started")).timestamp()
        self.assertTrue(int(begin) <= started <= time.time(), started)

        def describe(port):
            return {
                "vm_port": port,
                "host_port": port,
                "host_address": "127.0.0.1",
                "url": f"http://main.localhost:{port}",
            }

        expected = {
            "name": "main",
            "project": str(self.main),
            "runs": "shell",
            "memory_limit_bytes": 2 << 30,
        }
        ports = sorted(found.pop("ports"), key=lambda one: one["vm_port"])
        self.assertEqual(ports, [describe(one) for one in sorted((port, other))])
        self.assertEqual(found, expected)
        # Each of them has a line for people.
        (row,) = self.list_with_ports()
        self.assertEqual(set(row[3].split(", ")), {str(port), str(other)})

        # An older version does not say how much memory the VM can use, and one that does not answer has unknown ports.
        file = runs(self.cache)[0] / "session.json"
        description = json.loads(file.read_text())
        del description["memory_mib"]
        file.write_text(json.dumps(description))
        session.send_signal(signal.SIGSTOP)
        try:
            found = self.list_for_scripts()["main"]
            shown = run("list", cwd=ROOT, env=self.variables()).stdout.decode()
        finally:
            session.send_signal(signal.SIGCONT)
        self.assertIsNone(found["memory_limit_bytes"])
        self.assertIsNone(found["ports"])
        self.assertGreater(found["memory_bytes"], 50 << 20)
        self.assertIsNotNone(found["cpu_percent"])
        self.assertRegex(
            shown, r"\d+% +[\d.]+[MG]B / \? +\d+ (second|minute)s? +\? +\?\n$"
        )
        self.end(session)

    def test_a_run_that_cannot_be_read(self):
        runs_folder = self.cache / "runs"
        runs_folder.mkdir()
        (runs_folder / "1").write_text("")
        closed = runs_folder / "2"
        closed.mkdir(mode=0)
        self.addCleanup(closed.rmdir)
        self.addCleanup((runs_folder / "1").unlink)
        session = self.begin()
        result = run("list", cwd=ROOT, env=self.variables())
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout.decode().splitlines()[1].split()[0], "main")
        message = result.stderr.decode()
        self.assertTrue(message.startswith(f"hotdesk: cannot read {closed}: "), message)
        self.assertEqual(message.count("\n"), 1)
        result = run("list", "--json", cwd=ROOT, env=self.variables())
        self.assertEqual((result.returncode, result.stderr.decode()), (0, message))
        self.assertEqual(json.loads(result.stdout)[0]["name"], "main")
        self.assert_starts(
            self.sessions_in_doctor(), [("warning", f"cannot read {closed}: ")]
        )
        self.end(session)

    def test_the_list_does_not_wait(self):
        session = self.begin()
        with open(self.cache / "runs/lock") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertEqual(self.list()[0][0], "main")
        self.end(session)

    def test_arguments_are_never_shown(self):
        script = "echo ready; read -r _"
        process = start(
            *("shell", "-c", script, "the-secret"), cwd=self.main, env=self.variables()
        )
        self.assertEqual(process.stdout.readline(), b"ready\n")
        self.assertNotIn("the-secret", str(self.list()))
        for file in runs(self.cache)[0].glob("*.json"):
            self.assertNotIn("the-secret", file.read_text())
        self.end(process)

    def test_the_vm_cannot_see_the_list(self):
        script = "sudo find / -xdev -name session.json; sudo grep -c runs /proc/mounts"
        result = run("shell", "-c", script, cwd=self.main, env=self.variables())
        self.assertEqual(result.stdout, b"0\n")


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


def own_address():
    """The address that other computers use for this one. Without a network, there is none."""
    # This sends nothing.
    with (
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe,
        suppress(OSError),
    ):
        probe.connect(("192.0.2.1", 9))
        return probe.getsockname()[0]
    return None


class Ports(SessionTest):
    """Ports of the VM on this computer."""

    def free(self):
        """A port that nothing uses."""
        return free_ports(1)[0]

    def takes(self, address, port=0):
        """A program of the user that has this address. Returns it with its port."""
        family = socket.AF_INET6 if ":" in address else socket.AF_INET
        if IS_MAC and address in ("0.0.0.0", "::"):
            # It does not listen, because macOS could ask the user about that. The port is taken anyway.
            server = socket.socket(family)
            self.addCleanup(server.close)
            server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            server.bind((address, port))
        else:
            server = socket.create_server((address, port), family=family)
            self.addCleanup(server.close)
        return server, server.getsockname()[1]

    def is_open(self, port):
        """Whether somebody listens, on both addresses or on none."""
        found = set()
        for address in "127.0.0.1", "::1":
            try:
                socket.create_connection((address, port), timeout=TIMEOUT).close()
                found.add(True)
            except ConnectionRefusedError:
                found.add(False)
        self.assertEqual(len(found), 1)
        return found.pop()

    def forward(self, *arguments, cwd=None):
        """Starts the command, and returns it with what it says at first."""
        process = start(
            "forward", *arguments, cwd=cwd or self.main, env=self.variables()
        )
        return process, process.line()

    def refused(self, *arguments, cwd=None):
        """What the command says that does not succeed."""
        result = run("forward", *arguments, cwd=cwd or self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        return result.stderr.decode()

    def ports(self):
        """What the list says about the ports of each session."""
        return {row[0]: row[3] for row in self.list_with_ports()}

    def test_ports_in_the_configuration(self):
        port, off = self.free(), self.free()
        self.global_file.write_text(f"[ports]\nweb = {port}\noff = {off}")
        self.file.write_text(f"[ports]\noff = false\nagain = {port}")
        shown = run("config", cwd=self.main, env=self.variables()).stdout.decode()
        self.assertIn(f"web = {port}  # {self.global_file}\n", shown)
        self.assertIn(f"off = false  # {self.file}\n", shown)
        self.assertFalse(self.is_open(port))

        first = self.begin()
        self.assertEqual(self.ports(), {"main": str(port)})
        self.assertTrue(self.is_open(port))
        self.assertFalse(self.is_open(off))
        # Not under the address that other computers use
        if address := own_address():
            # macOS does not answer at all.
            with self.assertRaises((ConnectionRefusedError, TimeoutError)):
                socket.create_connection((address, port), timeout=2).close()
        # The next one cannot have the same.
        second = self.begin()
        other = self.ports()["main-2"]
        self.assertRegex(other, rf"^\d+:{port}$")
        other = int(other.split(":")[0])
        self.assertTrue(self.is_open(other))
        ((status, text),) = self.sessions_in_doctor("ports")
        self.assertEqual(status, "info")
        self.assertRegex(text, rf"^port {port} .* is used by the session 'main'\. ")

        output, errors = second.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((second.returncode, output), (0, b""))
        self.assertEqual(
            errors.decode(),
            f"hotdesk: port {port} of this computer is not available, "
            f"so port {port} of the VM is available as "
            f"localhost:{other}, and for browsers as http://main-2.localhost:{other}. "
            "'hotdesk list' shows the ports of all sessions\n",
        )
        self.assertFalse(self.is_open(other))
        self.assertTrue(self.is_open(port))
        _, errors = first.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((first.returncode, errors), (0, b""))
        self.assertFalse(self.is_open(port))

    def test_programs_of_the_user_keep_their_ports(self):
        for address in "127.0.0.1", "::1", "0.0.0.0", "::":
            with self.subTest(address):
                server, port = self.takes(address)
                self.file.write_text(f"[ports]\nweb = {port}")
                ((status, text),) = self.sessions_in_doctor("ports")
                self.assertEqual(status, "info")
                self.assertIn("is used by another program", text)
                session = self.begin()
                self.assertNotEqual(self.ports()["main"], str(port))
                message = f"hotdesk: port {port} is in use on this computer\n"
                self.assertEqual(self.refused(f"{port}:1"), message)
                self.end(session)
                server.close()
        # Also a program that starts later cannot get half of a port.
        self.file.write_text(f"[ports]\nweb = {port}")
        session = self.begin()
        self.assertEqual(self.ports()["main"], str(port))
        for address in "127.0.0.1", "::1", "0.0.0.0", "::":
            with self.subTest(later=address), self.assertRaises(OSError) as caught:
                self.takes(address, port)
            self.assertEqual(caught.exception.errno, errno.EADDRINUSE)
        self.end(session)
        self.takes("0.0.0.0", port)

    def needs_rights(self):
        with suppress(PermissionError):
            socket.create_server(("127.0.0.1", 81)).close()
            self.skipTest("this computer allows it")

    def test_a_port_that_needs_rights(self):
        self.needs_rights()
        self.file.write_text("[ports]\nweb = 81")
        ((status, text),) = self.sessions_in_doctor("ports")
        self.assertEqual(status, "info")
        self.assertIn("needs special rights", text)
        session = self.begin()
        found = self.ports()["main"]
        self.assertRegex(found, r"^\d+:81$")
        other = found.split(":")[0]
        self.assertTrue(self.is_open(int(other)))
        self.assertIn("'hotdesk forward 8081:3000'", self.refused("81:3000"))
        # It fails before anything is open.
        message = self.refused("0.0.0.0:81:3000")
        self.assertIn("'hotdesk forward 0.0.0.0:8081:3000'", message)
        _, errors = session.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(session.returncode, 0)
        self.assertEqual(
            errors.decode(),
            "hotdesk: port 81 of this computer is in use, or needs special rights, so port 81 of the VM is available as "
            f"localhost:{other}, and for browsers as http://main.localhost:{other}. "
            "'hotdesk list' shows the ports of all sessions\n",
        )

    def test_forward_until_ctrl_c(self):
        # Otherwise, each folder is a project of its own.
        self.git("init", cwd=self.main)
        session = self.begin()
        port = self.free()
        command, text = self.forward(str(port), cwd=self.folder("dev/main/deep/in it"))
        self.assertEqual(
            text,
            f"hotdesk: port {port} of the session 'main' is available as localhost:{port}, "
            f"and for browsers as http://main.localhost:{port}. Ctrl-C ends this\n",
        )
        self.assertTrue(self.is_open(port))
        self.assertEqual(self.ports(), {"main": str(port)})
        # Once more changes nothing, also when only one of them is left.
        again, same = self.forward(str(port))
        self.assertEqual(same, text)
        self.assertEqual(self.ports(), {"main": str(port)})
        again.send_signal(signal.SIGINT)
        again.communicate(timeout=TIMEOUT)
        self.assertTrue(self.is_open(port))

        command.send_signal(signal.SIGINT)
        command.communicate(timeout=TIMEOUT)
        self.assertEqual(command.returncode, -signal.SIGINT)
        wait_until(lambda: self.ports() == {"main": "-"}, "still open")
        self.assertFalse(self.is_open(port))
        # Also if nothing can end in an orderly way
        command, text = self.forward(f"{port}:80")
        address = f"http://main.localhost:{port}"
        self.assertIn(
            f" as localhost:{port}, and for browsers as {address}. Ctrl-C", text
        )
        self.assertEqual(self.ports(), {"main": f"{port}:80"})
        command.kill()
        command.communicate(timeout=TIMEOUT)
        wait_until(lambda: self.ports() == {"main": "-"}, "still open")
        self.end(session)

    def test_forward_ends_with_the_session(self):
        for end in self.end, lambda session: (session.kill(), session.communicate()):
            session = self.begin()
            port = self.free()
            command, _ = self.forward(str(port))
            end(session)
            output, errors = command.communicate(timeout=TIMEOUT)
            self.assertEqual((command.returncode, output), (0, b""))
            self.assertIn(b"hotdesk: the session '", errors)
            self.assertIn(b"' has ended\n", errors)
            self.assertFalse(self.is_open(port))
        self.end(self.begin())

    def test_forward_needs_one_session(self):
        port = str(self.free())
        other = self.folder("other")
        self.assertRegex(
            self.refused(port), "^hotdesk: no session of .*/main is running"
        )
        self.assertIn("no other one runs either", self.refused("--vm", "main", port))
        first, second = self.begin(), self.begin()
        self.assertEqual(
            self.refused(port),
            "hotdesk: several sessions of this project are running, and --vm chooses one of them: "
            "main, main-2\n",
        )
        self.assertRegex(
            self.refused(port, cwd=other), "^hotdesk: no session of .*/other is running"
        )
        self.assertEqual(
            self.refused("--vm", "wrong", port),
            "hotdesk: there is no session 'wrong'. Running are: main, main-2\n",
        )
        command, text = self.forward("--vm", "main-2", port, cwd=other)
        self.assertIn("of the session 'main-2'", text)
        self.assertEqual(self.ports(), {"main": "-", "main-2": port})
        # The other one gets another one.
        next_one, text = self.forward(port, "--vm", "main")
        found = self.ports()["main"]
        self.assertRegex(found, rf"^\d+:{port}$")
        address = f"http://main.localhost:{found.split(':')[0]}"
        self.assertIn(
            f", not as localhost:{port}, which the session 'main-2' uses, "
            f"and for browsers as {address}. ",
            text,
        )
        for process in command, next_one:
            process.terminate()
            process.communicate(timeout=TIMEOUT)

        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "cache": self.cache,
        }
        with Terminal("forward", port, cwd=self.main, **variables) as terminal:
            terminal.expect("Which one?\n  1  main\n  2  main-2\nNumber:")
            terminal.send("2\r")
            terminal.expect("of the session 'main-2'")
            # With the line break, which the screen does not show. Otherwise, the end lands in the same line.
            message = b"Ctrl-C ends this\r\n"
            terminal.wait_for(lambda: message in terminal.raw, "no line break")
            terminal.send("\x03")
            terminal.expect_end(130)
        self.end(first)
        self.end(second)

    def test_a_session_that_ends_during_the_question(self):
        first, second = self.begin(), self.begin()
        folders = sorted(runs(self.cache))
        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "cache": self.cache,
        }
        port = str(self.free())
        with Terminal("forward", port, cwd=self.main, **variables) as terminal:
            terminal.expect("Which one?\n  1  main\n  2  main-2\nNumber:")
            self.end(first)
            # Another project gets the same name, and the folder of the first one.
            other = self.begin("--name", "main", cwd=self.folder("other"))
            self.assertEqual(sorted(runs(self.cache)), folders)
            terminal.send("1\r")
            terminal.expect("the session 'main' has ended")
            terminal.expect_end(1)
        self.assertEqual(self.ports(), {"main": "-", "main-2": "-"})
        self.end(second)
        self.end(other)

    def test_an_address_needs_the_command(self):
        """The warning, the list and what is refused. Nothing listens in the VM."""
        port = str(self.free())
        session = self.begin()
        for wrong in f"0.0.0.0:{port}", f"[::]:{port}:{port}", f"a.org:{port}:{port}":
            result = run("forward", wrong, cwd=self.main, env=self.variables())
            self.assertEqual((result.returncode, result.stdout), (2, b""), wrong)
        # Nobody has this address, which is only for documentation.
        self.assertEqual(
            self.refused(f"192.0.2.1:{port}:{port}"),
            "hotdesk: this computer does not have the address 192.0.2.1\n",
        )
        self.assertFalse(self.is_open(port))

        # These mean the same, so there is no warning.
        for address in "localhost", "127.0.0.1":
            command, text = self.forward(f"{address}:{port}:{port}")
            self.assertIn(f"is available as localhost:{port}, ", text)
            self.assertEqual(self.ports(), {"main": port})
            # It stays as it is, whoever else asks.
            message = self.refused(f"0.0.0.0:{port}:{port}")
            self.assertIn("only for this computer", message)
            self.assertRegex(
                message, rf"'hotdesk forward 0\.0\.0\.0:\d+:{port}' chooses"
            )
            self.assertEqual(self.ports(), {"main": port})
            command.terminate()
            command.communicate(timeout=TIMEOUT)
            wait_until(lambda: self.ports() == {"main": "-"}, "still open")

        with self.subTest("open to the network"):
            self.needs_the_network()
            wide = f"0.0.0.0:{port}:{port}"
            command, text = self.forward(wide)
            self.assertEqual(
                text,
                "hotdesk: anyone on the network can use this server in the VM now, "
                f"with port {port} on all IPv4 addresses of this computer\n",
            )
            self.assertIn(f"is available as localhost:{port}, ", command.line())
            self.assertEqual(self.ports(), {"main": wide})
            message = self.refused(f"{port}:{port}")
            self.assertIn("under the address 0.0.0.0", message)
            command.terminate()
            command.communicate(timeout=TIMEOUT)
            wait_until(lambda: self.ports() == {"main": "-"}, "still open")
            self.assertFalse(self.is_open(port))
        self.end(session)

        self.file.write_text(f'[ports]\nweb = "0.0.0.0:{port}:{port}"')
        result = run("shell", "-c", "true", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 1)
        self.assertFalse(self.is_open(port))

    def test_a_session_that_does_not_answer(self):
        session = self.begin()
        session.send_signal(signal.SIGSTOP)
        try:
            self.assertEqual(self.ports(), {"main": "?"})
            self.assertEqual(
                self.refused("3000"), "hotdesk: the session 'main' does not answer\n"
            )
            who = f"the session 'main' in {self.main} runs, but does not answer"
            self.assert_starts(self.sessions_in_doctor(), [("warning", who)])
        finally:
            session.send_signal(signal.SIGCONT)
        self.assertEqual(self.ports(), {"main": "-"})
        self.end(session)

    def test_a_session_of_another_version(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        control = run_folder / "ctl.sock"
        control.unlink()
        self.assertEqual(self.ports(), {"main": "-"})
        self.assertIn("it runs with an older hotdesk", self.refused("3000"))
        self.assertEqual(self.sessions_in_doctor(), [])

        def answer(server):
            for _ in range(3):
                client = server.accept()[0]
                client.makefile("r").readline()
                client.sendall(b'{"version":2,"something":"else"}\n')
                client.close()

        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(control))
            server.listen()
            thread = threading.Thread(target=answer, args=(server,))
            thread.start()
            self.assertEqual(self.ports(), {"main": "?"})
            self.assertIn("another version of hotdesk", self.refused("3000"))
            self.assertEqual(self.sessions_in_doctor(), [])
            thread.join(TIMEOUT)
        self.end(session)

    def test_only_the_user_reaches_a_session(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        self.assertTrue((run_folder / "ctl.sock").is_socket())
        for folder in run_folder, run_folder.parent:
            self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
        self.end(session)
        # No VM can get the folder.
        for folder in self.cache, self.cache / "runs":
            result = run(
                *("--add-dir", str(folder), "shell", "-c", "true"),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"hotdesk keeps its own data", result.stderr)


class ServerTest(SessionTest):
    """Sessions with servers."""

    # Answers a connection, whose first line says what to do. The connection is its input and output.
    SERVER = """
        cat > /tmp/server <<'END'
#!/bin/bash
read -r what size
case $what in
    name) cat /tmp/name ;;
    send) yes 0123456789 | head -c "$size" ;;
    endless) exec yes endless ;;
    hash) sha256sum | cut -c 1-64 ;;
    echo) cat ;;
    reset) perl -MSocket -e '
        setsockopt(STDOUT, SOL_SOCKET, SO_LINGER, pack("ii", 1, 0)) or die;
        print "x" x 100000' ;;
esac
END
        chmod +x /tmp/server
        serve() {
            # Otherwise, the session would wait for its output.
            socat "$2-LISTEN:$1,fork,reuseaddr,backlog=1000$3" EXEC:/tmp/server,nofork \\
                < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
        }
    """

    def free(self, count):
        """Ports that nothing uses."""
        return free_ports(count)

    def configure(self, *ports):
        lines = [f"p{port} = {port}\n" for port in ports]
        self.file.write_text("[ports]\n" + "".join(lines))

    def serve(self, script, *ports, options=()):
        """A session that runs a script with these arguments, and waits for a line."""
        script = f"{self.SERVER}\n{script}\necho ready; read -r _"
        process = start(
            *(*options, "shell", "-c", script, "sh", *map(str, ports)),
            cwd=self.main,
            env=self.variables(),
        )
        line = process.stdout.readline()
        if line != b"ready\n":
            self.fail(process.communicate(b"\n", timeout=TIMEOUT))
        return process

    def connect(self, port, address="127.0.0.1"):
        try:
            client = socket.create_connection((address, port), timeout=TIMEOUT)
        except ConnectionRefusedError as error:
            error.add_note(str(self.list_with_ports()))
            raise
        self.addCleanup(client.close)
        return client

    def read(self, client):
        """Everything until the end. Fails after a reset."""
        found = bytearray()
        while data := client.recv(1 << 20):
            found += data
        return bytes(found)

    def ask(self, port, question, data=b"", address="127.0.0.1"):
        """Finishes the question before it reads the answer."""
        with self.connect(port, address) as client:
            client.sendall(f"{question}\n".encode())
            sender = threading.Thread(
                target=lambda: (client.sendall(data), client.shutdown(socket.SHUT_WR))
            )
            sender.start()
            answer = self.read(client)
            sender.join()
            return answer


class PortsWithServers(ServerTest):
    """Servers in the VM that programs on this computer use."""

    def test_a_server_can_use_any_address(self):
        ports = self.free(4)
        self.configure(*ports)
        session = self.serve(
            """
            serve "$1" TCP4 ,bind=127.0.0.1
            serve "$2" TCP6 ',bind=[::1]'
            serve "$3" TCP4
            serve "$4" TCP6 ,ipv6only=0
            """,
            *ports,
        )
        for port in ports:
            for address in "127.0.0.1", "::1":
                with self.subTest(position=ports.index(port), address=address):
                    self.assertEqual(self.ask(port, "echo", b"hi", address), b"hi")
        self.end(session)

    def test_a_server_that_others_can_reach(self):
        self.needs_the_network()
        (inside, wide, one) = self.free(3)
        session = self.serve('serve "$1" TCP4 ,bind=127.0.0.1', inside)
        own = own_address()
        for address, port in ("0.0.0.0", wide), (own, one):
            # Without a network, only one of them is possible.
            if not address:
                continue
            command = start(
                *("forward", f"{address}:{port}:{inside}"),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertIn("anyone on the network", command.line())
            self.assertIn(f"localhost:{port}", command.line())
            for reached in filter(None, ("127.0.0.1", "::1", own)):
                with self.subTest(address=address, reached=reached):
                    self.assertEqual(self.ask(port, "echo", b"hi", reached), b"hi")
            command.terminate()
            command.communicate(timeout=TIMEOUT)
        self.end(session)

    def test_a_server_that_starts_later(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('echo ready; read -r _; serve "$1" TCP4', port)
        begin = time.monotonic()
        for _ in range(3):
            # An empty answer would look as if the server had sent it.
            with self.assertRaises(ConnectionResetError):
                self.connect(port).recv(100)
        self.assertLess(time.monotonic() - begin, 5)
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
        self.end(session)

    def test_everything_arrives(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        size = 20_000_000
        expected = (b"0123456789\n" * (size // 11 + 1))[:size]
        for _ in range(3):
            # The client has finished, and the server closes the connection right after the last byte.
            self.assertEqual(self.ask(port, f"send {size}") == expected, True)
        data = os.urandom(size)
        found = self.ask(port, "hash", data).decode().strip()
        self.assertEqual(found, hashlib.sha256(data).hexdigest())
        # Both directions are busy at the same time.
        self.assertEqual(self.ask(port, "echo", data) == data, True)
        self.end(session)

    def test_an_answer_that_is_cut_off_is_an_error(self):
        (port, chosen) = self.free(2)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        with self.assertRaises(ConnectionResetError):
            self.ask(port, "reset")

        command = start(
            "forward", f"{chosen}:{port}", cwd=self.main, env=self.variables()
        )
        self.assertIn(f"localhost:{chosen}", command.line())

        def download(host):
            client = self.connect(host)
            client.sendall(b"endless\n")
            self.assertNotEqual(client.recv(100), b"")
            return client

        def read_slowly(client):
            while client.recv(1 << 20):
                time.sleep(0.001)

        def downloads(host):
            """One that is read fast, one slowly, and one not at all"""
            fast = pool.submit(self.read, download(host))
            return fast, pool.submit(read_slowly, download(host)), download(host)

        def assert_cut_off(fast, slow, waiting):
            for reader in fast, slow:
                with self.assertRaises(ConnectionResetError):
                    reader.result(TIMEOUT)
            # If the buffer of a client is full, macOS can lose the reset, no matter which program sends it. The client
            # then waits until it gives up. At least, it never looks like a normal end.
            waiting.settimeout(3)
            errors = (
                (ConnectionResetError, TimeoutError) if IS_MAC else ConnectionResetError
            )
            with self.assertRaises(errors):
                self.read(waiting)

        with ThreadPoolExecutor() as pool:
            clients = downloads(chosen)
            command.send_signal(signal.SIGINT)
            command.communicate(timeout=TIMEOUT)
            assert_cut_off(*clients)

            # Now the session ends.
            clients = downloads(port)
            begin = time.monotonic()
            self.end(session)
            self.assertLess(time.monotonic() - begin, 5)
            assert_cut_off(*clients)

    def test_downloads_that_nobody_reads(self):
        """Like a paused one in a browser. Nothing else may notice them."""
        (port,) = self.free(1)
        self.configure(port)
        here = socket.create_server(("127.0.0.1", 0))
        here.settimeout(TIMEOUT)
        self.addCleanup(here.close)
        session = self.serve(
            """
            serve "$1" TCP4
            while echo ready; read -r _; do
                curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY" "http://localhost:$2/"
            done
            """,
            port,
            here.getsockname()[1],
        )
        clients = []
        for count in 1, 20, 150:
            while len(clients) < count:
                clients.append(self.connect(port))
                clients[-1].sendall(b"endless\n")
                self.assertNotEqual(clients[-1].recv(100), b"")
            # Until everything on the way is full
            time.sleep(1)
            with self.subTest(count=count):
                begin = time.monotonic()
                self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
                # The proxy, and SSH
                session.stdin.write(b"\n")
                session.stdin.flush()
                with here.accept()[0] as client:
                    client.recv(1000)
                    client.sendall(b"HTTP/1.0 200 OK\r\n\r\nfrom the host\n")
                self.assertEqual(session.stdout.readline(), b"from the host\n")
                self.assertEqual(session.stdout.readline(), b"ready\n")
                self.assertLess(time.monotonic() - begin, 5)
            # It continues where it stopped. If much more than 60 are paused, macOS can take a while until it passes on
            # their data again.
            if count == 20:
                found = bytearray()
                while len(found) < 20_000_000:
                    found += clients[0].recv(1 << 20)
                self.assertEqual(set(found), set(b"endless\n"))
        begin = time.monotonic()
        session.terminate()
        session.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 5)

    def test_a_program_in_the_vm_sees_the_end(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve(
            """
            serve "$1" TCP4
            echo ready; read -r _
            pgrep -x yes > /dev/null || echo it does not run
            echo ready; read -r _
            for _ in $(seq 500); do pgrep -x yes > /dev/null || break; sleep 0.01; done
            pgrep -x yes || true
            """,
            port,
        )
        client = self.connect(port)
        client.sendall(b"endless\n")
        client.recv(100)
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        client.close()
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        self.end(session)

    def test_a_long_connection(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        client = self.connect(port)
        client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        client.sendall(b"echo\n")
        for pause in 0, 1, 3:
            time.sleep(pause)
            begin = time.monotonic()
            for number in range(200):
                message = b"%03d" % number
                client.sendall(message)
                self.assertEqual(client.recv(100), message)
            # Small messages do not wait for others.
            self.assertLess(time.monotonic() - begin, 4)
        client.shutdown(socket.SHUT_WR)
        self.assertEqual(self.read(client), b"")
        self.end(session)

    def test_many_connections(self):
        (port,) = self.free(1)
        self.configure(port)
        here = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(here.close)
        session = self.serve(
            """
            serve "$1" TCP4
            echo ready; read -r _
            curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY" "http://localhost:$2/"
            """,
            port,
            here.getsockname()[1],
        )
        data = os.urandom(5000)
        # 200 have a place, and the others wait. macOS lets only 128 wait, and resets further ones.
        with ThreadPoolExecutor(300) as pool:
            answers = pool.map(lambda _: self.ask(port, "echo", data), range(300))
            self.assertEqual({answer == data for answer in answers}, {True})

        # All places are taken, which does not affect the network of the VM.
        clients = [self.connect(port) for _ in range(200)]
        for client in clients:
            client.sendall(b"echo\nhi")
        for client in clients:
            self.assertEqual(client.recv(100), b"hi")
        further = self.connect(port)
        further.sendall(b"echo\nhi")
        further.settimeout(0.5)
        with self.assertRaises(TimeoutError):
            further.recv(100)
        session.stdin.write(b"\n")
        session.stdin.flush()
        here.settimeout(TIMEOUT)
        with here.accept()[0] as client:
            client.recv(1000)
            client.sendall(b"HTTP/1.0 200 OK\r\n\r\nfrom the host\n")
        self.assertEqual(session.stdout.readline(), b"from the host\n")
        self.assertEqual(session.stdout.readline(), b"ready\n")
        clients.pop().close()
        further.settimeout(TIMEOUT)
        self.assertEqual(further.recv(100), b"hi")
        begin = time.monotonic()
        self.end(session)
        self.assertLess(time.monotonic() - begin, 5)

    def test_few_open_files(self):
        (port,) = self.free(1)
        self.configure(port)
        host = socket.create_server(("127.0.0.1", 0), backlog=128)
        self.addCleanup(host.close)
        host.settimeout(TIMEOUT)
        script = f"""{self.SERVER}
            serve "$1" TCP4
            # More than there can be at once
            for _ in $(seq 150); do
                socat -u "PROXY:127.0.0.1:localhost:$2,proxyport=1080" - \\
                    < /dev/null > /dev/null 2>&1 &
            done
            echo ready; read -r _
        """
        limit = (1024, 1024)
        session = start(
            *("shell", "-c", script, "sh", str(port), str(host.getsockname()[1])),
            cwd=self.main,
            env=self.variables(),
            preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_NOFILE, limit),
        )
        self.assertEqual(session.stdout.readline(), b"ready\n")
        for _ in range(50):
            self.addCleanup(host.accept()[0].close)
        # The other direction has places of its own.
        clients = [self.connect(port) for _ in range(30)]
        for client in clients[:10]:
            client.sendall(b"echo\nhi")
            self.assertEqual(client.recv(2, socket.MSG_WAITALL), b"hi")
        self.assertEqual(self.list_with_ports()[0][3], str(port))
        begin = time.monotonic()
        self.end(session)
        self.assertLess(time.monotonic() - begin, 10)

    def test_each_session_has_its_own_server(self):
        (port,) = self.free(1)
        self.configure(port)
        script = 'echo "$2" > /tmp/name; serve "$1" TCP4'
        sessions = [self.serve(script, port, name) for name in ("first", "second")]
        ports = {row[0]: row[3] for row in self.list_with_ports()}
        other = int(ports["main-2"].split(":")[0])
        self.assertEqual(self.ask(port, "name"), b"first\n")
        self.assertEqual(self.ask(other, "name"), b"second\n")
        # The first is gone without a word, and the second is not affected.
        sessions[0].kill()
        sessions[0].wait()
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT)
        self.assertEqual(self.ask(other, "name"), b"second\n")
        # The next one gets the port. It stops the VM of the first.
        third = self.serve(script, port, "third")
        self.assertEqual(self.ask(port, "name"), b"third\n")
        self.assertEqual(self.ask(other, "name"), b"second\n")
        sessions[0].communicate(timeout=TIMEOUT)
        self.end(third)
        self.end(sessions[1])

    def test_the_vm_cannot_use_it(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve(
            """
            serve "$1" TCP4
            for number in $(seq 0 9) 4294967295; do
                ! sudo socat -T 1 -u /dev/null "VSOCK-CONNECT:$number:1081" 2> /dev/null ||
                    echo "reached $number"
            done
            sudo find / -xdev -name "ctl.sock" -o -xdev -name "fwd.sock" -o -xdev -name "tun.sock"
            # Nobody has asked for these tunnels, so the host closes them. Some have a secret, others wait.
            tunnels=()
            for number in $(seq 300); do
                if ((number % 2)); then head -c 100 /dev/urandom; fi |
                    sudo timeout 20 socat -t 20 - VSOCK-CONNECT:2:1082 > /tmp/tunnel 2> /dev/null &
                tunnels+=($!)
            done
            begin=$SECONDS
            wait "${tunnels[@]}"
            ((SECONDS - begin < 15)) || echo "they stay open"
            cat /tmp/tunnel
            echo ready; read -r _
            # Something else takes the place of the program.
            sudo systemctl stop hotdesk-ports.socket hotdesk-ports.service
            sudo socat VSOCK-LISTEN:1081,fork,reuseaddr "$2" < /dev/null > /dev/null 2>&1 &
            sleep 0.5
            echo ready; read -r _
            # It says that there is a tunnel, but there is none.
            sudo pkill -x socat
            sudo socat VSOCK-LISTEN:1081,fork,reuseaddr "$3" < /dev/null > /dev/null 2>&1 &
            sleep 0.5
            """,
            port,
            "SYSTEM:cat /dev/zero",
            "SYSTEM:printf '\\\\001'; sleep 60",
        )
        self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
        for _ in range(2):
            session.stdin.write(b"\n")
            session.stdin.flush()
            self.assertEqual(session.stdout.readline(), b"ready\n")
            for _ in range(3):
                with self.assertRaises(ConnectionResetError):
                    self.connect(port).recv(100)
        ports = [row[3] for row in self.list_with_ports()]
        self.assertEqual(ports, [str(port)])
        self.end(session)


class Websites(ServerTest):
    """Servers in the VM that a browser uses."""

    # Answers one request.
    WEBSITE = """
        cat > /tmp/website <<'END'
#!/bin/bash
read -r method path _
while read -r line && [ "$line" != $'\\r' ]; do
    case $line in Host:*) host=$line ;; esac
done
answer() { printf 'HTTP/1.1 %s\\r\\n\\r\\n' "$1"; }
case $path in
    /upgrade) answer "101 Switching Protocols"; exec cat ;;
    /events) answer "200 OK"; for i in $(seq 1000); do echo "data: $i"; sleep 0.1; done ;;
    /large) answer "200 OK"; exec head -c 300000000 /dev/zero ;;
    *) answer "200 OK"; echo "$(cat /tmp/name) got $host" ;;
esac
END
        chmod +x /tmp/website
        website() {
            socat "TCP4-LISTEN:$1,fork,reuseaddr,backlog=1000" EXEC:/tmp/website,nofork \\
                < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
        }
    """

    def website(self, name, port):
        """A session with this name whose server says the name. Returns it with its port on this computer."""
        script = f"{self.WEBSITE}\necho {name} > /tmp/name\nwebsite {port}"
        session = self.serve(script, options=("--name", name))
        ports = {row[0]: row[3] for row in self.list_with_ports()}
        return session, int(ports[name].split(":")[0])

    def request(self, port, path="/", host="localhost"):
        client = self.connect(port)
        client.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
        return client

    def head(self, client):
        found = b""
        while not found.endswith(b"\r\n\r\n"):
            data = client.recv(1)
            self.assertNotEqual(data, b"", found)
            found += data
        return found.decode()

    def assert_answers(self, port, name, host="localhost"):
        # Otherwise, it would keep its place.
        with self.request(port, host=host) as client:
            answer = self.read(client).decode().split("\r\n\r\n")[1].strip()
        self.assertEqual(answer, f"{name} got Host: {host}:{port}")

    def test_two_sessions_with_the_same_port(self):
        (port,) = self.free(1)
        self.configure(port)
        first, one = self.website("first", port)
        second, other = self.website("second", port)
        self.assertEqual(one, port)
        self.assertNotEqual(other, port)
        ports = {"first": one, "second": other}
        for name, number in ports.items():
            address = f"http://{name}.localhost:{number}"
            self.assertEqual(self.addresses[name], address)
            # Every name arrives, and only the port decides who gets it.
            hosts = "first.localhost", "second.localhost", "api.localhost"
            for host in (*hosts, "app.example.test"):
                self.assert_answers(number, name, host)
            # curl knows what such a name means, like browsers.
            if curl := shutil.which("curl", path="/usr/bin"):
                command = [curl, "-sS", "--noproxy", "*", address]
                result = subprocess.run(
                    command, capture_output=True, check=True, env={}
                )
                self.assertTrue(result.stdout.startswith(name.encode()), result)

        # The port is free, and nobody else gets it by itself.
        self.end(first)
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT)
        self.assert_answers(other, "second")
        command = start(
            *("forward", "--vm", "second", f"{port}:{port}"), env=self.variables()
        )
        self.assertIn(f"localhost:{port}, and", command.line())
        for number in port, other:
            self.assert_answers(number, "second")
        self.end(second)
        command.communicate(timeout=TIMEOUT)
        third, number = self.website("third", port)
        self.assertEqual(number, port)
        self.end(third)

    def test_long_connections(self):
        (port,) = self.free(1)
        self.configure(port)
        session, _ = self.website("main", port)
        # Browsers open some in advance.
        early = self.connect(port)
        # As a WebSocket, in both directions
        client = self.request(port, "/upgrade")
        self.assertIn(" 101 ", self.head(client))
        for data in b"\x81\x05hello", os.urandom(1000):
            client.sendall(data)
            self.assertEqual(client.recv(len(data), socket.MSG_WAITALL), data)
        # Each event arrives at once. All of them would take much longer than the client waits.
        events = self.request(port, "/events")
        self.head(events)
        for number in range(1, 6):
            expected = f"data: {number}\n".encode()
            found = events.recv(len(expected), socket.MSG_WAITALL)
            self.assertEqual(found, expected)

        before = self.memory(session)
        large = self.request(port, "/large")
        self.head(large)
        # A slow start, so that data could pile up
        time.sleep(1)
        length = 0
        while data := large.recv(1 << 20):
            length += len(data)
        self.assertEqual(length, 300_000_000)
        self.assertLess(self.memory(session) - before, 30_000)
        early.sendall(b"GET / HTTP/1.1\r\n\r\n")
        self.assertIn(b"main got", self.read(early))
        client.sendall(b"still there")
        self.assertEqual(client.recv(11, socket.MSG_WAITALL), b"still there")
        self.end(session)
        with self.assertRaises(ConnectionResetError):
            self.read(client)

    def memory(self, session):
        """In KB"""
        # Only the one of the system may do that on a Mac.
        ps = "/bin/ps" if IS_MAC else "ps"
        command = [ps, "-o", "rss=", "-p", str(session.pid)]
        return int(subprocess.run(command, capture_output=True, check=True).stdout)


@manual(
    "a change of what happens at the start or the end, such as a new kernel or image"
)
class StartTime(DevShellTest):
    def test_start_time(self):
        self.measure(PROJECT, environment())

    def test_start_time_with_a_dev_shell(self):
        self.measure(self.project, self.environment())

    def test_start_time_with_a_package(self):
        config = self.root / "config.toml"
        package = os.environ["HOTDESK_E2E_PACKAGE"]
        config.write_text(f'[profiles.claude]\npackage = "{package}"\n')
        self.measure(PROJECT, environment(HOTDESK_CONFIG=config))

    def test_start_time_with_docker(self):
        env = environment()
        self.measure(PROJECT, env, options=("--docker",))
        self.measure(
            PROJECT, env, "docker info > /dev/null; echo", options=("--docker",)
        )

    def test_start_time_with_caches(self):
        config = self.root / "hotdesk.toml"
        one = '[caches]\na = "~/.a"\nb = "target"\n'
        three = '[caches]\na = "~/.a"\n' + "".join(
            f'{name} = {{ path = "{path}", key = "{key}" }}\n'
            for name, path, key in (("b", "target", ":global"), ("c", "~/.c", "start"))
        )
        env = environment(HOTDESK_PROJECT_CONFIG=config)
        for text, script in (
            (one, "date > target/file"),
            (three, "date | tee target/file ~/.a/file > ~/.c/file"),
        ):
            config.write_text(text)
            self.measure(PROJECT, env)
            # The end takes longer if there is something to save.
            self.measure(PROJECT, env, f"echo; {script}")

    def measure(self, project, env, script="echo", options=()):
        first, total = [], []
        run("shell", "-c", "true", cwd=project, env=env)
        for _ in range(20):
            begin = time.monotonic()
            process = start(*options, "shell", "-c", script, cwd=project, env=env)
            process.stdout.readline()
            first.append((time.monotonic() - begin) * 1000)
            process.communicate(timeout=TIMEOUT)
            total.append((time.monotonic() - begin) * 1000)
        for name, times in (
            ("until a command runs", first),
            ("until hotdesk has ended", total),
        ):
            print(
                f"\n  {name}: median {statistics.median(times):.0f} ms,"
                f" {min(times):.0f} to {max(times):.0f} ms",
                end="",
                file=sys.stderr,
            )
        print(file=sys.stderr)


def leave_network():
    """Moves this process, and what it starts, to a new network that only consists of the computer itself."""
    user, group = os.getuid(), os.getgid()
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET)
    # Nobody becomes anyone else. Only this process may change the new network.
    for name, content in (
        ("setgroups", "deny"),
        ("uid_map", f"{user} {user} 1"),
        ("gid_map", f"{group} {group} 1"),
    ):
        Path("/proc/self", name).write_text(content)
    get_flags, set_flags, is_up = 0x8913, 0x8914, 1
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as any_socket:
        request = fcntl.ioctl(any_socket, get_flags, struct.pack("16sh14x", b"lo", 0))
        flags = struct.unpack("16sh14x", request)[1] | is_up
        fcntl.ioctl(any_socket, set_flags, struct.pack("16sh14x", b"lo", flags))


def check_only_local():
    """Fails unless the internet is out of reach. The address is one that nobody has."""
    script = "import socket; socket.create_connection(('192.0.2.1', 443), 1)"
    result = subprocess.run(
        [*ONLY_LOCAL, sys.executable, "-c", script], check=False, capture_output=True
    )
    expected = b"PermissionError" if IS_MAC else b"Network is unreachable"
    if expected not in result.stderr:
        error = result.stderr.decode(errors="replace")
        sys.exit(f"The tests would reach the internet, or something fails:\n{error}")


# Shows quickly whether the most important things still work. See specs/testing.md
SMOKE = [
    "Pipes.test_exit_status",
    "InTerminal.test_size_and_colours",
    "InTerminal.test_ctrl_c_only_reaches_the_program",
    "Ending.test_ctrl_c_with_a_pipe",
    "Ending.test_closed_window",
    "Isolation.test_nothing_of_the_host_is_visible",
    "Folders.test_the_project_is_live_at_the_same_path",
    "Folders.test_outside_of_git_only_the_current_folder_is_the_project",
    "Folders.test_root_cannot_write_to_a_read_only_folder",
    "GitTest.test_a_vm_cannot_make_the_next_one_see_more",
]


def run_group(name):
    # In its own process, because all tests in one share their folders.
    begin = time.monotonic()
    result = subprocess.run(
        [sys.executable, __file__, name],
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    return result, time.monotonic() - begin


def run_groups(part, parts):
    """Runs everything except for manual tests, and returns the names of the groups that have failed. Computers can
    share the work: each one runs another part, counted from 1."""
    names = [
        name
        for name, value in globals().items()
        if isinstance(value, type)
        and issubclass(value, Test)
        and unittest.defaultTestLoader.getTestCaseNames(value)
        and name not in MANUAL
    ]
    names.sort(key=lambda name: name not in LONGEST)
    names = names[part - 1 :: parts]
    failed = []

    def finish(name, result, seconds):
        output = result.stdout.decode(errors="replace").strip()
        print(f"=== {name}, {seconds:.0f} s\n{output}\n", flush=True)
        if result.returncode != 0:
            failed.append(name)

    with ThreadPoolExecutor(groups_at_once()) as pool:
        groups = {pool.submit(run_group, name): name for name in names}
        try:
            for group in as_completed(groups):
                finish(groups[group], *group.result())
        except KeyboardInterrupt:
            # Those that run have received the signal too.
            pool.shutdown(cancel_futures=True)
            raise
    return failed


def prepare():
    """What the tests expect of this process and in their folder, also those in configuration.py."""
    # A shell ignores some of them for its background jobs, and hotdesk would inherit that.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    for number in signal.SIGHUP, signal.SIGQUIT, signal.SIGTERM:
        signal.signal(number, signal.SIG_DFL)
    HOME.mkdir()
    PROJECT.mkdir()
    GIT_CONFIG.write_text(
        "[user]\n\tname = Global\n\temail = global@example.com\n"
        # Otherwise, Git can still change a repository some time after a commit.
        "[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n"
    )


if __name__ == "__main__":
    prepare()
    missing = [] if AGENTS.exists() else [install_claude, install_antigravity]
    if missing:
        AGENTS.mkdir(mode=0o700)
    if os.environ.pop("HOTDESK_E2E_LATEST", "") and missing:
        missing.remove(install_claude)
        # The only thing here that needs the internet. The ones that run in VMs still do not get there.
        install_from("https://downloads.claude.ai/claude-code-releases", "")
    if not IS_MAC:
        leave_network()
    check_only_local()
    with ThreadPoolExecutor() as pool:
        for installed in [pool.submit(install) for install in missing]:
            installed.result()
    AGENT.bind(str(ROOT / "agent"))
    AGENT.listen()
    AGENT.setblocking(False)
    try:
        if sys.argv[1:] == ["--smoke"]:
            sys.argv[1:] = SMOKE
        if len(sys.argv) == 1 or sys.argv[1] == "--part":
            wanted = " ".join(sys.argv[2:]) if sys.argv[1:] else "1/1"
            numbers = re.fullmatch(r"(\d+)/(\d+)", wanted)
            part, parts = map(int, numbers.groups()) if numbers else (0, 0)
            if not 1 <= part <= parts:
                sys.exit(f"--part needs a value such as 1/3, not '{wanted}'")
            failed = run_groups(part, parts)
            print("=== not run, because they are only worth it after some changes:")
            for name, when in MANUAL.items():
                print(f"{name}: {when}")
            print("Each runs with 'nix run .#e2e NAME'.\n")
            print(
                f"=== failed: {', '.join(failed)}"
                if failed
                else "=== all others passed"
            )
            sys.exit(1 if failed else 0)
        unittest.main(verbosity=2)
    finally:
        shutil.rmtree(ROOT)

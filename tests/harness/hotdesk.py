"""Starts hotdesk without a terminal, and looks at what it has started."""

import fcntl
import json
import os
import re
import subprocess
import time
from contextlib import suppress
from pathlib import Path

from harness.places import AGENTS, CACHE, GIT_CONFIG, HOME, PROJECT, ROOT, STATE
from harness.system import HYPERVISOR, ONLY_LOCAL

HOTDESK = [*ONLY_LOCAL, os.environ["HOTDESK"]]
# Generous, because the host may be busy. Nothing waits this long if all is well.
TIMEOUT = 40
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
# The programs that hotdesk runs on the host
TOOLS = Path(os.environ["HOTDESK_E2E_TOOLS"])
# What Claude's vendor has on its server, as far as the tests need it
VENDOR = Path(os.environ["HOTDESK_E2E_CLAUDE_SERVER"])
# The image that comes with hotdesk. The tests without a VM have another one.
IMAGE = os.environ.get("HOTDESK_E2E_IMAGE", "/dev/null")
# Nothing listens there.
NO_SERVER = "http://127.0.0.1:9"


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

    def enter(self, text=""):
        """Sends a line, for example to a script that waits for one."""
        self.stdin.write(f"{text}\n".encode())
        self.stdin.flush()

    def expect(self, text):
        """Reads the next line of the output, which has to be this one."""
        line = self.stdout.readline().decode()
        if line != f"{text}\n":
            # hotdesk may have said why.
            self.terminate()
            rest = self.communicate(timeout=TIMEOUT)
            raise AssertionError(f"{line!r} instead of {text!r}, then {rest}")

    def line(self):
        """The next line of the messages, but not that the project is new."""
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

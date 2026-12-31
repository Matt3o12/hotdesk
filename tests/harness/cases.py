"""What tests of several modules have in common."""

import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest
from contextlib import suppress
from pathlib import Path

from harness.hotdesk import (
    TIMEOUT,
    environment,
    processes,
    run,
    runs,
    start,
    stop_started,
    wait_until,
)
from harness.places import CACHE, ROOT
from harness.system import GUEST, HYPERVISOR, IS_MAC, WITHOUT_ROSETTA
from harness.vendors import DebianArchive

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


# For the helper of Linux, as on a system on which normal users cannot mount folders in a view of their own
ONLY_A_FEW = r"""
    case $1 in check-group)
        printf 'Error: not allowed\n\nCaused by:\n    No space left on device (os error 28)\n' >&2
        exit 1
    esac
"""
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
        for (kind, text), (expected_kind, begin) in zip(found, expected, strict=True):
            self.assertEqual(kind, expected_kind)
            self.assertTrue(text.startswith(begin), text)

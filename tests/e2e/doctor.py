"""What `hotdesk doctor` finds."""

import json
import re
import socket
from functools import partial
from pathlib import Path

from harness.cases import LOGIN, ONLY_A_FEW, ConfigurationTest
from harness.hotdesk import environment, quoted, run
from harness.system import (
    HYPERVISOR,
    IS_MAC,
    WITHOUT_NESTING,
    WITHOUT_ROSETTA,
    only_on_linux,
)
from harness.terminal import Terminal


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
        # KVM, Rosetta and memory depend on the computer, and most tests are not about logins, the installed Claude or updates.
        others = ("KVM", "Rosetta", "agent", "updates", "memory")
        found["info"] = [
            text
            for text in found["info"]
            if not text.startswith(others) and text not in self.logins
        ]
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
                    terminal.expect_end()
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
            terminal.expect_end()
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
            "default profile: 'hotdesk' alone starts antigravity, which you have not used",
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
        # Except for what would start by mistake
        (default,) = [text for text in found["info"] if text.startswith("default")]
        self.assertIn("'hotdesk' alone starts claude, which you have not used", default)
        found["info"].remove(default)
        self.assertNotIn("claude", str(found).lower())
        self.global_file.write_text('default-profile = "antigravity"')
        found = self.doctor("doctor", status=0)
        self.assertIn("default profile: antigravity", found["ok"])

        self.global_file.write_text('[profiles.claude]\nmemory = "4G"')
        found = self.doctor("doctor", status=0)
        self.assertEqual(profiles(found), [antigravity, claude])
        self.global_file.write_text("")
        (self.home / ".claude").mkdir()
        found = self.doctor("doctor", status=0)
        self.assertEqual(profiles(found), [antigravity, claude])

    def test_a_folder_that_the_sandbox_of_antigravity_can_hide(self):
        (self.home / ".gemini/antigravity-cli").mkdir(parents=True)
        options = ("--add-dir", self.folder("a*"), "doctor")
        found = self.doctor(*options, status=0)
        self.expect(found["warning"], "Antigravity's own sandbox can hide /")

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

    def test_a_dev_shell_needs_a_disk(self):
        # Then a plain shell has no agent, whose disk would count, too.
        self.global_file.write_text(
            "[profiles.claude]\nenable = false\n[profiles.antigravity]\nenable = false"
        )
        caches = (f'c{n} = {{ path = "~/c/{n}", key = "k{n}" }}' for n in range(20))
        self.file.write_text("\n".join(["[caches]", *caches]))
        self.doctor("doctor", status=0)
        (self.main / "flake.nix").write_text("this is no flake")
        self.git("add", ".", cwd=self.main)
        found = self.doctor("doctor", status=1)
        self.expect(found["problem"], "this one needs 2 and 21")
        self.doctor("--dev-shell", "none", "doctor", status=0)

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
        tools = self.tools_after({})
        (tools / HYPERVISOR).unlink()
        found = self.doctor("doctor", status=1, HOTDESK_TOOLS=tools)
        self.expect(found["problem"], "hypervisor: cannot run")
        self.expect(found["info"], "profile claude: does not start")

        without_nesting = f"""
            case "$1" in --version | check) exit 0 ;; esac
            echo "{WITHOUT_NESTING}" >&2
            exit 1
        """
        tools = self.tools_after({HYPERVISOR: without_nesting})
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

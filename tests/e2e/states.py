"""States of agents that are not those of the user."""

import json
import os
import re
import shutil

from harness.cases import LOGIN, AntigravityTest, ClaudeTest
from harness.hotdesk import TIMEOUT, processes, run, start, stop_started
from harness.system import HYPERVISOR
from harness.terminal import Terminal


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
        process.expect("ready")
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

        # Also if the instructions of the host are a link. The VM has nothing of what it leads to.
        (self.state / "skills").mkdir()
        skill = "skills/from-the-store"
        (self.state / skill).symlink_to(self.STORE / skill)
        look = f"""
            cat ~/.claude/CLAUDE.md
            ls {self.STORE}
            ~/.claude/{skill}/scripts/run
        """
        for target in self.STORE / "CLAUDE.md", self.root / "missing":
            path.unlink()
            path.symlink_to(target)
            self.assertEqual(self.use("live", look), "skills\nskill runs\n")
        path.unlink()
        path.symlink_to(self.STORE / "CLAUDE.md")
        self.PROFILE = ("--profile", "live")
        text = json.dumps(self.ask("hi"))
        self.assertNotIn("memory from the store", text)
        self.assertIn("a skill from the store", text)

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

        # Also if they are links. The VM has nothing of what they lead to.
        skill = "skills/from-the-store"
        (self.state / "config/skills").mkdir(exist_ok=True)
        (self.state / "config" / skill).symlink_to(self.STORE / skill)
        for name in files:
            (self.state / name).unlink()
            (self.state / name).symlink_to(self.STORE / "AGENTS.md")
        look = f"""
            cat ~/.gemini/config/AGENTS.md
            ls {self.STORE}
            ~/.gemini/config/{skill}/scripts/run
        """
        self.assertEqual(self.use("live", look), "skills\nskill runs\n")
        request = json.dumps(self.ask("-p", "hi", profile=("--profile", "live")))
        self.assertNotIn("a rule from the store", request)
        self.assertIn("a skill from the store", request)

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

"""Claude Code: its files, settings, variables and accounts."""

import json
import os
import shutil
import signal
import subprocess
import time
from pathlib import Path

from harness.cases import LOGIN, TRUST_QUESTION, ClaudeTest
from harness.hotdesk import TIMEOUT, quoted, run, runs, start, wait_until
from harness.places import CACHE
from harness.terminal import Terminal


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

"""Antigravity: its files, settings and sandbox."""

import json
import os
import shlex
import shutil

from harness.cases import AntigravityTest, ClaudeTest, DevShellTest

from e2e.claude import ClaudeState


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

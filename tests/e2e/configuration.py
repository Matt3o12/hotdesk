"""What sessions do with the configuration. tests/configuration.py has what needs no VM."""

import shlex
import shutil

from harness.cases import ConfigurationTest, ProjectTest
from harness.hotdesk import environment, quoted, run
from harness.places import AGENTS, ROOT
from harness.terminal import Terminal


class AcceptedFiles(ProjectTest):
    """An agent suggests a configuration, and the user decides at the next start."""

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

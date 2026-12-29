"""Tests of the configuration and of project groups with the real command, which refuses to start before there is a VM.

They need nothing that can run one, so `nix flake check` runs them. HOTDESK is the command to test. The tests that start
VMs are in e2e.py, and so is what both have in common.
"""

import hashlib
import os
import shutil
import time
import unittest

import e2e
from e2e import IS_MAC, Terminal, quoted, run

# No VM can start, because this is no kernel. It also has to work without the sandbox of e2e.py, which is there for what
# runs in VMs, and which a Nix build on a Mac cannot start.
NOTHING = ("HOTDESK_KERNEL=/dev/null", "HOTDESK_IMAGE=/dev/null")
e2e.HOTDESK = ["env", *NOTHING, os.environ["HOTDESK"]]


class WithoutVm(e2e.ConfigurationTest):
    @classmethod
    def setUpClass(cls):
        """No VM needs a disk here."""


class ConfigurationLimits(WithoutVm):
    """Nothing here gets as far as starting a VM."""

    def setUp(self):
        super().setUp()
        self.main = self.repository()

    def refuse(self, message, *options, cwd=None, **variables):
        env = {**self.variables(), **variables}
        self.assert_refused(message, *options, cwd=cwd or self.main, env=env)

    def test_config_shows_sources_and_no_secrets(self):
        self.global_file.write_text("""
            memory = "3G"
            [mounts]
            notes = "~/notes"
            [env]
            STRANGE = "\\u001b[2J"
            TOKEN = { file = "~/token" }
            "KEPT_*" = { forward = true }
        """)
        self.file.write_text("cpus = 3\n[mounts]\nnotes = false\n")
        (self.home / "token").write_text("sk-the-secret")
        env = self.variables(HOTDESK_CPUS=2, KEPT_ONE="sk-the-secret")
        # They are not needed for this.
        env["HOTDESK_KERNEL"] = env["HOTDESK_IMAGE"] = "/missing"
        result = run("--memory", "5G", "config", cwd=self.main, env=env)
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        self.assertNotIn(b"sk-the-secret", result.stdout)
        self.assertNotIn(b"\x1b", result.stdout)
        lines = result.stdout.decode().splitlines()
        for line in (
            'memory = "5G"  # --memory',
            "cpus = 2  # HOTDESK_CPUS",
            f"notes = false  # {self.file}",
            f'"KEPT_*" = {{ forward = true }}  # {self.global_file}',
            "copy-ignore = true  # default",
        ):
            self.assertIn(line, lines)
        (token,) = [line for line in lines if line.startswith("TOKEN = ")]
        self.assertIn("home/token", token)

    def test_mistakes_name_the_file_and_the_place(self):
        for file in self.global_file, self.file:
            for text, message in (
                ("[env]\nA = 1", "line 2"),
                ("[mount]", "unknown field `mount`"),
                ('[env]\nPATH = "/bin"', "the session depends on it"),
                ('[env]\nA = { file = "missing" }', "cannot set the variable 'A'"),
                ('[files]\na = "missing"', "cannot copy the file 'a'"),
                ('[mounts]\na = "missing"', "cannot use the mount 'a'"),
                ('[mounts]\na = "~"', "whole home folder"),
                ('dev-shell = "nixpkgs#a"', "dev-shell in"),
            ):
                with self.subTest(text, file=file.name):
                    file.write_text(text)
                    self.refuse(message)
                    self.refuse(str(file))
            file.write_text("")
        self.refuse("HOTDESK_MEMORY is not usable", HOTDESK_MEMORY="4")
        self.refuse("which does not exist", HOTDESK_CONFIG=self.root / "missing")

    def test_a_vm_can_neither_change_nor_create_the_files(self):
        folder = self.global_file.parent
        self.file.write_text('[mounts]\nconfig = "home/.config"\n')
        self.refuse("an agent could write one")
        self.refuse("an agent could write one", cwd=folder)
        self.global_file.write_text("")
        self.refuse("an agent could change it")
        self.refuse("an agent could change it", "--add-dir", str(folder))
        self.file.write_text('[mounts]\nitself = "."\n')
        self.refuse("whole home folder")
        # macOS shows every file here as well.
        file = self.main / "hotdesk.toml"
        file.write_text("")
        for start in ("/System/Volumes/Data", "/.nofollow") if IS_MAC else ():
            with self.subTest(start):
                self.refuse(
                    "Use the usual path", HOTDESK_PROJECT_CONFIG=f"{start}{file}"
                )

    def test_an_option_wins_over_a_wrong_variable(self):
        env = self.variables(HOTDESK_MEMORY=4, HOTDESK_CPUS="x")
        options = ("--memory", "5G", "--cpus", "2")
        result = run(*options, "config", cwd=self.main, env=env)
        self.assertEqual((result.returncode, result.stderr), (0, b""))

    def test_profiles_are_chosen_by_name(self):
        self.global_file.write_text("""
            memory = "3G"
            [profiles.claude]
            enable = false
            memory = "4G"
            [profiles.work]
            inherits = "claude"
            state = "~/work-state"
            [profiles.work.env]
            ANTHROPIC_AUTH_TOKEN = { file = "~/token" }
            [profiles.own]
            inherits = "work"
            state = ":repo"
            global-instructions = "vm.md"
        """)

        def refuse(message, *arguments):
            result = run(*arguments, cwd=self.main, env=self.variables())
            self.assertEqual((result.returncode, result.stdout), (1, b""))
            self.assertIn(message, result.stderr.decode())

        def config(*options):
            result = run(*options, "config", cwd=self.main, env=self.variables())
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            return result.stdout.decode()

        for name, message in (
            ("claude", "the profile 'claude' is disabled"),
            ("wrok", "there is no profile named 'wrok'"),
        ):
            message += ". Available are: antigravity, own, work"
            with self.subTest(name):
                refuse(
                    f"{message}. Commands are: shell, bash, exec, list, forward, config, cache, state, projects, doctor",
                    name,
                )
                refuse(message, "--profile", name, "shell")
                refuse(message, "--profile", name, "config")
        refuse("'hotdesk NAME' starts a profile", "--profile", "work", "work")
        refuse("not for 'cache'", "--profile", "work", "cache")
        refuse("not for 'state'", "--profile", "work", "state")
        refuse("not for 'doctor'", "--profile", "work", "doctor")
        # It gets as far as the first thing that is missing.
        refuse("cannot set the variable 'ANTHROPIC_AUTH_TOKEN'", "work")

        self.assertIn('memory = "3G"', config())
        shown = config("--profile", "work")
        for line in (
            "# Profile: work",
            f"# Folder with the agent's state: {self.home}/work-state",
            f"memory = \"4G\"  # {self.global_file}, profile 'claude'",
        ):
            self.assertIn(line, shown.splitlines())
        # The settings come from the usual folder.
        line = f"# The agent's state: :repo, only for VMs, with settings from {self.home}/.claude"
        shown = config("--profile", "own").splitlines()
        self.assertIn(line, shown)
        self.assertIn(f"# Global instructions: {self.global_file.parent}/vm.md", shown)

        for text, message in (
            (
                '[profiles.claude]\nstate = ":rep"',
                "Possible are ':ephemeral', ':worktree'",
            ),
            ('[profiles.a]\ninherits = "b"', "'b', which does not exist"),
            ('[profiles.cache]\ninherits = "claude"', "because that is a command"),
            ("[profiles.a.env]\nA = 1", "line 2"),
        ):
            with self.subTest(text):
                self.global_file.write_text(text)
                self.refuse(message)
                self.refuse(str(self.global_file))
        self.global_file.write_text("")
        self.file.write_text("[profiles.claude]")
        self.refuse("only possible in the global file")

    def test_an_agent_cannot_choose_a_file_of_the_host(self):
        (self.home / "private").write_text("secret")
        (self.main / "link").symlink_to(self.home / "private")
        (self.main / "folder").symlink_to(self.folder("notes"))
        for text in (
            '[files]\na = { source = "main/link", target = "~/a" }',
            '[env]\nA = { file = "main/link" }',
            '[mounts]\na = "main/folder"',
        ):
            with self.subTest(text):
                self.file.write_text(text)
                self.refuse("which an agent can change")

    def test_no_vm_sees_what_hotdesk_keeps(self):
        """Only a session with one of its states gets a part of it, and only that one."""
        own = self.root / "own"
        state = own / "states/v1-a/content"
        names = ("projects", "trusted", "accepted", "states", "states/v1-a")
        folders = [own, state, *(own / name for name in names)]
        state.mkdir(parents=True)
        for folder in folders:
            folder.mkdir(exist_ok=True)
            (folder / "file").write_text("own")
        link = self.home / "link"
        for folder in folders:
            link.unlink(missing_ok=True)
            link.symlink_to(folder)
            for path in folder, link:
                name, shell = quoted(path), ("shell", "-c", "true")
                for text, arguments in (
                    ("", ("--add-dir", path, *shell)),
                    (f'[mounts]\na = "{name}"', shell),
                    (f'[mounts]\na = {{ path = "{name}", read-only = true }}', shell),
                    (
                        f'[files]\na = {{ source = "{name}/file", target = "~/a" }}',
                        shell,
                    ),
                    (f'[env]\nA = {{ file = "{name}/file" }}', shell),
                    (
                        f'[profiles.a]\ninherits = "claude"\nstate = "{name}"',
                        ("--profile", "a", *shell),
                    ),
                    (
                        f'[profiles.a]\ninherits = "antigravity"\nstate = "{name}/new"',
                        ("--profile", "a", *shell),
                    ),
                ):
                    with self.subTest(text, arguments=arguments):
                        self.global_file.write_text(text)
                        env = self.variables(HOTDESK_STATE_DIR=own)
                        result = run(*map(str, arguments), cwd=self.main, env=env)
                        message = result.stderr.decode()
                        self.assertEqual((result.returncode, result.stdout), (1, b""))
                        self.assertIn("hotdesk keeps its own data in", message)
            # A cache is a disk of its own, and is never there.
            self.global_file.write_text(f'[caches]\na = "{quoted(folder)}"')
            env = self.variables(HOTDESK_STATE_DIR=own)
            result = run("shell", "-c", "true", cwd=self.main, env=env)
            self.assertIn("in the configuration in", result.stderr.decode())
        # The project neither
        self.global_file.write_text("")
        for folder in folders:
            env = self.variables(HOTDESK_STATE_DIR=own)
            result = run("shell", "-c", "true", cwd=folder, env=env)
            self.assertIn("hotdesk keeps its own data in", result.stderr.decode())


class ProjectGroups(WithoutVm):
    """Profiles that only start in some projects. Nothing here gets as far as starting a VM."""

    # The first thing that fails after the check
    PASSED = "cannot set the variable 'MISSING'"

    def setUp(self):
        super().setUp()
        self.answers = self.root / "state/projects"
        self.work = self.folder("dev/work")
        self.own = self.folder("dev/own")
        self.other = self.folder("other")
        self.configure(f"""
            [project-groups]
            personal = ["{self.own}"]
            work = ["{self.work}"]
        """)

    def configure(self, groups):
        groups = groups.replace(str(self.root), quoted(self.root))
        self.global_file.write_text(f"""
            [env]
            MISSING = {{ file = "missing" }}
            {groups}
            [profiles.private]
            inherits = "claude"
            state = "~/private"
            allowed-in = ["personal"]
            [profiles.work]
            inherits = "claude"
            allowed-in = ["work"]
            ask-in = ["personal"]
        """)

    def variables(self, **variables):
        return super().variables(HOTDESK_STATE_DIR=self.root / "state", **variables)

    def attempt(self, profile, cwd, *options):
        """Tries to start a profile without a terminal, and returns what hotdesk says at the end."""
        result = run(*options, profile, cwd=cwd, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        # Nobody but a session that starts needs it.
        self.assertEqual((self.home / "private").exists(), False)
        return result.stderr.decode()

    def expect(self, message, profile, cwd, *options):
        with self.subTest(profile=profile, cwd=cwd, options=options):
            try:
                said = self.attempt(profile, cwd, *options)
                self.assertIn(message, said)
                self.assertNotIn(self.PASSED, said)
            finally:
                shutil.rmtree(self.home / "private", ignore_errors=True)

    def starts(self, profile, cwd, *options):
        result = run(*options, profile, cwd=cwd, env=self.variables())
        self.assertIn(self.PASSED, result.stderr.decode())
        shutil.rmtree(self.home / "private", ignore_errors=True)

    def terminal(self, *arguments, cwd):
        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "HOTDESK_STATE_DIR": self.root / "state",
        }
        # Wide enough for every message, however long the path of the folder is
        options = {"rows": 40, "columns": 500, "cwd": cwd}
        return Terminal(*arguments, **options, **variables)

    def projects(self, *arguments, cwd=None, status=0):
        env = self.variables()
        result = run("projects", *arguments, cwd=cwd or self.other, env=env)
        self.assertEqual(result.returncode, status, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def saved(self):
        """The files with answers."""
        return [file for file in self.answers.iterdir() if file.name[0] != "."]

    UNKNOWN = "is in no project group yet, and there is no terminal to ask in"
    ANSWERED = "because you have answered that it belongs to the project group 'work'"
    REFUSED = "belongs to the project group 'work'. Only the configuration in"

    def test_the_configuration_is_final(self):
        inside = self.folder("dev/work/client/deep")
        main = self.repository("dev/work/main")
        tree = self.worktree(main, "dev/work/tree")
        for folder in self.work, inside, main, tree:
            self.expect(self.REFUSED, "private", folder)
            self.starts("work", folder)
            for action in ("set", "personal"), ("forget",):
                _, message = self.projects(*action, cwd=folder, status=1)
                self.assertIn("Only the configuration can change that", message)
        self.starts("private", self.own)

    def test_an_answer_that_the_configuration_overrides(self):
        # An answer cannot win over it, whoever has written it.
        name = "v1-" + hashlib.sha3_256(os.fsencode(self.work)).hexdigest()
        self.answers.mkdir(parents=True)
        (self.answers / name).write_text(f"personal\n{self.work}")
        self.expect(self.REFUSED, "private", self.work)
        output, _ = self.projects()
        line = f"personal  answer         {self.work}  (without effect, the configuration says 'work')\n"
        self.assertIn(line, output)
        self.projects("forget", str(self.work))
        self.assertNotIn("answer", self.projects()[0])
        self.assertEqual(list(self.saved()), [])

    def test_other_ways_to_a_folder_make_no_difference(self):
        client = self.folder("dev/work/Clïent")
        (self.root / "link").symlink_to(client)
        (self.own / "link").symlink_to(self.work)
        paths = [
            self.root / "link",
            self.own / "link",
            self.own / "../work/Clïent",
        ]
        configured = ["link", "dev/own/link"]
        if IS_MAC:
            # On Linux, these are other folders.
            paths += [
                self.root / "DEV/WORK/CLÏENT",
                self.root / "dev/work/Cli\u0308ent",
            ]
            configured += ["DEV/work/clïent", "dev/work/Cli\u0308ent"]
        for path in paths:
            self.expect(self.REFUSED, "private", path)
            self.expect(self.REFUSED, "private", self.own, "--add-dir", str(path))
        # The configuration can also use another spelling.
        for path in configured:
            self.configure(f"""
                [project-groups]
                personal = ["{self.root}/dev"]
                work = ["{self.root}/{path}"]
            """)
            self.expect(self.REFUSED, "private", client)

    def test_an_agent_cannot_move_a_group(self):
        (self.own / "link").symlink_to(self.other)
        self.configure(f"""
            [project-groups]
            personal = ["{self.own}"]
            work = ["{self.own}/link"]
        """)
        self.expect("which an agent can change", "private", self.own)

    def test_a_worktree_in_another_group_counts(self):
        main = self.repository("dev/own/main")
        self.starts("private", main)
        tree = self.worktree(main, "dev/work/tree")
        for folder in main, tree:
            self.expect(self.REFUSED, "private", folder)
        self.git("worktree", "remove", tree, cwd=main)
        self.starts("private", main)

    def test_a_worktree_elsewhere_does_not_decide_for_the_others(self):
        for name, answer, message in (
            ("answered", "work", self.ANSWERED),
            ("unknown", None, self.UNKNOWN),
        ):
            with self.subTest(name):
                main = self.repository(f"other/{name}")
                if answer:
                    self.projects("set", answer, cwd=main)
                tree = self.worktree(main, f"dev/own/{name}")
                for folder in main, tree:
                    self.expect(message, "private", folder)
                # It can still be answered.
                self.projects("set", "personal", cwd=main)
                self.starts("private", main)
                self.starts("private", tree)
                self.projects("forget", cwd=main)

    def test_an_agent_cannot_make_a_project_a_worktree(self):
        """It can write to a project and to an added folder at the same time, and connects the two."""
        own = self.repository("dev/own/main")
        tree = self.worktree(own, "dev/own/tree")
        for name, answer, message in (
            ("answered", "work", self.ANSWERED),
            ("unknown", None, self.UNKNOWN),
        ):
            with self.subTest(name):
                client = self.repository(f"other/{name}")
                if answer:
                    self.projects("set", answer, cwd=client)
                shutil.rmtree(client / ".git")
                shutil.copy(tree / ".git", client / ".git")
                entry = own / ".git/worktrees/tree/gitdir"
                entry.write_text(f"{client}/.git\n")
                self.expect(message, "private", client)
                self.expect(message, "private", own, "--add-dir", str(client))

    def test_a_group_whose_folder_is_missing(self):
        for name in "gone", "broken":
            (self.root / "broken").unlink(missing_ok=True)
            (self.root / "broken").symlink_to(self.root / "gone")
            self.configure(f"""
                [project-groups]
                personal = ["{self.own}"]
                work = ["{self.work}", "{self.root}/{name}"]
            """)
            for profile, folder in ("private", self.own), ("work", self.work):
                message = (
                    f"{self.root}/{name} of the project group 'work' does not exist"
                )
                self.expect(message, profile, folder)
            output, _ = self.projects()
            line = f"work      configuration  {self.root}/{name}  (missing)\n"
            self.assertIn(line, output)
            self.assertEqual(output.count("missing"), 1)
        # Somebody without limits does not need it.
        self.starts("claude", self.own)

    def test_a_group_whose_folder_is_a_circle(self):
        (self.root / "circle").symlink_to("circle")
        self.configure(f"""
            [project-groups]
            personal = ["{self.own}"]
            work = ["{self.root}/circle"]
        """)
        self.expect("leads through too many links", "private", self.own)
        output, _ = self.projects()
        self.assertIn(f"{self.root}/circle  (missing)\n", output)

    def test_a_repository_is_asked_about_once(self):
        main = self.repository()
        trees = [self.worktree(main, f"tree{number}") for number in range(4)]
        # More than fit on the screen
        inside = [self.worktree(main, f"main/trees/{number}") for number in range(45)]
        known = self.worktree(main, "dev/own/tree")
        question = "Which one do they belong to?"
        with self.terminal("private", cwd=trees[0]) as terminal:
            terminal.expect(question)
            shown = terminal.text()
            # Exactly those that get the answer
            listed = [line for line in shown.splitlines() if line.startswith("  /")]
            self.assertEqual(sorted(listed), sorted(f"  {f}" for f in (main, *trees)))
            terminal.send("1\n")
            terminal.expect(self.PASSED)
            self.assertEqual(terminal.text().count("Which one"), 1)
        lines = [f"personal  answer         {folder}\n" for folder in (main, *trees)]
        output, _ = self.projects()
        for line in lines:
            self.assertIn(line, output)
        self.assertEqual(output.count("answer"), len(lines))
        for folder in main, *trees, inside[0], known:
            self.starts("private", folder)
        # Each keeps its own.
        self.projects("set", "work", cwd=trees[1])
        for folder in main, trees[0], trees[1], known:
            self.expect(self.ANSWERED, "private", folder)

    def test_the_other_worktrees_of_an_added_folder(self):
        """The VM does not get them, but their commits, so they only count if their group is known."""
        project = self.folder("dev/own/project")
        main = self.repository("dev/own/main")
        tree = self.worktree(main, "dev/own/tree")
        elsewhere = self.worktree(main, "elsewhere")

        def adds(folder):
            return [("--add-dir", f"{folder}{mode}") for mode in ("", ":ro")]

        for folder in main, tree:
            for option in adds(folder):
                self.starts("private", project, *option)
        self.projects("set", "work", cwd=elsewhere)
        for folder in main, tree:
            for option in adds(folder):
                self.expect(self.ANSWERED, "private", project, *option)
        self.projects("forget", cwd=elsewhere)
        self.worktree(main, "dev/work/tree")
        for folder in main, tree:
            for option in adds(folder):
                self.expect(self.REFUSED, "private", project, *option)
            # The VM only gets a copy of its files, without anything from Git.
            self.starts("private", project, "--dev-shell", f"{folder}#tools")
        self.expect(self.REFUSED, "private", main)
        client = self.repository("dev/work/main")
        copy = self.worktree(client, "dev/own/copy")
        self.expect(self.REFUSED, "private", project, "--add-dir", str(copy))

    def test_a_group_with_a_path_that_goes_back(self):
        client = self.folder("clients/one")
        self.folder("one")
        self.folder("clients/two")
        (self.root / "link").symlink_to(self.root / "clients/two")
        self.configure(f"""
            [project-groups]
            personal = ["{self.own}"]
            work = ["{self.root}/link/../one"]
        """)
        self.expect("cannot contain '..'", "private", client)

    def test_the_folder_of_a_dev_shell(self):
        def shell(folder, *profile):
            return ("--dev-shell", f"{folder}#tools", *profile)

        client = self.folder("dev/work/shells")
        self.expect(self.REFUSED, "private", self.own, *shell(client))
        self.expect(self.UNKNOWN, "private", self.own, *shell(self.other))
        self.file.write_text(f'dev-shell = "{quoted(client)}"')
        self.expect(self.REFUSED, "private", self.own)
        self.starts("private", self.own, "--dev-shell", "none")
        self.file.write_text("")
        self.starts("private", self.own, *shell(self.own))
        self.starts("private", self.own, "--dev-shell", "name")
        self.starts("work", self.work, *shell(self.own))

    def test_two_starts_that_ask_at_the_same_time(self):
        question = "Which one does it belong to?"
        with self.terminal("private", cwd=self.other) as terminal:
            terminal.expect(question)
            self.projects("set", "work")
            terminal.send("1\n")
            terminal.expect_end(1)
            self.assertIn("because you have answered", terminal.text())
            self.assertNotIn(self.PASSED, terminal.text())
        self.expect(self.ANSWERED, "private", self.other)

    def test_what_was_typed_before_a_question_is_no_answer(self):
        with self.terminal("work", cwd=self.other) as terminal:
            terminal.expect("Which one does it belong to?")
            terminal.send("1\ny\n")
            terminal.expect("Start work anyway? [y/N]")
            time.sleep(1)
            self.assertNotIn(self.PASSED, terminal.text())
            terminal.send("\n")
            terminal.expect("'work' was not started")

    def test_a_folder_that_contains_another_group(self):
        self.configure(f"""
            [project-groups]
            personal = ["{self.root}/dev"]
            work = ["{self.work}"]
        """)
        self.starts("private", self.own)
        self.expect(self.REFUSED, "private", self.root / "dev")
        self.expect(
            self.REFUSED, "private", self.own, "--add-dir", str(self.root / "dev")
        )

    def test_an_unknown_project_is_asked_about_once(self):
        main = self.repository()
        inside = self.worktree(main, "main/trees/a")
        self.expect(self.UNKNOWN, "private", inside)
        self.assertFalse(self.answers.exists())

        question = f"{main} is in no project group yet. Which one does it belong to?"
        # Nothing is remembered without an answer.
        with self.terminal("private", cwd=inside) as terminal:
            terminal.expect(question)
            terminal.expect("1  personal")
            terminal.expect("2  work")
            terminal.send("3\n")
            terminal.expect("a number from 1 to 2")
            terminal.send("\n")
            terminal.expect_end(1)
            self.assertNotIn(str(inside), terminal.text())
        self.assertFalse(self.answers.exists())
        with self.terminal("private", cwd=inside) as terminal:
            terminal.expect(question)
            terminal.send("\x03")
            terminal.wait_for(lambda: "[exit 130" in terminal.text(), "no end")
        self.assertFalse(self.answers.exists())

        # A wrong answer is refused, and only the command changes it.
        with self.terminal("private", cwd=inside) as terminal:
            terminal.expect(question)
            terminal.send("2\n")
            terminal.expect_end(1)
            self.assertIn("'hotdesk projects set personal'", terminal.text())
        for folder in main, inside:
            self.expect(self.ANSWERED, "private", folder)
            self.starts("work", folder)
        # A folder in it that is a project of its own is still unknown.
        sub = self.folder("main/sub/.git").parent
        self.expect(self.UNKNOWN, "private", sub)
        self.projects("set", "personal", cwd=main)
        self.starts("private", main)
        self.starts("private", inside)

        # A worktree elsewhere has a group of its own.
        tree = self.worktree(main, "tree")
        for folder in main, tree:
            self.expect(f"{tree} {self.UNKNOWN}", "private", folder)
        with self.terminal("private", cwd=main) as terminal:
            terminal.expect(f"{tree} is in no")
            terminal.send("1\n")
            terminal.expect(self.PASSED)
        self.starts("private", tree)
        self.projects("set", "work", cwd=tree)
        for folder in main, tree:
            self.expect(self.ANSWERED, "private", folder)

    def test_some_projects_are_confirmed_each_time(self):
        question = "Start work anyway? [y/N]"
        for answer, starts in (
            ("\n", False),
            ("n\n", False),
            ("y\n", True),
            ("\n", False),
        ):
            with (
                self.subTest(answer),
                self.terminal("work", cwd=self.own) as terminal,
            ):
                terminal.expect(question)
                terminal.send(answer)
                terminal.expect_end(1)
                message = self.PASSED if starts else "'work' was not started"
                self.assertIn(message, terminal.text())
        self.assertFalse(self.answers.exists())
        self.expect("That needs a terminal", "work", self.own)
        # First the group, and then whether to start
        with self.terminal("work", cwd=self.other) as terminal:
            terminal.expect("Which one does it belong to?")
            terminal.send("1\n")
            terminal.expect(question)
            terminal.send("y\n")
            terminal.expect(self.PASSED)

    def test_added_folders(self):
        self.expect(self.REFUSED, "private", self.own, "--add-dir", f"{self.work}:ro")
        self.file.write_text('[mounts]\nclient = "dev/work"')
        self.expect(self.REFUSED, "private", self.own)
        self.file.write_text("")
        # A client's project may use them without a question.
        self.starts("work", self.work, "--add-dir", str(self.own))
        with self.terminal(
            "--add-dir", str(self.other), "private", cwd=self.own
        ) as terminal:
            terminal.expect(f"{self.other.name} is in no project group yet")
            terminal.send("1\n")
            terminal.expect(self.PASSED)
        self.starts("private", self.own, "--add-dir", str(self.other))
        self.starts("work", self.work, "--add-dir", str(self.other))
        self.expect(
            "That needs a terminal", "work", self.own, "--add-dir", str(self.work)
        )

    def test_a_shell_is_limited_like_its_profile(self):
        options = ("--profile", "private")
        self.expect(self.REFUSED, "shell", self.work, *options)
        self.starts("shell", self.own, *options)
        self.starts("shell", self.work)
        self.starts("shell", self.other)
        self.assertFalse(self.answers.exists())

    def test_damaged_answers_are_errors(self):
        self.projects("set", "work")
        (file,) = self.saved()
        content = file.read_bytes()
        for damaged in (
            b"",
            content[:-1],
            b"personal" + content[4:-1],
            b"\xff" + content,
        ):
            file.write_bytes(damaged)
            for folder in self.other, self.own:
                self.expect(str(file), "private", folder)
        file.write_bytes(content)
        for path, mode in (file, 0), (self.answers, 0):
            before = path.stat().st_mode
            path.chmod(mode)
            try:
                self.expect("cannot", "private", self.other)
                self.expect("cannot", "private", self.own)
            finally:
                path.chmod(before)
        self.expect("because you have answered", "private", self.other)

    def test_the_command(self):
        def listed():
            output, _ = self.projects()
            return [line.split(maxsplit=2) for line in output.splitlines()]

        gone = self.folder("gone")
        configured = [
            ["personal", "configuration", str(self.own)],
            ["work", "configuration", str(self.work)],
        ]
        self.assertEqual(listed(), configured)
        self.projects("set", "work")
        self.projects("set", "personal", str(gone))
        _, message = self.projects("set", "wrok", status=1)
        self.assertIn("Available are: personal, work", message)
        self.projects("set", "work", str(self.root / "missing"), status=1)
        answers = [
            ["personal", "answer", str(gone)],
            ["work", "answer", str(self.other)],
        ]
        self.assertEqual(sorted(listed()), sorted([*configured, *answers]))

        self.assertEqual(self.projects("list"), self.projects())
        hint = b"1 answer is about a folder that no longer exists"
        self.assertNotIn(hint, run("doctor", env=self.variables()).stdout)
        gone.rmdir()
        self.assertIn(hint, run("doctor", env=self.variables()).stdout)
        self.assertIn(b"--dry", run("projects", "cleanup", env=self.variables()).stderr)
        for option, left in ("--dry", 4), ("--force", 3):
            output, _ = self.projects("cleanup", option)
            self.assertEqual(output, f"personal  {gone}\n")
            self.assertEqual(len(listed()), left)
        self.assertEqual(self.projects("cleanup", "--force")[0], "")
        self.projects("forget")
        self.projects("forget", status=1)
        self.assertEqual(listed(), configured)

    def test_without_groups_nothing_is_asked(self):
        self.global_file.write_text("""
            [profiles.claude.env]
            MISSING = { file = "missing" }
        """)
        for folder in self.other, self.work:
            self.starts("claude", folder)
        output, message = self.projects()
        self.assertEqual(output, "")
        self.assertIn("there are no project groups", message)
        self.assertFalse(self.answers.exists())
        # Not every profile has to be limited.
        self.configure('[project-groups]\npersonal = ["~/a"]\nwork = ["~/b"]')
        self.starts("claude", self.other)
        self.assertFalse(self.answers.exists())


if __name__ == "__main__":
    e2e.prepare()
    try:
        unittest.main(verbosity=2)
    finally:
        shutil.rmtree(e2e.ROOT)

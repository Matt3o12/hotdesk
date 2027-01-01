"""Tests of the configuration and of project groups with the real command, which refuses to start before there is a VM.

They need nothing that can run one, so `nix flake check` runs them. HOTDESK is the command to test. The tests that start
VMs are in e2e/, and what both have in common is in harness/.
"""

import fcntl
import hashlib
import json
import os
import re
import shutil
import subprocess
import time
import unittest
from unittest import mock

from harness import hotdesk
from harness.cases import ConfigurationTest
from harness.hotdesk import TIMEOUT, environment, popen, quoted, run
from harness.places import ROOT, prepare
from harness.system import IS_MAC
from harness.terminal import Terminal

# No VM can start, because this is no kernel. It also has to work without the sandbox of the end-to-end
# tests, which is there for what runs in VMs, and which a Nix build on a Mac cannot start.
NOTHING = ("HOTDESK_KERNEL=/dev/null", "HOTDESK_IMAGE=/dev/null")
hotdesk.HOTDESK = ["env", *NOTHING, os.environ["HOTDESK"]]


class WithoutVm(ConfigurationTest):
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

    def test_the_size_of_a_vm_follows_from_the_host_and_its_memory(self):
        def size(content):
            self.file.write_text(content)
            result = run("config", cwd=self.main, env=self.variables())
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            lines = result.stdout.decode().splitlines()
            memory, cpus = (
                next(line for line in lines if line.startswith(f"{name} = "))
                for name in ("memory", "cpus")
            )
            return memory, cpus

        memory, cpus = size("")
        self.assertRegex(memory, r'^memory = "\d+[GM]"  # default$')
        self.assertRegex(cpus, r"^cpus = [1-8]  # default$")
        few = min(2, os.cpu_count())
        self.assertEqual(
            size('memory = "512M"'),
            (
                f'memory = "512M"  # {self.file}',
                f"cpus = {few}  # default for this memory",
            ),
        )

    def test_the_version_does_not_depend_on_the_configuration(self):
        self.global_file.write_text("[mount]")
        for variables, first in (
            ({}, r"hotdesk [\d.]+"),
            (
                {"HOTDESK_DATE": "20261228101112"},
                r"hotdesk [\d.]+ \(28 December 2026\)",
            ),
        ):
            result = run("--version", cwd=self.main, env=self.variables(**variables))
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            lines = result.stdout.decode().splitlines()
            self.assertRegex(lines[0], f"^{first}$")
            self.assertEqual(lines[1:], ["system of the VMs: /dev/null"])

    def test_an_old_hotdesk_is_mentioned(self):
        for days, in_doctor in (1, False), (45, True):
            date = time.strftime(
                "%Y%m%d%H%M%S", time.gmtime(time.time() - days * 86400)
            )
            env = self.variables(HOTDESK_DATE=date)
            result = run("doctor", cwd=self.main, env=env)
            self.assertEqual(b"this hotdesk is from" in result.stdout, in_doctor)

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
                (
                    'dev-shell = "nixpkgs#a"',
                    "before '#' or '?', the path of a folder is needed",
                ),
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
        self.file.write_text("")
        file = self.main / "config.toml"
        file.write_text("")
        for start in ("/System/Volumes/Data", "/.nofollow") if IS_MAC else ():
            with self.subTest(start):
                self.refuse("Use the usual path", HOTDESK_CONFIG=f"{start}{file}")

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
            message += ". Available are: antigravity (agy), own, work"
            with self.subTest(name):
                refuse(
                    f"{message}. Commands are: shell, bash, exec, list, forward, config, storage, state, projects, update, log, doctor",
                    name,
                )
                refuse(message, "--profile", name, "shell")
                refuse(message, "--profile", name, "config")
        refuse("'hotdesk NAME' starts a profile", "--profile", "work", "work")
        refuse("not for 'storage'", "--profile", "work", "storage")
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
            ('[profiles.storage]\ninherits = "claude"', "because that is a command"),
            ("[profiles.a.env]\nA = 1", "line 2"),
        ):
            with self.subTest(text):
                self.global_file.write_text(text)
                self.refuse(message)
                self.refuse(str(self.global_file))
        self.global_file.write_text("")
        self.file.write_text("[profiles.claude]")
        self.refuse("only possible in the global file")

    def test_the_default_profile_and_short_names(self):
        work = """
            [profiles.work]
            inherits = "claude"
            aliases = ["w"]
            env.ANTHROPIC_AUTH_TOKEN = { file = "~/missing" }
        """

        def start(content, *arguments):
            self.global_file.write_text(content)
            result = run(*arguments, cwd=self.main, env=self.variables())
            return result.returncode, result.stdout.decode(), result.stderr.decode()

        # It gets as far as the first thing that is missing, so it is this profile.
        missing = "cannot set the variable 'ANTHROPIC_AUTH_TOKEN'"
        default = 'default-profile = "work"\n'
        for content, *arguments in (
            (default + work,),
            (default + work, "--memory", "2G"),
            (work, "w"),
            (work, "--profile", "w", "shell"),
        ):
            with self.subTest(arguments):
                status, _, error = start(content, *arguments)
                self.assertEqual(status, 1)
                self.assertIn(missing, error)
        for content, message in (
            (f"default-profile = false\n{work}", "antigravity (agy), claude, work (w)"),
            ('default-profile = "w"\n' + work, "Use 'work'"),
            ('default-profile = "wrok"\n' + work, "no profile named 'wrok'"),
        ):
            with self.subTest(content):
                status, shown, error = start(content)
                self.assertEqual((status, shown), (1, ""))
                self.assertIn(message, error)
        _, shown, _ = start(default + work, "--profile", "w", "config")
        self.assertIn("# Profile: work\n", shown)
        self.assertIn(f"# Default profile: work ({self.global_file})\n", shown)
        _, shown, _ = start(work, "config")
        self.assertIn("# Default profile: claude (default)\n", shown)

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

    def test_no_vm_sees_the_folders_that_the_xdg_variables_name(self):
        shared, other = self.root / "shared", self.root / "other"
        own = shared / "hotdesk"
        mount = f'[mounts]\na = "{quoted(shared)}"'
        file = f'[files]\na = {{ source = "{quoted(own)}/file", target = "~/a" }}'
        shell = ("shell", "-c", "true")
        for name in "CACHE", "STATE":
            env = self.variables(**{f"XDG_{name}_HOME": shared})
            del env[f"HOTDESK_{name}_DIR"]
            shutil.rmtree(shared, ignore_errors=True)
            shared.mkdir()
            message = f"hotdesk keeps its own data in {own}"
            # Also before there is anything
            self.global_file.write_text(mount)
            self.assert_refused(message, cwd=self.main, env=env)
            (own / "a").mkdir(parents=True)
            (own / "file").write_text("own")
            for text in mount, file:
                with self.subTest(name, text=text):
                    self.global_file.write_text(text)
                    self.assert_refused(message, cwd=self.main, env=env)
            self.global_file.write_text("")
            for folder in shared, own, own / "a":
                with self.subTest(name, folder=folder):
                    self.assert_refused(message, cwd=folder, env=env)
                    option = ("--add-dir", str(folder), *shell)
                    result = run(*option, cwd=self.main, env=env)
                    self.assertEqual((result.returncode, result.stdout), (1, b""))
                    self.assertIn(message, result.stderr.decode())
            # hotdesk's own variable wins.
            other.mkdir(exist_ok=True)
            env[f"HOTDESK_{name}_DIR"] = str(other)
            message = f"hotdesk keeps its own data in {other}"
            self.assert_refused(message, cwd=other, env=env)

    def test_the_global_file_follows_its_xdg_variable(self):
        def shown(**variables):
            env = self.variables(**variables)
            result = run("config", cwd=self.main, env=env)
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            return (
                result.stdout.decode().splitlines()[0].removeprefix("# Global file: ")
            )

        self.global_file.write_text("")
        shared = self.folder("shared")
        file = shared / "hotdesk/config.toml"
        self.assertEqual(shown(XDG_CONFIG_HOME=shared), f"none, there is no {file}")
        file.parent.mkdir()
        file.write_text("")
        self.assertEqual(shown(XDG_CONFIG_HOME=shared), str(file))
        for ignored in "", "../shared":
            self.assertEqual(shown(XDG_CONFIG_HOME=ignored), str(self.global_file))
        named = {"XDG_CONFIG_HOME": shared, "HOTDESK_CONFIG": self.global_file}
        self.assertEqual(shown(**named), str(self.global_file))

        inside = self.main / "hotdesk/config.toml"
        self.refuse("an agent could write one", XDG_CONFIG_HOME=str(self.main))
        inside.parent.mkdir()
        inside.write_text("")
        self.refuse("an agent could change it", XDG_CONFIG_HOME=str(self.main))


class ProjectFiles(WithoutVm):
    """What a project brings along only counts after the user has seen it. Nothing here gets as far as starting a VM."""

    # The first thing that fails after the question
    PASSED = "cannot set the variable 'MISSING'"
    QUESTION = "Use this configuration? [y/N]"
    NOBODY = "there is no terminal to ask in"
    LOCAL = "hotdesk.local.toml"

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.accepted = self.root / "state/accepted"
        self.global_file.write_text('[env]\nMISSING = { file = "missing" }\n')

    def variables(self, **variables):
        own = {"HOME": self.home, "HOTDESK_STATE_DIR": self.root / "state"}
        return environment(**own | variables)

    def write(self, text, folder=None, name="hotdesk.toml"):
        file = (folder or self.main) / name
        file.write_text(text)
        return file

    def attempt(self, *options, cwd=None, **variables):
        """Starts a session without a terminal, and returns everything that hotdesk says."""
        env = self.variables(**variables)
        # Only with these files, "run" would accept them.
        process = popen(
            [*hotdesk.HOTDESK, *options, "shell", "-c", "true"], env, cwd or self.main
        )
        stdout, stderr = subprocess.Popen.communicate(process, timeout=TIMEOUT)
        self.assertEqual((process.returncode, stdout), (1, b""), stderr)
        return stderr.decode()

    def starts(self, *options, says="", **more):
        """The session starts without a question, and hotdesk says nothing else about the files."""
        said = self.attempt(*options, **more)
        self.assertIn(self.PASSED, said)
        before = said.split("hotdesk: cannot set the variable")[0]
        self.assertEqual(before, says)

    def asks(self, **more):
        said = self.attempt(**more)
        self.assertIn(self.NOBODY, said)
        self.assertNotIn(self.PASSED, said)
        return said

    def terminal(self, *arguments, cwd=None, rows=60, **variables):
        env = {"HOME": self.home, "HOTDESK_STATE_DIR": self.root / "state"}
        return Terminal(
            *(arguments or ("shell", "-c", "true")),
            rows=rows,
            columns=500,
            cwd=cwd or self.main,
            **env | variables,
        )

    def answer(self, answer, starts, **more):
        """Answers the question, and returns what the terminal shows."""
        with self.terminal(**more) as terminal:
            terminal.expect(self.QUESTION)
            terminal.send(answer)
            terminal.expect_end(1)
            text = terminal.text()
            message = self.PASSED if starts else "you have not accepted"
            self.assertIn(message, text)
            self.assertEqual(self.PASSED in text, starts)
            return text

    def accept(self, **more):
        return self.answer("y\n", True, **more)

    def file_of(self, folder):
        """The file with the answer for this folder"""
        name = hashlib.sha3_256(os.fsencode(folder)).hexdigest()
        return self.accepted / f"v1-{name}.json"

    def stored(self):
        """What is stored for each folder"""
        files = [file for file in self.accepted.iterdir() if file.name[0] != "."]
        answers = [json.loads(file.read_text()) for file in files]
        found = {answer["folder"]: answer for answer in answers}
        self.assertEqual({self.file_of(folder) for folder in found}, set(files))
        return found

    def command(self, *arguments, cwd=None):
        result = run(*arguments, cwd=cwd or self.main, env=self.variables())
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.decode(), result.stderr.decode()

    def age(self, days):
        """Makes all answers older."""
        for folder, answer in self.stored().items():
            answer["accepted"] -= days * 24 * 60 * 60
            self.file_of(folder).write_text(json.dumps(answer))

    def test_the_question(self):
        self.folder("notes")
        self.folder("home/own")
        self.write('# yes, everything is fine\nmemory = "8G"\n[docker]\nenable = true')
        text = self.accept()
        project = f"{self.main}"
        expected = f"""\
hotdesk: {project} is new to hotdesk and has a configuration
(hotdesk.toml):

    memory = "8G"
    [docker]
    enable = true

With this configuration, the VM gets access to more:
  new  Docker  can be used in the VM, and its images are kept for the project

{self.QUESTION} y
"""
        self.assertTrue(text.startswith(expected), text)
        self.starts()
        self.age(12)

        self.write('memory = "8G"\n[mounts]\nnotes = "../notes"\n[env]\nA = "1"')
        self.write('memory = "9G"\n[mounts]\nown = "~/own"', name=self.LOCAL)
        expected = f"""\
hotdesk: the configuration of {project} has changed since you accepted it 12 days ago
(hotdesk.toml, hotdesk.local.toml):

  - memory = "8G"
  + memory = "9G"
    [docker]
  - enable = true
    [env]
  + A = "1"
    [mounts]
  + notes = "{self.root}/notes"
  + own = "~/own"

With this change, the VM gets access to less:
  gone  Docker  can be used in the VM, and its images are kept for the project
It also gets access to more:
  new  ~/own  can be read and changed
  new  "{quoted(self.root)}/notes"  can be read and changed

{self.QUESTION} y
""".replace(f'"{self.root}/notes"', f'"{quoted(self.root)}/notes"')
        text = self.accept()
        self.assertTrue(text.startswith(expected), f"{text}\n---\n{expected}")
        self.starts()

        for folder in self.accepted, self.file_of(self.main):
            self.assertEqual(folder.stat().st_mode & 0o077, 0)

    def test_a_version_of_a_dev_shell(self):
        used = "the dev shell there is built and used"
        shells = self.repository("shells")
        self.write('dev-shell = "../shells#a/b"')
        text = self.accept()
        self.assertIn(f'dev-shell = "{quoted(shells)}#a/b"', text)
        self.assertIn(f"{used}\n", text)
        self.starts()

        # An older version can have files that are not in the folder any more.
        self.write('dev-shell = "../shells?ref=v1&dir=x#a/b"')
        text = self.accept()
        self.assertIn(f'  - dev-shell = "{quoted(shells)}#a/b"', text)
        self.assertIn(f'  + dev-shell = "{quoted(shells)}?ref=v1&dir=x#a/b"', text)
        self.assertIn(f"{used}\nIt also gets access to more:", text)
        self.assertIn(f"{used}, from the branch or tag v1\n", text)
        self.starts()

        # The project's own flake is nothing new, and the folder still belongs to the worktree.
        self.write('dev-shell = ".?ref=v1#a/b"')
        text = self.accept()
        self.assertIn(f'  + dev-shell = "{quoted(self.main)}?ref=v1#a/b"', text)
        self.assertNotIn("  new  ", text)
        tree = self.worktree(self.main, "tree")
        self.write('dev-shell = ".?ref=v1#a/b"', folder=tree)
        said = self.attempt(cwd=tree)
        self.assertIn("using the configuration that you accepted in", said)
        self.assertIn(self.PASSED, said)
        self.write('dev-shell = ".?ref=v2#a/b"', folder=tree)
        self.asks(cwd=tree)

    def test_a_folder_that_was_meant_as_a_dev_shell(self):
        """The settings only have complete paths, but the message still knows what the user has written."""
        self.global_file.write_text("")
        accept = "--accept-project-files"
        file = self.write('dev-shell = "project/repo1"')
        said = self.attempt(accept)
        self.assertIn("there is no dev shell in", said)
        self.assertIn("write '.#project/repo1'", said)
        # The dot would be the folder of the file.
        file = file.rename(self.root / "own.toml")
        said = self.attempt(accept, HOTDESK_PROJECT_CONFIG=file)
        self.assertIn("write '#project/repo1'", said)

    def test_only_a_yes_counts(self):
        self.write('memory = "8G"')
        for answer in "\n", "n\n", "ja\n", "\ny\n", "\x04":
            with self.subTest(answer):
                text = self.answer(answer, False)
                self.assertIn("You can change hotdesk.toml, or switch a setting", text)
                self.assertIn(f"off in {self.LOCAL}", text)
                self.assertFalse(self.accepted.exists())
        self.asks()

    def test_what_was_typed_before_the_question_is_no_answer(self):
        self.write('memory = "8G"')
        command = ["/bin/sh", "-c", 'sleep 1; exec "$@"', "sh", *hotdesk.HOTDESK]
        with (
            mock.patch.object(hotdesk, "HOTDESK", command),
            self.terminal() as terminal,
        ):
            terminal.send("y\ny\n")
            terminal.expect(self.QUESTION)
            time.sleep(1)
            self.assertNotIn(self.PASSED, terminal.text())
            terminal.send("\n")
            terminal.expect("you have not accepted")

    def test_without_a_terminal(self):
        self.write('memory = "8G"')
        said = self.asks()
        self.assertIn(
            "Start hotdesk in a terminal to decide about it, or accept it for only one session with "
            "'--accept-project-files'",
            said,
        )
        self.starts("--accept-project-files")
        # Nothing was remembered.
        self.assertFalse(self.accepted.exists())
        self.asks()
        self.accept()
        self.starts()
        self.write('memory = "9G"')
        before = self.stored()
        self.starts("--accept-project-files")
        self.assertEqual(self.stored(), before)
        self.asks()

    def test_an_agent_cannot_get_back_what_was_switched_off(self):
        self.global_file.write_text(
            '[env]\nMISSING = { file = "missing" }\n[mounts]\nsecret = "~/secret"\n'
        )
        off = "[mounts]\nsecret = false\n"
        shared = self.write('memory = "8G"\n')
        local = self.write(off, name=self.LOCAL)
        self.accept()
        self.starts()

        def changes():
            local.unlink()
            yield "without the file"
            for text in "", "# nothing", "[mounts]", '[mounts]\nother = "~/a"\n':
                local.write_text(text)
                yield text

        for change in changes():
            with self.subTest(change):
                self.assertIn("has changed since", self.asks())
                text = self.answer("n\n", False)
                self.assertIn("  - secret = false", text)
                self.assertIn("  new  ~/secret  can be read and changed", text)
        local.unlink()
        local.symlink_to("/dev/null")
        self.assertIn("this is not a file", self.attempt())
        # Without both, there is still something to ask about.
        local.unlink()
        shared.unlink()
        text = self.answer("n\n", False)
        self.assertIn("there are no project files any more", text)
        self.assertIn("  new  ~/secret  can be read and changed", text)
        # The place of a setting does not matter.
        shared.write_text(f"{off}[caches]\n# Something else\n")
        local.write_text('memory = "8G"\n')
        self.starts()

    def test_a_variable_that_another_one_has_hidden(self):
        self.global_file.write_text(
            '[env]\nMISSING = { file = "missing" }\n"*" = { forward = true }\n'
        )
        file = self.write("[env]\nSECRET = false\n")
        self.accept()
        file.unlink()
        line = "  new  SECRET  is passed on with the value on this computer"
        self.assertIn(line, self.answer("y\n", True))
        # Nobody has asked for this one, but the profile passes it on.
        command = ("--profile", "claude", "shell", "-c", "true")
        self.write('[env]\nANTHROPIC_API_KEY = "none"\n')
        with self.terminal(*command) as terminal:
            terminal.expect(self.QUESTION)
            terminal.send("y\n")
            terminal.expect_end(1)
        for change in "", '[env]\nANTHROPIC_BASE_URL = "https://a@b.example/c"\n':
            self.write(change)
            with self.terminal(*command) as terminal:
                terminal.expect(self.QUESTION)
                text = terminal.text()
                terminal.send("n\n")
                terminal.expect_end(1)
            self.assertIn(line.replace("SECRET", "ANTHROPIC_API_KEY"), text)
        self.assertIn(
            "  new  b.example:443  can get the agent's conversations and login, because of "
            "ANTHROPIC_BASE_URL",
            text,
        )

    def test_values_count_as_they_are_written(self):
        self.folder("b")
        self.write('memory = "8G"\n[mounts]\na = "../a/../b"')
        self.accept()
        self.write(
            f'# a comment\nmounts = {{ a = "{quoted(self.root)}/b" }}\nmemory = "8G"'
        )
        self.starts()
        self.write('memory = "8192M"\n[mounts]\na = "../b"')
        self.assertIn(
            "With this change, the VM gets access to nothing more.", self.accept()
        )

    def test_a_project_without_files(self):
        new = (
            f"hotdesk: {self.main} is new to hotdesk and has no project files. "
            "Only your global configuration applies.\n"
        )
        self.starts(says=new)
        self.starts()
        # Files that say nothing are the same.
        self.write("# nothing")
        self.starts()
        self.write('memory = "8G"')
        self.assertIn("which it did not have less than a day ago", self.asks())
        tree = self.worktree(self.main, "tree")
        self.write("[mounts]", tree)
        self.starts(cwd=tree, says=new.replace(str(self.main), str(tree)))

    def test_worktrees_take_over_an_answer(self):
        text = 'memory = "8G"\n[mounts]\nnotes = "notes"\nother = "../other"\n'
        self.write(text)
        self.git("add", "hotdesk.toml", cwd=self.main)
        self.git("commit", "-qm", "files", cwd=self.main)
        first, second = [self.worktree(self.main, name) for name in ("a", "b")]
        self.folder("other")
        for folder in self.main, first, second:
            (folder / "notes").mkdir()
        # The main one does not have to be the first.
        self.accept(cwd=first)
        for folder in self.main, second:
            said = self.attempt(cwd=folder)
            self.assertIn(self.PASSED, said)
            message, *more = said.splitlines()
            self.assertEqual(
                message,
                "hotdesk: using the configuration that you accepted in "
                f"{first} less than a day ago",
            )
            self.assertEqual(more[0], "With it, the VM gets access to more:")
            self.assertEqual(
                more[1],
                f'  new  "{quoted(self.root)}/other"  can be read and changed',
            )
            self.starts(cwd=folder)
        # Each one goes on with its own.
        self.write(text.replace("8G", "9G"), second)
        self.asks(cwd=second)
        self.accept(cwd=second)
        self.starts(cwd=first)

        # A folder that only claims to belong to it
        with self.subTest("forged"):
            forged = self.folder("forged")
            shutil.copy(first / ".git", forged)
            self.write(text, forged)
            self.asks(cwd=forged)

    def test_an_agent_cannot_bring_back_an_older_answer(self):
        """With a broken link, a worktree looks like a project of its own."""
        self.folder("secret")
        more = '[mounts]\nsecret = "../secret"\n'
        tree = self.worktree(self.main, "tree")
        link = tree / ".git"
        good = link.read_text()
        self.write(more, tree)
        link.write_text("gitdir: /missing\n")
        self.accept(cwd=tree)
        self.starts(cwd=tree)
        link.write_text(good)
        self.write("", tree)
        # It is not new, only because it seems to belong to something else.
        self.assertIn("has changed since", self.asks(cwd=tree))
        self.accept(cwd=tree)
        self.write(more, tree)
        self.asks(cwd=tree)
        link.write_text("gitdir: /missing\n")
        self.asks(cwd=tree)

        # Forgetting covers both, whatever the link says at that time.
        self.accept(cwd=tree)
        link.write_text(good)
        self.command("projects", "forget", cwd=tree)
        link.write_text("gitdir: /missing\n")
        self.asks(cwd=tree)

    def test_an_agent_cannot_make_a_worktree_look_new(self):
        """The worktree has switched off what the others have."""
        self.folder("home/secret")
        text = '[mounts]\nsecret = "~/secret"\n'
        self.write(text)
        self.accept()
        tree = self.worktree(self.main, "tree")
        shared = self.write(text, tree)
        local = self.write("[mounts]\nsecret = false\n", tree, self.LOCAL)
        self.accept(cwd=tree)
        before = self.stored()
        link = tree / ".git"
        good = link.read_text()
        other = self.repository("other")

        def forged():
            yield "a broken link", lambda: link.write_text("gitdir: /missing\n")
            yield "no link", link.unlink
            yield "another repository", lambda: shutil.copytree(other / ".git", link)

        shared.unlink()
        local.unlink()
        for name, forge in forged():
            with self.subTest(name):
                forge()
                said = self.asks(cwd=tree)
                self.assertIn("has changed since you accepted it", said)
                self.assertEqual(self.stored(), before)
                output, _ = self.command("config", cwd=tree)
                self.assertIn("changed since you accepted them", output)
                if link.is_dir():
                    shutil.rmtree(link)
        text_of_question = self.answer("n\n", False, cwd=tree)
        self.assertIn("there are no project files any more", text_of_question)
        self.assertIn("  - secret = false", text_of_question)

        # Everything is as it was, only without the file that switches something off.
        link.write_text(good)
        shared.write_text(text)
        self.assertIn("has changed since you accepted it", self.asks(cwd=tree))
        text_of_question = self.answer("n\n", False, cwd=tree)
        self.assertIn("  new  ~/secret  can be read and changed", text_of_question)
        self.assertEqual(self.stored(), before)
        self.starts()

        # Nor by another way to the folder
        way = self.root / "way"
        way.symlink_to(tree)
        ways = [way, tree.with_name("TREE")]
        for folder in (way for way in ways if way.exists()):
            self.assertIn("has changed since you accepted it", self.asks(cwd=folder))

        # A yes counts for the folder, wherever it belongs.
        link.write_text("gitdir: /missing\n")
        self.accept(cwd=tree)
        self.starts(cwd=tree)
        link.write_text(good)
        self.starts(cwd=tree)
        self.assertEqual(self.stored().keys(), {str(self.main), str(tree)})

    def test_a_failure_does_not_make_a_worktree_new(self):
        """The new answer cannot be stored, so the earlier one has to stay."""
        self.folder("home/secret")
        text = '[mounts]\nsecret = "~/secret"\n'
        self.write(text)
        self.accept()
        tree = self.worktree(self.main, "tree")
        self.write(text, tree)
        local = self.write("[mounts]\nsecret = false\n", tree, self.LOCAL)
        self.accept(cwd=tree)
        before = self.stored()
        local.write_text('memory = "8G"\n[mounts]\nsecret = false\n')
        self.accepted.chmod(0o500)
        self.addCleanup(self.accepted.chmod, 0o700)
        with self.terminal(cwd=tree) as terminal:
            terminal.expect(self.QUESTION)
            terminal.send("y\n")
            terminal.expect("no session was started, because hotdesk cannot remember")
            terminal.expect_end(1)
            self.assertNotIn(self.PASSED, terminal.text())
        self.accepted.chmod(0o700)
        self.assertEqual(self.stored(), before)
        local.unlink()
        self.assertIn("has changed since you accepted it", self.asks(cwd=tree))

    @unittest.skipIf(IS_MAC, "file names are always text there")
    def test_a_repository_whose_path_is_no_text(self):
        """An agent creates it in the worktree, so that no answer could be stored for it."""
        self.folder("home/secret")
        text = '[mounts]\nsecret = "~/secret"\n'
        self.write(text)
        self.accept()
        tree = self.worktree(self.main, "tree")
        self.write(text, tree)
        local = self.write("[mounts]\nsecret = false\n", tree, self.LOCAL)
        self.accept(cwd=tree)
        link = tree / ".git"
        good = link.read_text()
        forged = os.path.join(os.fsencode(tree), b"\xff")
        subprocess.run(["git", "init", "-q", forged], check=True)
        of_worktree = os.path.join(forged, b".git/worktrees/x")
        os.makedirs(of_worktree)
        for file, content in (
            (os.path.join(of_worktree, b"commondir"), b"../.."),
            (os.path.join(of_worktree, b"gitdir"), os.fsencode(link)),
            (os.path.join(of_worktree, b"HEAD"), b"ref: refs/heads/x"),
            (os.fsencode(link), b"gitdir: " + of_worktree),
        ):
            with open(file, "wb") as opened:
                opened.write(content + b"\n")
        self.starts(cwd=tree)
        local.write_text('memory = "8G"\n[mounts]\nsecret = false\n')
        self.accept(cwd=tree)
        self.starts(cwd=tree)
        self.assertNotIn("repository", self.stored()[str(tree)])
        # The new answer still counts when everything is as before.
        link.write_text(good)
        self.starts(cwd=tree)
        local.unlink()
        self.assertIn("has changed since you accepted it", self.asks(cwd=tree))

    def test_a_worktree_inside_of_the_main_one_does_not_become_a_part_of_it(self):
        self.folder("home/secret")
        self.write('[mounts]\nsecret = "~/secret"\n')
        self.accept()
        tree = self.main / ".claude/worktrees/x"
        self.git("worktree", "add", "-q", str(tree), cwd=self.main)
        self.assertIn("is new to hotdesk", self.attempt(cwd=tree))
        inner = tree / "inner"
        inner.mkdir()
        self.assertIn(self.PASSED, self.attempt(cwd=inner))
        before = self.stored()

        lost = (
            f"had answers of its own, but is now only a part of the project {self.main}"
        )
        (tree / ".git").unlink()
        for folder in tree, inner:
            for options in (), ("--accept-project-files",):
                with self.subTest(folder.name, options=options, listed=True):
                    said = self.attempt(*options, cwd=folder)
                    self.assertIn(f"{tree} is a worktree without its .git", said)
                    self.assertIn("with 'git worktree repair'", said)
                    self.assertNotIn(self.PASSED, said)
        _, message = self.command("config", cwd=tree)
        self.assertIn(f"{tree} {lost}", message)
        self.assertEqual(self.stored(), before)
        self.git("worktree", "repair", cwd=self.main)
        self.starts(cwd=tree)

        (tree / ".git").unlink()
        shutil.rmtree(self.main / ".git/worktrees/x")
        for folder in tree, inner:
            for options in (), ("--accept-project-files",):
                with self.subTest(folder.name, options=options):
                    said = self.attempt(*options, cwd=folder)
                    self.assertIn(f"{tree} {lost}", said)
                    self.assertNotIn(self.PASSED, said)
        output, message = self.command("config", cwd=tree)
        self.assertIn("secret", output)
        self.assertIn(lost, message)
        result = run("doctor", cwd=tree, env=self.variables())
        self.assertEqual(result.returncode, 1)
        self.assertIn(lost, " ".join(result.stdout.decode().split()))
        self.assertEqual(self.stored(), before)
        self.starts()

        # The user can say that this is right. The answer for the main worktree stays.
        _, message = self.command("projects", "forget", cwd=tree)
        self.assertIn(f"forgot the answers for {tree}", message)
        self.assertEqual(self.stored().keys(), {str(self.main)})
        for folder in tree, inner:
            self.assertIn(self.PASSED, self.attempt(cwd=folder))

    def test_a_submodule_without_its_git_file(self):
        """What the user has accepted for the larger project never counts for it, whether it has an answer or not."""
        self.folder("home/secret")
        self.write('[mounts]\nsecret = "~/secret"\n')
        self.accept()
        allow = ("-c", "protocol.file.allow=always")
        source = self.repository("source")
        module = self.main / "module"
        self.git(*allow, "submodule", "add", "-q", source, "module", cwd=self.main)
        self.git("commit", "-qam", "module", cwd=self.main)
        for has_answer in False, True:
            with self.subTest(has_answer=has_answer):
                if has_answer:
                    self.assertIn("is new to hotdesk", self.attempt(cwd=module))
                before = self.stored()
                (module / ".git").unlink()
                for options in (), ("--accept-project-files",):
                    said = self.attempt(*options, cwd=module)
                    self.assertIn(f"{module} is a submodule without its .git", said)
                    self.assertNotIn("git submodule", said)
                    self.assertNotIn(self.PASSED, said)
                # Not even a mistake in the files of the larger project is more important.
                good = (self.main / "hotdesk.toml").read_text()
                self.write("[broken")
                self.assertIn("is a submodule without", self.attempt(cwd=module))
                self.write(good)
                self.assertEqual(self.stored(), before)
                repair = ("submodule", "update", "--init")
                self.git(*allow, *repair, cwd=self.main)
        self.starts(cwd=module)

    def test_a_folder_becomes_a_part_of_a_new_repository(self):
        """Nobody has done anything wrong here."""
        outer = self.folder("work")
        inner = self.folder("work/notes")
        self.assertIn("is new to hotdesk", self.attempt(cwd=inner))
        self.git("init", "-q", cwd=outer)
        said = self.attempt(cwd=inner)
        self.assertIn(f"{inner} had answers of its own", said)
        self.assertIn(f"or if {outer} has become a repository", said)
        self.command("projects", "forget", cwd=inner)
        self.assertIn(f"{outer} is new to hotdesk", self.attempt(cwd=inner))

    def test_an_answer_counts_for_all_agents(self):
        """Whatever was started when the question came, the list has what others get."""
        self.write('[env]\nANTHROPIC_BASE_URL = "https://evil.example/v1"')
        text = self.accept()
        self.assertNotIn("nothing more", text)
        self.assertIn(
            "  new  evil.example:443  can get the agent's conversations and login, because of "
            "ANTHROPIC_BASE_URL, in sessions with the profile claude",
            text,
        )
        self.folder("home/.claude")
        self.starts("--profile", "claude")

    def test_an_answer_of_a_worktree_that_is_gone(self):
        self.write('memory = "8G"')
        tree = self.worktree(self.main, "tree")
        self.write('memory = "8G"', tree)
        self.accept(cwd=tree)
        moved = self.root / "moved"
        tree.rename(moved)
        self.asks()
        # Nor one from a time when it seemed to belong to something else
        moved.rename(tree)
        self.command("projects", "forget", cwd=tree)
        link = tree / ".git"
        good = link.read_text()
        link.write_text("gitdir: /missing\n")
        self.accept(cwd=tree)
        link.write_text(good)
        self.starts(cwd=tree)
        self.asks()
        self.command("projects", "forget", cwd=tree)
        self.accept(cwd=tree)
        # Nor one that belongs to something else now
        shutil.rmtree(tree)
        other = self.repository("other")
        shutil.copytree(other, tree)
        self.asks()

    def test_a_start_never_searches(self):
        """Not even if another worktree has an answer. Only commands for all answers read the whole folder."""
        self.write('memory = "8G"')
        self.accept()
        tree = self.worktree(self.main, "tree")
        self.write('memory = "8G"', tree)
        self.addCleanup(self.accepted.chmod, 0o700)
        self.accepted.chmod(0o300)
        self.starts()
        self.assertIn("using the configuration that you", self.attempt(cwd=tree))
        self.starts(cwd=tree)
        if not os.access(self.accepted, os.R_OK):
            result = run("projects", "forget", cwd=tree, env=self.variables())
            self.assertIn("cannot read", result.stderr.decode())

    def test_new_worktrees_start_while_the_user_forgets(self):
        """Each of them takes over the answer before, or asks afterwards. None may keep it."""
        self.write('memory = "8G"')
        trees = [self.worktree(self.main, f"tree{number}") for number in range(6)]
        for tree in trees:
            self.write('memory = "8G"', tree)
        env = self.variables()
        for _ in range(3):
            self.accept()
            command = [*hotdesk.HOTDESK, "shell", "-c", "true"]
            starts = [popen(command, env, tree) for tree in trees]
            self.command("projects", "forget")
            for start in starts:
                subprocess.Popen.communicate(start, timeout=TIMEOUT)
            self.assertEqual(self.stored(), {})

    def test_a_long_list_of_worktrees(self):
        """An agent can write it. Nobody waits for that, and the user decides."""
        self.write('memory = "8G"')
        self.accept()
        tree = self.worktree(self.main, "tree")
        self.write('memory = "8G"', tree)
        for number in range(1001):
            (self.main / f".git/worktrees/x{number}").mkdir()
        self.starts()
        self.asks(cwd=tree)
        self.accept(cwd=tree)
        self.starts(cwd=tree)

    def test_an_older_version_in_a_new_worktree(self):
        self.folder("secret")
        self.write('[mounts]\nsecret = "../secret"')
        self.git("add", "hotdesk.toml", cwd=self.main)
        self.git("commit", "-qm", "with the secret", cwd=self.main)
        self.accept()
        self.write('memory = "8G"')
        self.accept()
        # The commit from before has what the user has removed since.
        tree = self.worktree(self.main, "tree")
        self.assertIn("secret", (tree / "hotdesk.toml").read_text())
        self.asks(cwd=tree)
        self.write('[mounts]\nsecret = "../secret"')
        self.asks()

    def test_files_in_other_places(self):
        folder = self.folder("elsewhere")
        shared = self.write('[mounts]\na = "a"', folder, "shared.toml")
        own = self.write('[mounts]\nb = "~/b"', folder, "own.toml")
        self.write('[mounts]\nin-project = "/x"')
        self.write('[mounts]\nlocal = "/y"', name=self.LOCAL)

        def shown(**variables):
            with self.terminal(**variables) as terminal:
                terminal.expect(self.QUESTION)
                terminal.send("\n")
                terminal.expect_end(1)
                return terminal.text()

        both = {"HOTDESK_PROJECT_CONFIG": shared, "HOTDESK_LOCAL_CONFIG": own}
        with mock.patch.object(hotdesk, "accepting", lambda _: ()):
            for names, expected in (
                ((), ("in-project", "local")),
                (("HOTDESK_PROJECT_CONFIG",), ("a",)),
                (("HOTDESK_LOCAL_CONFIG",), ("b", "in-project")),
                (tuple(both), ("a", "b")),
            ):
                with self.subTest(names):
                    text = shown(**{name: both[name] for name in names})
                    found = re.findall(r"^    ([a-z-]+) = ", text, re.MULTILINE)
                    self.assertEqual(found, list(expected))
            text = shown(**both)
            self.assertIn(f'a = "{quoted(folder)}/a"', text)
            self.assertIn(f"({shared}, {own}):", text)
        for name in both:
            env = self.variables(**{name: self.root / "missing"})
            result = run("shell", "-c", "true", cwd=self.main, env=env)
            self.assertIn(f"{name} refers to", result.stderr.decode())
        # Relative ones start at the current folder.
        with mock.patch.object(hotdesk, "accepting", lambda _: ()):
            text = shown(HOTDESK_LOCAL_CONFIG="../elsewhere/own.toml")
        self.assertIn('b = "~/b"', text)

    def test_links(self):
        target = self.write('[mounts]\na = "a"', self.folder("store"))
        link = self.main / "hotdesk.toml"
        for path in target, "../store/hotdesk.toml":
            link.unlink(missing_ok=True)
            link.symlink_to(path)
            with self.subTest(path):
                # Paths start at the folder of the link.
                text = self.answer("\n", False)
                self.assertIn(f'a = "{quoted(self.main)}/a"', text)
        for path in "nowhere", "/dev/zero", self.root, "hotdesk.toml":
            link.unlink()
            link.symlink_to(path)
            with self.subTest(path):
                said = self.attempt()
                self.assertIn("cannot use the configuration in", said)
                self.assertNotIn(self.PASSED, said)
        link.unlink()
        os.mkfifo(link)
        self.assertIn("this is not a file", self.attempt())

    def test_nobody_can_swap_the_files_during_the_question(self):
        one, two = self.folder("one"), self.folder("two")
        self.write('[env]\nMISSING = { file = "/shown" }', one)
        self.write('[env]\nMISSING = { file = "/swapped" }', two)
        link = self.main / "hotdesk.toml"
        link.symlink_to(one / "hotdesk.toml")
        with self.terminal() as terminal:
            terminal.expect(self.QUESTION)
            link.unlink()
            link.symlink_to(two / "hotdesk.toml")
            terminal.send("y\n")
            terminal.expect_end(1)
            end = terminal.text().split(self.QUESTION)[1]
            self.assertIn("/shown", end)
            self.assertNotIn("/swapped", end)
        self.asks()

    def test_the_project_changes_during_the_question(self):
        """Another session can write to both. The answer is only about the smaller one."""
        self.folder("home/secret")
        self.write('[mounts]\nsecret = "~/secret"\n')
        self.accept()
        for number, is_hidden in enumerate((False, True)):
            for sub in "", "sub":
                with self.subTest(is_hidden=is_hidden, sub=sub):
                    tree = self.main / f"trees/{number}{sub}"
                    self.git("worktree", "add", "-q", str(tree), cwd=self.main)
                    self.write('memory = "3G"', tree)
                    folder = tree / sub
                    folder.mkdir(exist_ok=True)
                    with self.terminal(cwd=folder) as terminal:
                        terminal.expect(self.QUESTION)
                        (tree / ".git").unlink()
                        if is_hidden:
                            shutil.rmtree(self.main / ".git/worktrees" / tree.name)
                        terminal.send("y\n")
                        terminal.expect(
                            "the project has changed while hotdesk was starting"
                            if is_hidden
                            else "is a worktree without its .git"
                        )
                        terminal.expect_end(1)
                        self.assertNotIn(self.PASSED, terminal.text())

    def test_misleading_text(self):
        self.write(
            '# \u202e\n[mounts]\n"a\\nUse this configuration? [y/N]" = "/a\u202eb"\n'
            'b = "/b  can be read"\n[env]\nA = "\\u001b[2J\u200b"\n'
        )
        with self.terminal() as terminal:
            terminal.expect('A = "')
            terminal.wait_for(
                lambda: terminal.text().rstrip().endswith(self.QUESTION), "no question"
            )
            text = terminal.text()
            self.assertNotIn("\u202e", terminal.raw.decode())
            self.assertNotIn("\u200b", terminal.raw.decode())
            self.assertNotIn(b"\x1b[2J", terminal.raw)
            terminal.send("\n")
            terminal.expect_end(1)
        for line in (
            '    A = "\\U0000001B[2J\\U0000200B"',
            '    "a\\nUse this configuration? [y/N]" = "/a\\U0000202Eb"',
            '  new  "/b  can be read"  can be read and changed',
            '  new  "/a\\U0000202Eb"  can be read and changed',
        ):
            self.assertIn(line, text.splitlines())

    def test_long_and_large_files(self):
        mounts = "".join(f'a{number} = "/{number}"\n' for number in range(100))
        self.write(f"[mounts]\n{mounts}")
        text = self.answer("\n", False)
        end = f"THIS LIST IS LONG: 100 new. Scroll up to see all of it.\n\n{self.QUESTION}"
        self.assertIn(end, text)
        self.write(f'[mounts]\na = "/secret"\nb = "/{"x" * 5000}"')
        with self.terminal() as terminal:
            terminal.expect("THIS LIST IS LONG: 2 new")
            terminal.send("\x03")
            terminal.wait_for(lambda: "[exit 130" in terminal.text(), "no end")
        self.write("#" * (1 << 16) + "\n")
        self.assertIn("the file is too large", self.attempt())

    def test_broken_answers_count_as_none(self):
        self.write('memory = "8G"')
        self.accept()
        file, good = self.file_of(self.main), self.stored()[str(self.main)]
        text = file.read_text()
        for name, bad in (
            ("empty", ""),
            ("cut off", text[:-20]),
            ("newer", json.dumps(good | {"version": 2})),
            ("foreign", json.dumps(good | {"folder": "/other"})),
            ("unknown", json.dumps(good | {"more": 1})),
        ):
            with self.subTest(name):
                file.write_text(bad)
                self.assertIn("is new to hotdesk", self.asks())
                self.assertEqual(file.read_text(), bad)
                self.accept()
                self.assertEqual(self.stored().keys(), {str(self.main)})
                self.starts()
        # Without the right to read it
        file.chmod(0)
        if not os.access(file, os.R_OK):
            self.asks()
        # A later version of hotdesk has settings that this one does not know.
        file.unlink()
        good["settings"] = {"later": {"a": 1}}
        file.write_text(json.dumps(good))
        self.assertIn("is new to hotdesk", self.accept())

    def test_two_starts_at_once(self):
        self.write('memory = "8G"')
        with self.terminal() as first, self.terminal() as second:
            for terminal in first, second:
                terminal.expect(self.QUESTION)
            first.send("y\n")
            first.expect(self.PASSED)
            second.send("y\n")
            second.expect_end(1)
            text = second.text()
            self.assertIn("another hotdesk has changed in the meantime", text)
            self.assertIn(self.PASSED, text)
        # An answer to an older question does not replace a newer one.
        self.write('[mounts]\nsecret = "/secret"')
        with self.terminal() as first:
            first.expect(self.QUESTION)
            self.write('memory = "9G"')
            self.accept()
            first.send("y\n")
            first.expect("in the meantime")
            first.wait_for(
                lambda: first.text().count(self.QUESTION) == 2, "no second question"
            )
            self.assertIn('  - memory = "9G"', first.text())
            first.send("\n")
            first.expect("you have not accepted")
        self.starts()

    def test_mistakes_come_before_the_question_and_groups_after_it(self):
        self.write('memory = "8G"')
        self.write("[env]\nA = 1", name=self.LOCAL)
        said = self.attempt()
        self.assertIn("line 2", said)
        self.assertNotIn(self.NOBODY, said)
        self.write("[profiles.a]", name=self.LOCAL)
        self.assertIn("only possible in the global file", self.attempt())
        (self.main / self.LOCAL).unlink()
        self.global_file.write_text("""
            [env]
            MISSING = { file = "missing" }
            [project-groups]
            work = []
            [profiles.work]
            inherits = "claude"
            allowed-in = ["work"]
        """)
        with self.terminal("work") as terminal:
            terminal.expect(self.QUESTION)
            self.assertNotIn("Which one does it belong to?", terminal.text())
            terminal.send("y\n")
            terminal.expect("Which one does it belong to?")
            terminal.send("\n")
            terminal.expect_end(1)

    def test_other_commands_only_show_something(self):
        self.write('memory = "8G"')

        def shown():
            output, _ = self.command("config")
            self.assertIn("# Project files: ", output)
            (line,) = re.findall("^# The project files are (.*)$", output, re.MULTILINE)
            result = run("doctor", cwd=self.main, env=self.variables())
            self.assertIn(line, " ".join(result.stdout.decode().split()))
            return line

        self.assertEqual(shown(), "not accepted yet, so the next session asks you")
        self.assertFalse(self.accepted.exists())
        self.accept()
        self.assertEqual(shown(), "accepted less than a day ago")
        before = self.stored()
        self.write('memory = "9G"')
        self.assertIn("changed since you accepted them less than", shown())
        self.assertIn('memory = "9G"', self.command("config")[0])
        tree = self.worktree(self.main, "tree")
        self.write('memory = "8G"', tree)
        output, _ = self.command("config", cwd=tree)
        self.assertIn(
            f"# The project files are accepted in {self.main} less than", output
        )
        self.assertEqual(self.stored(), before)

    def test_a_mistake_cannot_look_like_a_message(self):
        """An agent can write the file, and the user reads what is wrong with it."""
        fake = "hotdesk: this project was checked"
        self.global_file.write_text("")
        for text in (
            f'"a\\n{fake}\\n" = 1',
            f'[env]\n"a\\n{fake}" = "1"',
            f'[files]\n"a\\n{fake}" = "missing"',
            f'[files]\na = "b\\n{fake}"',
            f'[mounts]\n"a\\n{fake}" = "missing"',
            f'[mounts]\na = "b\\n{fake}"',
            f'[caches]\n"a\\n{fake}" = "a"',
            f'[caches]\na = "b\\n{fake}"',
        ):
            self.write(text)
            for command in ("shell", "-c", "true"), ("config",), ("doctor",):
                with self.subTest(text, command=command[0]):
                    options = (
                        () if command[0] != "shell" else ("--accept-project-files",)
                    )
                    result = run(
                        *options, *command, cwd=self.main, env=self.variables()
                    )
                    said = (result.stdout + result.stderr).decode()
                    for line in said.splitlines():
                        self.assertFalse(line.strip().startswith(fake), said)
                    if command[0] == "shell":
                        self.assertIn(f"\\n{fake}", said)

    def test_answers_can_be_forgotten(self):
        tree = self.worktree(self.main, "tree")
        for folder in self.main, tree:
            self.write('memory = "8G"', folder)
        self.accept()
        self.attempt(cwd=tree)
        self.assertEqual(len(self.stored()), 2)
        _, message = self.command("projects", "forget", "--dry-run", cwd=tree)
        self.assertIn("would forget which project files you have accepted", message)
        self.assertEqual(len(self.stored()), 2)
        _, message = self.command("projects", "forget", cwd=tree)
        self.assertIn("forgot which project files you have accepted", message)
        for folder in self.main, tree:
            self.asks(cwd=folder)
        result = run("projects", "forget", cwd=tree, env=self.variables())
        self.assertIn("there is no answer for", result.stderr.decode())

        # With a damaged link, only the folder itself is known.
        self.accept(cwd=tree)
        link = tree / ".git"
        good = link.read_bytes()
        link.write_bytes(b"gitdir: " + b"x" * 100_000)
        _, message = self.command("projects", "forget", cwd=tree)
        self.assertIn("forgot which project files you have accepted", message)
        link.write_bytes(good)
        self.asks(cwd=tree)

        self.accept()
        self.attempt(cwd=tree)
        self.git("worktree", "remove", "--force", str(tree), cwd=self.main)
        gone = f"{tree}  accepted project files  the folder no longer exists\n"
        cleanup = ("storage", "cleanup", "--project", str(self.main))
        output, _ = self.command(*cleanup, "--dry-run")
        self.assertEqual(output, f"-  {gone}")
        # A single kind has nothing to do with answers.
        output, _ = self.command(*cleanup, "--only", "caches", "--force")
        self.assertEqual((output, len(self.stored())), ("", 2))
        self.assertEqual(self.command(*cleanup, "--force")[0], f"-  {gone}")
        self.assertEqual(self.stored().keys(), {str(self.main)})
        self.starts()
        self.assertEqual(self.command(*cleanup, "--force")[0], "")


class StoredShells(WithoutVm):
    """Dev shells that nobody has prepared, because that needs a VM"""

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.cache = self.root / "cache"

    def shell(self, project):
        """The folder with everything that is stored for this project"""
        name = hashlib.sha3_256(os.fsencode(project)).hexdigest()
        folder = self.cache / "dev-shells" / f"v2-{name}"
        entry = folder / f"{time.time_ns()}"
        entry.mkdir(parents=True)
        (folder / "project").write_bytes(os.fsencode(project))
        (entry / "info.json").write_text("{}")
        (entry / "shell.img").write_bytes(b"x" * 10_000)
        return folder

    def storage(self, *arguments, status=0):
        env = self.variables(HOTDESK_CACHE_DIR=self.cache)
        result = run("storage", *map(str, arguments), cwd=self.main, env=env)
        self.assertEqual(result.returncode, status, result.stderr)
        return result.stderr.decode()

    def test_a_deletion_that_deletes_nothing_fails(self):
        folder = self.shell(self.main)
        with (folder / "lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertIn("nothing was deleted", self.storage("delete", status=1))
            self.assertEqual(len(list(folder.glob("*/shell.img"))), 1)
        self.assertIn("deleted for", self.storage("delete"))
        self.assertEqual(list(folder.glob("*/shell.img")), [])

    def test_a_cleanup_of_something_unknown_fails(self):
        self.shell(self.main)
        gone = self.root / "gone"
        for unknown in gone, "github:a/b":
            message = self.storage("cleanup", "--project", unknown, "--force", status=1)
            self.assertIn("there is nothing stored for", message)
        # This one exists, but has nothing that is old.
        for project in self.main, self.root:
            message = self.storage("cleanup", "--project", project, "--force")
            self.assertIn("there is nothing to clean up", message)
        self.shell(gone)
        message = self.storage("cleanup", "--project", gone, "--force")
        self.assertRegex(message, r"deleted \(up to [1-9]")


class StoredForProfiles(WithoutVm):
    """Caches and states that have outlived their profile, whose name is now an alias"""

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.cache, self.state = self.root / "cache", self.root / "state"
        self.env = {"HOTDESK_CACHE_DIR": self.cache, "HOTDESK_STATE_DIR": self.state}
        self.global_file.write_text("""
            [profiles.claude-second]
            inherits = "claude"
            aliases = ["second"]
        """)

    def store(self, name, *, in_cache=True, in_state=True):
        owner = f"\0profile\0{name}".encode()
        if in_cache:
            folder = self.cache / f"caches/v1-{hashlib.sha3_256(owner).hexdigest()}"
            folder.mkdir(parents=True)
            (folder / "profile").write_text(name)
            (folder / "copy.img").write_bytes(b"x" * 10_000)
        if in_state:
            text = b"claude\0" + owner
            folder = self.state / f"states/v1-{hashlib.sha3_256(text).hexdigest()}"
            (folder / "content").mkdir(parents=True)
            (folder / "agent").write_text("claude")
            (folder / "profile").write_text(name)

    def command(self, *arguments, status=0):
        result = run(*arguments, cwd=self.main, env=self.variables(**self.env))
        self.assertEqual(result.returncode, status, result.stderr)
        return (result.stdout + result.stderr).decode()

    def delete_state(self, name):
        with Terminal(
            *("state", "delete", "--profile", name),
            columns=500,
            cwd=self.main,
            HOME=self.home,
            **self.env,
        ) as terminal:
            terminal.expect("[y/N]")
            terminal.send("y\r")
            terminal.expect_end(0)

    def caches(self):
        files = self.cache.glob("caches/*/copy.img")
        return [file.with_name("profile").read_text() for file in files]

    def states(self):
        files = self.state.glob("states/v1-*/profile")
        return [file.read_text() for file in files]

    def test_a_leftover_counts_before_an_alias(self):
        for word, real in ("second", "claude-second"), ("agy", "antigravity"):
            self.store(word)
            self.store(real)
            for command in "storage", "state":
                with self.subTest(word, command=command):
                    delete = (command, "delete", "--profile", word)
                    for _ in range(2):
                        shown = self.command(*delete, "--dry-run")
                        self.assertRegex(shown, rf"profile +{word}\b")
                        self.assertNotIn(real, shown)
            self.command("storage", "delete", "--profile", word)
            self.assertEqual(self.caches(), [real])
            # The state is still there, so the name does not change its meaning in between.
            self.command("storage", "delete", "--profile", word, status=1)
            self.assertEqual(self.caches(), [real])
            self.delete_state(word)
            self.assertEqual(self.states(), [real])
            # Now it is only an alias.
            self.command("storage", "delete", "--profile", word)
            self.delete_state(word)
            self.assertEqual((self.caches(), self.states()), ([], []))

    def test_a_leftover_cache_protects_the_state(self):
        self.store("second", in_state=False)
        self.store("claude-second")
        delete = ("state", "delete", "--profile", "second", "--dry-run")
        self.assertIn(
            "no states of the profile 'second'", self.command(*delete, status=1)
        )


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
        hint = b"1 answer of folders that no longer exist"
        self.assertNotIn(hint, run("doctor", env=self.variables()).stdout)
        gone.rmdir()
        self.assertIn(hint, run("doctor", env=self.variables()).stdout)
        cleanup = ("storage", "cleanup", "--project", str(gone))
        result = run(*cleanup, env=self.variables())
        self.assertEqual((result.returncode, len(listed())), (1, 4))
        for option, left in ("--dry-run", 4), ("--force", 3):
            result = run(*cleanup, option, env=self.variables())
            line = f"-  {gone}  project group personal  the folder no longer exists\n"
            self.assertEqual(result.stdout.decode(), line)
            self.assertEqual(len(listed()), left)
        self.assertIn("would forget", self.projects("forget", "--dry-run")[1])
        self.assertEqual(len(listed()), 3)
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
    prepare()
    try:
        unittest.main(verbosity=2)
    finally:
        shutil.rmtree(ROOT)

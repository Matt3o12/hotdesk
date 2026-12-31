"""Files of the VM in an editor on the host."""

import json
import os
import re
import shlex
import shutil
import tempfile
import time
from contextlib import suppress
from pathlib import Path

from harness.cases import ConfigurationTest
from harness.hotdesk import run, wait_until
from harness.places import CACHE, ROOT
from harness.terminal import Terminal

from e2e.agents import AgentPackage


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

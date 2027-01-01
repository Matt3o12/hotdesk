"""Ctrl+Z, `fg` and `bg` in the user's shell."""

import json
import time

from harness.cases import LOGIN, TRUST_QUESTION, ClaudeTest, SessionTest
from harness.hotdesk import environment, processes, run, runs, wait_until
from harness.places import ROOT
from harness.terminal import UsersShell


class Suspending(SessionTest):
    # Like Claude: it cleans up before it stops itself, and draws everything again after that.
    LIKE_CLAUDE = r"""
        while sleep 0.1; do date +%s%N > tick; done &
        before=$(stty -g)
        for n in 1 2 3; do
            stty raw -echo
            printf '\033[?1049h\033[?1003h\033[Hscreen %s, %s\r\n' $n "$(stty size)"
            dd bs=1 count=1 status=none > /dev/null
            printf '\033[?1003l\033[?1049l'
            stty "$before"
            echo suspended $n
            kill -TSTP $$
        done
        kill $!
        exit 6
    """

    def start(self, *arguments, **options):
        """Returns a shell in which hotdesk has been started."""
        shell = self.enterContext(UsersShell(cwd=self.main, env=self.variables()))
        shell.expect_prompt()
        shell.start(self.variables(), *arguments, **options)
        return shell

    def assert_goes_on(self, file):
        """Something in the VM still writes to this file of the project."""
        wait_until(file.exists, "it has not started")
        before = file.read_text()
        wait_until(lambda: file.read_text() not in ("", before), "it has stopped")

    def test_as_often_as_one_likes(self):
        shell = self.start("shell", "-c", self.LIKE_CLAUDE)
        for number, size in (1, "24 80"), (2, "30 100"), (3, "31 101"):
            shell.expect(f"screen {number}, {size}")
            shell.send("x")
            shell.expect(f"suspended {number}")
            shell.expect_stop()
            self.assert_goes_on(self.main / "tick")
            shell.resize(29 + number, 99 + number)
            shell.enter("fg")
        self.assertEqual(shell.expect_prompt(), 6)

    def test_a_program_that_cleans_up_nothing(self):
        """The shell is usable, and the program still gets each key."""
        script = r"""
            stty raw -echo; printf '\033[?1049h\033[?1003hdirty'
            for n in 1 2; do kill -STOP $$; echo again $n; dd bs=1 count=1 status=none | od -c; done
        """
        shell = self.start("shell", "-c", script)
        for number in 1, 2:
            shell.expect_stop()
            self.assertGreater(
                shell.raw.rfind(b"\x1b[?1003l"), shell.raw.rfind(b"\x1b[?1003h")
            )
            self.assertIn(b"\x1b[?1049l", shell.raw)
            shell.enter("fg")
            shell.expect(f"again {number}")
            # It would be a signal if the terminal was not raw.
            shell.send("\x03")
            shell.expect("003")
        self.assertEqual(shell.expect_prompt(), 0)

    def test_a_program_that_knows_nothing_about_it(self):
        shell = self.start("shell", "-c", "echo started; sleep 2; echo end")
        shell.expect("\nstarted")
        shell.send("\x1a")
        shell.expect_stop()
        shell.enter("fg")
        shell.expect("\nend")
        shell.expect_prompt()

    def test_a_script_around_it(self):
        """The shell only notices if the script stops as well."""
        script = self.root / "script"
        script.write_text('#!/bin/sh\n"$@"\necho after $?\n')
        script.chmod(0o755)
        shell = self.start(
            *("shell", "-c", "for n in 1 2; do kill -TSTP $$; done; exit 3"),
            around=[script],
        )
        for _ in range(2):
            shell.expect_stop()
            shell.enter("fg")
        shell.expect("after 3")
        shell.expect_prompt()

    def test_in_the_background(self):
        """It stops again, and the terminal still belongs to the shell."""
        shell = self.start("shell", "-c", "kill -TSTP $$; read -r x; echo got $x")
        shell.expect_stop()
        for _ in range(2):
            shell.enter("bg")
            shell.go_on(0.5)
            shell.enter("echo")
            shell.expect_stop()
        shell.enter("fg")
        shell.go_on(0.5)
        shell.enter("it")
        shell.expect("got it")
        shell.expect_prompt()

    def test_the_end_while_it_is_suspended(self):
        """Everything is saved, and the shell of the user does not notice."""
        self.file.write_text('[caches]\ntarget = "~/target"')
        for end in "kill", "close":
            with self.subTest(end):
                script = f"echo {end} > ~/target/file; kill -TSTP $$; sleep 100"
                shell = self.start("shell", "-c", script)
                shell.expect_stop()
                before = len(shell.raw)
                if end == "kill":
                    shell.enter("kill %1")
                    wait_until(lambda: not runs(self.cache), "it goes on")
                    shell.expect_prompt()
                    self.assertNotIn(b"\x1b[?1003l", shell.raw[before:])
                else:
                    shell.close()
                wait_until(
                    lambda: not runs(self.cache) and not processes(self.cache),
                    "something is left",
                )
                saved = run(
                    *("shell", "-c", "cat ~/target/file"),
                    cwd=self.main,
                    env=self.variables(),
                )
                self.assertEqual(saved.stdout.decode(), f"{end}\n", saved.stderr)

    def test_the_shell_in_the_vm(self):
        """It has jobs of its own."""
        shell = self.start("shell")
        shell.expect("agent@hotdesk")
        shell.enter("sh -c 'echo started; sleep 1; echo end'")
        shell.expect("\nstarted")
        shell.send("\x1a")
        shell.expect("Stopped")
        shell.enter("clear; hostname; fg")
        shell.expect("\nhotdesk")
        shell.expect("\nend")
        # This is the only way to stop the shell itself.
        shell.enter("clear; kill -STOP $$")
        shell.expect_stop()
        shell.enter("fg")
        shell.enter("clear; hostname; exit 4")
        shell.expect("\nhotdesk")
        self.assertEqual(shell.expect_prompt(), 4)

    def test_others_do_not_wait_for_it(self):
        shell = self.start("shell", "-c", "kill -TSTP $$; read -r x")
        shell.expect_stop()
        begin = time.monotonic()
        (row,) = self.list_with_ports()
        self.assertEqual(row[-1], "?")
        result = run("exec", "true", cwd=self.main, env=self.variables())
        self.assertIn(b"does not answer", result.stderr)
        run("doctor", cwd=ROOT, env=self.variables())
        other = self.begin("--name", "other", cwd=self.folder("other"))
        self.end(other)
        self.assertLess(time.monotonic() - begin, 30)
        shell.enter("fg")
        shell.go_on(0.5)
        shell.enter("")
        shell.expect_prompt()

    def test_exec(self):
        """Only this one stops."""
        session = self.begin()
        shell = self.start("exec", "sh", "-c", self.LIKE_CLAUDE)
        for number in 1, 2, 3:
            shell.expect(f"screen {number}, ")
            shell.send("x")
            shell.expect_stop()
            self.assert_goes_on(self.main / "tick")
            output = run("exec", "echo", "hi", cwd=self.main, env=self.variables())
            self.assertEqual(output.stdout, b"hi\n")
            shell.enter("fg")
        self.assertEqual(shell.expect_prompt(), 6)
        self.assertEqual(list(runs(self.cache)[0].glob("*z")), [])
        shell.start(self.variables(), "exec", "sh", "-c", "kill -TSTP $$")
        shell.expect_stop()
        self.end(session)
        shell.enter("fg")
        shell.expect("has ended, and everything")
        shell.expect_prompt()


class SuspendingClaude(ClaudeTest):
    def test_claude_goes_on(self):
        self.write(".credentials.json", json.dumps(LOGIN))
        introduced = {"hasCompletedOnboarding": True, "theme": "dark"}
        (self.home / ".claude.json").write_text(json.dumps(introduced))
        env = environment(HOME=self.home)
        shell = self.enterContext(
            UsersShell(cwd=self.project, env=env, rows=40, columns=120)
        )
        shell.expect_prompt()
        shell.start(env, "claude")
        shell.expect(TRUST_QUESTION)
        shell.go_on(1)
        # The first choice is to end.
        shell.send("\x1b[B")
        shell.go_on(1)
        shell.send("\r")
        shell.expect("auto mode on")
        text = ""
        for word in "one", "two":
            shell.send(word)
            text += word
            shell.expect(text)
            shell.send("\x1a")
            shell.expect_stop()
            shell.enter("fg")
            shell.expect(text)
        shell.send("\x1a")
        shell.expect_stop()
        shell.enter("kill %1")
        wait_until(lambda: not runs(), "it goes on")
        shell.expect_prompt()

"""What hotdesk asks while a program uses the terminal, for example before it pastes a file."""

import os
import re
import shlex
import shutil
import signal
import socket
import subprocess
import time
from contextlib import suppress

from harness.cases import manual
from harness.hotdesk import TIMEOUT, environment, quoted, run, wait_until
from harness.places import ROOT
from harness.system import free_ports, only_on_macos

from e2e.pasting import PastingTest


@only_on_macos
class Dialogs(PastingTest):
    """What hotdesk asks while a program uses the terminal"""

    KEYS = "y  paste          any other key  cancel"
    QUESTION = "Paste this file into the VM?"

    def setUp(self):
        super().setUp()
        # An agent could have put it into the clipboard.
        # The usual folder of a test has a long name, which does not fit into one line.
        self.outside = ROOT / "o"
        self.outside.mkdir()
        self.addCleanup(shutil.rmtree, self.outside)
        self.secret = self.outside / "secret.txt"
        self.secret.write_text("secret content")
        self.copy_files(self.secret)

    def terminal(self, *arguments, **options):
        options = {"answers": True, "columns": 120, "LANG": "en_GB.UTF-8"} | options
        return super().terminal(*arguments, **options)

    def shell(self, **options):
        terminal = self.terminal("shell", **options)
        terminal.expect("agent@hotdesk")
        # The path of the project would be in the way.
        terminal.send("PS1='$ '; clear; echo before\r")
        terminal.wait_for(lambda: terminal.text().startswith("before\n$"), "no prompt")
        return terminal

    def closed(self, terminal):
        terminal.wait_for(lambda: "─ hotdesk ─" not in terminal.text(), "still open")

    def test_on_the_main_screen(self):
        terminal = self.shell()
        before = terminal.text().rstrip()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        lines = [line.strip() for line in terminal.text().split("\n")]
        box = [line.strip("│").strip() for line in lines if line]
        self.assertRegex(box[0], "^╭─ hotdesk ─+╮$")
        self.assertRegex(box[-1], "^╰─+╯$")
        path, text = str(self.secret), "The agent will be able to read it."
        self.assertEqual(
            [line for line in box[1:-1] if line],
            [self.QUESTION, path, "14B", text, self.KEYS],
        )
        self.assertEqual(
            {len(line) for line in lines if line}, {len(lines[-1] or box[0])}
        )
        terminal.send("y")
        terminal.expect(f"{before} cat /tmp/pasted/1/secret.txt")
        terminal.send("\r")
        terminal.expect("\nsecret content$")

    def test_the_program_cannot_hide_a_dialog(self):
        """Whatever it has done to the terminal, the dialog looks as usual."""
        for name, before in (
            ("status line", r"\033[1$}"),
            ("an unfinished title", r"\033]0;title"),
            ("an unfinished sequence", r"\033[1;2"),
            ("other letters", r"\033(0"),
            ("invisible text", r"\033[8m"),
            ("scrolling", r"\033[3;5r\033[?6h"),
            ("inserting", r"\033[4h\033[?7l\033[?5h"),
        ):
            with self.subTest(name=name):
                script = f"echo READY; printf '{before}'; sleep 100"
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                terminal.go_on(0.5)
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                lines = [line for line in terminal.text().split("\n") if line.strip()]
                self.assertRegex(lines[0], "^ *╭─ hotdesk ─+╮$")
                self.assertRegex(lines[-1], "^ *╰─+╯$")
                self.assertEqual({len(line) for line in lines}, {len(lines[0])})
                box = [line.strip("│ ") for line in lines[1:-1]]
                self.assertEqual(
                    [line for line in box if line],
                    [
                        *(self.QUESTION, str(self.secret), "14B"),
                        *("The agent will be able to read it.", self.KEYS),
                    ],
                )
                terminal.send("n")

    def test_a_dialog_that_nobody_can_see(self):
        """The terminal takes text for something else, but answers as usual. Then no key counts."""
        for name, before, after in (
            ("printer", r"\033[5i", r"\033[4i"),
            ("file", r"\033]1337;MultipartFile=inline=1\007", r"\033]1337;FileEnd\007"),
        ):
            with self.subTest(name=name):
                script = f"""
                    stty raw -echo; echo READY; printf '{before}'
                    head -c 8 > /dev/null; printf '{after}'; echo AGAIN; ls /tmp/pasted; sleep 100
                """
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                terminal.go_on(0.5)
                self.assertTrue(terminal.screen.hidden)
                terminal.send(self.CTRL_V)
                terminal.wait_for(
                    lambda terminal=terminal: b"any other key" in terminal.raw,
                    "no keys",
                )
                terminal.send("y")
                # The program gets the message instead of the file.
                terminal.expect("AGAIN")
                terminal.expect("cannot access '/tmp/pasted'")

    def test_every_other_key_cancels(self):
        script = "stty raw -echo; echo READY; head -c 4 | od -An -tx1; ls /tmp/pasted; sleep 100"
        terminal = self.terminal("shell", "-c", script)
        terminal.expect("READY")
        for letter, key in zip("abcd", ("\x03", "\r", "\x1b", "n"), strict=True):
            terminal.send(f"{self.CTRL_V}{letter}")
            terminal.expect(self.KEYS)
            terminal.send(key)
            self.closed(terminal)
        # Only what was typed besides the dialogs has arrived, also Ctrl+C, and no message.
        terminal.expect("61 62 63 64")
        terminal.expect("cannot access '/tmp/pasted'")

    def test_only_keys_that_come_after_the_hint_count(self):
        config = self.root / "config.toml"
        config.write_text("[dialogs]\ndelay = 3")
        # What the terminal says by itself, which the program gets
        answers = (
            *("\x1b]11;y\x1b\\", "\x1b]52;c;y\x07", "\x1bP1$ry\x1b\\"),
            *("\x1b[?62;22c", "\x1b[<0;12;3M"),
        )
        length = len("".join(answers))
        script = f"stty raw -echo; echo READY; head -c {length} | od -An -v -tx1; ls /tmp/pasted"
        terminal = self.terminal("shell", "-c", script, HOTDESK_CONFIG=config)
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.expect(self.QUESTION)
        start = time.monotonic()
        for key in "y", "\x03", "\r":
            terminal.send(key)
            terminal.go_on(0.3)
        terminal.expect(self.KEYS)
        self.assertGreater(time.monotonic() - start, 2.5)
        # Pasted text can pause.
        for text in (
            *answers,
            "\x1b[200~y\x1b[201~",
            "yes",
            "\x1b[200~a",
            "y",
            "\x1b[201~",
        ):
            terminal.send(text)
            terminal.go_on(0.3)
            terminal.expect(self.KEYS)
        terminal.send("n")
        terminal.expect("cannot access '/tmp/pasted'")
        found = re.findall(
            r"\b[0-9a-f]{2}\b", terminal.text().split("READY")[1].split("ls:")[0]
        )
        self.assertEqual(bytes.fromhex("".join(found)).decode(), "".join(answers))

    def test_the_terminal_marks_pasted_text(self):
        """Otherwise, a pasted "y" would be a key. The wheel must not send keys either."""
        for before in "h", "l":
            with self.subTest(before=before):
                script = (
                    f"printf '\\033[?2004{before}\\033[?1007h'; echo READY; sleep 100"
                )
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                modes = terminal.answers.modes
                self.assertEqual((2004 in modes, 1007 in modes), (before == "h", True))
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                self.assertEqual((2004 in modes, 1007 in modes), (True, False))
                terminal.send("n")
                self.closed(terminal)
                self.assertEqual((2004 in modes, 1007 in modes), (before == "h", True))

    def test_a_terminal_of_another_user(self):
        """After `su`, nobody can open it by its name. Then there are no dialogs, but the rest works."""
        shared = self.project / "shared"
        shared.write_text("shared content")
        terminal = self.terminal("shell")
        os.chmod(os.ptsname(terminal.fd), 0)
        terminal.expect("agent@hotdesk")
        terminal.send(f"clear; echo {self.CTRL_V}\r")
        terminal.expect("this terminal cannot show a dialog")
        self.copy_files(shared)
        terminal.send(f"clear; cat {self.CTRL_V}\r")
        terminal.wait_for(
            lambda: terminal.text().startswith("shared content"), "nothing pasted"
        )
        self.assertNotIn("only text can be pasted", terminal.text())

    def test_a_new_size_without_a_dialog(self):
        """The window changes while the terminal should answer."""
        terminal = self.terminal("shell", answers=False)
        terminal.expect("agent@hotdesk")
        terminal.send(f"clear; stty size; : {self.CTRL_V}")
        terminal.wait_for(lambda: b"$p\x1b[c" in terminal.raw, "no question")
        terminal.resize(33, 111)
        terminal.expect("this terminal cannot show a dialog")
        terminal.send("\rclear; stty size\r")
        terminal.expect("33 111")

    def test_a_paste_that_begins_before_the_dialog(self):
        """The program gets all of it, and the next Ctrl+V is a key again."""
        paste = "\x1b[200~abcd\x1b[201~"
        for place in 8, len(paste) - 2:
            with self.subTest(place=place):
                script = f"stty raw -echo; echo READY; head -c {len(paste)} | od -An -v -tx1; echo END; cat"
                terminal = self.terminal("shell", "-c", script)
                terminal.expect("READY")
                terminal.send(self.CTRL_V + paste[:place])
                terminal.expect(self.QUESTION)
                terminal.go_on(0.5)
                terminal.send(paste[place:])
                terminal.expect(self.KEYS)
                terminal.send("n")
                terminal.expect("END")
                text = terminal.text().split("READY")[1].split("END")[0]
                self.assertEqual(bytes.fromhex("".join(text.split())).decode(), paste)
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                terminal.send("n")
                self.closed(terminal)

    def test_a_paste_without_an_end(self):
        """Keys do not make the end of the dialog wait longer."""
        terminal = self.shell()
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("n\x1b[200~abc")
        for _ in range(7):
            terminal.go_on(1)
            terminal.send("q")
        self.assertNotIn("─ hotdesk ─", terminal.text())

    def test_the_terminal_is_behind(self):
        """Ctrl+C ends the wait for it, and does not reach the program."""
        script = "stty raw -echo; echo READY; head -c 1 | od -An -v -tx1; echo END"
        terminal = self.terminal("shell", "-c", script, answers="behind")
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.wait_for(lambda: b"\x1b[6n" in terminal.raw, "no question")
        terminal.send("\x03")
        terminal.go_on(3)
        self.assertNotIn("END", terminal.text())
        terminal.send("x")
        terminal.expect("END")
        # The first line may have moved out of the window.
        self.assertRegex(terminal.text(), r"\A(READY)?\s+78\s+END")

    def test_the_file_is_replaced_while_the_dialog_is_open(self):
        terminal = self.shell()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        other = self.outside / "other"
        other.write_text("another content")
        other.replace(self.secret)
        terminal.send("y")
        terminal.expect("cat /tmp/pasted/1/secret.txt")
        terminal.send("\r")
        terminal.expect("\nsecret content$")

    def test_several_files_and_a_small_window(self):
        shared = self.project / "shared"
        shared.write_text("shared")
        self.copy_files(shared, self.secret)
        terminal = self.shell()
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        lines = terminal.text().split("\n")
        text = "".join(line.strip("│ ") for line in lines)
        for part in "Paste these 2 files into the VM?", str(shared), str(self.secret):
            # A line can end at a space.
            self.assertIn(part.replace(" ", ""), text.replace(" ", ""))
        terminal.resize(6, 120)
        terminal.expect("The window is too small for a dialog.")
        terminal.expect("Any key cancels.")
        terminal.send("y")
        self.closed(terminal)
        terminal.wait_for(lambda: "too small" not in terminal.text(), "still open")
        terminal.resize(24, 120)
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("/tmp/pasted/2-1/shared /tmp/pasted/2-2/secret.txt")
        # Without the outer one, there is nothing to ask.
        self.copy_files(shared)
        terminal.send(f"\x15echo {self.CTRL_V}")
        terminal.expect("echo /tmp/pasted/3/shared")

    def test_allowed_folders(self):
        config = self.root / "config.toml"
        folder = self.root / "allowed"
        folder.mkdir()
        (folder / "file").write_text("allowed content")
        (folder / "link").symlink_to(self.secret)
        self.copy_files(folder / "file")
        # One of them does not exist.
        config.write_text(f'[paste]\nallow = ["{quoted(folder)}", "/missing/folder"]')
        terminal = self.shell(HOTDESK_CONFIG=config)
        terminal.send(f"cat {self.CTRL_V}\r")
        terminal.expect("\nallowed content$")
        self.assertNotIn(b"Paste this", terminal.raw)
        # The VM still does not see the folder, and links do not lead out of it.
        terminal.send(f"clear; ls {shlex.quote(str(folder))}\r")
        terminal.expect("No such file or directory")
        self.copy_files(folder / "link")
        terminal.send(f"clear; echo {self.CTRL_V}\r")
        terminal.expect("[hotdesk: link is behind a link")
        self.copy_files(self.secret)
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("n")
        self.closed(terminal)

        config.write_text('[paste]\nallow = ["/"]')
        terminal = self.shell(HOTDESK_CONFIG=config)
        terminal.send(f"cat {self.CTRL_V}\r")
        terminal.expect("\nsecret content$")

        # An agent could let it name another folder.
        (self.project / "way").symlink_to(folder)
        config.write_text(f'[paste]\nallow = ["{quoted(self.project)}/way"]')
        env = environment(HOME=self.home, HOTDESK_CONFIG=config)
        for command in ("shell", "-c", "true"), ("doctor",):
            result = run(*command, cwd=self.project, env=env)
            self.assertEqual(result.returncode, 1)
            message = (result.stdout + result.stderr).decode()
            self.assertRegex(
                message, "cannot allow to paste files from .*which an agent can change"
            )

    def test_what_cannot_be_pasted_is_not_asked_about(self):
        """The VM does not learn what is wrong."""
        large = self.root / "large"
        with large.open("wb") as file:
            file.truncate((100 << 20) + 1)
        closed = self.root / "closed"
        closed.write_text("content")
        closed.chmod(0)
        link = self.root / "link"
        link.symlink_to(self.secret)
        terminal = self.shell()
        paths = (large, closed, link, self.root / "missing", self.root)
        for number, file in enumerate(paths):
            with self.subTest(file=file.name):
                self.copy_files(file)
                terminal.send(f"clear; ls /tmp/pasted; echo {number} {self.CTRL_V}\r")
                terminal.expect(
                    f"\n{number} [hotdesk: this cannot be pasted. It has to be"
                )
                self.assertIn("cannot access '/tmp/pasted'", terminal.text())
        self.assertNotIn(b"Paste this", terminal.raw)

    def test_vim(self):
        (self.project / "text").write_text("first line\n")
        terminal = self.shell()
        before = terminal.text().rstrip()
        terminal.send("vim text\r")
        terminal.expect("first line")
        terminal.send("O")
        terminal.expect("INSERT")
        for key, line in (("n", ""), ("y", "/tmp/pasted/2/secret.txt")):
            terminal.send(self.CTRL_V)
            terminal.expect(self.KEYS)
            self.assertNotIn("first line", terminal.text())
            terminal.send(key)
            # Everything is there again, and nothing else.
            terminal.expect("INSERT")
            terminal.expect(f"{line}\nfirst line\n~")
            self.assertNotIn("hotdesk ─", terminal.text())
        terminal.send("\x1b:q!\r")
        terminal.expect(f"{before} vim text\n$")

    @manual("a change of how long a dialog waits")
    def test_nobody_answers(self):
        terminal = self.shell()
        terminal.send(f"# {self.CTRL_V}")
        terminal.expect(self.KEYS)
        # The dialog closes after a minute.
        terminal.go_on(TIMEOUT - 10)
        terminal.expect(self.KEYS)
        terminal.go_on(20)
        terminal.expect(
            "$ # '[hotdesk: nothing was pasted, because nobody has answered]'"
        )

    def test_the_session_ends_during_a_dialog(self):
        for signals in [signal.SIGTERM], [signal.SIGINT] * 3, [signal.SIGKILL]:
            with self.subTest(signals=signals):
                terminal = self.shell()
                hotdesk = terminal.hotdesk_pid()
                command = ["pgrep", "-P", str(hotdesk), "-x", "ssh"]
                ssh = subprocess.check_output(command, text=True).strip()
                terminal.send(self.CTRL_V)
                terminal.expect(self.KEYS)
                self.assertEqual(self.letter(ssh), "T")
                start = time.monotonic()
                for number in signals:
                    # The first one may already be enough.
                    with suppress(ProcessLookupError):
                        os.kill(hotdesk, number)
                    time.sleep(0.01)
                # A killed hotdesk leaves the dialog on the screen.
                end = f"[exit {128 + signals[0]}, settings".encode()
                terminal.wait_for(
                    lambda end=end, terminal=terminal: end in terminal.raw, "no end"
                )
                self.assertLess(time.monotonic() - start, 5)
                if signals[0] == signal.SIGKILL:
                    wait_until(
                        lambda ssh=ssh: self.letter(ssh) != "T", "ssh is stopped"
                    )
                    # The next one ends its VM.
                    self.assertEqual(run("shell", "-c", "true").returncode, 0)
                else:
                    self.assertNotIn("─ hotdesk ─", terminal.text())
                wait_until(lambda ssh=ssh: not self.letter(ssh), "ssh still runs")

    @staticmethod
    def letter(process):
        """The first letter of what the system says about it, or nothing if it is gone."""
        command = ["ps", "-o", "stat=", "-p", process]
        found = subprocess.run(command, check=False, capture_output=True, text=True)
        return found.stdout[:1]

    def test_the_output_is_complete(self):
        """Also if the terminal is slow, and with a dialog in between."""
        terminal = self.terminal("shell", "-c", "seq 1 60000; echo DONE")
        terminal.expect("\n2")
        time.sleep(1)
        terminal.send(self.CTRL_V)
        time.sleep(1)
        terminal.wait_for(
            lambda: b"any other key" in terminal.raw or b"DONE" in terminal.raw, ""
        )
        if b"any other key" in terminal.raw:
            terminal.send("n")
        terminal.expect("DONE")
        before, dialog, after = terminal.raw.partition(b"\x18\x1b\\\x1b<")
        if dialog:
            after = after.partition(b"\x1b[?1049l")[2]
        lines = b"".join(b"%d\r\n" % number for number in range(1, 60_001))
        self.assertTrue(lines in before + after, "something is missing")

    def test_the_vm_stays_reachable_while_a_program_prints(self):
        (port,) = free_ports(1)
        config = self.root / "hotdesk.toml"
        config.write_text(f"[ports]\nweb = {port}\n")
        script = """
            socat "TCP4-LISTEN:$1,fork,reuseaddr" "EXEC:echo hi" < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
            echo READY
            until [ -e print ]; do sleep 0.01; done
            seq 1 60000; touch printed; echo DONE
        """
        terminal = self.terminal(
            *("shell", "-c", script, "sh", str(port)), HOTDESK_PROJECT_CONFIG=config
        )
        terminal.expect("READY")
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        (self.project / "print").touch()
        wait_until((self.project / "printed").exists, "the program cannot print")
        result = run(
            *("exec", "echo", "hi"), cwd=self.project, env=environment(HOME=self.home)
        )
        self.assertEqual((result.stdout, result.stderr), (b"hi\n", b""))
        with socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT) as client:
            client.settimeout(TIMEOUT)
            self.assertEqual(client.recv(3, socket.MSG_WAITALL), b"hi\n")
        terminal.send("n")
        terminal.expect("DONE")
        terminal.expect_end(0)

    def test_claude(self):
        """In both of its modes, and in the one for shell commands"""
        for number in "0", "1":
            with self.subTest(full_screen=number):
                mode = f"export CLAUDE_CODE_NO_FLICKER={number}"
                self.ask_in_claude(
                    self.claude(before=mode), is_full_screen=number == "1"
                )

    def ask_in_claude(self, terminal, is_full_screen):
        terminal.expect("❯")
        terminal.go_on(1)
        terminal.send("some words ")
        terminal.expect("some words")
        self.assertEqual(terminal.answers.main is not None, is_full_screen)

        def content():
            """Without the logo, which moves at first, and a hint that disappears after a while"""
            text = re.sub("[▀-▟]", "", terminal.text())
            return [
                re.sub(" *◐.*/effort$", "", line).strip() for line in text.split("\n")
            ]

        before = content()
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("\x03")
        # Everything is there again.
        terminal.wait_for(lambda: content() == before, "another screen")
        terminal.send(self.CTRL_V)
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("some words /tmp/pasted/2/secret.txt")
        # Empties the prompt
        terminal.send("\x15")
        terminal.wait_for(lambda: "some words" not in terminal.text(), "still there")
        terminal.send("!")
        terminal.go_on(0.5)
        terminal.send(f"cat {self.CTRL_V}")
        terminal.expect(self.KEYS)
        terminal.send("y")
        terminal.expect("cat /tmp/pasted/3/secret.txt")
        terminal.send("\r")
        terminal.expect("secret content")

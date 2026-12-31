"""Pasting images and files."""

import hashlib
import itertools
import json
import os
import random
import shlex
import shutil
import struct
import subprocess
import time
import zlib
from pathlib import Path

from harness.cases import LOGIN, ClaudeTest
from harness.hotdesk import TIMEOUT, wait_until
from harness.places import GIT_CONFIG, ROOT
from harness.system import only_on_macos
from harness.terminal import Terminal


@only_on_macos
class PastingTest(ClaudeTest):
    """Never uses the clipboard of the user, but a pasteboard of its own."""

    PROFILE = ()
    CTRL_V = "\x16"
    # What a program that reacts to the key does
    FETCH = """
        stty raw -echo; echo READY; dd bs=1 count=1 2> /dev/null | od -An -tx1; stty sane
        wl-paste --list-types; wl-paste -t image/png | head -c 8 | od -An -c; wl-paste | wc -c
        sleep "$1"; wl-paste; ls /tmp/.hotdesk-clipboard | wc -l; echo DONE
    """

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.board = f"hotdesk-test-{os.getpid()}"
        cls.tools = ROOT / "pasting-tools"
        cls.tools.mkdir()
        cls.addClassCleanup(shutil.rmtree, cls.tools)
        for tool in Path(os.environ["HOTDESK_E2E_TOOLS"]).iterdir():
            (cls.tools / tool.name).symlink_to(tool)
        # Only the tests can say which pasteboard it is. They already run in a sandbox, which cannot contain another.
        helper = cls.tools / "hotdesk-clipboard"
        cls.real = helper.resolve()
        cls.slow = cls.tools / "slow"
        cls.protected = cls.tools / "protected"
        helper.unlink()
        helper.write_text(
            f"#!/bin/sh\n[ ! -e '{cls.slow}' ] || sleep 100\n"
            f"[ ! -e '{cls.protected}' ] || exec '{cls.real}' --pasteboard {cls.board} \"$1\"\n"
            f"exec '{cls.real}' --unprotected --pasteboard {cls.board} \"$1\"\n"
        )
        helper.chmod(0o755)
        cls.addClassCleanup(cls.pasteboard, "p.releaseGlobally")

    @classmethod
    def pasteboard(cls, script, *arguments):
        """Runs JavaScript in which `p` is the pasteboard of the tests, and `a` are the arguments."""
        setup = f"""ObjC.import("AppKit"); function run(a) {{
            const p = $.NSPasteboard.pasteboardWithName("{cls.board}");
            if (!p.name.js.startsWith("hotdesk-test-")) throw "wrong pasteboard";
            {script}
        }}"""
        command = ["osascript", "-l", "JavaScript", "-e", setup, *map(str, arguments)]
        subprocess.run(command, check=True, capture_output=True, timeout=TIMEOUT)

    def copy_files(self, *paths):
        """Like the Finder, which adds an icon."""
        self.pasteboard(
            """p.clearContents;
            const urls = a.map(path => $.NSURL.fileURLWithPath(path));
            if (!p.writeObjects($(urls))) throw "not copied";
            const icon = $.NSWorkspace.sharedWorkspace.iconForFile(a[0]).TIFFRepresentation;
            p.addTypesOwner($(["public.tiff"]), null);
            if (!p.setDataForType(icon, "public.tiff")) throw "no icon";""",
            *paths,
        )

    def copy_image(self, kind, path):
        self.pasteboard(
            """p.clearContents;
            if (!p.setDataForType($.NSData.dataWithContentsOfFile(a[1]), a[0])) throw "not copied";""",
            kind,
            path,
        )

    def image(self, kind, size=300):
        """An image with a pattern, in this format, in the project."""
        png, path = self.root / "source.png", self.project / f"image.{kind}"
        if not png.exists():
            row = b"\0" + bytes(n * 7 % 256 for n in range(size * 3))
            chunks = (
                (b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)),
                (b"IDAT", zlib.compress(row * size)),
                (b"IEND", b""),
            )
            parts = [
                struct.pack(">I", len(data))
                + name
                + data
                + struct.pack(">I", zlib.crc32(name + data))
                for name, data in chunks
            ]
            png.write_bytes(b"\x89PNG\r\n\x1a\n" + b"".join(parts))
        command = ["sips", "-s", "format", kind, png, "--out", path]
        subprocess.run(command, check=True, capture_output=True)
        return path

    def terminal(self, *arguments, **options):
        env = {"HOTDESK_TOOLS": self.tools, "HOME": self.home}
        # The prompt contains the long path of the project.
        options = {"rows": 40, "columns": 300, "cwd": self.project} | options
        return self.enterContext(Terminal(*arguments, **options, **env))

    def fetch(self, key, seconds=0):
        """What a program gets that asks for an image after this key."""
        terminal = self.terminal("shell", "-c", self.FETCH, "sh", str(seconds))
        terminal.expect("READY")
        terminal.send(key)
        terminal.expect("DONE")
        text = terminal.text().split("READY")[1].split("DONE")[0]
        return " ".join(text.split())


@only_on_macos
class Pasting(PastingTest):
    def test_image(self):
        tiff = self.image("tiff")
        self.copy_image("public.tiff", tiff)
        # The program gets the key as well, and a TIFF is converted.
        output = self.fetch(self.CTRL_V, 6)
        self.assertRegex(
            output,
            r"^16 image/png 211 P N G \\r \\n 032 \\n [1-9]\d+ Nothing is copied 0$",
        )

    def test_text_does_not_arrive(self):
        self.pasteboard(
            "p.clearContents; p.setStringForType('a password', 'public.utf8-plain-text')"
        )
        output = self.fetch(self.CTRL_V)
        self.assertRegex(output, "^16 Nothing is copied Nothing is copied")
        self.assertNotIn("password", output)

    def test_nothing_arrives_without_the_key(self):
        self.copy_image("public.png", self.image("png"))
        self.assertRegex(self.fetch("a"), "^61 Nothing is copied")

    def test_the_session_works_without_the_clipboard(self):
        tools = self.root / "tools"
        tools.mkdir()
        for tool in self.tools.iterdir():
            if tool.name != "hotdesk-clipboard":
                (tools / tool.name).symlink_to(tool.resolve())
        env = {"HOTDESK_TOOLS": tools, "HOME": self.home}
        command = ("shell", "-c", self.FETCH, "sh", "0")
        with Terminal(*command, cwd=self.project, **env) as terminal:
            terminal.expect("READY")
            terminal.send(self.CTRL_V)
            terminal.expect("DONE")
            self.assertRegex(terminal.text(), r"\b16\s+Nothing is copied")

    def test_switched_off(self):
        self.copy_image("public.png", self.image("png"))
        tools, read = self.root / "tools", self.root / "read"
        tools.mkdir()
        for tool in self.tools.iterdir():
            if tool.name != "hotdesk-clipboard":
                (tools / tool.name).symlink_to(tool.resolve())
        helper = tools / "hotdesk-clipboard"
        helper.write_text(
            f"#!/bin/sh\ntouch {shlex.quote(str(read))}\nexec '{self.tools}/hotdesk-clipboard' \"$1\"\n"
        )
        helper.chmod(0o755)
        config = self.root / "config.toml"
        script = """
            stty raw -echo; echo READY; dd bs=1 count=1 2> /dev/null | od -An -tx1; stty sane
            command -v wl-paste || echo no program
            ls -d /tmp/.hotdesk-clipboard /tmp/pasted 2> /dev/null; echo DONE
        """
        for enable, expected in (
            # Shows that the test would notice it.
            ("true", "16 /usr/local/bin/wl-paste /tmp/.hotdesk-clipboard"),
            ("false", "16 no program"),
        ):
            with self.subTest(enable=enable):
                read.unlink(missing_ok=True)
                config.write_text(f"[paste]\nenable = {enable}")
                env = {"HOTDESK_TOOLS": tools, "HOTDESK_CONFIG": config}
                env["HOME"] = self.home
                command = ("shell", "-c", script)
                with Terminal(*command, cwd=self.project, **env) as terminal:
                    terminal.expect("READY")
                    terminal.send(self.CTRL_V)
                    terminal.expect("DONE")
                    text = terminal.text().split("READY")[1].split("DONE")[0]
                    self.assertEqual(" ".join(text.split()), expected)
                self.assertEqual(read.exists(), enable == "true")

    def test_copied_image_file(self):
        jpeg = self.image("jpeg")
        self.copy_files(jpeg)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        # Bash takes the key and waits for another.
        terminal.send(self.CTRL_V + "\x01")
        time.sleep(1)
        terminal.send("\x15clear; wl-paste --list-types; wl-paste | md5sum\r")
        digest = hashlib.md5(jpeg.read_bytes()).hexdigest()
        terminal.expect(f"image/jpeg\n{digest}")

    def test_files(self):
        pdf = self.project / "My 'report' $(touch x)\x1b[201~\r.pdf"
        pdf.write_bytes(b"%PDF-1.4 " + random.Random(1).randbytes(3_000_000))
        other = self.project / "other"
        other.write_bytes(b"other")
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        self.copy_files(pdf)
        # What is typed at once comes after the path.
        terminal.send(f"clear; md5sum {self.CTRL_V}; echo EN''D\r")
        digest = hashlib.md5(pdf.read_bytes()).hexdigest()
        path = "/tmp/pasted/1/My__report____touch_x___201__.pdf"
        terminal.expect(f"{digest}  {path}\nEND")
        self.copy_files(pdf, other)
        terminal.send(f"clear; cat {self.CTRL_V} | wc -c; echo EN''D\r")
        terminal.expect(f"{pdf.stat().st_size + 5}\nEND")
        # Pasted text is only text, also if it is a path or contains the key.
        text = f"{GIT_CONFIG}{self.CTRL_V}"
        terminal.send(f"clear; echo \x1b[200~{text}\x1b[201~; ls /tmp/pasted | wc -l\r")
        terminal.expect("\n3\n")
        self.assertIn(str(GIT_CONFIG), terminal.text())
        self.assertFalse((self.project / "x").exists())

    def test_refused(self):
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        large = self.project / "large"
        with large.open("wb") as file:
            file.truncate((100 << 20) + 1)
        link = self.project / "link"
        link.symlink_to(large)
        for path, message in (
            (self.project, "project is a folder, and only files can be pasted"),
            (large, "large cannot be pasted, because the limit is 100MB"),
            (link, "link is behind a link, and only real files can be pasted"),
        ):
            with self.subTest(path=path.name):
                self.copy_files(path)
                terminal.send(f"clear\r# {self.CTRL_V}")
                terminal.expect(f"# '[hotdesk: {message}]'")
                terminal.send("\r")
        terminal.send("clear; ls /tmp/pasted\r")
        terminal.expect("cannot access '/tmp/pasted'")

    def test_without_dialogs(self):
        """The terminal does not answer. If hotdesk knows that before, it does not even look at the file."""
        text = self.root / "secret.txt"
        text.write_text("content")
        for term, files in (
            ("xterm-256color", [text]),
            ("dumb", [text, self.root / "missing", self.root]),
        ):
            with self.subTest(term=term):
                terminal = self.terminal("shell", TERM=term)
                terminal.expect("agent@hotdesk")
                for number, file in enumerate(files):
                    self.copy_files(file)
                    terminal.send(
                        f"echo; ls /tmp/pasted; echo {number} {self.CTRL_V}\r"
                    )
                    message = (
                        "this terminal cannot show a dialog, so only files from folders"
                    )
                    terminal.expect(f"\n{number} [hotdesk: {message}")
                    self.assertIn("cannot access '/tmp/pasted'", terminal.text())

    def test_ctrl_c_if_the_vm_talks_without_an_end(self):
        self.copy_image("public.png", self.image("png"))
        script = """
            printf '#!/bin/sh\\nexec yes\\n' | sudo tee /usr/local/bin/mv > /dev/null
            sudo chmod 755 /usr/local/bin/mv
            stty raw -echo; echo READY; head -c 4 | od -An -tx1
        """
        terminal = self.terminal("shell", "-c", script)
        terminal.expect("READY")
        # The second one waits until the image of the first one is deleted.
        terminal.send("a" + self.CTRL_V)
        time.sleep(1)
        terminal.send(self.CTRL_V)
        time.sleep(0.5)
        start = time.monotonic()
        terminal.send("\x03b")
        terminal.expect("61 16 03 62")
        self.assertLess(time.monotonic() - start, 2)

    def test_a_name_cannot_run_commands(self):
        folder = self.project / "x'; touch pwned; echo '"
        folder.mkdir()
        self.copy_files(folder)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        terminal.send(f"{self.CTRL_V}\r")
        terminal.expect("command not found")
        self.assertFalse((self.project / "pwned").exists())

    def test_the_last_image_is_gone_after_the_next_key(self):
        self.copy_image("public.png", self.image("png"))
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        # Bash takes the key and waits for another.
        terminal.send(self.CTRL_V + "\x01")
        terminal.send("\x15clear; wl-paste --list-types\r")
        terminal.expect("image/png\n")
        self.pasteboard(
            "p.clearContents; p.setStringForType('text', 'public.utf8-plain-text')"
        )
        terminal.send(self.CTRL_V + "\x01")
        terminal.send("\x15clear; wl-paste --list-types\r")
        terminal.expect("Nothing is copied")

    def test_ctrl_c_during_a_copy(self):
        self.addCleanup(self.slow.unlink)
        self.slow.touch()
        terminal = self.terminal(
            "shell", "-c", "stty raw -echo; echo READY; head -c 6 | od -An -tx1"
        )
        terminal.expect("READY")
        start = time.monotonic()
        terminal.send("a" + self.CTRL_V + "bc")
        time.sleep(0.5)
        terminal.send("d\x03e")
        # Without the key that did not do anything
        terminal.expect("61 62 63 64 03 65")
        self.assertLess(time.monotonic() - start, 2)

    def test_a_copy_that_does_not_arrive(self):
        """Nothing is left of an image if the VM gets half of it, or gets it too late."""
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        png = self.image("png")

        numbers = itertools.count()

        def use(command):
            """Runs it, and returns the last word of its output."""
            # Another one each time, because the last one may still be on the screen.
            number = next(numbers)
            terminal.send(f"\x15clear; {command}; echo D''ONE{number}\r")
            terminal.expect(f"DONE{number}")
            return terminal.text().split(f"DONE{number}")[0].split()[-1]

        def left(before=":"):
            return use(f"{before}; ls -A /tmp/.hotdesk-clipboard | wc -l")

        def replace(program, script):
            path = f"/usr/local/bin/{program}"
            use(f"echo '{script}' | sudo tee {path}; sudo chmod +x {path}")

        # Bash takes the key and waits for another.
        key = self.CTRL_V + "\x01"
        self.copy_image("public.png", png)
        terminal.send(key)
        self.assertEqual(left(), "1")
        # The script also cleans up if something else ends it.
        self.assertEqual(
            left('pkill -HUP -f "trap .rm -f"; pkill -x cat; sleep 0.5'), "0"
        )

        # The name of the project has quotes, which would end those around the script.
        use('ln -sv "$PWD" /tmp/project')
        # The image has arrived, but does not get its name before the user has given up.
        replace(
            "mv",
            "cd /tmp/project; touch waits; until [ -e goes-on ]; do sleep 0.05; done; "
            'exec /usr/bin/mv "$@"',
        )
        terminal.send(self.CTRL_V)
        wait_until((self.project / "waits").exists, "the image has not arrived")
        terminal.send("\x03")
        self.assertEqual(left(), "1")
        # It would stay for five seconds otherwise.
        gone = '[ -z "$(ls -A /tmp/.hotdesk-clipboard)" ]'
        wait = f"for _ in $(seq 30); do {gone} && break; sleep 0.1; done"
        self.assertEqual(left(f"touch goes-on; {wait}"), "0")

        replace("head", '/usr/bin/head "$@" | /usr/bin/head -c 3')
        terminal.send(f"clear\r# {self.CTRL_V}")
        terminal.expect("[hotdesk: the image cannot be stored in the VM]")
        terminal.send("\r")
        self.assertEqual(left(), "0")
        other = self.project / "other"
        other.write_text("content")
        self.copy_files(other)
        terminal.send(f"clear\r# {self.CTRL_V}")
        terminal.expect("[hotdesk: this cannot be stored in the VM")

    def test_an_image_with_too_many_pixels(self):
        """A small file can need several gigabytes of memory."""
        side, rows = 40_000, 1_000
        strip = zlib.compress(bytes(side * rows), 9)
        count = side // rows
        lists = 8 + len(strip) + len(strip) % 2
        entries = (
            *((256, 1, side), (257, 1, side), (258, 1, 8), (259, 1, 8), (262, 1, 1)),
            *(
                (273, count, lists),
                (277, 1, 1),
                (278, 1, rows),
                (279, count, lists + 4 * count),
            ),
        )
        path = self.root / "bomb.tiff"
        path.write_bytes(
            struct.pack("<2sHI", b"II", 42, lists + 8 * count)
            + strip.ljust(lists - 8, b"\0")
            + struct.pack(f"<{2 * count}I", *[8] * count, *[len(strip)] * count)
            + struct.pack("<H", len(entries))
            + b"".join(struct.pack("<HHII", tag, 4, *rest) for tag, *rest in entries)
            + bytes(4)
        )
        self.copy_image("public.tiff", path)
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        start = time.monotonic()
        terminal.send(self.CTRL_V)
        terminal.expect("'[hotdesk: the image is too large to be converted]'")
        self.assertLess(time.monotonic() - start, 2)

    def test_hotdesk_in_a_sandbox(self):
        """The program that reads the clipboard cannot have its own one then. All of these tests run like this."""
        self.addCleanup(self.protected.unlink)
        self.protected.touch()
        terminal = self.terminal("shell")
        terminal.expect("agent@hotdesk")
        self.copy_image("public.png", self.image("png"))
        terminal.send(f"clear; echo; echo {self.CTRL_V}\r")
        terminal.expect("\n[hotdesk: the image or file cannot be read safely.")
        self.pasteboard(
            "p.clearContents; p.setStringForType('text', 'public.utf8-plain-text')"
        )
        # Bash takes the key, and prints the next one as it is.
        terminal.send(f"clear; echo; echo a{self.CTRL_V}\x02b | od -An -tx1\r")
        terminal.expect("\n 61 02 62 0a")

    def test_the_sandbox_of_the_program(self):
        """It is enough for its work."""
        for kind in ("tiff", "heic"):
            with self.subTest(kind=kind):
                folder = self.root / f"copy-{kind}"
                folder.mkdir()
                self.copy_files(self.image(kind))
                command = [self.real, "--pasteboard", self.board, folder]
                result = subprocess.run(
                    command,
                    check=False,
                    input="copy\ncopy\n",
                    capture_output=True,
                    text=True,
                    timeout=TIMEOUT,
                )
                self.assertIn('{"done":{"image":"png"}}', result.stdout, result.stderr)
                self.assertEqual((folder / "content").read_bytes()[:4], b"\x89PNG")

    def test_claude(self):
        """Claude attaches an image, and sees the path of another file."""
        self.write(".credentials.json", LOGIN)
        start = """
            perl -e "$1" 8080 /tmp/requests & until [ -e /tmp/requests ]; do sleep 0.01; done
            jq -n --arg p "$PWD" '{hasCompletedOnboarding: true,
                projects: {($p): {hasTrustDialogAccepted: true}}}' > ~/.claude.json
            printf %s "$2" > ~/.claude/.credentials.json
            ANTHROPIC_BASE_URL=http://127.0.0.1:8080 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 claude
            clear; cat /tmp/requests/message-* | grep -o "\\"media_type\\":\\"image/[a-z]*\\"\\|/tmp/pasted/[^ \\\\]*pdf" | sort -u
            echo DONE
        """
        pdf = self.project / "report.pdf"
        pdf.write_bytes(b"%PDF-1.4")
        terminal = self.terminal(
            *("shell", "-c", "mkdir -p ~/.claude\n" + start, "sh"),
            *(self.API.read_text(), json.dumps(LOGIN)),
        )
        terminal.expect("❯")
        time.sleep(1)
        # At the start of the prompt, a slash could also begin a command.
        self.copy_files(pdf)
        terminal.send(self.CTRL_V)
        terminal.expect("/tmp/pasted/1/report.pdf")
        self.copy_image("public.tiff", self.image("tiff"))
        terminal.send(self.CTRL_V)
        terminal.expect("[Image #1]")
        self.copy_files(self.image("jpeg"))
        terminal.send(self.CTRL_V)
        terminal.expect("[Image #2]")
        terminal.send("what is this?")
        terminal.expect("what is this?")
        time.sleep(0.5)
        terminal.send("\r")
        terminal.expect("pong")
        # Claude wants to have it twice. The first one can still be about the answer.
        for _ in range(3):
            terminal.send("\x03")
            time.sleep(0.3)
        kinds = "".join(f'"media_type":"image/{kind}"\n' for kind in ("jpeg", "png"))
        terminal.expect(f"{kinds}/tmp/pasted/1/report.pdf\nDONE")

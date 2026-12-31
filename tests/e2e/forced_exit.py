"""Quitting while something is saved at the end of a session."""

import fcntl
import os
import signal
import subprocess
import time
from contextlib import suppress

from harness.cases import CacheTest, manual
from harness.hotdesk import (
    HOTDESK,
    SAVING,
    STARTED,
    TIMEOUT,
    processes,
    runs,
    start,
    wait_until,
)
from harness.places import CACHE
from harness.terminal import Terminal

from e2e.docker import Docker, DockerImages
from e2e.nix_builds import NixBuilds


class ForcedExit(CacheTest):
    """Whoever does not want to wait at the end of a session is told what is lost, and can quit then."""

    # The first script at the end works, and the one for the caches takes forever.
    HANG = """
        echo new > rust/target/file
        printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/fstrim > /dev/null
        sudo chmod +x /usr/local/bin/fstrim
        echo ready; read -r _
    """

    def setUp(self):
        super().setUp()
        self.use("echo old > rust/target/file")

    def interrupt(self, process, doing, loss, repeated=5):
        """The first signal shows a message. A key that is held after that does not count."""
        process.send_signal(signal.SIGINT)
        time.sleep(0.05)
        process.send_signal(signal.SIGTERM)
        message = process.message()
        self.assertIn(f"hotdesk: still {doing}. Pressing Ctrl-C again quits", message)
        self.assertIn(loss, message)
        for _ in range(repeated):
            process.send_signal(signal.SIGINT)
            time.sleep(0.1)
        # Signals only count again a second after the message, and when there was none for a moment.
        time.sleep(1)
        self.assertIsNone(process.poll())

    def force(self, process):
        """Quits soon, and leaves no VM behind. Returns the messages."""
        begin = time.monotonic()
        process.send_signal(signal.SIGINT)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 3)
        self.assertEqual(process.returncode, -signal.SIGINT)
        wait_until(lambda: not processes(), "something still runs")
        return (stderr or b"").decode()

    def test_while_caches_are_saved(self):
        for has_ended in True, False:
            with self.subTest(has_ended=has_ended):
                process = self.start(self.HANG)
                if has_ended:
                    process.stdin.write(b"\n")
                    process.stdin.flush()
                else:
                    # This ends the session, and does not count.
                    process.send_signal(signal.SIGTERM)
                self.assertRegex(process.line(), SAVING)
                # Once for longer than the second in which no signal counts
                repeated = 20 if has_ended else 5
                loss = "stay as they were"
                self.interrupt(process, "saving the caches", loss, repeated)
                self.assertIn("are not saved: a further signal", self.force(process))
                self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_while_docker_images_are_saved(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        images = DockerImages.IMAGES
        self.assertEqual(self.use(f"{Docker.PREPARE}{images}"), "small\n")
        process = self.start(f"docker tag small new\n{self.HANG}")
        process.stdin.write(b"\n")
        process.stdin.flush()
        doing = "saving the caches and the Docker images"
        self.assertRegex(process.line(), SAVING)
        self.interrupt(process, doing, "stay as they were")
        self.assertIn("are not saved: a further signal", self.force(process))
        output = self.use(f"{images}; cat rust/target/file")
        self.assertEqual(output, "small\nold\n")

    def test_while_nix_builds_are_saved(self):
        (self.main / "default.nix").write_text(NixBuilds.FILE)
        script = f"""{self.zstd("sleep 100")}
            echo new > rust/target/file
            nix-build --no-out-link default.nix -A other 2> /dev/null > /dev/null
            echo ready; read -r _
        """
        process = self.start(script)
        process.stdin.write(b"\n")
        process.stdin.flush()
        doing = "saving what Nix has built"
        self.assertRegex(process.line(), SAVING)
        self.interrupt(process, doing, "the caches of this session are lost")
        self.assertIn("Nix has to build again", self.force(process))
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_while_the_folders_are_stored(self):
        """The VM does not answer, so nobody knows whether there is something that Nix has built."""
        script = """
            printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/sync > /dev/null
            sudo chmod +x /usr/local/bin/sync
            echo ready; read -r _
        """
        loss = "Nix has to build again what is not saved yet"
        process = self.start(script)
        process.stdin.write(b"\n")
        process.stdin.flush()
        self.assertRegex(process.line(), SAVING)
        doing = "making sure that your folders contain everything"
        self.interrupt(process, doing, loss)
        process.send_signal(signal.SIGINT)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertIn("did not confirm", stderr.decode())
        self.assertIn(loss, stderr.decode())

    def test_with_the_keyboard(self):
        variables = {"HOTDESK_PROJECT_CONFIG": self.file}
        command = ("shell", "-ec", self.HANG)
        with Terminal(*command, cwd=self.main, **variables) as terminal:
            terminal.expect("ready")
            terminal.send("\r")
            terminal.expect("saving everything")
            terminal.send("\x03")
            terminal.expect("again quits at once")
            # Long enough for the message
            time.sleep(1.2)
            terminal.send("\x03")
            terminal.expect_end(130)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_when_hotdesk_itself_hangs(self):
        """It cannot write its messages here, while the VM still runs."""
        reader, writer = os.pipe()
        self.addCleanup(os.close, reader)
        os.set_blocking(writer, False)
        with suppress(BlockingIOError):
            while True:
                os.write(writer, b"x")
        os.set_blocking(writer, True)
        process = subprocess.Popen(
            [*HOTDESK, "--accept-project-files", "shell", "-ec", self.HANG],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=writer,
            env=self.variables(),
            cwd=self.main,
        )
        os.close(writer)
        STARTED.append(process)
        self.assertEqual(process.stdout.readline(), b"ready\n")
        process.stdin.write(b"\n")
        process.stdin.flush()
        # Until it wants to say that saving takes long
        time.sleep(2)
        process.send_signal(signal.SIGINT)
        time.sleep(1.5)
        self.assertIsNone(process.poll())
        self.assertTrue(processes())
        self.force(process)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    @manual("a change of how a VM is ended, or of when caches are saved")
    def test_caches_of_a_vm_that_cannot_be_ended(self):
        tools, end = self.tools_with_a_stuck_vm()
        env = self.variables(HOTDESK_TOOLS=tools)
        self.configure("""
            [caches]
            downloads = { path = "~/.tool/downloads", key = "other" }
            build = { path = "rust/target", type = "copy" }
        """)
        self.use("echo old > ~/.tool/downloads/file")
        script = "echo new > rust/target/file; echo ready; read -r _"
        for case in "stuck", "forced", "slow":
            with self.subTest(case):
                process = start("shell", "-ec", script, cwd=self.main, env=env)
                self.assertEqual(process.stdout.readline(), b"ready\n")
                begin = time.monotonic()
                process.stdin.write(b"\n")
                process.stdin.flush()
                self.assertRegex(process.line(), SAVING)
                if case == "forced":
                    self.interrupt(process, "saving the caches", "stay as they were")
                    process.send_signal(signal.SIGINT)
                elif case == "slow":
                    # Longer than hotdesk waits without caches
                    time.sleep(8)
                    self.assertIsNone(process.poll())
                    end()
                message = process.communicate(timeout=TIMEOUT)[1].decode()
                time_taken = time.monotonic() - begin
                status = -signal.SIGINT if case == "forced" else 0
                self.assertEqual(process.returncode, status, message)
                if case == "slow":
                    self.assertEqual(message, "")
                    self.assertEqual(self.use("cat rust/target/file"), "new\n")
                    continue
                if case == "stuck":
                    self.assertGreater(time_taken, 29)
                self.assertLess(time_taken, 40 if case == "stuck" else 12)
                self.assertIn("cannot end the VM's process", message)
                # The other one has not changed.
                self.assertEqual(message.count("are not saved"), 1, message)
                self.assertNotIn("'other'", message)
                end()
                self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_during_the_cleanup(self):
        self.configure('[caches]\nbuild = { path = "build", key = ":worktree" }')
        for is_forced in True, False:
            with self.subTest(is_forced=is_forced):
                tree = self.worktree(self.main, f"tree-{is_forced}")
                self.use("date > build/file", tree)
                self.git("worktree", "remove", "--force", tree, cwd=self.main)
                process = self.start("echo ready; read -r _")
                # Another hotdesk could be busy with the caches.
                with (CACHE / "caches/lock").open("w") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    process.stdin.write(b"\n")
                    process.stdin.flush()
                    wait_until(lambda: not runs(), "the session has not ended")
                    self.interrupt(process, "cleaning up", "at once\n")
                    if is_forced:
                        self.assertEqual(
                            self.force(process),
                            "hotdesk: quitting while still cleaning up\n",
                        )
                if not is_forced:
                    # What hotdesk was doing still comes to its end.
                    _, stderr = process.communicate(timeout=TIMEOUT)
                    self.assertEqual(stderr, b"")
                output, _ = self.storage("cleanup", "--dry-run")
                self.assertEqual(str(tree) in output, is_forced)

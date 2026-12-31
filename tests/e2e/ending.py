"""The start and the end of a session, also at a bad moment."""

import fcntl
import os
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path

from harness.cases import Test, manual
from harness.hotdesk import (
    HOTDESK,
    TIMEOUT,
    environment,
    is_free,
    popen,
    processes,
    run,
    runs,
    start,
    stop_started,
    wait_until,
)
from harness.places import CACHE, ROOT
from harness.system import HYPERVISOR, IS_MAC, only_on_macos
from harness.terminal import Terminal


class Ending(Test):
    def test_signals_at_any_time(self):
        signals = [signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT]
        # Until long after a program runs
        for step in range(24):
            number = signals[step % len(signals)]
            delay = step * 0.025
            with self.subTest(signal=number.name, delay=f"{delay:.3f}"):
                process = start("shell", "-c", "sleep 100")
                time.sleep(delay)
                process.send_signal(number)
                process.communicate(timeout=TIMEOUT)
                self.assertEqual(process.returncode, -number)
                self.assert_nothing_left()

    def test_ctrl_c_during_the_start(self):
        for delay in 0.05, 0.15, 0.25:
            with (
                self.subTest(delay=delay),
                Terminal("shell", "-c", "sleep 100") as terminal,
            ):
                time.sleep(delay)
                terminal.send("\x03")
                terminal.expect_end(130)

    def test_ctrl_c_with_a_pipe(self):
        # Everything in the terminal gets this signal, not only hotdesk.
        process = start("shell", "-c", "echo started; sleep 100", process_group=0)
        self.assertEqual(process.stdout.readline(), b"started\n")
        os.killpg(process.pid, signal.SIGINT)
        process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, -signal.SIGINT)

    def test_closed_window(self):
        with Terminal("shell") as terminal:
            terminal.expect("agent@hotdesk")
            terminal.close()
            wait_until(lambda: not runs() and not processes(), "something is left")

    def test_killed_hotdesk_is_cleaned_up_by_the_next(self):
        live = start("shell")
        self.addCleanup(live.communicate)
        live.stdin.write(b"echo ready\n")
        live.stdin.flush()
        self.assertEqual(live.stdout.readline(), b"ready\n")
        killed = start("shell", "-c", "echo started; sleep 100")
        self.assertEqual(killed.stdout.readline(), b"started\n")
        killed.kill()
        killed.wait()
        self.assertEqual(len(runs()), 2)

        self.assertEqual(run("shell", "-c", "true").returncode, 0)
        self.assertEqual(len(runs()), 1)
        vms = [line for line in processes() if HYPERVISOR in line]
        self.assertEqual(len(vms), 1)
        killed.communicate(timeout=TIMEOUT)

        live.stdin.write(b"echo alive\n")
        live.stdin.flush()
        self.assertEqual(live.stdout.readline(), b"alive\n")
        live.stdin.write(b"exit\n")
        live.stdin.close()
        self.assertEqual(live.wait(timeout=TIMEOUT), 0)

    @only_on_macos
    def test_no_vm_survives_a_killed_hotdesk(self):
        killed = start("shell", "-c", "echo started; sleep 100")
        self.assertEqual(killed.stdout.readline(), b"started\n")
        (folder,) = runs()
        # A part of macOS runs the VM, and it locks the disk. hotdesk relies on that to know when it can use the disk.
        with (folder / "root.img").open() as disk:
            with self.assertRaises(BlockingIOError):
                fcntl.flock(disk, fcntl.LOCK_SH | fcntl.LOCK_NB)
            killed.kill()
            killed.wait()
            wait_until(lambda: not processes(), "still there")
            wait_until(lambda: is_free(disk), "the VM is still there")
        killed.communicate(timeout=TIMEOUT)
        self.assertEqual(run("shell", "-c", "true").returncode, 0)

    def test_reused_process_id(self):
        # This process has the ID that a VM had whose hotdesk was killed.
        unrelated = subprocess.Popen(["sleep", "100"])
        self.addCleanup(unrelated.wait)
        self.addCleanup(unrelated.kill)
        dead = CACHE / "runs" / "1"
        dead.mkdir(parents=True)
        (dead / "lock").touch()
        (dead / "vm").write_text(f"{unrelated.pid}\n")
        self.assertEqual(run("shell", "-c", "true").returncode, 0)
        self.assertIsNone(unrelated.poll())

    def test_stopped_vm(self):
        for command, message in (
            ("sudo poweroff -f", b"the VM has stopped"),
            (
                "sudo reboot -f",
                b"the VM was restarted" if IS_MAC else b"the VM has stopped",
            ),
            # These end the connection first. The reason may only be known later.
            ("sudo reboot", b"hotdesk: the "),
            ("sudo pkill sshd", b"hotdesk: the connection to the VM was lost"),
        ):
            with self.subTest(command):
                result = run("shell", "-c", f"{command}; sleep 100")
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertIn(b"did not confirm", result.stderr)

    @manual("a change of the limit for the start of a VM")
    def test_a_vm_that_hangs_at_the_start_is_given_up(self):
        process = start("shell", "-c", "true")
        wait_until(lambda: any((run / "vm").exists() for run in runs()), "no VM")
        (run,) = runs()
        wait_until(lambda: (run / "vm").read_text().strip(), "no process")
        begin = time.monotonic()
        os.kill(int((run / "vm").read_text().split()[0]), signal.SIGSTOP)
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 1)
        message = b"the VM was not ready within 20 seconds, it was still "
        self.assertIn(message, stderr)
        # It depends on the computer how far the VM has come by then.
        doing = stderr.split(message)[1]
        steps = b"booting", b"being set up", b"logging the user in"
        self.assertTrue(doing.startswith(steps), stderr)
        self.assertGreater(time.monotonic() - begin, 15)
        self.assertEqual(processes(), [])

    def test_vm_that_does_not_start(self):
        # As with a broken image. Its own kernel command line is needed to find the disk.
        original = Path(os.environ["HOTDESK_E2E_IMAGE"])
        image = ROOT / "broken-image"
        image.mkdir()
        (image / "root.img").symlink_to(original / "root.img")
        cmdline = (original / "cmdline").read_text()
        (image / "cmdline").write_text(
            cmdline.replace("root=/dev/vda", "root=/dev/vdz")
        )
        result = run("shell", env=environment(HOTDESK_IMAGE=image))
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"the VM has crashed", result.stderr)
        self.assertIn(b"Unable to mount root fs", result.stderr)

    def test_impossible_requests(self):
        for arguments, message in (
            (["--memory", "1M", "shell"], b"needs at least"),
            (["--memory", "9000G", "shell"], b"9216000MB of memory is not possible"),
            (["--cpus", "500", "shell"], b"500 CPUs is not possible"),
            # Linux allows less for a single one.
            (["shell", "-c", "true", *["a" * 100_000] * 2], b"arguments are too long"),
        ):
            with self.subTest(message):
                result = run(*arguments)
                self.assertEqual(result.returncode, 1)
                self.assertIn(message, result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)

    def test_ignored_signals_stay_ignored(self):
        # As with nohup
        script = 'trap "" HUP; exec "$0" "$@"'
        program = "echo started; read; exit 4"
        process = popen(
            ["/bin/sh", "-c", script, *HOTDESK, "shell", "-c", program],
            environment(),
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        process.send_signal(signal.SIGHUP)
        time.sleep(0.2)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 4)

    def test_waiting_for_another_hotdesk_can_be_interrupted(self):
        folder = CACHE / "runs"
        folder.mkdir(parents=True, exist_ok=True)
        with open(folder / "lock", "w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            process = start("shell")
            time.sleep(0.3)
            self.assertIsNone(process.poll())
            process.send_signal(signal.SIGINT)
            process.communicate(timeout=5)
        self.assertEqual(process.returncode, -signal.SIGINT)

    def test_unusable_folder_for_sockets(self):
        cache = ROOT / ("long" * 20)
        result = run("shell", env=environment(cache))
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"too long for a socket", result.stderr)
        self.assert_nothing_left(cache)


class FirstStart(Test):
    def setUp(self):
        self.cache = Path(tempfile.mkdtemp(prefix="c", dir=ROOT))
        self.addCleanup(shutil.rmtree, self.cache)
        self.addCleanup(self.assert_nothing_left, self.cache)
        self.addCleanup(stop_started)

    def templates(self):
        return sorted(p.suffix for p in (self.cache / "templates").iterdir())

    def test_several_at_once(self):
        started = [start("shell", "-c", "echo ok", cache=self.cache) for _ in range(4)]
        results = [process.communicate(timeout=TIMEOUT) for process in started]
        self.assertEqual([stdout for stdout, _ in results], [b"ok\n"] * 4)
        self.assertEqual(sum(b"preparing" in stderr for _, stderr in results), 1)
        self.assertEqual(self.templates(), ["", ".img"])

    def test_interrupted(self):
        for number in signal.SIGTERM, signal.SIGKILL:
            process = start("shell", "-c", "true", cache=self.cache)
            process.line()
            time.sleep(0.05)
            process.send_signal(number)
            process.communicate(timeout=TIMEOUT)
            self.assertEqual(process.returncode, -number)
        self.assertNotIn(".img", self.templates())
        self.assertEqual(
            run("shell", "-c", "true", env=environment(self.cache)).returncode, 0
        )
        self.assertEqual(self.templates(), ["", ".img"])

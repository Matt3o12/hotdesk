"""Sessions that run at the same time: their list and their names."""

import fcntl
import json
import shutil
import signal
import time
from datetime import datetime

from harness.cases import SessionTest, manual
from harness.hotdesk import SAVING, TIMEOUT, processes, run, runs, start, wait_until
from harness.places import ROOT
from harness.system import free_ports

from e2e.docker import Docker


class Sessions(SessionTest):
    """The list of the running sessions, and their names."""

    def test_two_sessions_in_one_folder(self):
        self.assert_no_session()
        # Showing nothing creates nothing either.
        self.assertFalse((self.cache / "runs").exists())
        first, second = self.begin(), self.begin()
        path = str(self.main)
        self.assertEqual(
            self.list(), [["main", path, "shell"], ["main-2", path, "shell"]]
        )
        self.end(first)
        self.assertEqual(self.list(), [["main-2", path, "shell"]])
        # The number of a session that has ended is not used again while others run.
        third = self.begin()
        self.assertEqual([row[0] for row in self.list()], ["main-2", "main-3"])
        self.end(second)
        self.end(third)
        self.assert_no_session()

    def test_the_same_name_in_another_folder(self):
        other = self.folder("Other/Main")
        sessions = self.begin(), self.begin(cwd=other)
        names = {row[0]: row[1] for row in self.list()}
        self.assertEqual(names, {"main": str(self.main), "main-2": str(other)})
        for session in sessions:
            self.end(session)

    def test_sessions_that_start_at_once(self):
        sessions = [
            start(
                *("shell", "-c", "echo ready; read -r _"),
                cwd=self.main,
                env=self.variables(),
            )
            for _ in range(3)
        ]
        for session in sessions:
            self.assertEqual(session.stdout.readline(), b"ready\n")
        self.assertEqual({row[0] for row in self.list()}, {"main", "main-2", "main-3"})
        for session in sessions:
            self.end(session)

    def test_a_chosen_name(self):
        session = self.begin("--name", "fix-login")
        self.assertEqual(self.list()[0][0], "fix-login")
        other = self.folder("other")
        options = ("--name", "fix-login", "shell", "-c", "echo started")
        result = run(*options, cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertEqual(
            result.stderr.decode(),
            f"hotdesk: the name 'fix-login' is in use by a session in {self.main}\n",
        )
        self.end(session)
        # It is free again.
        result = run(*options, cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"started\n"))
        result = run("--name", "Fix", "shell", cwd=other, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        self.assertIn(b"lowercase letters", result.stderr)

    def test_a_killed_hotdesk_is_no_session(self):
        killed = self.begin()
        killed.kill()
        killed.wait()
        before = sorted(self.cache.rglob("*"))
        self.assert_no_session()
        self.assertEqual(sorted(self.cache.rglob("*")), before)
        self.end(session := self.begin("--name", "main"))
        self.assertEqual(session.returncode, 0)
        killed.communicate(timeout=TIMEOUT)

    def test_doctor_explains_what_is_left(self):
        session, killed = self.begin(), self.begin()
        self.assertEqual(self.sessions_in_doctor(), [])
        killed.kill()
        killed.wait()
        who = f"the hotdesk of the session 'main-2' in {self.main} was killed"
        files = [("info", f"{who} or has crashed, and left files behind")]
        # The VM ends by itself, but it can take a moment.
        wait_until(
            lambda: [kind for kind, _ in self.sessions_in_doctor()] == ["info"],
            "no hint",
        )
        self.assert_starts(self.sessions_in_doctor(), files)
        killed.communicate(timeout=TIMEOUT)

        self.end(self.begin())
        self.assertEqual(self.sessions_in_doctor(), [])
        self.end(session)

    def test_while_docker_images_are_saved(self):
        script = f"""{Docker.PREPARE}
            printf '#!/bin/sh\\nsleep 100\\n' | sudo tee /usr/local/bin/fstrim > /dev/null
            sudo chmod +x /usr/local/bin/fstrim
            echo ready; read -r _
        """
        command = ("--docker", "shell", "-ec", script)
        process = start(*command, cwd=self.main, env=self.variables())
        self.assertEqual(process.stdout.readline(), b"ready\n")
        process.stdin.write(b"\n")
        process.stdin.flush()
        self.assertRegex(process.line(), SAVING)
        self.assertEqual(self.list(), [["main", str(self.main), "shell"]])
        self.assertEqual(self.sessions_in_doctor(), [])
        process.kill()
        process.wait()
        self.assert_no_session()
        # The VM ends by itself, and doctor does not mention what is just changing.
        wait_until(lambda: len(self.sessions_in_doctor()) == 1, "no hint")
        # Nothing was saved, and the next start removes the rest.
        result = run(
            *("--docker", "shell", "-c", "docker images -q | wc -l"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual((result.stdout, result.stderr), (b"0\n", b""))
        self.assertEqual(self.sessions_in_doctor(), [])
        self.assertEqual(runs(self.cache), [])
        process.communicate(timeout=TIMEOUT)

    def test_a_vm_without_hotdesk_ends_with_the_next_start(self):
        killed = self.begin()
        killed.kill()
        killed.wait()
        self.end(self.begin())
        self.assertEqual(self.sessions_in_doctor(), [])
        self.assertEqual(processes(self.cache), [])
        killed.communicate(timeout=TIMEOUT)

    STUCK = "the system cannot end the VM's process"

    def test_a_vm_that_cannot_be_ended(self):
        self.leave_a_stuck_vm("end")

    @manual("a change of how a VM is ended, or of what is said about one that is left")
    def test_a_vm_that_can_never_be_ended(self):
        self.leave_a_stuck_vm("start", "end", "crash")

    def leave_a_stuck_vm(self, *cases):
        """At these moments of a session"""
        tools, end = self.tools_with_a_stuck_vm()
        stuck = {**self.variables(), "HOTDESK_TOOLS": str(tools)}
        script = "echo ready; read -r _"
        for case in cases:
            with self.subTest(case):
                process = start("shell", "-c", script, cwd=self.main, env=stuck)
                if case == "start":
                    wait_until((self.root / "left").exists, "no VM")
                    begin = time.monotonic()
                    process.send_signal(signal.SIGINT)
                    status = -signal.SIGINT
                else:
                    self.assertEqual(process.stdout.readline(), b"ready\n")
                    begin = time.monotonic()
                    if case == "crash":
                        process.kill()
                    status = -signal.SIGKILL if case == "crash" else 0
                if case == "crash":
                    process.wait()
                    # Nobody has tried to end this VM yet.
                    result = run(
                        "shell", "-c", "true", cwd=self.main, env=self.variables()
                    )
                    self.assertEqual(result.returncode, 0)
                    message = result.stderr.decode()
                    process.communicate(timeout=TIMEOUT)
                else:
                    message = process.communicate(b"\n", timeout=TIMEOUT)[1].decode()
                self.assertLess(time.monotonic() - begin, 10)
                self.assertEqual(process.returncode, status)
                self.assertEqual(message.count(self.STUCK), 1, message)
                self.assertEqual(message.count("\n"), 1, message)

                self.assert_no_session()
                who = f"the VM of the session 'main' in {self.main} was killed, but"
                found = self.sessions_in_doctor()
                self.assert_starts(found, [("warning", who)])
                self.assertIn(f"delete {runs(self.cache)[0]} yourself", found[0][1])
                # The next one neither waits nor uses the folder.
                begin = time.monotonic()
                session = self.begin()
                self.assertLess(time.monotonic() - begin, 4)
                self.assertEqual(self.list()[0][0], "main")
                self.assertEqual(len(runs(self.cache)), 2)
                _, message = session.communicate(b"\n", timeout=TIMEOUT)
                self.assertEqual((session.returncode, message), (0, b""))
                self.assertEqual(len(runs(self.cache)), 1)

                # It ends late.
                end()
                self.end(self.begin())
                self.assertEqual(runs(self.cache), [])
                self.assertEqual(self.sessions_in_doctor(), [])

    def test_doctor_shows_names_on_one_line(self):
        folder = self.cache / "runs/1"
        folder.mkdir(parents=True)
        (folder / "lock").write_text("")
        description = {"name": "a", "project": "/a\nok", "runs": "shell", "since": 1}
        (folder / "session.json").write_text(json.dumps(description))
        who = "the hotdesk of the session 'a' in /a\\nok was killed"
        self.assert_starts(self.sessions_in_doctor(), [("info", who)])
        shutil.rmtree(folder)

    def test_a_session_of_an_older_version(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        (run_folder / "session.json").unlink()
        self.assert_no_session()
        self.assert_starts(self.sessions_in_doctor(), [("info", "a session runs that")])
        self.end(session)

    def test_what_the_vms_use(self):
        # Random, because the system could compress anything else.
        script = """
            echo ready; read -r _
            head -c 400M /dev/urandom > /dev/shm/file; while :; do :; done & busy=$!
            read -r _; kill $busy
        """
        options = {"busy": (), "idle": ("--memory", "1536M")}
        sessions = {}
        for name, more in options.items():
            process = start(
                *("--name", name, *more, "shell", "-c", script),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertEqual(process.stdout.readline(), b"ready\n", process.stderr)
            sessions[name] = process

        def cpu(name):
            return self.list_for_scripts()[name]["cpu_percent"]

        def memory(sessions):
            return {name: one["memory_bytes"] >> 20 for name, one in sessions.items()}

        # What the system does at its start takes a moment.
        wait_until(lambda: max(cpu("busy"), cpu("idle")) < 40, "never idle")
        before = memory(self.list_for_scripts())
        sessions["busy"].stdin.write(b"\n")
        sessions["busy"].stdin.flush()

        def has_grown():
            return memory(self.list_for_scripts())["busy"] >= before["busy"] + 350

        wait_until(has_grown, "the memory does not grow")
        wait_until(lambda: cpu("busy") > 60, "never busy")
        wait_until(lambda: cpu("idle") < 40, "both are busy")
        listed = self.list_for_scripts()
        after = memory(listed)
        self.assertLess(after["idle"], before["idle"] + 200)
        # The process needs some for itself.
        self.assertLess(after["busy"], 2048 + 256)
        limits = {name: one["memory_limit_bytes"] for name, one in listed.items()}
        self.assertEqual(limits, {"busy": 2 << 30, "idle": 1536 << 20})

        shown = run("list", cwd=ROOT, env=self.variables()).stdout.decode()
        self.assertRegex(shown, r"\nbusy .*% +[\d.]+[MG]B / 2GB ")
        self.assertRegex(shown, r"\nidle .*% +[\d.]+[MG]B / 1.5GB ")
        sessions["busy"].stdin.write(b"\n")
        for session in sessions.values():
            # The other one has two lines to read.
            _, errors = session.communicate(b"\n\n", timeout=TIMEOUT)
            self.assertEqual((session.returncode, errors), (0, b""))

    def test_the_list_for_scripts(self):
        begin = time.time()
        port, other = free_ports(2)
        self.file.write_text(f"[ports]\na = {port}\nb = {other}")
        session = self.begin()
        found = self.list_for_scripts()["main"]
        self.assertGreater(found.pop("memory_bytes"), 50 << 20)
        self.assertGreaterEqual(found.pop("cpu_percent"), 0)
        started = datetime.fromisoformat(found.pop("started")).timestamp()
        self.assertTrue(int(begin) <= started <= time.time(), started)

        def describe(port):
            return {
                "vm_port": port,
                "host_port": port,
                "host_address": "127.0.0.1",
                "url": f"http://main.localhost:{port}",
            }

        expected = {
            "name": "main",
            "project": str(self.main),
            "runs": "shell",
            "memory_limit_bytes": 2 << 30,
        }
        ports = sorted(found.pop("ports"), key=lambda one: one["vm_port"])
        self.assertEqual(ports, [describe(one) for one in sorted((port, other))])
        self.assertEqual(found, expected)
        # Each of them has a line for people.
        (row,) = self.list_with_ports()
        self.assertEqual(set(row[3].split(", ")), {str(port), str(other)})

        # An older version does not say how much memory the VM can use, and one that does not answer has unknown ports.
        file = runs(self.cache)[0] / "session.json"
        description = json.loads(file.read_text())
        del description["memory_mib"]
        file.write_text(json.dumps(description))
        session.send_signal(signal.SIGSTOP)
        try:
            found = self.list_for_scripts()["main"]
            shown = run("list", cwd=ROOT, env=self.variables()).stdout.decode()
        finally:
            session.send_signal(signal.SIGCONT)
        self.assertIsNone(found["memory_limit_bytes"])
        self.assertIsNone(found["ports"])
        self.assertGreater(found["memory_bytes"], 50 << 20)
        self.assertIsNotNone(found["cpu_percent"])
        self.assertRegex(
            shown, r"\d+% +[\d.]+[MG]B / \? +\d+ (second|minute)s? +\? +\?\n$"
        )
        self.end(session)

    def test_a_run_that_cannot_be_read(self):
        runs_folder = self.cache / "runs"
        runs_folder.mkdir()
        (runs_folder / "1").write_text("")
        closed = runs_folder / "2"
        closed.mkdir(mode=0)
        self.addCleanup(closed.rmdir)
        self.addCleanup((runs_folder / "1").unlink)
        session = self.begin()
        result = run("list", cwd=ROOT, env=self.variables())
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout.decode().splitlines()[1].split()[0], "main")
        message = result.stderr.decode()
        self.assertTrue(message.startswith(f"hotdesk: cannot read {closed}: "), message)
        self.assertEqual(message.count("\n"), 1)
        result = run("list", "--json", cwd=ROOT, env=self.variables())
        self.assertEqual((result.returncode, result.stderr.decode()), (0, message))
        self.assertEqual(json.loads(result.stdout)[0]["name"], "main")
        self.assert_starts(
            self.sessions_in_doctor(), [("warning", f"cannot read {closed}: ")]
        )
        self.end(session)

    def test_the_list_does_not_wait(self):
        session = self.begin()
        with open(self.cache / "runs/lock") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.assertEqual(self.list()[0][0], "main")
        self.end(session)

    def test_arguments_are_never_shown(self):
        script = "echo ready; read -r _"
        process = start(
            *("shell", "-c", script, "the-secret"), cwd=self.main, env=self.variables()
        )
        self.assertEqual(process.stdout.readline(), b"ready\n")
        self.assertNotIn("the-secret", str(self.list()))
        for file in runs(self.cache)[0].glob("*.json"):
            self.assertNotIn("the-secret", file.read_text())
        self.end(process)

    def test_the_vm_cannot_see_the_list(self):
        script = "sudo find / -xdev -name session.json; sudo grep -c runs /proc/mounts"
        result = run("shell", "-c", script, cwd=self.main, env=self.variables())
        self.assertEqual(result.stdout, b"0\n")

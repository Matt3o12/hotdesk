"""Memory that VMs give back to the host while they run."""

import re
import time
from pathlib import Path

from harness.cases import SessionTest
from harness.hotdesk import run
from harness.places import ROOT
from harness.system import only_on_linux, only_on_macos


class ReturnedMemory(SessionTest):
    # Random, because the host could compress anything else.
    SCRIPT = """
        echo ready; read -r _
        head -c 1G /dev/urandom > /dev/shm/file; echo used; read -r _
        rm /dev/shm/file; echo free; read -r _
        head -c 1G /dev/urandom > ~/file; sync; echo cached; read -r _
        systemctl is-active hotdesk-return-memory.service
        read -r _
    """

    def held(self, name):
        """What the VM has of the host's memory, in MB"""
        return self.list_for_scripts()[name]["memory_bytes"] >> 20

    def wait_for_less(self, name, most, seconds):
        end = time.monotonic() + seconds
        while (held := self.held(name)) > most:
            self.assertLess(time.monotonic(), end, f"{name} still has {held} MB")
            time.sleep(1)

    def doctor(self):
        result = run("doctor", cwd=self.main, env=self.variables())
        return result.returncode, result.stdout.decode()

    @only_on_linux
    def test_a_vm_returns_what_it_no_longer_needs(self):
        sessions = {}
        for name, setting in ("returns", "true"), ("keeps", "false"):
            self.global_file.write_text(f"return-memory = {setting}")
            sessions[name] = self.begin(
                *("--memory", "2G", "--name", name), script=self.SCRIPT
            )
        before = {name: self.held(name) for name in sessions}

        def both(expected):
            for session in sessions.values():
                session.enter()
            for session in sessions.values():
                session.expect(expected)

        both("used")
        for name in sessions:
            self.assertGreater(self.held(name), before[name] + 900)
        both("free")
        self.wait_for_less("returns", before["returns"] + 300, seconds=60)
        self.assertGreater(self.held("keeps"), before["keeps"] + 900)
        # It can still use all of it. Files stay until the VM is idle.
        both("cached")
        self.assertGreater(self.held("returns"), before["returns"] + 900)
        self.wait_for_less("returns", before["returns"] + 300, seconds=150)
        self.assertGreater(self.held("keeps"), before["keeps"] + 900)

        for name, expected in ("returns", "active"), ("keeps", "inactive"):
            sessions[name].enter()
            sessions[name].expect(expected)
            self.end(sessions[name])

    @only_on_linux
    def test_doctor_says_whether_this_computer_is_suitable(self):
        setting = Path("/sys/kernel/mm/transparent_hugepage/shmem_enabled")
        has_huge_pages = not re.search(r"\[(never|deny)\]", setting.read_text())
        keeps = "VMs keep the memory that they have used until they end, because"
        self.global_file.write_text("")
        _, found = self.doctor()
        if has_huge_pages:
            self.assertRegex(found, r"ok +memory +VMs return what")
        else:
            self.assertRegex(found, rf"info +memory +{keeps} this computer does not")
            self.assertIn(f"'advise' in {setting}", found)
        self.global_file.write_text("return-memory = false")
        _, found = self.doctor()
        self.assertRegex(found, rf"info +memory +{keeps} return-memory is off")

    @only_on_macos
    def test_a_mac_cannot_do_it(self):
        message = "VMs on a Mac cannot return memory while they run"
        for setting, works in ('"auto"', True), ("false", True), ("true", False):
            with self.subTest(setting):
                self.global_file.write_text(f"return-memory = {setting}")
                shown = run("config", cwd=ROOT, env=self.variables()).stdout.decode()
                value = setting.strip('"')
                line = f"# Return memory to this computer: {value} ({self.global_file})"
                self.assertIn(line, shown.splitlines())
                status, found = self.doctor()
                self.assertEqual(
                    (status, message in found), (int(not works), not works)
                )
                if not works:
                    self.assert_refused(message, cwd=self.main, env=self.variables())

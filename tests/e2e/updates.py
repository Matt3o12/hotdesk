"""Security updates of the system in the VM."""

import json
import os
import shutil
import signal
import time

from harness.cases import ConfigurationTest, WithUpdates
from harness.hotdesk import (
    IMAGE,
    NO_SERVER,
    TIMEOUT,
    environment,
    quoted,
    run,
    runs,
    start,
    wait_until,
)
from harness.places import CACHE
from harness.vendors import VendorServer


class Updates(WithUpdates, ConfigurationTest):
    """Security updates of the system. Those of agents are in AgentDownload."""

    CURRENT = "zip -h | head -1"

    def setUp(self):
        super().setUp()
        self.use_archive()
        self.project = self.folder("project")
        # They are not what this is about.
        self.agents_off = "".join(
            f"[profiles.{name}]\nenable = false\n" for name in ("claude", "antigravity")
        )
        self.global_file.write_text(self.agents_off)

    def variables(self, **variables):
        return self.with_updates(super().variables(**variables))

    def hotdesk(self, *arguments, status=0, **variables):
        """Returns what hotdesk says."""
        env = self.variables(**variables)
        result = run(*arguments, cwd=self.project, env=env)
        output = (result.stdout + result.stderr).decode()
        self.assertEqual(result.returncode, status, output)
        return " ".join(output.split())

    def session(self, script=CURRENT, message=""):
        result = run("shell", "-ec", script, cwd=self.project, env=self.variables())
        errors = result.stderr.decode()
        self.assertEqual(result.returncode, 0, errors)
        self.assertIn(message, errors)
        if not message:
            self.assertEqual(errors, "")
        return result.stdout.decode()

    def assert_original(self):
        self.assertNotIn("zip 9", self.session())

    def state(self, **changes):
        """What hotdesk remembers, after these changes"""
        (file,) = self.systems.glob("*/state.json")
        state = json.loads(file.read_text()) | changes
        if changes:
            file.write_text(json.dumps(state))
        return state

    def stored(self):
        """The disks with updated systems"""
        self.assertEqual(list(self.systems.glob("*/work")), [])
        return sorted(self.systems.glob("*/*/root.img"))

    def test_the_next_session_uses_an_update(self):
        self.add()
        self.archive.server.go_on.clear()
        # Nobody waits for it, and it goes on after the session.
        self.assert_original()
        self.assertTrue(self.is_updating())
        # Its VM is no session.
        wait_until(lambda: runs(CACHE), "no VM")
        self.assertIn("there are no running sessions", self.hotdesk("list"))
        self.assert_original()
        self.assertEqual(self.stored_after_update(), 1)
        self.assertEqual(self.downloads(), ["zip_99_all.deb"])
        # It has no terminal, so only the log knows about it.
        log = self.hotdesk("log", "--background")
        self.assertIn("new sessions use an updated system. Changed: zip", log)
        self.assertEqual(self.session(), "zip 99\n")

        # Nobody looks again on the same day.
        self.wait_for_update()
        self.assertEqual(self.archive.server.asked, [])
        (disk,) = self.stored()
        checked = self.state(next=1, checked=1)["checked"]
        self.assertEqual(self.session(), "zip 99\n")
        self.wait_for_update()
        self.assertGreater(self.state()["checked"], checked)
        # It starts from the image again, but would have the same result.
        self.assertNotEqual(self.archive.server.asked, [])
        self.assertEqual((self.downloads(), self.stored()), ([], [disk]))

    def stored_after_update(self):
        self.archive.server.go_on.set()
        self.wait_for_update()
        return len(self.stored())

    def test_the_new_system_is_like_that_of_the_image(self):
        # What real packages bring back, and what the update itself needs
        self.add(
            script="""
                echo 0123456789abcdef0123456789abcdef > /etc/machine-id
                echo key > /etc/ssh/ssh_host_rsa_key
                echo program > /usr/bin/ctr
                echo python > /usr/lib/binfmt.d/python3.99.conf
                echo '[user]' > /etc/gitconfig
                sed -i 's/pam_unix.so/pam_unix.so nullok/' /etc/pam.d/common-auth
                ln -sf /usr/lib/systemd/system/docker.service /etc/systemd/system/multi-user.target.wants/
                echo log > /var/log/some.log
            """
        )
        look = """
            cat /etc/apt/sources.list.d/* /etc/pam.d/common-auth
            ls -A /etc/ssh /etc/systemd/system/*.wants /usr/lib/binfmt.d /var/log /var/cache/apt /var/lib/apt/lists
            readlink /var/lock /var/lib/dbus/machine-id
            ls /usr/bin/ctr /usr/sbin/policy-rc.d 2>&1 || true
            ls -d /run/update /run/hotdesk/update /run/hotdesk/new-system 2>&1 || true
            ! grep '\\[user\\]' /etc/gitconfig
            systemctl is-system-running
        """
        env = environment(HOME=self.home)
        original = run("shell", "-ec", look, cwd=self.project, env=env)
        self.assertEqual(original.returncode, 0, original.stderr)
        self.hotdesk("update")
        self.assertEqual(self.session(look), original.stdout.decode())
        ids = {self.session("cat /etc/machine-id") for _ in range(2)}
        self.assertEqual(len(ids), 2)
        self.assertNotIn("0123456789abcdef0123456789abcdef\n", ids)

    def test_the_vm_gets_nothing_and_reaches_nothing_else(self):
        other = VendorServer(self.folder("other"))
        self.addCleanup(other.stop)
        (self.root / "other/file").write_text("reached")
        self.file.write_text(f'[mounts]\nextra = "{quoted(self.folder("extra"))}"\n')
        self.add(
            script=f"""
                exec > /usr/share/seen
                # Without the root folder of the new system
                grep virtiofs /proc/1/mounts | cut -d ' ' -f 2,4
                curl -sS --proxy socks5h://127.0.0.1:1080 {self.url}/debian-security/dists/ -o /dev/null && echo archive
                curl -sS --proxy socks5h://127.0.0.1:1080 {other.url}/file || true
                curl -sS --connect-timeout 5 http://127.1:{other.server_port}/file || true
                ls -A /proc/1/root/home/agent /proc/1/root/opt | grep -v ^/proc
            """
        )
        self.hotdesk("update")
        self.assertEqual(other.asked, [])
        seen = self.session("cat /usr/share/seen").splitlines()
        folders = [line for line in seen if line.startswith("/")]
        self.assertEqual(len(folders), 1, seen)
        self.assertTrue(folders[0].startswith("/run/hotdesk/update ro,"), seen)
        self.assertIn("archive", seen)
        self.assertNotIn("reached", seen)
        self.assertEqual([line for line in seen if "project" in line], [])

    def test_what_is_wrong_is_not_used(self):
        def expired():
            self.add()
            self.archive.publish(days=-1)

        def unsigned():
            file = self.archive.site / "debian-security/dists/trixie-security/InRelease"
            file.write_bytes(
                file.read_bytes().replace(b"Origin: Debian", b"Origin: debian")
            )

        def changed():
            self.archive.packages["debian-security"].clear()
            file = self.add()
            content = file.read_bytes()
            file.write_bytes(content[:-1] + bytes([content[-1] ^ 1]))

        def incomplete():
            self.archive.packages["debian-security"].clear()
            self.add("99.1", script="echo has failed; exit 1")

        def unusable():
            self.archive.packages["debian-security"].clear()
            unit = "[Service]\\nType=oneshot\\nExecStart=/bin/false\\n"
            self.add(
                "99.2",
                script=f"""
                    printf '{unit}' > /etc/systemd/system/broken.service
                    ln -s ../broken.service /etc/systemd/system/multi-user.target.wants/
                """,
            )

        for prepare, message in (
            (expired, "expired"),
            (unsigned, "InRelease"),
            (changed, "Hash Sum mismatch|unexpected size"),
            (incomplete, "dpkg"),
            (unusable, "does not work: .*these services have failed: broken.service"),
        ):
            with self.subTest(prepare.__name__):
                prepare()
                text = self.hotdesk("update", status=1)
                self.assertRegex(
                    text, f"cannot update the system of the VMs: .*({message})"
                )
                self.assertEqual(self.stored(), [])
                self.assertRegex(self.state()["error"], message)
                self.assert_original()

    def test_without_internet(self):
        self.url = NO_SERVER
        self.assert_original()
        self.wait_for_update()
        state = self.state()
        self.assertIn("127.0.0.1", state["error"])
        # A session is silent about it for a week, and does not try it again at once.
        self.assert_original()
        self.assertFalse(self.is_updating())
        self.assertEqual(self.state(), state)
        doctor = self.hotdesk("doctor")
        self.assertIn("the last update of the VMs' system has failed: ", doctor)
        self.state(started=int(time.time()) - 8 * 24 * 3600)
        self.session("true", "no security updates for more than a week")

        self.url = self.archive.server.url
        self.add()
        self.hotdesk("update")
        self.assertEqual(self.session(), "zip 99\n")
        self.assertNotIn("has failed", self.hotdesk("doctor"))

    def test_rolling_back(self):
        self.add()
        self.hotdesk("update")
        self.add("100")
        text = self.hotdesk("update")
        self.assertIn("Changed packages: zip", text)
        self.assertEqual(self.session(), "zip 100\n")
        self.assertEqual(len(self.stored()), 2)

        text = self.hotdesk("update", "--rollback")
        self.assertIn("now use the system with the security updates from", text)
        # Nothing brings the update back, also when it is time for the next one.
        self.state(next=1)
        self.downloads()
        self.assertEqual(self.session(), "zip 99\n")
        self.wait_for_update()
        self.assertEqual(self.archive.server.asked, [])
        self.assertIn("because you have rolled back one", self.hotdesk("doctor"))
        for word in "now", "already":
            text = self.hotdesk("update", "--rollback")
            self.assertIn(f"{word} use the system that came with hotdesk", text)
        self.assert_original()

        # After a week, each session says that updates are missing, unless the user does not want any.
        self.state(paused=int(time.time()) - 8 * 24 * 3600)
        self.session("true", "'hotdesk update' installs them again")
        self.global_file.write_text(f"image-updates = false\n{self.agents_off}")
        self.assert_original()
        self.global_file.write_text(self.agents_off)

        self.hotdesk("update")
        self.assertEqual(self.session(), "zip 100\n")
        self.assertNotIn("rolled back", self.hotdesk("doctor"))

    def test_a_cleanup_only_deletes_what_was_replaced(self):
        for version in "99", "100":
            self.add(version)
            self.hotdesk("update")
        replaced, current = self.stored()
        # Before a session has used it, both are old.
        time_ = time.time() - 3 * 24 * 3600
        for disk in replaced, current:
            os.utime(disk.with_name("info.json"), (time_, time_))
        self.assertIn("system images", self.hotdesk("storage"))
        cleanup = ("storage", "cleanup", "--unused-for", "1d", "--force")
        self.assertIn("system images", self.hotdesk(*cleanup))
        self.assertEqual(self.stored(), [current])
        self.assertEqual(self.session(), "zip 100\n")

    def test_running_sessions_keep_their_system(self):
        self.add()
        self.hotdesk("update")
        process = start(
            *(
                "--name",
                "old",
                "shell",
                "-c",
                f"echo started; read -r _; {self.CURRENT}",
            ),
            cwd=self.project,
            env=self.variables(),
        )
        self.assertEqual(process.stdout.readline(), b"started\n")
        self.assertNotIn("another system or kernel", self.hotdesk("doctor"))
        self.hotdesk("update", "--rollback")
        self.assertEqual(self.stored(), [])
        self.assertRegex(
            self.hotdesk("doctor"), "session 'old' in .* has another system or kernel"
        )
        stdout, _ = process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((process.returncode, stdout), (0, b"zip 99\n"))

    def test_two_at_once(self):
        self.add()
        started = [
            start("update", cwd=self.project, env=self.variables()) for _ in range(2)
        ]
        results = [process.communicate(timeout=2 * TIMEOUT) for process in started]
        self.assertEqual([process.returncode for process in started], [0, 0], results)
        self.assertEqual(
            (self.downloads(), len(self.stored())), (["zip_99_all.deb"], 1)
        )
        self.assertEqual(self.session(), "zip 99\n")

    def test_interrupted(self):
        self.add()
        for number in signal.SIGINT, signal.SIGKILL:
            self.archive.server.go_on.clear()
            self.downloads()
            process = start("update", cwd=self.project, env=self.variables())
            wait_until(self.downloads, "nothing is downloaded")
            process.send_signal(number)
            process.communicate(timeout=TIMEOUT)
            self.assertEqual(process.returncode, -number)
            self.archive.server.go_on.set()
            self.assert_original()
            self.assertIsNone(self.state()["error"])
            self.assertFalse(self.is_updating())
        self.hotdesk("update")
        self.assertEqual((self.session(), len(self.stored())), ("zip 99\n", 1))

    def test_an_update_that_needs_a_new_package(self):
        self.archive.add(
            "hotdesk-library", "1", {"usr/share/library": ""}, place="debian"
        )
        # The same as in the image otherwise
        self.archive.add("wget", "99", {"usr/bin/wget": ""}, place="debian")
        self.add(relations="Depends: hotdesk-library")
        self.hotdesk("update")
        script = f"{self.CURRENT}; ls /usr/share/library"
        self.assertEqual(self.session(script), "zip 99\n/usr/share/library\n")

    def test_an_update_that_does_not_fit(self):
        self.archive.add(
            "hotdesk-library", "1", {"usr/share/library": ""}, place="debian"
        )
        missing = "these security updates need a newer hotdesk: zip"
        for relations in "Depends: hotdesk-library (>= 2)", "Conflicts: wget":
            with self.subTest(relations):
                self.archive.packages["debian-security"].clear()
                self.add(relations=relations)
                text = self.hotdesk("update")
                self.assertIn(missing, text)
                self.assertNotIn("has all security updates", text)
                self.assert_original()
                self.assertIn(missing, self.hotdesk("doctor"))
                # It is no failure.
                state = self.state()
                self.assertIsNone(state["error"])
                self.assertGreater(state["next"], time.time() + 23 * 3600)
        # Others are installed.
        program = {"usr/bin/wget": "#!/bin/sh\necho wget 99\n"}
        self.archive.packages["debian-security"].clear()
        self.archive.add("wget", "99", program)
        self.add(relations="Conflicts: unzip")
        text = self.hotdesk("update")
        self.assertIn(missing, text)
        self.assertIn("Changed packages: wget", text)
        self.assertEqual(self.session("wget"), "wget 99\n")
        self.archive.packages["debian-security"].clear()
        self.archive.publish()
        self.assertIn("no longer has some of the updates", self.hotdesk("update"))
        self.assertNotIn(missing, self.hotdesk("doctor"))

    def test_a_deleted_system(self):
        self.add()
        self.hotdesk("update")
        (disk,) = self.stored()
        shutil.rmtree(disk.parent)
        self.assertNotIn("security updates from", self.hotdesk("--version"))
        self.url = NO_SERVER
        self.assert_original()
        self.wait_for_update()
        self.assertIsNotNone(self.state()["error"])
        # Not every session tries it again.
        self.assert_original()
        self.assertFalse(self.is_updating())

    def test_switched_off(self):
        self.add()
        self.hotdesk("update")
        self.assertRegex(
            self.hotdesk("--version"), "system of the VMs: .*, security updates from"
        )
        self.downloads()
        for text, variables in (
            ("image-updates is off", {}),
            ("HOTDESK_IMAGE is set", {"HOTDESK_IMAGE": IMAGE}),
        ):
            with self.subTest(text):
                setting = "" if variables else "image-updates = false\n"
                self.global_file.write_text(setting + self.agents_off)
                env = self.variables() | variables
                self.state(next=1)

                def hotdesk(*arguments, env=env):
                    result = run(*arguments, cwd=self.project, env=env)
                    return result.returncode, (result.stdout + result.stderr).decode()

                self.assertNotIn("zip 9", hotdesk("shell", "-c", self.CURRENT)[1])
                self.assertFalse(self.is_updating())
                status, output = hotdesk("update")
                self.assertEqual(status, 0, output)
                self.assertIn(text, output)
                status, output = hotdesk("update", "--rollback")
                self.assertEqual(status, 1)
                self.assertIn(text, output)
                self.assertEqual(self.archive.server.asked, [])
        self.assertIn(IMAGE, hotdesk("--version")[1])

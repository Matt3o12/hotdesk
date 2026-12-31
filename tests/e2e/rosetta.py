"""Programs for x86_64 on a Mac."""

import struct
import unittest

from harness.cases import ConfigurationTest
from harness.hotdesk import run
from harness.system import IS_X86_64, WITHOUT_ROSETTA, has_rosetta


def program_for_x86_64(text):
    """The smallest one that prints something. It needs no libraries."""
    start, headers = 0x400000, 64 + 56
    code = b"".join(
        (
            b"\xb8\x01\0\0\0",  # mov eax, 1 (write)
            b"\xbf\x01\0\0\0",  # mov edi, 1
            b"\x48\x8d\x35\x10\0\0\0",  # lea rsi, [rip + 16], the text
            b"\xba" + struct.pack("<I", len(text)),  # mov edx, length
            b"\x0f\x05",  # syscall
            b"\xb8\x3c\0\0\0",  # mov eax, 60 (exit)
            b"\x31\xff",  # xor edi, edi
            b"\x0f\x05",  # syscall
        )
    )
    size = headers + len(code) + len(text)
    executable, x86_64, loaded, readable_and_executable = 2, 62, 1, 5
    header = struct.pack(
        "<16sHHIQQQIHHHHHH",
        b"\x7fELF\x02\x01\x01",
        *(executable, x86_64, 1, start + headers, 64, 0, 0, 64, 56, 1, 64, 0, 0),
    )
    segment = struct.pack(
        "<IIQQQQQQ",
        *(loaded, readable_and_executable, 0, start, start, size, size, 0x1000),
    )
    return header + segment + code + text


class Rosetta(ConfigurationTest):
    SCRIPT = """
        ./program
        sudo ./program
        # What a container is: other namespaces, and another root folder with nothing of the system
        mkdir -p ~/root/proc && cp program ~/root
        sudo unshare --mount --pid --fork --net --ipc --uts sh -c '
            mount -t proc proc "$1/proc" && exec chroot "$1" /program
        ' sh ~/root
        # Packages can do this. If systemd has an entry to add, it forgets all others first.
        echo ':other:M::other::/bin/true:' | sudo tee /etc/binfmt.d/other.conf > /dev/null
        sudo systemctl restart systemd-binfmt
        ls /proc/sys/fs/binfmt_misc/other
        ./program
        # Another kernel may not support it.
        sudo mount -t tmpfs none /proc/sys/fs
        for required in true false; do
            sudo sed -n '/^enable_rosetta() {/,/^enable_rosetta [a-z]/p' /run/hotdesk/setup |
                sed "s/^enable_rosetta [a-z]*/enable_rosetta $required/" | sudo sh -eu 2>&1
            echo "status $?"
        done
    """
    NO_SUPPORT = (
        b"the VM has no Rosetta: its kernel cannot start programs with another one\n"
    )
    WITHOUT = """
        ./program 2> /dev/null || echo "status $?"
        ls -d /run/rosetta /etc/binfmt.d/rosetta.conf 2> /dev/null
        ls /proc/sys/fs/binfmt_misc
    """
    # A processor with x86_64 runs it without help.
    NOTHING = ("it runs" if IS_X86_64 else "status 126") + "\nregister\nstatus\n"

    def setUp(self):
        super().setUp()
        self.project = self.folder("project")
        program = self.project / "program"
        program.write_bytes(program_for_x86_64(b"it runs\n"))
        program.chmod(0o755)

    def session(self, script, *options, **variables):
        env = self.variables(**variables)
        return run(*options, "shell", "-c", script, cwd=self.project, env=env)

    @unittest.skipUnless(has_rosetta(), "this computer has no Rosetta")
    def test_programs_for_x86_64_run(self):
        for content, options in (
            ("[rosetta]\nenable = true\n", ()),
            ("", ("--rosetta",)),
        ):
            with self.subTest(content, options=options):
                self.file.write_text(content)
                result = self.session(self.SCRIPT, *options)
                runs, other = b"it runs\n", b"/proc/sys/fs/binfmt_misc/other\n"
                missing = b"".join(
                    self.NO_SUPPORT + status
                    for status in (b"status 1\n", b"status 0\n")
                )
                self.assertEqual(
                    (result.stdout, result.stderr),
                    (runs * 3 + other + runs + missing, b""),
                )

    def test_it_is_off_by_default(self):
        result = self.session(self.WITHOUT)
        self.assertEqual((result.stdout.decode(), result.stderr), (self.NOTHING, b""))

    def test_a_computer_without_it(self):
        tools = self.tools_without_rosetta()
        for content, options in (
            ("[rosetta]\nenable = true\n", ()),
            ("", ("--rosetta",)),
        ):
            with self.subTest(content, options=options):
                self.global_file.write_text(content)
                self.file.write_text("")
                refused = self.session("echo started", *options, HOTDESK_TOOLS=tools)
                self.assertEqual((refused.returncode, refused.stdout), (1, b""))
                self.assertIn(WITHOUT_ROSETTA, refused.stderr.decode())
                self.assertIn(b"require = false", refused.stderr)
                self.file.write_text("[rosetta]\nrequire = false\n")
                result = self.session(self.WITHOUT, *options, HOTDESK_TOOLS=tools)
                self.assertEqual(result.stdout.decode(), self.NOTHING)
                self.assertIn(b"the VM has no Rosetta: ", result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)

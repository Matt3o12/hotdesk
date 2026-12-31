"""VMs inside of a VM."""

import os
import unittest
from pathlib import Path

from harness.cases import ConfigurationTest
from harness.hotdesk import run
from harness.system import HYPERVISOR, IS_MAC, WITHOUT_NESTING, supports_nesting


class Kvm(ConfigurationTest):
    SCRIPT = """
        create_vm() {
            perl -e 'open(my $kvm, "+<", "/dev/kvm") or die "$!\n"; ioctl($kvm, 0xAE01, 0) or die "$!\n"' &&
                echo created
        }
        create_vm
        # The system may still be busy with its devices.
        sudo udevadm trigger --settle /dev/kvm
        create_vm
        cat /sys/kernel/mm/transparent_hugepage/enabled /sys/kernel/mm/transparent_hugepage/shmem_enabled
        # Another kernel may not have it.
        sudo rm /dev/kvm
        for required in true false; do
            sudo sed -n '/^enable_kvm() {/,/^enable_kvm [a-z]/p' /run/hotdesk/setup |
                sed "s/^enable_kvm [a-z]*/enable_kvm $required/" | sudo sh -eu 2>&1
            echo "status $?"
        done
    """
    WITHOUT = """
        sudo ls /dev/kvm 2> /dev/null || echo no KVM
        cat /sys/kernel/mm/transparent_hugepage/enabled /sys/kernel/mm/transparent_hugepage/shmem_enabled
    """
    # Huge pages are off, as nothing asks for them.
    NOTHING = (
        "no KVM\nalways madvise [never]\nalways within_size advise [never] deny force\n"
    )

    def setUp(self):
        super().setUp()
        self.project = self.folder("project")

    def session(self, script, *options, **variables):
        env = self.variables(**variables)
        return run(*options, "shell", "-c", script, cwd=self.project, env=env)

    def without_nesting(self):
        """The tools of hotdesk on a computer that cannot run VMs in a VM."""
        tools = self.tools_without_hypervisor()
        original = Path(os.environ["HOTDESK_E2E_TOOLS"]) / HYPERVISOR
        option = "check-nesting" if IS_MAC else "nested=on"
        (tools / HYPERVISOR).write_text(f"""#!/bin/sh
            case " $* " in *{option}*)
                echo "{WITHOUT_NESTING}" >&2
                exit 1
            esac
            exec {original} "$@"
        """)
        (tools / HYPERVISOR).chmod(0o755)
        return tools

    @unittest.skipUnless(supports_nesting(), "this computer cannot do it")
    def test_the_agent_can_create_a_vm(self):
        for content, options in (
            ("[kvm]\nenable = true\n", ()),
            ("", ("--kvm",)),
            ("[kvm]\nenable = false\n", ("--kvm",)),
        ):
            with self.subTest(content, options=options):
                self.file.write_text(content)
                result = self.session(self.SCRIPT, *options)
                self.assertEqual(result.stderr, b"")
                self.assertEqual(
                    result.stdout.decode().splitlines(),
                    [
                        "created",
                        "created",
                        "always [madvise] never",
                        "always within_size [advise] never deny force",
                        "the VM has no KVM: its kernel does not offer it",
                        "status 1",
                        "the VM has no KVM: its kernel does not offer it",
                        "status 0",
                    ],
                )

    def test_it_is_off_by_default(self):
        result = self.session(self.WITHOUT)
        self.assertEqual((result.stdout.decode(), result.stderr), (self.NOTHING, b""))

    def test_a_computer_that_cannot_do_it(self):
        tools = self.without_nesting()
        reason = b"an M3 chip" if IS_MAC else b"a processor"
        for content, options in (("[kvm]\nenable = true\n", ()), ("", ("--kvm",))):
            with self.subTest(content, options=options):
                self.global_file.write_text(content)
                self.file.write_text("")
                refused = self.session("echo started", *options, HOTDESK_TOOLS=tools)
                self.assertEqual((refused.returncode, refused.stdout), (1, b""))
                self.assertIn(reason, refused.stderr)
                self.assertIn(b"require = false", refused.stderr)
                self.file.write_text("[kvm]\nrequire = false\n")
                result = self.session(self.WITHOUT, *options, HOTDESK_TOOLS=tools)
                self.assertEqual(result.stdout.decode(), self.NOTHING)
                self.assertIn(b"the VM has no KVM: this ", result.stderr)
                self.assertEqual(result.stderr.count(b"\n"), 1)

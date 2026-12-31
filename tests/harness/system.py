"""The computer that runs the tests: what it can do, its ports, and how the tests stay away from the internet."""

import fcntl
import os
import platform
import random
import re
import socket
import struct
import subprocess
import sys
import unittest
from contextlib import suppress
from pathlib import Path

IS_MAC = sys.platform == "darwin"
# What Nix calls the system of the VMs. A Mac says "arm64" instead of "aarch64".
GUEST = f"{platform.machine().replace('arm64', 'aarch64')}-linux"
IS_X86_64 = GUEST == "x86_64-linux"
only_on_macos = unittest.skipUnless(IS_MAC, "only exists on macOS")
only_on_linux = unittest.skipIf(IS_MAC, "only exists on Linux")
# No VM of the tests reaches the internet, whatever runs in it. Its connections are made by hotdesk,
# and macOS only lets this one, and what it starts, connect to the computer itself. On Linux, all of the
# tests run in a network of their own, see leave_network().
ONLY_LOCAL = [
    "/usr/bin/sandbox-exec",
    "-p",
    """
    (version 1)
    (allow default)
    (deny network-outbound (remote ip "*:*"))
    (allow network-outbound (remote ip "localhost:*"))
    """,
]
if not IS_MAC:
    ONLY_LOCAL = []
# The process that is the VM
HYPERVISOR = "hotdesk-mac-vm" if IS_MAC else "cloud-hypervisor"
# The first number of the version, or 0 on Linux
MACOS = int(platform.mac_ver()[0].split(".")[0]) if IS_MAC else 0
# A part of what hotdesk says on a computer without Rosetta. An older macOS is refused before anything else.
if not IS_MAC:
    WITHOUT_ROSETTA = "only Macs with"
elif MACOS < 26:
    WITHOUT_ROSETTA = "macOS 26 or newer"
else:
    WITHOUT_ROSETTA = "softwareupdate --install-rosetta"
WITHOUT_NESTING = (
    "this Mac cannot run VMs inside of a VM. That needs an M3 chip or a newer one, and macOS 15 or newer"
    if IS_MAC
    else "Error: Nested virtualization requested but not supported"
)


def supports_nesting():
    """What Apple says, and not what hotdesk finds out: M3 or newer, and macOS 15 or newer. On Linux, only the
    kernel can tell. On x86_64, hotdesk reads the same file, so only a test that creates a VM shows that both are right."""
    if IS_X86_64:
        parameters = Path("/sys/module").glob("kvm_*/parameters/nested")
        return any(file.read_text().strip() in ("1", "Y") for file in parameters)
    if not IS_MAC:
        check_extension, arm_el2 = 0xAE03, 240
        try:
            with open("/dev/kvm", "rb") as kvm:
                return fcntl.ioctl(kvm, check_extension, arm_el2) > 0
        except OSError:
            # The tests of the configuration load this file, too, and need no VMs.
            return False
    command = ["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"]
    chip = subprocess.check_output(command).decode()
    release = int(platform.mac_ver()[0].split(".")[0])
    return release >= 15 and not re.match(r"Apple M[12]\b", chip)


def has_rosetta():
    """What Apple says, and not what hotdesk finds out: a part of macOS 27, and before that something to install.
    Older ones do not work with the kernel of the VMs."""
    installed = Path("/Library/Apple/usr/libexec/oah/RosettaLinux/rosetta").exists()
    return MACOS >= 27 or (MACOS == 26 and installed)


def free_ports(count):
    """Not from the system: it would soon give the same ones to other programs, for connections that they open."""
    ports = set()
    while len(ports) < count:
        port = random.randrange(20_000, 32_000)
        with suppress(OSError), socket.create_server(("127.0.0.1", port)):
            ports.add(port)
    return list(ports)


def own_address():
    """The address that other computers use for this one. Without a network, there is none."""
    # This sends nothing.
    with (
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe,
        suppress(OSError),
    ):
        probe.connect(("192.0.2.1", 9))
        return probe.getsockname()[0]
    return None


def leave_network():
    """Moves this process, and what it starts, to a new network that only consists of the computer itself."""
    user, group = os.getuid(), os.getgid()
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET)
    # Nobody becomes anyone else. Only this process may change the new network.
    for name, content in (
        ("setgroups", "deny"),
        ("uid_map", f"{user} {user} 1"),
        ("gid_map", f"{group} {group} 1"),
    ):
        Path("/proc/self", name).write_text(content)
    get_flags, set_flags, is_up = 0x8913, 0x8914, 1
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as any_socket:
        request = fcntl.ioctl(any_socket, get_flags, struct.pack("16sh14x", b"lo", 0))
        flags = struct.unpack("16sh14x", request)[1] | is_up
        fcntl.ioctl(any_socket, set_flags, struct.pack("16sh14x", b"lo", flags))


def check_only_local():
    """Fails unless the internet is out of reach. The address is one that nobody has."""
    script = "import socket; socket.create_connection(('192.0.2.1', 443), 1)"
    result = subprocess.run(
        [*ONLY_LOCAL, sys.executable, "-c", script], check=False, capture_output=True
    )
    expected = b"PermissionError" if IS_MAC else b"Network is unreachable"
    if expected not in result.stderr:
        error = result.stderr.decode(errors="replace")
        sys.exit(f"The tests would reach the internet, or something fails:\n{error}")

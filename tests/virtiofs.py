"""A client for virtiofsd that takes the place of a VM. Root in a VM can send anything to the device, while a normal
kernel never sends names with a slash."""

import errno
import mmap
import os
import select
import socket
import struct
import time

# What the client asks for, see linux/fuse.h
LOOKUP, FORGET, SETATTR, SYMLINK, MKNOD, MKDIR = 1, 2, 4, 6, 8, 9
UNLINK, RMDIR, RENAME, LINK, OPEN, READ, WRITE = 10, 11, 12, 13, 14, 15, 16
SETXATTR, INIT, CREATE, RENAME2 = 21, 26, 35, 45

# The number of the shared folder itself
ROOT = 1

# Where the parts of the queue are in the memory that both sides share
DESCRIPTORS, AVAILABLE, USED, REQUEST, REPLY = 0, 0x1000, 0x2000, 0x4000, 0x8000
MEMORY = 0x10000
QUEUE_SIZE = 16


class Virtiofs:
    def __init__(self, path):
        self.connection = socket.socket(socket.AF_UNIX)
        self.connection.settimeout(10)
        # The helper may still be starting.
        end = time.monotonic() + 10
        while self.connection.connect_ex(str(path)):
            if time.monotonic() > end:
                raise TimeoutError(f"nobody listens at {path}")
            time.sleep(0.01)
        self.file = os.memfd_create("vm")
        os.ftruncate(self.file, MEMORY)
        self.memory = mmap.mmap(self.file, MEMORY)
        self.kick, self.call = os.eventfd(0), os.eventfd(0)
        self.count = 0

        version_1 = 1 << 32
        self._send(3)  # SET_OWNER
        self._send(2, struct.pack("<Q", version_1))  # SET_FEATURES
        # SET_MEM_TABLE. The same addresses in the VM and in its process make it simpler.
        self._send(5, struct.pack("<IIQQQQ", 1, 0, 0, MEMORY, 0, 0), self.file)
        # The first queue is for urgent requests only.
        for queue in 0, 1:
            self._send(8, struct.pack("<II", queue, QUEUE_SIZE))  # SET_VRING_NUM
            self._send(10, struct.pack("<II", queue, 0))  # SET_VRING_BASE
            addresses = DESCRIPTORS, USED, AVAILABLE, 0
            self._send(
                9, struct.pack("<IIQQQQ", queue, 0, *addresses)
            )  # SET_VRING_ADDR
            self._send(13, struct.pack("<Q", queue), self.call)  # SET_VRING_CALL
            if queue:
                self._send(12, struct.pack("<Q", queue), self.kick)  # SET_VRING_KICK
        self.ask(INIT, struct.pack("<IIII", 7, 38, 0, 0), node=0)

    def _send(self, request, content=b"", *files):
        header = struct.pack("<III", request, 1, len(content))
        socket.send_fds(self.connection, [header + content], files)

    def ask(self, operation, content=b"", node=ROOT):
        """Returns the answer, or raises the error."""
        header = struct.pack(
            "<IIQQIIIHH", 40 + len(content), operation, 1, node, 0, 0, 1, 0, 0
        )
        request = header + content
        self.memory[REQUEST : REQUEST + len(request)] = request
        reply_size = MEMORY - REPLY
        has_next, is_writable = 1, 2
        descriptors = struct.pack("<QIHH", REQUEST, len(request), has_next, 1)
        descriptors += struct.pack("<QIHH", REPLY, reply_size, is_writable, 0)
        self.memory[DESCRIPTORS : DESCRIPTORS + len(descriptors)] = descriptors
        entry = AVAILABLE + 4 + 2 * (self.count % QUEUE_SIZE)
        self.memory[entry : entry + 2] = struct.pack("<H", 0)
        self.count += 1
        self.memory[AVAILABLE + 2 : AVAILABLE + 4] = struct.pack("<H", self.count)
        os.eventfd_write(self.kick, 1)
        while struct.unpack("<H", self.memory[USED + 2 : USED + 4])[0] != self.count:
            # It also ends the wait when virtiofsd ends.
            if not select.select([self.call], [], [], 10)[0]:
                raise TimeoutError("virtiofsd does not answer")
            os.eventfd_read(self.call)
        length, error, _ = struct.unpack("<IiQ", self.memory[REPLY : REPLY + 16])
        if error:
            raise OSError(-error, errno.errorcode.get(-error, "?"))
        return self.memory[REPLY + 16 : REPLY + length]

    def lookup(self, name, node=ROOT):
        """The number of a file or folder."""
        return struct.unpack("<Q", self.ask(LOOKUP, text(name), node)[:8])[0]

    def rename(self, old, new, node=ROOT, target=ROOT):
        self.ask(RENAME, struct.pack("<Q", target) + text(old, new), node)

    def rename_with(self, flags, old, new):
        self.ask(RENAME2, struct.pack("<QII", ROOT, flags, 0) + text(old, new))

    def unlink(self, name):
        self.ask(UNLINK, text(name))

    def rmdir(self, name):
        self.ask(RMDIR, text(name))

    def mkdir(self, name):
        self.ask(MKDIR, struct.pack("<II", 0o755, 0) + text(name))

    def mknod(self, name, mode):
        self.ask(MKNOD, struct.pack("<IIII", mode, 0, 0, 0) + text(name))

    def symlink(self, name, target):
        self.ask(SYMLINK, text(name, target))

    def link(self, node, name):
        self.ask(LINK, struct.pack("<Q", node) + text(name))

    def create(self, name):
        flags = os.O_CREAT | os.O_WRONLY
        self.ask(CREATE, struct.pack("<IIII", flags, 0o644, 0, 0) + text(name))

    def read(self, node):
        handle = self.ask(OPEN, struct.pack("<II", os.O_RDONLY, 0), node)[:8]
        return self.ask(
            READ, handle + struct.pack("<QIIQII", 0, 4096, 0, 0, 0, 0), node
        )

    def write(self, node, content):
        handle = self.ask(OPEN, struct.pack("<II", os.O_WRONLY | os.O_TRUNC, 0), node)[
            :8
        ]
        size = struct.pack("<QIIQII", 0, len(content), 0, 0, 0, 0)
        self.ask(WRITE, handle + size + content, node)

    def close(self):
        self.connection.close()
        self.memory.close()
        for file in self.file, self.kick, self.call:
            os.close(file)


def text(*names):
    return b"".join(os.fsencode(name) + b"\0" for name in names)

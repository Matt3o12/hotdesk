"""The temporary folder of the tests, which also serves as the home folder, and what is in it."""

import os
import signal
import socket
import tempfile
from pathlib import Path

from harness.system import IS_MAC

# On Linux, the usual folder is /tmp, which belongs to the VM's system. On a Mac, this is the usual one of the user, also
# if TMPDIR says something else: Claude Code sets it for its commands, and ignores every CLAUDE.md below its own
# "scratchpad", also in a VM. The name of a socket could also become too long.
DARWIN_USER_TEMP_DIR = 65537
ROOT = Path(
    tempfile.mkdtemp(
        prefix="hotdesk-",
        dir=os.confstr(DARWIN_USER_TEMP_DIR) if IS_MAC else Path.home(),
    )
).resolve()
HOME = ROOT / "home"
# Most tests share it, so that the disk is only prepared once.
CACHE = ROOT / "cache"
# What hotdesk remembers for the user
STATE = ROOT / "state"
# Where hotdesk starts, unless a test has a project of its own.
PROJECT = ROOT / "project"
# Git's global configuration, for the tests and for hotdesk
GIT_CONFIG = ROOT / "gitconfig"
# The installed agents, which all tests share that are not about this. Whoever starts the tests creates it.
AGENTS = Path(os.environ.setdefault("HOTDESK_E2E_AGENTS", str(ROOT / "agents")))
# Stands in for the user's SSH agent. The tests check that nobody connects to it.
AGENT = socket.socket(socket.AF_UNIX)


def prepare():
    """What the tests expect of this process and in their folder, also those of configuration.py."""
    # A shell ignores some of them for its background jobs, and hotdesk would inherit that.
    signal.signal(signal.SIGINT, signal.default_int_handler)
    for number in signal.SIGHUP, signal.SIGQUIT, signal.SIGTERM:
        signal.signal(number, signal.SIG_DFL)
    HOME.mkdir()
    PROJECT.mkdir()
    GIT_CONFIG.write_text(
        "[user]\n\tname = Global\n\temail = global@example.com\n"
        # Otherwise, Git can still change a repository some time after a commit.
        "[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n"
    )

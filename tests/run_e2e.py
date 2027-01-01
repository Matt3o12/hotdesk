"""End-to-end tests: run the real command, which starts real VMs.

Start them with `nix run .#e2e`. Without arguments, several groups run at once, each in a process
and a temporary folder of its own. `--smoke` only runs a few tests, and
`--part 1/3` the first of three parts. Other arguments go to unittest,
for example `-k signal`, and then everything runs one after the other. Those marked with `manual`
only run if they are named. HOTDESK is the command to test. The temporary folder also serves as the
home folder.

The tests are in `e2e/`, and what they have in common in `harness/`. Every class of a module in `e2e/` is a group,
and its name is enough, without the one of the module.
"""

import importlib
import os
import pkgutil
import re
import shutil
import subprocess
import sys
import time
import unittest
from concurrent.futures import ThreadPoolExecutor, as_completed
from types import SimpleNamespace

import e2e
from harness.cases import MANUAL, Test
from harness.places import AGENT, AGENTS, ROOT, prepare
from harness.system import IS_MAC, check_only_local, leave_network
from harness.vendors import install_antigravity, install_claude, install_from


def groups_at_once():
    """How many groups of tests run at the same time. Each one usually has one VM, and rarely up to four.
    A VM can use up to 4 GB by default, but those of most tests need far less."""
    chosen = os.environ.get("HOTDESK_E2E_GROUPS")
    if chosen:
        return max(1, int(chosen))
    memory = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE") >> 30
    return max(1, min(5, os.cpu_count() // 3, memory // 8))


# The classes by their names, which are all different. They are in the order of the modules.
TESTS = {
    name: value
    for module in pkgutil.iter_modules(e2e.__path__, "e2e.")
    for name, value in vars(importlib.import_module(module.name)).items()
    if isinstance(value, type)
    and issubclass(value, Test)
    and value.__module__ == module.name
}

# They start first. Otherwise, everything would wait for one of them at the end.
LONGEST = ("DevShells", "NixBuilds", "Dialogs", "DockerImages", "ForcedExit")
# Shows quickly whether the most important things still work. See specs/testing.md
SMOKE = [
    "Pipes.test_exit_status",
    "InTerminal.test_size_and_colours",
    "InTerminal.test_ctrl_c_only_reaches_the_program",
    "Ending.test_ctrl_c_with_a_pipe",
    "Ending.test_closed_window",
    "Isolation.test_nothing_of_the_host_is_visible",
    "Folders.test_the_project_is_live_at_the_same_path",
    "Folders.test_outside_of_git_only_the_current_folder_is_the_project",
    "Folders.test_root_cannot_write_to_a_read_only_folder",
    "GitTest.test_a_vm_cannot_make_the_next_one_see_more",
]


def run_group(name):
    # In its own process, because all tests in one share their folders.
    begin = time.monotonic()
    result = subprocess.run(
        [sys.executable, __file__, name],
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    return result, time.monotonic() - begin


def run_groups(part, parts):
    """Runs everything except for manual tests, and returns the names of the groups that have failed. Computers can
    share the work: each one runs another part, counted from 1."""
    names = [
        name
        for name, value in TESTS.items()
        if unittest.defaultTestLoader.getTestCaseNames(value) and name not in MANUAL
    ]
    names.sort(key=lambda name: name not in LONGEST)
    names = names[part - 1 :: parts]
    failed = []

    def finish(name, result, seconds):
        output = result.stdout.decode(errors="replace").strip()
        print(f"=== {name}, {seconds:.0f} s\n{output}\n", flush=True)
        if result.returncode != 0:
            failed.append(name)

    with ThreadPoolExecutor(groups_at_once()) as pool:
        groups = {pool.submit(run_group, name): name for name in names}
        try:
            for group in as_completed(groups):
                finish(groups[group], *group.result())
        except KeyboardInterrupt:
            # Those that run have received the signal too.
            pool.shutdown(cancel_futures=True)
            raise
    return failed


if __name__ == "__main__":
    prepare()
    missing = [] if AGENTS.exists() else [install_claude, install_antigravity]
    if missing:
        AGENTS.mkdir(mode=0o700)
    if os.environ.pop("HOTDESK_E2E_LATEST", "") and missing:
        missing.remove(install_claude)
        # The only thing here that needs the internet. The ones that run in VMs still do not get there.
        install_from("https://downloads.claude.ai/claude-code-releases", "")
    if not IS_MAC:
        leave_network()
    check_only_local()
    with ThreadPoolExecutor() as pool:
        for installed in [pool.submit(install) for install in missing]:
            installed.result()
    AGENT.bind(str(ROOT / "agent"))
    AGENT.listen()
    AGENT.setblocking(False)
    try:
        if sys.argv[1:] == ["--smoke"]:
            sys.argv[1:] = SMOKE
        if len(sys.argv) == 1 or sys.argv[1] == "--part":
            wanted = " ".join(sys.argv[2:]) if sys.argv[1:] else "1/1"
            numbers = re.fullmatch(r"(\d+)/(\d+)", wanted)
            part, parts = map(int, numbers.groups()) if numbers else (0, 0)
            if not 1 <= part <= parts:
                sys.exit(f"--part needs a value such as 1/3, not '{wanted}'")
            failed = run_groups(part, parts)
            print("=== not run, because they are only worth it after some changes:")
            for name, when in MANUAL.items():
                print(f"{name}: {when}")
            print("Each runs with 'nix run .#e2e NAME'.\n")
            print(
                f"=== failed: {', '.join(failed)}"
                if failed
                else "=== all others passed"
            )
            sys.exit(1 if failed else 0)
        unittest.main(SimpleNamespace(**TESTS), verbosity=2)
    finally:
        shutil.rmtree(ROOT)

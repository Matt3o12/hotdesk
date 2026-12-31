"""The project and other folders of the host in a VM."""

import os
import signal
import subprocess
import time
from contextlib import suppress
from pathlib import Path

from harness.cases import ProjectTest, manual
from harness.hotdesk import TIMEOUT, environment, run, start, vm_processes, wait_until
from harness.places import CACHE, HOME, ROOT
from harness.system import IS_MAC, IS_X86_64, only_on_linux
from harness.virtiofs import ROOT as SHARED
from harness.virtiofs import Virtiofs

# Counts the folders of the host that a VM sees, without the one that every session has.
OTHER_FOLDERS = "grep virtiofs /proc/mounts | grep -vc nix-builds"


class SharingProcesses(ProjectTest):
    """On Linux, a process shares each folder with the VM, and one shares all other worktrees."""

    def setUp(self):
        super().setUp()
        self.main = self.repository()
        self.worktree(self.main, "other")

    def start(self):
        session = start("shell", "-c", "echo started; sleep 100", cwd=self.main)
        self.assertEqual(session.stdout.readline(), b"started\n")
        return session

    @only_on_linux
    def test_nothing_survives_a_killed_hotdesk(self):
        killed = self.start()
        vm, *others = vm_processes()
        # Two for each device
        self.assertEqual(len(others), 6)
        killed.kill()
        killed.communicate(timeout=TIMEOUT)
        for pid in vm, *others:
            wait_until(lambda pid=pid: not Path("/proc", pid).exists(), "still there")
        self.assertEqual(run("shell", "-c", "true").returncode, 0)

    @only_on_linux
    def test_folders_that_are_no_longer_shared_end_the_session(self):
        for is_group, name in (False, "/.+"), (True, "the other worktrees"):
            with self.subTest(name):
                session = self.start()
                for watcher in vm_processes()[1:4]:
                    arguments = Path("/proc", watcher, "cmdline").read_bytes()
                    if (b"group" in arguments.split(b"\0")) == is_group:
                        break
                command = ["pgrep", "-P", watcher]
                os.kill(int(subprocess.check_output(command)), signal.SIGKILL)
                _, errors = session.communicate(timeout=TIMEOUT)
                self.assertEqual(session.returncode, 1)
                message = f"the program that shares {name} with the VM has failed"
                self.assertRegex(errors.decode(), message)


class Folders(ProjectTest):
    def test_the_project_is_live_at_the_same_path(self):
        project = self.repository("project")
        (project / "sub").mkdir()
        self.folder("neighbour")
        (self.root / "link").symlink_to(project)
        link = self.root / "link/sub"
        script = (
            "pwd; cat ../file; mkdir ../new; echo from the VM > ../new/file; ls ../.."
        )
        result = run("shell", "-c", script, cwd=link, env=environment(PWD=link))
        self.assertEqual(result.stdout.decode(), f"{project}/sub\nfirst\nproject\n")
        self.assertEqual(result.stderr.decode(), f"hotdesk: the project is {project}\n")
        self.assertEqual((project / "new/file").read_text(), "from the VM\n")
        # The links that lead to the folder were deleted, but not the folder.
        self.assertEqual((project / "file").read_text(), "first\n")

    def test_outside_of_git_only_the_current_folder_is_the_project(self):
        parent = self.folder("parent")
        folder = self.folder("parent/sub")
        (parent / "file").touch()
        script = "ls -A ..; git init -q; git commit -q --allow-empty -m new; git log --format=%an"
        self.assertEqual(self.script(script, cwd=folder), "sub\nGlobal\n")

    def test_the_agent_owns_everything(self):
        project = self.repository()
        # At once, before anything that the setup did as root is forgotten
        self.script(
            "touch new; chmod 600 file; mkdir a; touch a/b; rm file", cwd=project
        )
        self.script(
            "sudo ls -laR . > /dev/null; git status > /dev/null; echo x > new; touch a/c",
            cwd=project,
        )

    # What root in the VM can try with the folder $1 and what is in it. Nothing may succeed.
    TRY = """
        cd /
        attack() {
            for command in 'echo x > "$0/file"' 'echo x >> "$0/file"' 'touch "$0/new"' \
                'mkdir "$0/new"' 'rm -f "$0/file"' 'mv "$0/file" "$0/new"' \
                'ln "$0/file" "$0/new"' 'ln -s x "$0/new"' 'chmod 777 "$0/file"' \
                'truncate -s 0 "$0/file"' 'touch -d 2001-01-01 "$0/file"' 'rmdir "$0/empty"'
            do
                ! sh -c "$command" "$1" 2> /dev/null || echo "succeeded: $command in $1"
            done
        }
    """

    # The same if the folder is a device of its own
    ATTACK = f"""{TRY}
        tag=$(awk -v ORS= '$3 == "virtiofs" && $4 ~ /^ro/ {{ print $1 }}' /proc/mounts)
        attack "$1"
        mount -o remount,rw "$1"
        attack "$1"
        mkdir /other /bind
        mount -t virtiofs -o rw "$tag" /other
        attack /other
        mount --bind "$1" /bind
        mount -o remount,rw,bind /bind
        attack /bind
        umount /bind "$1"
        mount -t virtiofs -o rw "$tag" "$1"
        attack "$1"
    """

    def test_root_cannot_write_to_a_read_only_folder(self):
        folder = self.folder("read only")
        (folder / "file").write_text("content")
        (folder / "empty").mkdir()
        before = [(p.name, p.stat()) for p in sorted(folder.iterdir())]
        output = self.script(
            'cat "$2/file"; sudo sh -c "$1" sh "$2"',
            self.ATTACK,
            folder,
            cwd=self.folder("project"),
            options=["--add-dir", f"{folder}:ro"],
        )
        self.assertEqual(output, "content")
        after = [(p.name, p.stat()) for p in sorted(folder.iterdir())]
        self.assertEqual(
            [(name, s.st_mode, s.st_size, s.st_mtime_ns) for name, s in after],
            [(name, s.st_mode, s.st_size, s.st_mtime_ns) for name, s in before],
        )

    def test_a_folder_replaced_during_the_start_is_not_followed(self):
        # From before hotdesk looks at it until the VM starts, also on a busy computer
        self.replace_during_the_start(1, 2, 4, 8, 19)

    @manual("a change of how folders are checked or shared at the start")
    def test_a_folder_replaced_at_any_moment_of_the_start_is_not_followed(self):
        self.replace_during_the_start(*range(20))

    def replace_during_the_start(self, *steps):
        """As an agent could do in a VM that already runs"""
        project = self.folder("outer/project")
        kept, secret = self.root / "outer/kept", self.folder("secret")
        (project / "file").write_text("right")
        (secret / "file").write_text("secret")
        outputs = []
        for step in steps:
            process = start("shell", "-c", 'cat "$1/file"', "sh", project, cwd=project)
            time.sleep(step * 0.004)
            project.rename(kept)
            project.symlink_to(secret)
            output, _ = process.communicate(timeout=TIMEOUT)
            outputs.append(output)
            project.unlink()
            kept.rename(project)
        self.assertNotIn(b"secret", outputs)
        self.assertIn(b"right", outputs)

    def test_everything_that_programs_do_with_files_works(self):
        project = self.repository()
        output = self.script(
            """
            mkdir -p a/deep b; echo one > a/deep/file; mv a/deep b/moved; mv b/moved/file file2
            ln file2 hard; ln -s file2 soft; mkfifo pipe; echo two >> soft; truncate -s 4 hard
            touch -d 2001-01-01 b; chmod 700 b; mv -T b c; cp -r c d; rm -r d; cat file2; stat -c %h file2
            sed -i s/one/three/ file2; cat file2 hard
            git add file2; git -c user.name=x -c user.email=x commit -qm test; git gc -q; git status --short
            """,
            cwd=project,
        )
        self.assertEqual(output, "one\n2\nthree\none\n?? hard\n?? soft\n")
        self.assertEqual((project / "c").stat().st_mode & 0o777, 0o700)
        self.git("fsck", cwd=project)

    @only_on_linux
    def test_root_in_the_vm_cannot_leave_a_folder(self):
        for access in "rw", "ro":
            with self.subTest(access=access):
                self.leave_a_folder(self.folder(access), access)

    def leave_a_folder(self, home, access):
        project = home / "project"
        for name in ".ssh", "readonly", "project/sub":
            (home / name).mkdir(parents=True)
        for name in (
            ".ssh/id",
            ".bashrc",
            "readonly/file",
            "project/evil",
            "project/mine",
        ):
            (home / name).write_text(name)

        def outside():
            files = [
                path for path in home.rglob("*") if not path.is_relative_to(project)
            ]
            return {path: path.is_dir() or path.read_text() for path in files}

        before = outside()
        # Like hotdesk does it, but with another program instead of the hypervisor. The shell takes the place of
        # hotdesk, because the tests have rights in their network that keep others from seeing their files.
        tools, path = Path(os.environ["HOTDESK_E2E_TOOLS"]), ROOT / f"{access}.sock"
        script = """
            exec 9< "$3"
            "$1/hotdesk-start-vm" vm $$ "$1/virtiofsd" "$2" /proc/$$/fd/9/. "$4" -- sleep 100 &
            wait
        """
        vm = subprocess.Popen(
            ["bash", "-c", script, "bash", tools, path, project, access],
            stderr=subprocess.DEVNULL,
        )
        self.addCleanup(vm.wait)
        self.addCleanup(vm.kill)
        client = Virtiofs(path)
        self.addCleanup(client.close)

        mine, sub = client.lookup("mine"), client.lookup("sub")
        self.assertEqual(client.read(mine), b"project/mine")
        exchange, fifo, file = 2, 0o010644, 0o100644
        for name, *arguments in (
            ("rename", "../.ssh/id", "stolen"),
            ("rename", "evil", "../.bashrc"),
            ("rename", "../../.ssh/id", "stolen", sub, sub),
            ("rename_with", exchange, "evil", "../.bashrc"),
            ("unlink", "../readonly/file"),
            ("unlink", str(home / ".bashrc")),
            ("rmdir", "../readonly"),
            ("mkdir", "../new"),
            ("mkdir", str(home / "new")),
            ("symlink", "../new", "evil"),
            ("link", mine, "../new"),
            ("mknod", "../new", fifo),
            ("mknod", "../new", file),
        ):
            with (
                self.subTest(name=name, arguments=arguments),
                self.assertRaises(OSError),
            ):
                getattr(client, name)(*arguments)
        # It takes this for a name in the folder.
        with suppress(OSError):
            client.create("../new")
        self.assertEqual(outside(), before)

        inside = [
            (client.write, mine, b"changed"),
            (client.rename, "mine", "mine", SHARED, sub),
            (client.link, mine, "link"),
            (client.symlink, "soft", "link"),
            (client.mkdir, "folder"),
            (client.rename_with, exchange, "folder", "link"),
            (client.rmdir, "link"),
            (client.mknod, "fifo", fifo),
        ]
        for action, *arguments in inside:
            if access == "ro":
                self.assertRaises(OSError, action, *arguments)
            else:
                action(*arguments)
        if access == "rw":
            self.assertEqual((project / "sub/mine").read_text(), "changed")

    def check_mounts(self, vm, top):
        """In the view of virtiofsd, which this VM has started through two others"""
        pid = str(vm)
        for _ in range(3):
            pid = subprocess.check_output(["pgrep", "-P", pid], text=True).strip()
        self.assertIn("virtiofsd", Path("/proc", pid, "comm").read_text())
        mounts = Path("/proc", pid, "mountinfo").read_text().splitlines()
        top = str(top).replace(" ", r"\040")
        inside = [mount.split() for mount in mounts]
        inside = [mount for mount in inside if f"{mount[4]}/".startswith(f"{top}/")]
        # Itself, and the two folders
        self.assertEqual(len(inside), 3, mounts)
        for mount in inside:
            self.assertIn("ro", mount[5].split(","), mount)
        # Nothing gets from there to the system.
        self.assertNotIn(" shared:", "\n".join(mounts))

    @only_on_linux
    def test_root_in_the_vm_cannot_leave_or_change_worktrees(self):
        home = self.folder("home")
        top = home / "run"
        top.mkdir()
        (top / "disk").write_text("private")
        for name in "0", "1":
            (home / name / "sub").mkdir(parents=True)
            (home / name / "file").write_text(name)
        (home / "secret").write_text("secret")
        before = {p: p.stat().st_mtime_ns for p in home.rglob("*")}
        tools, path = Path(os.environ["HOTDESK_E2E_TOOLS"]), ROOT / "group.sock"
        script = """
            exec 7< "$3" 8< "$4"
            "$1/hotdesk-start-vm" vm $$ "$1/virtiofsd" "$2" "$5" group 0 /proc/$$/fd/7 7 /proc/$$/fd/8 \\
                -- sleep 100 &
            wait
        """
        folders = home / "0", home / "1", top
        vm = subprocess.Popen(
            ["bash", "-c", script, "bash", tools, path, *folders],
            stderr=subprocess.DEVNULL,
        )
        self.addCleanup(vm.wait)
        self.addCleanup(vm.kill)
        client = Virtiofs(path)
        self.addCleanup(client.close)
        one = client.lookup("0")
        file = client.lookup("file", one)
        self.assertEqual(client.read(file), b"0")
        self.assertEqual(client.read(client.lookup("file", client.lookup("7"))), b"1")
        self.check_mounts(vm.pid, top)
        for name, *arguments in (
            *(
                ("lookup", name)
                for name in ("1", "disk", "../secret", "0/../../secret")
            ),
            *(
                ("lookup", name, one)
                for name in ("../secret", "../../secret", str(home / "secret"), "../7")
            ),
            ("write", file, b"changed"),
            ("create", "new"),
            ("mkdir", "new"),
            ("mkdir", "0/new"),
            ("mkdir", str(home / "new")),
            ("rmdir", "0"),
            ("rmdir", "0/sub"),
            ("unlink", "0/file"),
            ("unlink", str(home / "secret")),
            ("rename", "file", "new", one, one),
            ("rename", "../secret", "stolen", one, one),
            ("link", file, "new"),
            ("symlink", "new", "evil"),
            ("mknod", "0/new", 0o100644),
        ):
            with (
                self.subTest(name=name, arguments=arguments),
                self.assertRaises(OSError),
            ):
                getattr(client, name)(*arguments)
        # Outside, there is nothing to read, however far up somebody goes.
        node = client.lookup("sub", one)
        for _ in range(12):
            node = client.lookup("..", node)
            for path in "secret", "run/disk", "home/secret", str(home / "secret")[1:]:
                with self.assertRaises(OSError):
                    found = node
                    for part in path.split("/"):
                        found = client.lookup(part, found)
                    client.read(found)
        self.assertEqual({p: p.stat().st_mtime_ns for p in home.rglob("*")}, before)

    def test_nested_folders_keep_their_own_access(self):
        outer = self.folder("outer")
        project = self.folder("outer/project")
        inner = self.folder("outer/project/inner")
        output = self.script(
            f"""
            touch "$1/project/inner/new"
            ! sudo touch "$1/new" 2> /dev/null
            # The shell around this script is still in there.
            sudo umount -l "$1/project"
            ! sudo touch "$1/project/inner/other" 2> /dev/null
            {OTHER_FOLDERS}
            """,
            outer,
            cwd=project,
            options=["--add-dir", f"{outer}:ro", "--add-dir", str(inner)],
        )
        self.assertEqual(output, "1\n")
        self.assertEqual([p.name for p in inner.iterdir()], ["new"])

        # Relative paths, links and duplicates
        (self.root / "link").symlink_to(outer)
        result = run(
            *("--add-dir", "..", "--add-dir", f"{self.root}/link:ro"),
            *("shell", "-c", f'touch "$1/new"; {OTHER_FOLDERS}'),
            *("sh", outer),
            cwd=project,
        )
        self.assertEqual(result.stdout, b"1\n")
        self.assertIn(f"{self.root}/link is {outer} in reality", result.stderr.decode())
        self.assertTrue((outer / "new").exists())

    def test_unsuitable_folders_are_refused(self):
        project = self.folder("project")
        for message, *options in (
            ("cannot be read-only", "--add-dir", ".:ro"),
            ("whole home folder", "--add-dir", str(HOME)),
            ("whole home folder", "--add-dir", "/:ro"),
            *([("Use the usual path", "--add-dir", f"/.nofollow{HOME}:ro")] * IS_MAC),
            ("keeps its own data", "--add-dir", str(CACHE)),
            ("belongs to the system", "--add-dir", "/usr/share:ro"),
            ("cannot add missing", "--add-dir", "missing"),
        ):
            with self.subTest(options):
                self.assert_refused(message, *options, cwd=project)
        self.assert_refused("whole home folder", cwd=HOME)
        many = [self.folder(f"many/{number}") for number in range(21)]
        options = [word for folder in many for word in ("--add-dir", str(folder))]
        self.assert_refused("at most 21 folders", *options, cwd=project)

    # Writes through mapped memory, which stays in the VM until somebody asks for it. The
    # process keeps running. Numbers are those of Linux on ARM.
    MAPPED = r"""
        perl -e '
            open(my $file, "+>", $ARGV[0]) or die; truncate($file, 4096) or die;
            my $memory = syscall(MMAP, 0, 4096, 3, 1, fileno($file), 0);
            pipe(my $out, my $in) or die; syswrite($in, "mapped");
            syscall(READ, fileno($out), $memory + 0, 6) == 6 or die;
            $| = 1; print "written\n"; close(STDOUT); close(STDERR); sleep 100
        ' "$1"
    """
    # Linux numbers its system calls differently on each architecture.
    MAPPED = MAPPED.replace("MMAP", "9" if IS_X86_64 else "222")
    MAPPED = MAPPED.replace("READ", "0" if IS_X86_64 else "63")

    def test_the_cache_cannot_be_moved_by_an_agent(self):
        project = self.folder("project")
        (project / "cache").symlink_to(self.folder("target"))
        env = environment(cache=project / "cache/hotdesk")
        self.assert_refused("leads through the link", cwd=project, env=env)

    def test_links_in_other_worktrees_cannot_move_the_cache(self):
        main = self.repository()
        (self.worktree(main, "tree") / "cache").symlink_to(self.folder("target"))
        env = environment(cache=self.root / "tree/cache/hotdesk")
        self.assert_refused("leads through the link", cwd=main, env=env)

    def test_everything_written_is_on_the_host_at_the_end(self):
        project = self.folder("project")
        for name, end, status in (
            ("exit", "exit 3", 3),
            ("SIGTERM", signal.SIGTERM, -signal.SIGTERM),
            ("SIGHUP", signal.SIGHUP, -signal.SIGHUP),
            ("SIGINT", signal.SIGINT, -signal.SIGINT),
        ):
            with self.subTest(name):
                script = f"({self.MAPPED}) & echo last > last; " + (
                    f"sleep 0.3; {end}" if isinstance(end, str) else "sleep 100"
                )
                process = start("shell", "-c", script, "sh", name, cwd=project)
                self.assertEqual(process.stdout.readline(), b"written\n")
                if not isinstance(end, str):
                    process.send_signal(end)
                _, stderr = process.communicate(timeout=TIMEOUT)
                self.assertEqual((process.returncode, stderr), (status, b""))
                content = (project / name).read_bytes()
                self.assertEqual(content.rstrip(b"\0"), b"mapped")
                self.assertEqual((project / "last").read_text(), "last\n")

    def test_nobody_has_to_wait_for_an_endless_flush(self):
        script = """
            sudo sh -c 'printf "#!/bin/sh\\nsleep 100\\n" > /usr/local/bin/sync
                chmod +x /usr/local/bin/sync'
        """
        # A second signal ends the wait, but not the first one, and not closing a window.
        process = start("shell", "-c", f"({script}); echo done")
        self.assertEqual(process.stdout.readline(), b"done\n")
        for number in signal.SIGINT, signal.SIGHUP:
            time.sleep(0.7)
            process.send_signal(number)
        time.sleep(0.7)
        self.assertIsNone(process.poll())
        process.send_signal(signal.SIGINT)
        begin = time.monotonic()
        _, stderr = process.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 3)
        self.assertIn(b"still making sure that your folders contain", stderr)
        self.assertIn(b"did not confirm", stderr)

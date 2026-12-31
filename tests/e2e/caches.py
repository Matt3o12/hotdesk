"""Caches that sessions share, and what is kept for them."""

import hashlib
import json
import os
import re
import shutil
import signal
import time

from harness.cases import LOGIN, CacheTest, manual
from harness.hotdesk import TIMEOUT, environment, run
from harness.places import CACHE
from harness.system import IS_MAC, has_rosetta
from harness.terminal import Terminal


class CacheContent(CacheTest):
    def test_content_survives(self):
        output = self.use("""
            stat -c "%U %F" ~/.tool ~/.tool/downloads rust/target
            touch rust/file
            findmnt -no FSTYPE rust/target
            echo one > ~/.tool/downloads/file
            echo two > rust/target/file
            echo lost > ~/.tool/file
        """)
        self.assertEqual(output, "agent directory\n" * 3 + "ext4\n")
        # In another folder of the project, and with a changed path
        self.configure("""
            [caches]
            downloads = "~/elsewhere"
            build = "rust/target"
        """)
        script = "cat ~/elsewhere/file target/file; ls -A ~/.tool || echo none"
        # hotdesk says that the project is another folder.
        result = run(
            *("shell", "-c", script), cwd=self.main / "rust", env=self.variables()
        )
        self.assertEqual(result.stdout, b"one\ntwo\nnone\n", result.stderr)

    def test_the_folder_of_the_host_is_covered(self):
        target = self.main / "rust/target"
        target.mkdir(parents=True)
        (target / "host").write_text("host\n")
        self.assertEqual(self.use("ls -A rust/target; echo vm > rust/target/vm"), "")
        self.assertEqual(self.use("ls -A rust/target"), "vm\n")
        self.assertEqual([path.name for path in target.iterdir()], ["host"])
        self.assertEqual((target / "host").read_text(), "host\n")

    def test_missing_folders_belong_to_the_user_and_others_do_not_change(self):
        (self.main / "rust").mkdir(mode=0o700)
        self.configure("""
            [caches]
            a = "rust/new/target"
            b = "~/.tool/a/b"
        """)
        output = self.use("""
            touch rust/file rust/new/file ~/.tool/a/file
            stat -c "%a" rust rust/new
            stat -c "%U %a" rust/new/target ~/.tool/a ~/.tool/a/b
        """)
        # In a shared folder, the VM shows whoever looked last as the owner.
        self.assertEqual(output, "700\n755\n" + "agent 755\n" * 3)
        # Also after root was the first to look at them
        self.use("sudo ls -laR rust > /dev/null; touch rust/new/other")
        self.assertEqual((self.main / "rust").stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.main / "rust/new").stat().st_uid, os.getuid())

    def test_worktrees_share_and_other_projects_do_not(self):
        tree = self.worktree(self.main, "tree")
        other = self.repository("other")
        self.use("echo main > rust/target/file")
        self.assertEqual(self.use("cat rust/target/file", cwd=tree), "main\n")
        self.use("echo tree > rust/target/file", cwd=tree)
        self.assertEqual(self.use("cat rust/target/file"), "tree\n")
        self.assertEqual(self.use("ls -A rust/target", cwd=other), "")

    def test_claude_learns_about_them(self):
        output = self.use("tail -n 2 /etc/claude-code/CLAUDE.md")
        paths = (
            f"  - `{self.main}/rust/target`\n",
            "  - `/home/agent/.tool/downloads`\n",
        )
        for path in paths:
            self.assertIn(path, output)
        self.configure('[caches]\na = { path = "~/a", key = ":global" }')
        output = self.use("tail -n 1 /etc/claude-code/CLAUDE.md")
        self.assertIn("`/home/agent/a`. Other projects of the user share it", output)

    def test_space_is_given_back(self):
        self.use("head -c 300M /dev/urandom > rust/target/large")
        self.assertGreater(self.space(), 300e6)
        self.use("rm rust/target/large")
        self.assertLess(self.space(), 100e6)


class CacheSaving(CacheTest):
    ADD = "echo ready; read -r _; touch rust/target/"

    def test_the_last_session_wins(self):
        self.use("touch rust/target/before")
        one, two = self.start(f"{self.ADD}one"), self.start(f"{self.ADD}two")
        self.assertEqual(self.end(two), "")
        self.assertEqual(self.end(one), "")
        self.assertEqual(self.use("ls rust/target"), "before\none\n")

    def test_a_session_without_changes_does_not_save(self):
        self.use("echo old > rust/target/file")
        # Reading and mounting are no changes.
        reading = "cat rust/target/file; ls -lAR ~/.tool rust > /dev/null"
        reader = self.start(f"echo ready; {reading}; read -r _; {reading}")
        self.use("echo new > rust/target/file")
        self.assertEqual(self.end(reader), "")
        self.assertEqual(self.use("cat rust/target/file"), "new\n")

    def test_programs_in_the_background(self):
        # One that ignores requests to end, one that is stopped, and one of the system
        self.use("""
            setsid sh -c 'trap "" TERM HUP; while :; do date >> rust/target/log; done' \\
                > /dev/null 2>&1 &
            setsid sh -c 'exec 3> rust/target/open; kill -STOP $$' > /dev/null 2>&1 &
            sudo systemd-run --quiet --working-directory="$PWD/rust/target" sleep 100
            echo done > rust/target/file
            while [ ! -s rust/target/log ] || [ ! -e rust/target/open ]; do sleep 0.1; done
        """)
        output = self.use("cat rust/target/file; ls rust/target")
        self.assertEqual(output, "done\nfile\nlog\nopen\n")

    def test_signals(self):
        for number in signal.SIGTERM, signal.SIGHUP, signal.SIGINT:
            with self.subTest(number.name):
                process = self.start(
                    f"echo {number.name} > rust/target/file; echo ready; sleep 100"
                )
                process.send_signal(number)
                _, stderr = process.communicate(timeout=TIMEOUT)
                messages = stderr.decode()
                self.assertEqual((process.returncode, messages), (-number, ""))
                self.assertEqual(self.use("cat rust/target/file"), f"{number.name}\n")

    def test_caches_are_saved_even_if_folders_are_not(self):
        script = """
            echo new > rust/target/file
            sudo tee /usr/local/bin/sync > /dev/null << 'END'
#!/bin/sh
[ "$2" != -- ] || exit 1
exec /usr/bin/sync "$@"
END
            sudo chmod +x /usr/local/bin/sync
            echo ready; read -r _
        """
        messages = self.end(self.start(script))
        self.assertIn("did not confirm", messages)
        self.assertNotIn("are not saved", messages)
        self.assertEqual(self.use("cat rust/target/file"), "new\n")

    def test_a_lost_vm_keeps_the_old_cache(self):
        self.use("echo old > rust/target/file")
        change = "echo new > rust/target/file; sync"
        result = run(
            *("shell", "-c", f"{change}; sudo poweroff -f; sleep 100"),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn(b"the caches of this session are not saved", result.stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

        process = self.start(f"{change}; echo ready; sleep 100")
        process.kill()
        # The next start stops the VM, which keeps the pipes open.
        self.assertEqual(self.use("cat rust/target/file"), "old\n")
        process.communicate(timeout=TIMEOUT)

    def test_a_failure_keeps_the_old_cache_and_the_status(self):
        self.use("echo old > rust/target/file")
        fake = "/usr/local/bin/umount"
        process = self.start(f"""
            echo new > rust/target/file
            printf '#!/bin/sh\\nexit 1\\n' | sudo tee {fake} > /dev/null
            sudo chmod +x {fake}
            echo ready; read -r _; exit 7
        """)
        stderr = self.end(process, status=7)
        self.assertIn("the caches of this session are not saved", stderr)
        self.assertIn("still uses them", stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")

    def test_a_disk_that_claims_another_format_is_not_kept(self):
        self.use("echo old > rust/target/file")
        # The mark of Apple's sparse images, which macOS would not show to the next VM as they are
        process = self.start("""
            echo new > rust/target/file
            disk=$(findmnt -nvo SOURCE rust/target)
            printf shdw | sudo dd of="$disk" conv=notrunc,fsync status=none
            echo ready; read -r _
        """)
        stderr = self.end(process)
        self.assertIn("the caches of this session are not saved", stderr)
        self.assertIn("in a bad state", stderr)
        self.assertEqual(self.use("cat rust/target/file"), "old\n")


class CacheLimits(CacheTest):
    def refuse(self, message, cwd=None):
        self.assert_refused(message, cwd=cwd or self.main, env=self.variables())

    def test_errors_in_the_file(self):
        for text, message in (
            ("[caches", "TOML parse error"),
            ('memori = "4G"', "unknown field `memori`"),
            ('[caches]\na = { path = "a", type = "pool" }', "unknown variant `pool`"),
            ('[caches]\na = { path = "a", size = 1 }', "unknown field `size`"),
            ("[caches]\na = { }", "missing field `path`"),
            ('[caches]\na = { path = "a", key = ":all" }', "Possible are ':repo'"),
            ('[caches]\n"a/b" = "a"', "cannot be the name of a cache"),
            ('[caches]\na = "../a"', "must not contain '..'"),
            ('[caches]\na = "/var/a"', "neither in the project nor in the home folder"),
            ('[caches]\na = "~"', "would cover all of"),
            ('[caches]\na = "."', "would cover all of"),
            ('[caches]\na = ".git/a"', "Git keeps its data there"),
            ('[caches]\na = "a"\nb = "a/b"', "cannot contain each other"),
        ):
            with self.subTest(text):
                self.configure(text)
                self.refuse(message)

    def test_the_state_of_claude_cannot_be_covered(self):
        # Only Claude gets it, not a shell. Claude itself never starts here.
        home = self.folder("home")
        (home / ".claude").mkdir()
        (home / ".claude/.credentials.json").write_text(json.dumps(LOGIN))
        for path in "~/.claude", "~/.claude/a":
            with self.subTest(path):
                self.configure(f'[caches]\na = "{path}"')
                result = run(
                    "claude", "--version", cwd=self.main, env=self.variables(HOME=home)
                )
                self.assertEqual((result.returncode, result.stdout), (1, b""))
                self.assertIn(b"the cache 'a'", result.stderr)
                self.assertIn(b"/home/agent/.claude", result.stderr)

    def test_the_global_file_has_to_be_out_of_reach(self):
        """Nobody is asked about a change of it."""
        tree = self.worktree(self.main, "tree")

        def refuse(message, file, cwd=self.main):
            env = environment(HOTDESK_CONFIG=file)
            self.assert_refused(message, cwd=cwd, env=env)

        for folder in self.main, self.main / ".git", tree:
            file = folder / "config.toml"
            file.write_text(self.TWO)
            for cwd in self.main, tree:
                with self.subTest(folder=folder.name, cwd=cwd.name):
                    refuse("an agent could change it", file, cwd)
        link = self.root / "config.toml"
        refuse("which does not exist", link)
        link.symlink_to(tree / "config.toml")
        refuse("an agent could change it", link)

    def test_links_and_files_are_refused(self):
        (self.main / "rust").symlink_to(self.root)
        self.refuse("is a link")
        (self.main / "rust").unlink()
        (self.main / "rust").mkdir()
        (self.main / "rust/target").write_text("")
        self.refuse("is not a folder")
        self.assertEqual((self.main / "rust/target").read_text(), "")
        (self.main / "rust/target").unlink()

        # An agent can change the disk itself.
        disk = "/run/hotdesk/caches/0"
        for command in "ln -s /etc", "touch":
            with self.subTest(command):
                self.use(f"""
                    sudo umount rust/target
                    sudo rm -r {disk}/build
                    sudo {command} {disk}/build
                """)
                self.refuse("is not a folder any more")
                self.storage("delete")
                self.assertEqual(self.use("ls -A rust/target"), "")

    def test_what_agents_leave_behind_misleads_nobody(self):
        """Calls the functions of the setup with what the host would refuse before, or what is hard to bring about."""
        output = self.use(
            """
            sudo sed -n '/^keep_only() {/,/^open_caches [0-9]/p' /run/hotdesk/setup | sed '$d' > /tmp/functions
            sudo sh -eu <<'END' 2>&1
                . /tmp/functions
                try() { ("$@") || echo "status $?"; }

                echo "# places"
                mkdir -p /tmp/places/real /tmp/outside
                cd /tmp/places
                touch file ../outside/file
                ln -s real link; ln -s ../outside out; ln -s gone broken
                for place in real real/a/b new "it's new/a" link link/a out out/a/b broken file; do
                    try check_place name "$PWD/$place"
                done

                echo "# disks"
                damaged() { mount() { false; }; open_caches 0 "$1"; }
                for key in :repo :worktree :global work; do try damaged "$key"; done
                service() { mount() { false; }; open_service_data 0 data "$1"; }
                for name in docker nix; do try service "$name"; done
                try open_caches 77 work

                echo "# folders"
                number=x remedy=this
                mkdir -p "$caches/x"
                ln -s gone "$caches/x/broken"
                nothing() { mount() { :; }; show_cache "$1" /tmp/places/real agent; }
                try nothing broken
                try nothing new
                stat -c "%U %F" "$caches/x/new"

                echo "# services"
                for original in "ln -s /tmp/outside" touch; do
                    $original "$caches/x/data"
                    show_service_data /tmp/service one two file
                    stat -c %F "$caches/x/data"
                    umount /tmp/service
                    rm -r "$caches/x/data"
                done
                mkdir -p "$caches/x/data"
                cd "$caches/x/data"
                mkdir one 'two b' 'one two' three three/one .hidden ..x
                touch one/a 'two b/a' 'one two/a' three/one/a .hidden/a ..x/a file
                ln -s /tmp/outside two
                # Also if there is nothing to do
                for _ in 1 2; do
                    show_service_data /tmp/service one two file
                    ls -A /tmp/service /tmp/service/one
                    umount /tmp/service
                done
                ls /tmp/outside
            END
        """.replace("            END", "END")
        )
        place = "the cache 'name' cannot be at /tmp/places"
        link = "because this leads through a link to /tmp"
        damaged = "are damaged. 'hotdesk storage delete"
        left = "/tmp/service:\none\n\n/tmp/service/one:\na"
        expected = f"""# places
{place}/link, {link}/places/real
status 1
{place}/link/a, {link}/places/real/a
status 1
{place}/out, {link}/outside
status 1
{place}/out/a/b, {link}/outside/a/b
status 1
{place}/broken, {link}/places/gone
status 1
{place}/file, because this is not a folder
status 1
# disks
the caches with the key ':repo' {damaged} --only caches' deletes them
status 1
the caches with the key ':worktree' {damaged} --only caches' deletes them
status 1
the caches with the key ':global' {damaged} --key :global' deletes them
status 1
the caches with the key 'work' {damaged} --key work' deletes them
status 1
data {damaged} --only docker' deletes them
status 1
data {damaged} --only nix-builds' deletes them
status 1
the disk with the caches with the key 'work' is missing
status 1
# folders
the cache 'broken' is not a folder any more. this deletes it
status 1
the cache 'new' cannot be at /tmp/places/real, because something else has changed this folder
status 1
agent directory
# services
directory
directory
{left}
{left}
file
"""
        self.assertEqual(output, expected)

    def test_without_caches_there_is_no_disk(self):
        for text in "", "[caches]":
            self.configure(text)
            output = self.use("(cat /sys/block/*/serial; ls /run/hotdesk) 2>&1 || true")
            self.assertNotIn("cache", output)
        self.assertNotIn(str(self.main), self.storage()[0])

    def test_the_number_of_keys_is_limited(self):
        def configure(count, more=""):
            lines = (
                f'c{n} = {{ path = "~/c/{n}", key = "limit-{n}" }}'
                for n in range(count)
            )
            self.configure("\n".join(["[caches]", *lines, more]))

        # The project and what Nix has built are the only folders of the host. Claude has a disk too.
        configure(19)
        output = self.use("for n in ~/c/*; do echo $n > $n/file; done; ls ~/c | wc -l")
        self.assertEqual(output.strip(), "19")
        output = self.use("cat ~/c/*/file | sort -u | wc -l")
        self.assertEqual(output.strip(), "19")
        if IS_MAC and has_rosetta():
            # This is one more device, besides the most disks and besides the most folders.
            for count, more in (19, 0), (0, 19):
                configure(count)
                folders = [self.folder(f"more/{number}") for number in range(more)]
                options = [text for folder in folders for text in ("--add-dir", folder)]
                script = ("shell", "-c", "ls -d /run/rosetta")
                env = self.variables()
                result = run("--rosetta", *options, *script, cwd=self.main, env=env)
                self.assertEqual(result.stdout, b"/run/rosetta\n", result.stderr)
        # The images of Docker need a disk too.
        for count, more in (20, ""), (19, "[docker]\nenable = true"):
            configure(count, more)
            self.refuse("this one needs 2 and 21")
            result = run("doctor", cwd=self.main, env=self.variables())
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"this one needs 2 and 21", result.stdout)
        for number in range(19):
            self.storage("delete", "--key", f"limit-{number}")


class CacheKeys(CacheTest):
    """Every test has keys of its own, because all of them share the folder with the caches."""

    def setUp(self):
        super().setUp()
        self.key = f"key-{self.root.stat().st_ino}"
        self.configure(f"""
            [caches]
            repo = "repo"
            tree = {{ path = "tree", key = ":worktree" }}
            all = {{ path = "~/all", key = ":global" }}
            own = {{ path = "~/own", key = "{self.key}" }}
        """)
        # Another test could have left something there.
        run("storage", "delete", "--key", ":global", env=environment())

    PATHS = "repo tree ~/all ~/own"

    def fill(self, word, cwd=None):
        self.use(f"for path in {self.PATHS}; do echo {word} > $path/file; done", cwd)

    def content(self, cwd=None):
        """The words in the caches of the repository, the worktree, all projects, and with an own key."""
        script = (
            f"for path in {self.PATHS}; do cat $path/file 2> /dev/null || echo -; done"
        )
        return self.use(script, cwd).split()

    def test_who_shares_a_cache(self):
        tree = self.worktree(self.main, "linked")
        other = self.repository("other")
        self.fill("main")
        # Nothing was saved for this one.
        self.assertEqual(self.content(tree), ["main", "-", "main", "main"])
        self.fill("linked", tree)
        self.assertEqual(self.content(), ["linked", "main", "linked", "linked"])
        self.assertEqual(self.content(other), ["-", "-", "linked", "linked"])

        # Another project can have them at other paths, but needs the same names.
        self.configure(f"""
            [caches]
            all = {{ path = "elsewhere", key = ":global" }}
            own = {{ path = "~/deep/own", key = "{self.key}" }}
            another = {{ path = "~/another", key = "{self.key}" }}
        """)
        script = "cat elsewhere/file ~/deep/own/file; ls -A ~/another; "
        output = self.use(f"{script}touch ~/another/new", other)
        self.assertEqual(output, "linked\nlinked\n")

    def test_a_profile_has_its_own(self):
        """Another profile does not get it, also if one inherits from the other. Neither does a shell without one."""
        names = [f"{name}-{self.root.stat().st_ino}" for name in ("one", "two")]
        config = self.root / "global.toml"
        config.write_text(f"""
            [caches]
            shared = {{ path = "~/shared", key = ":profile" }}
            [profiles.{names[0]}]
            inherits = "claude"
            state = "state"
            [profiles.{names[1]}]
            inherits = "{names[0]}"
        """)
        (self.root / "state").mkdir()
        other = self.repository("other")

        def use(name, script, cwd):
            options = ("--profile", name) if name else ()
            result = run(
                *(*options, "shell", "-ec", script),
                env=environment(HOTDESK_CONFIG=config),
                cwd=cwd,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            return result.stdout.decode()

        run("storage", "delete", "--profile", "shell", env=environment())
        for name in *names, None:
            self.assertEqual(use(name, "ls ~/shared", self.main), "")
            use(name, f"echo {name} > ~/shared/file", self.main)
        for name in *names, None:
            self.assertEqual(use(name, "cat ~/shared/file", other), f"{name}\n")

        self.storage("delete", "--profile", names[0])
        listed = self.storage()[0]
        self.assertNotIn(names[0], listed)
        self.assertIn(f"  profile {names[1]}\n", listed)
        self.assertIn("  profile shell  (shells without a profile)\n", listed)
        self.assertEqual(use(names[0], "ls ~/shared", other), "")
        _, error = self.storage("delete", "--profile", "missing", status=1)
        self.assertIn("nothing stored for profile missing", error)

    def test_a_project_without_git(self):
        folder = self.folder("plain")
        self.fill("plain", folder)
        self.assertEqual(self.content(folder), ["plain"] * 4)
        script = 'test "$(stat -c %d repo)" = "$(stat -c %d tree)" && echo same'
        self.assertEqual(self.use(script, folder), "same\n")
        lines = [line for line in self.storage()[0].splitlines() if str(folder) in line]
        self.assertEqual(len(lines), 1)
        self.assertTrue(lines[0].endswith(f"  {folder}"), lines)

    def test_two_sessions_at_the_same_time(self):
        tree = self.worktree(self.main, "linked")
        self.fill("before")
        script = f"""
            echo ready; read -r _
            for path in {self.PATHS}; do echo NAME > $path/file; echo > $path/NAME; done
        """
        first = self.start(script.replace("NAME", "first"))
        second = self.start(script.replace("NAME", "second"), tree)
        self.assertEqual(self.end(second), "")
        self.assertEqual(self.end(first), "")
        # The last one replaces everything that both share, and nothing else.
        self.assertEqual(self.content(), ["first"] * 4)
        self.assertEqual(self.content(tree), ["first", "second", "first", "first"])
        output = self.use("ls repo tree ~/all ~/own", tree)
        self.assertEqual(output.count("second"), 1, output)

    def test_only_what_has_changed_is_saved(self):
        self.fill("old")
        reader = self.start("echo ready; read -r _; echo new > ~/own/file")
        self.fill("other")
        self.assertEqual(self.end(reader), "")
        self.assertEqual(self.content(), ["other", "other", "other", "new"])

    def test_one_that_cannot_be_saved_does_not_stop_the_others(self):
        self.fill("old")
        fake = "/usr/local/bin/umount"
        process = self.start(f"""
            for path in {self.PATHS}; do echo new > $path/file; done
            disk=$(findmnt -no SOURCE ~/all | sed 's/\\[.*//')
            printf '#!/bin/sh\ncase "$*" in *%s) exit 1;; esac; exec /usr/bin/umount "$@"\n' \\
                "$disk" | sudo tee {fake} > /dev/null
            sudo chmod +x {fake}
            echo ready; read -r _; exit 7
        """)
        stderr = self.end(process, status=7)
        self.assertIn("with the key ':global' are not saved", stderr)
        self.assertIn("still uses them", stderr)
        self.assertEqual(stderr.count("not saved"), 1, stderr)
        self.assertEqual(self.content(), ["new", "new", "old", "new"])

    def test_a_damaged_one_can_be_deleted(self):
        self.fill("old")
        self.use("""
            sudo umount ~/own
            sudo sh -ec 'own=$(echo /run/hotdesk/caches/*/own); rm -r "$own"; touch "$own"'
        """)
        command = f"hotdesk storage delete --key {self.key}"
        result = run("shell", "-c", "true", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 1)
        self.assertIn(command, result.stderr.decode())
        self.storage("delete", "--key", self.key)
        self.assertEqual(self.content()[3], "-")

    def test_the_format_of_a_repository_stays_the_same(self):
        """Another version with the same number in the name finds exactly these files."""
        self.fill("old")
        name = "v1-" + hashlib.sha3_256(os.fsencode(self.main)).hexdigest()
        folder = CACHE / "caches" / name
        files = sorted(path.name for path in folder.iterdir())
        self.assertEqual(files, ["copy.img", "generation", "project", "used"])
        self.assertEqual((folder / "project").read_bytes(), os.fsencode(self.main))


class CacheWorktrees(CacheTest):
    """Caches of worktrees, and what happens to them when the worktree is gone."""

    def setUp(self):
        super().setUp()
        self.configure("""
            [caches]
            build = { path = "build", key = ":worktree" }
            other = "other"
        """)

    def stale(self):
        """What a cleanup would delete of this test, without the space and in a fixed order."""
        output = self.storage("cleanup", "--dry-run")[0]
        lines = [line for line in output.splitlines() if str(self.root) in line]
        lines = [re.sub(" {2,}", "  ", line.strip()) for line in lines]
        return sorted(line.split("  ", 1)[1] for line in lines)

    def fill(self, folder):
        self.use(f"echo {folder.name} | tee build/file other/file", folder)

    def test_the_main_one_and_a_new_one(self):
        """The main one is a worktree too, and a new one starts empty."""
        tree, new = [self.worktree(self.main, name) for name in ("a", "b")]
        self.fill(tree)
        self.fill(self.main)
        self.assertEqual(self.use("cat other/file; ls -A build", new), "main\n")
        self.assertEqual(self.use("cat build/file"), "main\n")
        self.assertEqual(self.use("cat build/file", tree), "a\n")
        self.assertEqual(
            self.stored(),
            [[self.main], [self.main, tree], [self.main, self.main]],
        )

    def test_a_removed_one_is_forgotten_at_the_end(self):
        removed, moved, kept = [
            self.worktree(self.main, name) for name in ("removed", "moved", "kept")
        ]
        elsewhere = self.repository("elsewhere")
        elsewhere_tree = self.worktree(elsewhere, "elsewhere-tree")
        for folder in removed, moved, kept, elsewhere_tree:
            self.fill(folder)
        self.git("worktree", "remove", "--force", removed, cwd=self.main)
        self.git("worktree", "remove", "--force", elsewhere_tree, cwd=elsewhere)
        # As if it was on a disk that is not connected
        moved.rename(self.root / "hidden")

        gone = "no longer exists"
        expected = [
            f"{elsewhere}  caches  the worktree {elsewhere_tree} {gone}",
            f"{self.main}  caches  the worktree {moved} {gone}, but Git still knows it",
            f"{self.main}  caches  the worktree {removed} {gone}",
        ]
        self.assertEqual(self.stale(), expected)

        session = self.start("echo ready; read -r _")
        # Not at the start
        self.assertEqual(self.stale(), expected)
        self.assertEqual(self.end(session), "")
        self.assertEqual(self.stale(), expected[:2])
        self.assertIn([self.main, kept], self.stored())
        # It comes back with its caches.
        (self.root / "hidden").rename(moved)
        self.assertEqual(self.use("cat build/file", moved), "moved\n")

    def test_an_agent_can_only_affect_its_own_repository(self):
        own, other = self.worktree(self.main, "own"), self.repository("another")
        foreign = self.worktree(other, "foreign")
        for folder in own, foreign:
            self.fill(folder)
        foreign.rename(self.root / "hidden")
        script = "rm -rf .git/worktrees; ln -s ../../another/.git/worktrees .git"
        self.use(f"{script}/worktrees")
        self.assertIn([self.main, own], self.stored())
        self.assertEqual(len(self.stale()), 1)

    def test_the_two_ways_to_write_an_accent(self):
        """Git can write a path in another way than the disk. Both are the same folder on a Mac."""
        tree = self.worktree(self.main, "disk-a\u0308/tree")
        self.fill(tree)
        entry = self.main / ".git/worktrees/tree/gitdir"
        entry.write_text(f"{self.root}/disk-\u00e4/tree/.git\n")
        tree.parent.rename(self.root / "hidden")
        self.use("true")
        (line,) = self.stale()
        self.assertIn("but Git still knows it", line)

    def test_a_long_list_does_not_hold_up_the_end(self):
        self.end_with_a_list((5000, None), (5, "/a"))

    @manual("a change of how hotdesk finds out which worktrees are gone")
    def test_a_list_with_long_paths_does_not_hold_up_the_end(self):
        self.end_with_a_list(
            (1500, "/a" * 32000),
            (900, "/a" * 32000),
            (900, "/a" * 2000),
            (900, "/a" * 500),
            (5000, None),
            (5, "/a"),
        )

    def end_with_a_list(self, *lists):
        """Each has this number of entries with this path."""
        entries = self.main / ".git/worktrees"
        for count, path in lists:
            with self.subTest(count=count, length=path and len(path)):
                tree = self.worktree(self.main, f"tree-{count}-{len(path or '')}")
                self.fill(tree)
                shutil.rmtree(tree)
                # Git does not know the worktree any more, but something else.
                shutil.rmtree(entries)
                for number in range(count):
                    entry = entries / str(number)
                    entry.mkdir(parents=True)
                    if path:
                        (entry / "gitdir").write_text(f"{path}/.git\n")
                process = self.start("echo ready; read -r _; exit 5")
                begin = time.monotonic()
                stderr = self.end(process, status=5)
                self.assertLess(time.monotonic() - begin, 5)
                begin = time.monotonic()
                lines = [line for line in self.stale() if str(tree) in line]
                self.assertLess(time.monotonic() - begin, 5)
                if count == 5:
                    self.assertEqual((stderr, lines), ("", []))
                elif "cannot delete the caches" in stderr:
                    self.assertIn("but Git may still know it", lines[0])
                else:
                    # This computer was fast enough to read everything.
                    self.assertEqual((count, lines), (900, []))
                shutil.rmtree(entries)

    def test_a_failure_is_only_mentioned(self):
        tree = self.worktree(self.main, "tree")
        self.fill(tree)
        shutil.rmtree(tree)
        entry = self.main / ".git/worktrees/tree/gitdir"
        entry.write_text("a" * 100_000)
        result = run("shell", "-c", "exit 5", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 5)
        self.assertIn(b"cannot delete the caches of worktrees", result.stderr)
        remark = "no longer exists, but Git may still know it"
        expected = [f"{self.main}  caches  the worktree {tree} {remark}"]
        self.assertEqual(self.stale(), expected)


class Cargo(CacheTest):
    """The extension [cargo]. Nothing is compiled, because only the folders matter."""

    FOLDERS = "~/.cargo/registry ~/.cargo/git target"

    def test_its_folders_are_kept(self):
        self.configure("[cargo]\nenable = true")
        # Whatever else Cargo writes into its folder is lost.
        output = self.use(f"""
            stat -c %U ~/.cargo {self.FOLDERS}
            for folder in {self.FOLDERS}; do echo main > $folder/file; done
            echo secret > ~/.cargo/credentials.toml
        """)
        self.assertEqual(output, "agent\n" * 4)
        script = f"for folder in {self.FOLDERS}; do cat $folder/file; done; "
        self.assertEqual(
            self.use(f"{script}ls -A ~/.cargo"), "main\n" * 3 + "git\nregistry\n"
        )

        # Another worktree shares the downloads, and has a build output of its own.
        tree = self.worktree(self.main, "tree")
        output = self.use("cat ~/.cargo/*/file; ls -A target", cwd=tree)
        self.assertEqual(output, "main\n" * 2)
        self.use(
            f"for folder in {self.FOLDERS}; do echo tree > $folder/file; done", tree
        )
        self.assertEqual(self.use(script), "tree\ntree\nmain\n")

    def test_a_new_worktree_can_start_with_a_copy(self):
        self.configure("""
            [cargo]
            enable = true
            target = "backend/target"
            copy-target = true
            [caches]
            other = { path = "other", key = ":worktree" }
        """)
        self.use("echo main | tee backend/target/file other/file")
        tree = self.worktree(self.main, "tree")
        # Nothing else of the first worktree comes with it.
        script = "cat backend/target/file; ls -A other"
        self.assertEqual(self.use(script, tree), "main\n")
        self.assertEqual(
            self.use("sudo ls /run/hotdesk/caches/*/ | grep -c other", tree), "1\n"
        )
        self.use("echo tree > backend/target/file", tree)
        self.assertEqual(self.use(script), "main\nfile\n")


class CacheCommand(CacheTest):
    def test_delete_belongs_to_a_project_or_a_key(self):
        key = f"key-{self.root.stat().st_ino}"
        self.configure(f"""
            [caches]
            repo = "repo"
            tree = {{ path = "tree", key = ":worktree" }}
            own = {{ path = "~/own", key = "{key}" }}
        """)
        trees = [self.worktree(self.main, name) for name in ("a", "b")]
        for folder in self.main, *trees:
            self.use("date | tee repo/file tree/file ~/own/file", folder)
        # A single worktree that is gone, as the list shows it
        shutil.rmtree(trees[1])
        before = len(self.stored())
        _, stderr = self.storage("delete", "--project", trees[1])
        self.assertIn(f"deleted for the worktree {trees[1]}: caches (", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        # What is left of a worktree is inside of the project, but is no part of it.
        inside = self.worktree(self.main, "main/inside")
        self.use("date > tree/file", inside)
        self.git("worktree", "remove", "--force", inside, cwd=self.main)
        inside.mkdir()
        _, stderr = self.storage("delete", "--project", inside)
        self.assertIn(f"deleted for the worktree {inside}: caches (", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        output, stderr = self.storage("delete", "--dry-run", cwd=trees[0])
        self.assertRegex(
            output, rf"^[0-9.]+[kMG]?B  {re.escape(str(self.main))}  caches$"
        )
        self.assertIn("nothing was deleted", stderr)
        _, stderr = self.storage("delete", "--only", "docker", cwd=trees[0], status=1)
        self.assertIn("nothing of this kind stored", stderr)
        self.assertEqual(len(self.stored()), before - 1)
        _, stderr = self.storage("delete", "--only", "caches", cwd=trees[0])
        self.assertIn(f"deleted for {self.main}: caches (", stderr)
        self.assertEqual(self.stored(), [])
        output, _ = self.storage()
        self.assertNotIn(str(self.main), output)
        self.assertEqual(self.row(f"key {key}")["LAST USED"], "today")

        _, stderr = self.storage("delete", "--key", key)
        self.assertIn(f"deleted for key {key}: caches (", stderr)
        _, stderr = self.storage("delete", "--key", key, status=1)
        self.assertIn(f"there is nothing stored for key {key}", stderr)
        for arguments, message in (
            (["--key", ":repo"], "'hotdesk storage delete' in the project"),
            (["--key", ":worktree"], "'hotdesk storage delete' in the project"),
            (["--key", ":other"], "Possible are"),
            (["--key", key, "--project", self.main], "cannot be used with"),
        ):
            _, stderr = self.storage("delete", *arguments, status=2)
            self.assertIn(message, stderr)

    def test_cleanup(self):
        self.configure("""
            [caches]
            repo = "repo"
            tree = { path = "tree", key = ":worktree" }
        """)
        tree = self.worktree(self.main, "linked")
        self.use("date | tee repo/file tree/file", tree)
        other = self.repository("other\x1b[2J")
        self.use("date > repo/file", other)
        # What other tests have left behind
        self.storage("cleanup", "--force")
        self.storage("cleanup", "--dry-run", "--force", status=2)
        _, stderr = self.storage("cleanup")
        self.assertIn("there is nothing to clean up", stderr)

        self.assertEqual(self.doctor(), (0, []))
        shutil.rmtree(tree)
        shutil.rmtree(other)
        before = self.storage()[0]
        output, stderr = self.storage("cleanup", "--dry-run")
        self.assertIn("nothing was deleted", stderr)
        self.assertNotIn("\x1b", output + before)
        gone = "\n".join(sorted(output.splitlines()))
        self.assertIn(f"the worktree {tree} no longer exists, but Git still", gone)
        self.assertRegex(gone, r"\[2J +caches +the folder no longer exists")
        status, lines = self.doctor()
        self.assertEqual((status, len(lines)), (0, 1), lines)
        self.assertRegex(lines[0], "^info +storage +up to [0-9.]+[kMG]?B of folders")
        # Nobody can answer the question.
        same, stderr = self.storage("cleanup", status=1)
        self.assertEqual(same, output)
        self.assertIn("nothing was deleted, because hotdesk asks before", stderr)
        self.assertEqual(self.storage("list")[0], before)
        # Only one project
        same, _ = self.storage("cleanup", "--project", self.main, "--dry-run")
        self.assertEqual(len(same.splitlines()), 1, same)
        same, _ = self.storage("cleanup", "--only", "dev-shells", "--dry-run")
        self.assertEqual(same, "")

        with Terminal(
            *("storage", "cleanup"),
            columns=250,
            cwd=self.main,
            **environment(),
        ) as terminal:
            terminal.expect("[y/N]")
            terminal.send("\r")
            terminal.expect_end(0)
        self.assertEqual(self.storage("list")[0], before)

        same, stderr = self.storage("cleanup", "--force")
        self.assertEqual(same, output)
        self.assertIn("deleted (up to", stderr)
        self.assertEqual(self.doctor(), (0, []))
        # What still exists stays.
        self.assertEqual(self.stored(), [[self.main]])

    def test_cleanup_of_unused_data(self):
        self.configure("""
            [caches]
            repo = "repo"
            tree = { path = "tree", key = ":worktree" }
        """)
        self.use("date | tee repo/file tree/file")

        def age(days):
            """As if nobody had used the cache of the repository for this long."""
            name = "v1-" + hashlib.sha3_256(os.fsencode(self.main)).hexdigest()
            for file in "used", "copy.img":
                time_ = time.time() - days * 24 * 60 * 60 - 60
                os.utime(CACHE / "caches" / name / file, (time_, time_))

        project = ("cleanup", "--project", self.main)
        age(89)
        self.assertEqual(self.storage(*project, "--force")[0], "")
        output, _ = self.storage(*project, "--unused-for", "7d", "--dry-run")
        self.assertRegex(output, r"  caches  unused for 89 days\n$")
        age(90)
        # A session that changes nothing uses it as well, and as long as it runs.
        session = self.start("echo ready; read -r _")
        age(90)
        self.assertEqual(self.row()["LAST USED"], "in use")
        self.assertEqual(self.storage(*project, "--force")[0], "")
        self.end(session)
        self.assertRegex(self.storage(*project, "--dry-run")[0], "unused for 90 days")
        self.use("cat repo/file")
        self.assertEqual(self.storage(*project, "--force")[0], "")
        age(90)
        self.storage(*project, "--force")
        self.assertEqual(self.stored(), [[self.main, self.main]])

    def test_show_and_delete(self):
        self.assertNotIn(str(self.main), self.storage()[0])
        _, stderr = self.storage("delete", status=1)
        self.assertIn("there is nothing stored for", stderr)

        self.use("echo a > rust/target/file")
        self.assertGreater(self.space(), 0)
        # Any folder in any worktree
        tree = self.worktree(self.main, "tree")
        (tree / "sub").mkdir()
        _, stderr = self.storage("delete", "--project", tree / "sub")
        self.assertIn(f"deleted for {self.main}: caches (", stderr)
        self.assertNotIn(str(self.main), self.storage()[0])
        self.assertEqual(self.use("ls -A rust/target; touch rust/target/b"), "")

        # The project does not have to exist any more.
        self.main.rename(self.root / "moved")
        self.storage("delete", "--project", self.main, cwd=self.root)
        self.assertNotIn(str(self.main), self.storage(cwd=self.root)[0])

    def test_deleted_caches_do_not_come_back(self):
        self.use("echo old > rust/target/file")
        # It keeps its copy.
        script = "echo ready; read -r _; cat rust/target/file; touch rust/target/new"
        sessions = [self.start(script) for _ in range(2)]
        self.storage("delete")
        self.assertIn("were deleted during this session", self.end(sessions[0]))
        self.assertNotIn(str(self.main), self.storage()[0])
        # Also not if there is a new one by now
        self.assertEqual(self.use("ls rust/target; touch rust/target/other"), "")
        self.assertIn("were deleted during this session", self.end(sessions[1]))
        self.assertEqual(self.use("ls rust/target"), "other\n")

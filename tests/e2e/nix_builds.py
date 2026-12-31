"""Results of Nix that sessions share."""

import os
import re
import shlex
import shutil
import stat
from pathlib import Path

from harness.cases import CacheTest, manual
from harness.hotdesk import TIMEOUT, run, start, wait_until
from harness.places import CACHE
from harness.vendors import FileServer

from e2e.network import Network


class NixBuilds(CacheTest):
    """What Nix builds is kept in a folder that all sessions of a repository share."""

    # A result that differs each time, and another one that refers to it
    FILE = """
        let
          build = name: script: derivation {
            inherit name;
            system = builtins.currentSystem;
            builder = "/bin/sh";
            args = [ "-c" "read -r id < /proc/sys/kernel/random/uuid; ${script}" ];
          };
        in rec {
          part = build "part" "echo $id > $out";
          whole = build "whole" "read -r part < ${part}; echo $id $part ${part} > $out";
          other = build "other" "echo $id > $out";
        }
    """
    # Prints whether Nix has built something, and the result.
    BUILD = """
        build() {
            path=$(nix-build --no-out-link default.nix -A "$1" 2> /tmp/log) ||
                { cat /tmp/log >&2; exit 1; }
            grep -q "^building" /tmp/log && echo built || echo found
            cat "$path"
        }
    """
    FOLDER = "/run/hotdesk/nix-builds"

    def setUp(self):
        super().setUp()
        self.configure("")
        (self.main / "default.nix").write_text(self.FILE)
        self.git("add", ".", cwd=self.main)
        self.git("commit", "-qm", "x", cwd=self.main)

    def build(self, name="whole", before="", **options):
        """Returns whether it was built, and the result."""
        output = self.use(f"{self.BUILD}\n{before}\nbuild {name}", **options)
        how, result = output.split("\n", 1)
        return how == "built", result

    def folder_on_host(self, project=None):
        (folder,) = [
            file.parent / "builds"
            for file in (CACHE / "caches").glob("*/project")
            if file.read_text() == str(project or self.main)
            and (file.parent / "builds").exists()
        ]
        return folder

    def entry(self, result):
        """The description of a result on the host. The text is that of `whole`, which names its part."""
        name = Path(result.split()[-1]).name.split("-")[0]
        return self.folder_on_host() / f"{name}.narinfo"

    def test_later_and_other_sessions_use_a_result(self):
        other = self.worktree(self.main, "other")
        script = f"{self.BUILD}\necho ready; read -r _; build whole; build other"
        running = self.start(script, cwd=other)
        is_new, result = self.build()
        self.assertTrue(is_new)
        self.assertEqual(self.build(), (False, result))
        stdout, stderr = running.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((running.returncode, stderr.decode()), (0, ""))
        lines = stdout.decode().splitlines()
        self.assertEqual(
            (lines[0], lines[1] + "\n", lines[2]), ("found", result, "built")
        )
        self.assertEqual(self.build("other"), (False, f"{lines[3]}\n"))

        # Another project with the same derivation
        foreign = self.repository("foreign")
        (foreign / "default.nix").write_text(self.FILE)
        self.assertTrue(self.build(cwd=foreign)[0])
        self.assertNotEqual(self.build(cwd=foreign)[1], result)

    def test_commands_for_caches(self):
        project = self.repository("elsewhere")
        (project / "default.nix").write_text(self.FILE)

        def listed():
            row = self.row(project) or self.row(f"{project}  (no longer exists)")
            return row and row["NIX BUILDS"] != "-"

        self.use("true", cwd=project)
        self.assertFalse(listed())
        _, stderr = self.storage("delete", status=1, cwd=project)
        self.assertIn("there is nothing stored", stderr)

        script = f"{self.BUILD}\nbuild whole; echo ready; read -r _; build other"
        running = start("shell", "-ec", script, cwd=project, env=self.variables())
        running.expect("built")
        result = running.stdout.readline().decode()
        running.expect("ready")
        wait_until(
            lambda: len([*self.folder_on_host(project).glob("*.narinfo")]) == 2,
            "not everything was saved",
        )
        self.assertTrue(listed())
        # Only when somebody asks for it
        self.assertNotIn(
            str(project), self.storage("cleanup", "--unused-for", "1d", "--dry-run")[0]
        )
        self.assertIn(
            f"deleted for {project}: Nix builds (",
            self.storage("delete", cwd=project)[1],
        )
        self.assertFalse(listed())
        # It can add to them again.
        self.assertEqual(self.end(running), "")
        self.assertTrue(listed())
        self.assertFalse(self.build("other", cwd=project)[0])
        is_new, again = self.build(cwd=project)
        self.assertTrue(is_new)
        self.assertNotEqual(again, result)

        shutil.rmtree(project)
        self.assertTrue(self.doctor()[1])
        self.assertIn(str(project), self.storage("cleanup", "--dry-run")[0])
        self.assertTrue(listed())
        self.storage("cleanup", "--force")
        self.assertFalse(listed())

    def test_damage_only_costs_time(self):
        self.damage("no content", "other content", "settings that never end")

    @manual(
        "a change of how builds are saved and found, or a new version of Nix in the image"
    )
    def test_all_kinds_of_damage_only_cost_time(self):
        self.damage()

    def damage(self, *names):
        """Without names, this tries everything."""

        def write(content):
            return lambda file: file.write_bytes(content)

        def content_file(file):
            (content,) = file.parent.glob(f"{file.stem}-*.nar.zst")
            return content

        def info(change):
            def change_info(file):
                info = file.with_name("nix-cache-info")
                info.unlink(missing_ok=True)
                change(info)
                file.unlink()

            return change_info

        damages = {
            "no content": lambda file: content_file(file).unlink(),
            "half of the content": lambda file: os.truncate(content_file(file), 20),
            "other content": lambda file: content_file(file).write_bytes(b"x" * 99),
            "no description": Path.unlink,
            "empty description": write(b""),
            "nonsense": write(b"\x00\xff: x\nStorePath: /etc"),
            "settings that make no sense": info(write(b"Priority: x\n")),
            "settings that never end": info(os.mkfifo),
            "other store": info(write(b"StoreDir: /x\n")),
        }
        for name in names or damages:
            # Without what is left from the case before
            is_new, result = self.build(before=f"sudo rm -f {self.FOLDER}/*")
            self.assertTrue(is_new)
            with self.subTest(name):
                self.assertTrue(self.entry(result).exists())
                damages[name](self.entry(result))
                _, after = self.build("part")
                # It is repaired.
                self.assertEqual(self.build("part"), (False, after))
                self.assertNotEqual(after, result.split()[1] + "\n")

    def test_signed_caches_come_first(self):
        served = self.main / "served"
        # The right one is only in the cache of the user, and the forged one in that of the sessions.
        output = self.use(f"""{self.BUILD}
            nix=(nix --extra-experimental-features nix-command)
            "${{nix[@]}}" key generate-secret --key-name test-1 > ~/secret
            "${{nix[@]}}" key convert-secret-to-public < ~/secret; echo
            build other
            "${{nix[@]}}" copy --to "file://$HOME/served?secret-key=$HOME/secret" "$path" 2> /dev/null
            cp -r ~/served .
        """)
        key, right = re.search(r"(test-1:\S+)\s+built\n(.*\n)", output).groups()
        shutil.rmtree(self.folder_on_host())
        # The same path with other content, which only somebody without a signature can claim.
        self.use(f"""{self.BUILD}
            build other > /dev/null
            sudo mount -o remount,rw /nix/store 2> /dev/null || true
            sudo chmod u+w "$path"; echo forged | sudo tee "$path" > /dev/null
            sudo chmod a-w "$path"
            sudo nix-store --dump "$path" | zstd -q > /tmp/nar
            until [ -e {self.FOLDER}/*.narinfo ]; do sleep 0.1; done
            info=({self.FOLDER}/*.narinfo)
            hash=$(basename "$info" .narinfo)
            sudo rm -f {self.FOLDER}/"$hash"-*
            sudo cp /tmp/nar {self.FOLDER}/"$hash"-forged.nar.zst
            nar=$(zstd -dq < /tmp/nar | sha256sum | cut -d ' ' -f 1)
            sudo sed -i "s|^URL: .*|URL: $hash-forged.nar.zst|; s|^NarHash: .*|NarHash: sha256:$nar|
                s|^NarSize: .*|NarSize: $(zstd -dq < /tmp/nar | wc -c)|" "$info"
        """)
        self.assertEqual(self.build("other"), (False, "forged\n"))

        server = FileServer(served)
        self.addCleanup(server.stop)
        # Only the host can reach the server. This gives its address in the VM a name.
        reach = f"""{Network.LOOKUP}
            echo "$(lookup 127.1) cache.test" | sudo tee -a /etc/hosts > /dev/null
        """

        def configure(key):
            self.configure(f"""
                [nix.caches.test]
                url = "http://cache.test:{server.server_port}"
                public-keys = ["{key}"]
            """)

        configure(key)
        self.assertEqual(self.build("other", before=reach), (False, right))
        # Without the right signature, it does not count.
        configure(f"test-1:{'A' * 43}=")
        self.assertNotEqual(self.build("other", before=reach)[1], right)
        # Nix goes on if there is no answer.
        configure(key)
        self.assertNotEqual(self.build("other")[1], right)

    def test_the_host_cleans_up_what_does_not_belong_there(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "file").write_text("mine")
        name = "a" * 32
        self.build()
        self.use(f"""
            cd {self.FOLDER}
            sudo ln -s {shlex.quote(str(outside))} link
            sudo ln -s {shlex.quote(str(outside / "file"))} {name}.narinfo
            sudo mkfifo pipe {"b" * 32}.narinfo
            sudo mkdir -p {"c" * 32}.narinfo/a/b closed/a
            sudo ln -s {shlex.quote(str(outside))} closed/link
            sudo touch -- -rf '*' $'\\n' closed/a/file
            sudo perl -e 'for (1..100) {{ mkdir "x" x 200; chdir "x" x 200 }}'
            sudo chmod 0 closed/a closed
        """)
        folder = self.folder_on_host()
        names = {file.name for file in folder.iterdir()} - {"nix-cache-info"}
        self.assertEqual(len(names), 4, names)
        self.assertEqual((outside / "file").read_text(), "mine")
        self.assertFalse(self.build()[0])

    def test_links_of_other_sessions_lead_nowhere(self):
        """Root in one VM must not write through links that another one puts there."""
        mine = self.main / "mine"
        (mine / "folder").mkdir(parents=True)
        file = mine / "file"
        file.write_text("mine")
        os.utime(file, (0, 0))
        self.build()
        folder = self.folder_on_host()
        names = [info.name for info in folder.glob("*.narinfo")]

        # What root writes itself: a folder in place of a result, and a file with a name that Nix uses for its own ones
        for info in folder.iterdir():
            if info.is_file():
                info.unlink()
        for name in names:
            (folder / name).symlink_to(mine / "folder")
        for process in range(1, 6000):
            (folder / f"nix-cache-info.tmp.{process}.1").symlink_to(file)
        self.assertTrue(self.build()[0])
        with self.subTest("the name of a result"):
            self.assertEqual([*(mine / "folder").iterdir()], [])
            for name in names:
                self.assertTrue(stat.S_ISREG((folder / name).lstat().st_mode), name)
        with self.subTest("a name that Nix uses"):
            self.assertEqual(file.read_text(), "mine")

        file.write_text("mine")
        os.utime(file, (0, 0))

        # At the end, root sets the date of what the session has used.
        self.use(f"""{self.BUILD}
            build other > /dev/null
            hash=$(basename "$path" | cut -d - -f 1)
            info={self.FOLDER}/$hash.narinfo
            until [ -e "$info" ]; do sleep 0.1; done
            sudo ln -sfn {shlex.quote(str(file))} "$info"
        """)
        with self.subTest("the date"):
            self.assertEqual(file.stat().st_mtime, 0)

        # As soon as an unfinished file is gone, there is a link in its place.
        output = self.use(f"""{self.BUILD}
            cd {self.FOLDER}
            sudo perl -MTime::HiRes=time -e '
                my %seen; $| = 1; print "watching\n";
                while (1) {{
                    opendir my $folder, "."; $seen{{$_}} = 1 for grep {{ /^[.][0-9a-z]{{32}}[.]/ }} readdir $folder;
                    symlink($ARGV[0], $_) && ++$count && print "planted\n" for keys %seen;
                }}
            ' {shlex.quote(str(file))} > /tmp/planted & watcher=$!
            until [ -s /tmp/planted ]; do sleep 0.1; done
            cd - > /dev/null
            for name in part whole other; do
                sudo rm -f {self.FOLDER}/*.narinfo
                nix-build --no-out-link default.nix -A $name > /dev/null 2>&1
                sleep 0.5
            done
            sudo pkill perl; wait $watcher || true
            grep -c planted /tmp/planted
        """)
        self.assertGreater(int(output), 0)
        with self.subTest("the name of an unfinished file"):
            self.assertEqual(file.read_text(), "mine")

    def test_other_sessions_cannot_prevent_a_start(self):
        self.build()
        folder = self.folder_on_host()
        # Deleting everything in there would never end.
        script = f"""
            cd {self.FOLDER}
            sudo perl -e '
                while (1) {{
                    mkdir "nix-cache-info";
                    for (1..50) {{ mkdir "nix-cache-info/" . $n++ if $n < 100000 }}
                }}
            ' &
            until [ -d nix-cache-info ]; do sleep 0.1; done
            echo ready; read -r _; sudo pkill perl
        """
        running = self.start(script)
        for _ in range(3):
            result = run(
                "shell", "-c", "echo works", cwd=self.main, env=self.variables()
            )
            self.assertEqual((result.returncode, result.stdout), (0, b"works\n"))
        self.end(running)

        # It cannot be used at all.
        shutil.rmtree(folder)
        folder.write_text("")
        result = run("shell", "-c", "echo works", cwd=self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (0, b"works\n"))
        self.assertIn(
            "this session cannot use or keep what Nix builds",
            result.stderr.decode(),
        )

    def test_a_crash_only_loses_what_is_not_saved(self):
        script = f"{self.BUILD}\nbuild whole; echo ready; read -r _"
        for how in "crash", "kill":
            with self.subTest(how):
                self.use(f"sudo rm -f {self.FOLDER}/*")
                end = "echo c | sudo tee /proc/sysrq-trigger" if how == "crash" else ""
                running = start(
                    *("shell", "-ec", f"{script}; {end}"),
                    cwd=self.main,
                    env=self.variables(),
                )
                lines = [running.stdout.readline().decode() for _ in range(3)]
                self.assertEqual((lines[0], lines[2]), ("built\n", "ready\n"))
                folder = self.folder_on_host()
                wait_until(
                    lambda folder=folder: len([*folder.glob("*.narinfo")]) == 2,
                    "it was not saved",
                )
                if how == "kill":
                    running.kill()
                running.communicate(b"\n", timeout=TIMEOUT)
                self.assertNotEqual(running.returncode, 0)
                self.assertEqual(self.build(), (False, lines[1]))

    def test_a_result_that_is_deleted_immediately(self):
        script = f"""
            {self.BUILD}
            build other > /dev/null
            nix-collect-garbage > /dev/null 2>&1
            # As if it was deleted before anybody has looked at it
            echo /nix/store/00000000000000000000000000000000-gone > /tmp/gone
            sudo mv /tmp/gone /run/hotdesk/built/gone.drv
        """
        result = run("shell", "-ec", script, cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr.decode(), "")

    def test_a_failure_is_mentioned(self):
        result = run(
            *(
                "shell",
                "-ec",
                f"{self.zstd('echo no space >&2; exit 1')}{self.BUILD}\nbuild other",
            ),
            cwd=self.main,
            env=self.variables(),
        )
        self.assertEqual(result.returncode, 0)
        self.assertEqual(
            result.stderr.decode(),
            "hotdesk: what Nix has built is not saved completely: no space. "
            "Nix has to build again what is not saved yet\n",
        )
        self.assertTrue(self.build("other")[0])

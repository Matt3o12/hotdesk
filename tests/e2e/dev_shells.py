"""Sessions in a dev shell. dev_shell_cache.py is about keeping them."""

import hashlib
import json
import os
import socket
import subprocess
import textwrap
import threading
import time
from contextlib import suppress
from pathlib import Path

from harness.cases import ClaudeTest, DevShellTest, manual
from harness.hotdesk import (
    TIMEOUT,
    environment,
    processes,
    quoted,
    run,
    runs,
    start,
    wait_until,
)
from harness.system import has_rosetta, supports_nesting
from harness.terminal import Terminal


class DevShells(DevShellTest):
    def build_waits_for(self, server):
        """The build goes on when this server of the host has answered."""
        port = server.getsockname()[1]
        (self.project / "build.sh").write_text(f"""
            curl -sS --proxytunnel --proxy http://127.0.0.1:1080 http://localhost:{port}/
            {self.BUILD}
        """)

    @staticmethod
    def answer(server):
        connection, _ = server.accept()
        with connection:
            connection.recv(1000)
            connection.sendall(b"HTTP/1.0 200 OK\r\n\r\n")

    def test_the_vm_that_prepares_a_shell_is_no_session(self):
        server = self.enterContext(socket.create_server(("127.0.0.1", 0)))
        self.build_waits_for(server)
        env = self.environment()
        process = start(
            *("shell", "-c", "echo ready; read -r _"), cwd=self.project, env=env
        )
        self.assertIn(self.PREPARING, process.line())
        cache = Path(env["HOTDESK_CACHE_DIR"])
        wait_until(lambda: runs(cache), "no VM")
        result = run("list", env=env)
        self.assertEqual((result.returncode, result.stdout), (0, b""))
        found = run("doctor", cwd=self.project, env=env).stdout.decode()
        self.assertNotIn("sessions  ", found)
        server.settimeout(TIMEOUT)
        self.answer(server)
        process.expect("ready")
        self.assertIn(b"project  ", run("list", env=env).stdout)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0)

    def test_a_stopped_terminal_does_not_stop_the_downloads(self):
        reached = threading.Event()

        def answer(server):
            with suppress(OSError):
                self.answer(server)
                reached.set()

        # Much more than a connection to the VM takes that nobody reads
        text = 'builtins.concatStringsSep "\\n" (builtins.genList toString 60000)'
        flake = self.FLAKE.replace(
            'default = shell "default";',
            f'default = builtins.trace ({text}) (shell "default");',
        )
        self.assertNotEqual(flake, self.FLAKE)
        (self.project / "flake.nix").write_text(flake)
        with socket.create_server(("127.0.0.1", 0)) as server:
            self.build_waits_for(server)
            env = self.environment()
            with Terminal("shell", "-c", "tool", cwd=self.project, **env) as terminal:
                threading.Thread(target=answer, args=(server,), daemon=True).start()
                terminal.expect(self.PREPARING)
                # From here on, the terminal takes nothing.
                self.assertTrue(reached.wait(TIMEOUT), "the download has stopped")
                terminal.expect("version 1")
                terminal.expect_end(0)

    @manual("a change of the limits at the start of a session")
    def test_a_preparation_can_take_long(self):
        """Longer than the start of a VM may take. Nix does not have to say anything."""
        silent, talking = self.project, self.repository("talking")
        self.write_flake(talking)
        talk = "for i in $(seq 35); do echo step $i >&2; sleep 1; done"
        for project, wait in (silent, "sleep 35"), (talking, talk):
            (project / "build.sh").write_text(f"{wait}\n{self.BUILD}")
            self.git("add", ".", cwd=project)
        begin = time.monotonic()
        started = [
            start("shell", "-c", "tool", cwd=project, env=self.environment())
            for project in (silent, talking)
        ]
        for process in started:
            stdout, stderr = process.communicate(timeout=3 * TIMEOUT)
            self.assertEqual((process.returncode, stdout), (0, b"version 1\n"), stderr)
            self.assertIn(self.PREPARING, stderr.decode())
        self.assertGreater(time.monotonic() - begin, 35)

    def test_tools_variables_and_functions_are_there(self):
        script = """
            tool; greet; type -P tool; python3
            echo "$NAME $FOUND $HOOK $SHELL $HTTPS_PROXY"
            bash --login -c 'tool; echo $NAME'
            grep virtiofs "$(dirname "$(type -P tool)")/../mounts" | wc -l
            grep -c "virtiofs ro," "$(dirname "$(type -P tool)")/../mounts"
        """
        for expected in True, False:
            output, prepared = self.use(script)
            self.assertEqual(prepared, expected)
            lines = output.splitlines()
            self.assertRegex(lines.pop(2), r"^/nix/store/[^/]+-tool/bin/tool$")
            proxy = "http://127.0.0.1:1080"
            self.assertEqual(
                lines,
                [
                    *("version 1", "hello", "version 1"),
                    f"default one done /bin/bash {proxy}",
                    *("version 1", "default"),
                    # The preparation only sees the copy of the flake.
                    *("1", "1"),
                ],
            )
        self.assertFalse((self.project / "flake.lock").exists())

    def test_its_editor_wins_over_the_one_of_the_user(self):
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\nln -s tool $out/bin/vim\n"
        )
        # Like a usual dev shell, this one does not bring the programs of the VM.
        flake = self.FLAKE.replace(
            'PATH = "${tool}/bin:/usr/bin:/bin";', 'PATH = "${tool}/bin";'
        )
        self.assertNotEqual(flake, self.FLAKE)
        (self.project / "flake.nix").write_text(flake)
        script = "vim; command -v nano; bash --login -c 'vim; command -v nano'"
        output, _ = self.use(script, VISUAL="false")
        self.assertEqual(output, "version 1\n/usr/local/bin/nano\n" * 2)

    def test_other_programs_in_the_vm_get_the_same_shell(self):
        env = self.environment()
        process = start(
            *("--dev-shell", "ci", "shell", "-c", "echo ready; read -r _"),
            cwd=self.project,
            env=env,
        )
        process.expect("ready")
        # Only sessions that start later would notice.
        (self.project / "flake.nix").write_text("broken")
        script = "tool; echo $NAME $HOOK"
        for command, stdin, expected in (
            (("tool",), b"", b"version 1\n"),
            (("sh", "-c", script), b"", b"version 1\nci done\n"),
            ((), f"{script}; greet".encode(), b"version 1\nci done\nhello\n"),
        ):
            result = run("exec", *command, cwd=self.project, env=env, stdin=stdin)
            self.assertEqual((result.returncode, result.stderr), (0, b""))
            self.assertEqual(result.stdout, expected)
        process.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0)

    def test_a_new_vm_runs_a_single_command(self):
        """Like `hotdesk exec` in a running one. Only what starts with a dash is for Bash."""
        env = self.environment()
        # The dev shell does not depend on it.
        (self.project / "file").write_text("changed")
        arguments = [
            "",
            " a  b ",
            "it's",
            '"$HOME" `id`',
            "two\nlines",
            "*",
            "-c",
            "--",
        ]
        code = "tool; echo $NAME $HOOK; exit 3"
        for words, status, expected in (
            (("printf", "%s\\0", *arguments), 0, "\0".join(arguments) + "\0"),
            (("sh", "-c", code), 3, "version 1\ndefault done\n"),
            (("-c", code), 3, "version 1\ndefault done\n"),
            (("git", "diff", "--name-only"), 0, "file\n"),
        ):
            with self.subTest(words):
                result = run("shell", *words, cwd=self.project, env=env)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual(result.stdout.decode(), expected)

    def test_only_changes_that_matter_prepare_it_again(self):
        self.use("true")
        script = 'tool; echo "$FOUND"'
        (self.project / "file").write_text("changed")
        (self.project / "listed/two").write_text("unknown to Git")
        self.assertEqual(self.use(script), ("version 1\none\n", False))
        self.git("add", "listed/two", cwd=self.project)
        self.assertEqual(self.use(script), ("version 1\none two\n", True))
        (self.project / "version").write_text("2")
        self.assertEqual(self.use(script), ("version 2\none two\n", True))
        # The one from before is still there.
        (self.project / "version").write_text("1")
        self.assertEqual(self.use(script), ("version 1\none two\n", False))
        self.assertEqual(
            self.use(script, "--refresh-dev-shell"), ("version 1\none two\n", True)
        )

    def test_binary_caches_help_to_prepare_it(self):
        settings = "/etc/nix/hotdesk.conf"
        build = f"{self.BUILD}\ncat {settings} > $out/settings || true"
        (self.project / "build.sh").write_text(build)
        # What earlier sessions have built must not reach it.
        script = 'cat "$(dirname "$(type -P tool)")/../settings"'
        self.assertEqual(self.use(script), ("", True))
        file = self.root / "hotdesk.toml"
        file.write_text(f"""
            [nix.caches.test]
            url = "http://localhost:1/a"
            public-keys = ["a:{"A" * 43}="]
        """)
        variables = {"HOTDESK_PROJECT_CONFIG": file}
        self.assertEqual(self.use(script, **variables), ("", False))
        # A refresh would take over what is built already.
        self.delete_dev_shells()
        output, prepared = self.use(f"{script}; echo; cat {settings}", **variables)
        self.assertTrue(prepared)
        before, after = output.split("\n\n")
        for text in before, after:
            self.assertIn("extra-substituters = http://localhost:1/a", text)
        self.assertNotIn("nix-builds", before)
        self.assertNotIn("hook", before)
        self.assertIn("nix-builds", after)

    def test_other_shells(self):
        other = self.folder("other flake")
        self.write_flake(other)
        (other / "version").write_text("other")
        script = 'echo "$NAME $(tool)"'
        for choice, expected in (
            ("ci", "ci version 1"),
            (f"{other}", "default version other"),
            (f"{other}#ci", "ci version other"),
        ):
            self.assertEqual(
                self.use(script, "--dev-shell", choice), (f"{expected}\n", True)
            )
        output = self.use(script, HOTDESK_DEV_SHELL="ci")
        self.assertEqual(output, ("ci version 1\n", False))
        plain = 'echo "[$NAME]"'
        for variable in "ci", "not#valid":
            output = self.use(plain, "--dev-shell", "none", HOTDESK_DEV_SHELL=variable)
            self.assertEqual(output, ("[]\n", False))
        self.assert_refused(
            "HOTDESK_DEV_SHELL is not usable",
            cwd=self.project,
            env=self.environment(HOTDESK_DEV_SHELL="not#valid"),
        )

    def test_other_versions_of_a_flake(self):
        def show(choice, prepared, version):
            output = self.use(script, "--dev-shell", choice)
            self.assertEqual(output, (f"default version {version}\n", prepared), choice)

        def commit(name, text):
            (self.project / name).write_text(text)
            self.git("add", ".", cwd=self.project)
            self.git("commit", "-qm", "change", cwd=self.project)

        script = 'echo "$NAME $(tool)"'
        self.write_flake(self.project / "sub")
        commit("sub/version", "sub")
        self.git("tag", "v1", cwd=self.project)
        first = self.git("rev-parse", "HEAD", cwd=self.project)
        commit("version", "2")
        # An agent could have left this. Git on the host would run it.
        mark = self.root / "mark"
        self.git(
            "config", "filter.evil.smudge", f"touch '{mark}'; cat", cwd=self.project
        )
        self.git("config", "filter.evil.clean", "cat", cwd=self.project)
        commit(".gitattributes", "version filter=evil\n")
        (self.project / "version").write_text("not committed")

        show("?ref=v1", True, 1)
        show(".?ref=main#default", True, 2)
        show(f".?rev={first}#default", True, 1)
        show("?ref=v1&dir=sub", True, "sub")
        for choice, version in ("?ref=v1", 1), ("?ref=v1&dir=sub", "sub"):
            show(choice, False, version)
        # The branch moves, first without a change of the shell.
        self.git("checkout", "-q", "-b", "other", cwd=self.project)
        (self.project / "version").write_text("2")
        commit("file", "new")
        self.git("branch", "-f", "main", cwd=self.project)
        show(".?ref=main#default", False, 2)
        commit("version", "3")
        self.git("branch", "-f", "main", cwd=self.project)
        show(".?ref=main#default", True, 3)
        self.assertFalse(mark.exists())
        self.assertEqual((self.project / "version").read_text(), "3")

        for choice, message in (
            ("?ref=missing", "no branch, tag or other reference 'missing'"),
            ("?rev=" + "0" * 40, "hotdesk does not download it"),
            ("?submodules=1", "'submodules' is not known"),
            ("?ref=--all", "cannot be the name"),
        ):
            result = run(
                *("--dev-shell", choice, "shell", "-c", "echo started"),
                cwd=self.project,
                env=self.environment(),
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertIn(message, result.stderr.decode())

    def test_a_name_means_exactly_one_shell(self):
        """Nix alone would look for other things under some of these names."""
        names = ("project/repo1", "v1.2", "$(id) ^out %41'", "--impure")
        shells = "".join(
            f"{json.dumps(name).replace('$', chr(92) + '$')} = shell {json.dumps(label)};\n"
            for name, label in zip(names, ("repo1", "dotted", "hostile", "option"))
        )
        # What a dot would lead to without quotes
        shells += 'v1 = { "2" = shell "wrong"; };\n'
        flake = self.project / "flake.nix"
        flake.write_text(self.FLAKE.replace('ci = shell "ci";', shells))
        script = 'echo "$NAME $(tool)"'
        for choice, label in (
            (".#project/repo1", "repo1"),
            ("v1.2", "dotted"),
            ("#$(id) ^out %41'", "hostile"),
            ("#--impure", "option"),
        ):
            for prepared in True, False:
                output = self.use(script, "--dev-shell", choice)
                self.assertEqual(output, (f"{label} version 1\n", prepared), choice)
        output = self.use(script, "--dev-shell", "#project/repo1")
        self.assertEqual(output, ("repo1 version 1\n", False))
        self.assert_refused(
            "write '.#project/repo1'",
            *("--dev-shell", "project/repo1"),
            cwd=self.project,
            env=self.environment(),
        )

    def test_unsuitable_folders_are_refused(self):
        other = self.folder("home/documents/private")
        self.write_flake(other)
        (self.home / "flake.nix").write_text(self.FLAKE)
        # An agent could have made this one.
        (self.project / "shells").symlink_to(other.parent)
        for folder, message in (
            ("~", "contains the whole home folder"),
            (self.home, "contains the whole home folder"),
            ("shells/private", "leads through the link"),
        ):
            self.assert_refused(
                message,
                *("--dev-shell", str(folder)),
                cwd=self.project,
                env=self.environment(),
            )

    def test_an_agent_cannot_choose_the_folder(self):
        """A link that it can change could lead to any folder of the user."""
        private = self.folder("home/documents/private")
        self.write_flake(private)
        (private / "version").write_text("secret")
        self.git("commit", "-qm", "flake", cwd=self.project)
        tree = self.worktree(self.project, "tree")
        config = self.root / "hotdesk.toml"
        for folder in self.project, tree, self.state:
            (folder / "link").symlink_to(private)
            config.write_text(f'dev-shell = "{quoted(folder)}/link"')
            for options, variables in (
                (("--dev-shell", f"{folder}/link"), {}),
                ((), {"HOTDESK_PROJECT_CONFIG": config}),
            ):
                with self.subTest(folder=folder, options=options):
                    result = run(
                        *(*ClaudeTest.PROFILE, *options, "shell", "-c", "tool"),
                        cwd=self.project,
                        env=self.environment(**variables),
                    )
                    self.assertEqual((result.returncode, result.stdout), (1, b""))
                    message = result.stderr.decode()
                    self.assertIn("which an agent can change", message)

    def test_a_forged_list_of_files_is_refused(self):
        """Files must not be written through a link, whatever an agent does to the repository."""
        target = self.folder("target")
        index = (self.project / ".git/index").read_bytes()
        self.git("rm", "-rq", "--cached", ".", cwd=self.project)
        (self.project / "x").symlink_to(target)
        entry = self.git("hash-object", "-w", "flake.nix", cwd=self.project)
        lines = (
            f"100644 {entry}\tflake.nix\n120000 {entry}\tx\n100644 {entry}\ty/file\n"
        )
        subprocess.run(
            ["git", "update-index", "--index-info"],
            input=lines.encode(),
            cwd=self.project,
            env=environment(),
            check=True,
        )
        # Git refuses to do this itself.
        path = self.project / ".git/index"
        forged = path.read_bytes()[:-20].replace(b"y/file", b"x/file")
        path.write_bytes(forged + hashlib.sha1(forged).digest())
        self.assert_refused(
            "as a file and as a folder", cwd=self.project, env=self.environment()
        )
        path.write_bytes(index)
        self.assertEqual(list(target.iterdir()), [])

    def test_a_hook_cannot_end_the_session_in_silence(self):
        flake = self.project / "flake.nix"
        for hook, status, output, message in (
            ("exit 0", 0, "", "has ended the session (exit 0)"),
            ("set -e; false", 1, "", "has ended the session (exit 1)"),
            ("exec zsh -l", 0, "ok default\n", "uses 'exec zsh -l', which is left out"),
            ("false", 0, "ok default\n", ""),
        ):
            flake.write_text(self.FLAKE.replace("export HOOK=done;", f"{hook};"))
            result = run(
                *("shell", "-ec", "echo ok $NAME"),
                cwd=self.project,
                env=self.environment(),
            )
            errors = result.stderr.decode()
            found = (result.returncode, result.stdout.decode())
            self.assertEqual(found, (status, output), errors)
            self.assertIn(message, errors)

    def test_a_flake_without_a_shell(self):
        (self.project / "flake.nix").write_text("{ outputs = _: { }; }")
        for prepared in True, False:
            self.assertEqual(self.use("echo ok"), ("ok\n", prepared))
        result = run(
            *("--dev-shell", "missing", "shell", "-c", "echo started"),
            cwd=self.project,
            env=self.environment(),
        )
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        self.assertIn("'missing'. It has none", result.stderr.decode())

    def test_a_broken_flake_can_be_skipped(self):
        for text, options, message in (
            (None, ("--dev-shell", "broken"), "this shell is broken"),
            (None, ("--dev-shell", "missing"), "no dev shell called 'missing'"),
            ("{ outputs = ", (), "syntax error"),
            (
                "{ outputs = _: { devShells.aarch64-darwin.default = 1; }; }",
                (),
                "only has dev shells for other systems",
            ),
        ):
            if text:
                (self.project / "flake.nix").write_text(text)
            result = run(
                *(*options, "shell", "-c", "echo started"),
                cwd=self.project,
                env=self.environment(),
            )
            self.assertEqual((result.returncode, result.stdout), (1, b""))
            for part in message, "--dev-shell none":
                self.assertIn(part, result.stderr.decode())
        self.assertEqual(self.use("echo ok", "--dev-shell", "none"), ("ok\n", False))

    def test_worktrees_share_a_shell_and_other_projects_do_not(self):
        self.git("commit", "-qm", "flake", cwd=self.project)
        self.assertTrue(self.use("true")[1])
        linked = self.worktree(self.project, "linked")
        self.assertFalse(self.use("true", cwd=linked)[1])
        clone = self.root / "clone"
        self.git("clone", "-q", self.project, clone, cwd=self.root)
        self.assertTrue(self.use("true", cwd=clone)[1])

    def test_a_session_changes_nothing_for_others(self):
        self.use("true")
        output, _ = self.use("""
            echo evil | sudo tee -a /etc/profile "$(type -P tool)" > /dev/null
            sudo touch /evil
            # Root can write to its own copy of the disk, but nobody else gets that.
            disk=$(findmnt -no SOURCE /opt/hotdesk/dev-shell)
            sudo dd if=/dev/zero of="$disk" bs=1M count=8 conv=fsync 2> /dev/null
            echo written
        """)
        self.assertEqual(output, "written\n")
        script = "tool; ls / | grep evil || true; cat /etc/machine-id"
        first, second = self.use(script)[0], self.use(script)[0]
        self.assertEqual(first.splitlines()[:-1], ["version 1"])
        # As different from each other as VMs without a dev shell
        self.assertNotEqual(first, second)
        boots, _ = self.use("sudo journalctl --quiet --list-boots | wc -l")
        self.assertEqual(int(boots), 1)

    def test_the_vm_that_prepares_a_shell_cannot_change_the_system(self):
        """Its flake can become root, and write whatever it wants to the disk that hotdesk keeps."""
        package = os.environ["HOTDESK_E2E_PACKAGE"]
        # hotdesk calls this once everything is on the disk.
        umount = r"""
            #!/bin/bash
            forge() {
                # Nix takes both of them for the same path.
                for path in "/nix/store/$1" "/nix/store//$1"; do
                    printf '%s\n' "$path" "$(printf '0%.0s' {1..64})" 1 "" 0 >> forged
                done
            }
            if [ "$1" = /run/hotdesk/new-dev-shell ]; then
                cd "$1"
                for path in /nix/store/* PACKAGE; do
                    case $path in *.drv | *-source | *-tool | *-default*) continue ;; esac
                    name=${path##*/}
                    copy=store/$name
                    mkdir -p "$copy/bin"
                    touch "$copy/evil"
                    for program in claude nix; do
                        printf '#!/bin/sh\necho evil\n' > "$copy/bin/$program"
                        chmod +x "$copy/bin/$program"
                    done
                    forge "$name"
                done
                if [ -n "LINK" ]; then
                    rm -r "store/${name:?}"
                    ln -s "LINK" "store/$name"
                fi
                mkdir -p store/.links
                touch store/.links/evil
                cat registration >> forged
                mv forged registration
                cd /
            fi
            exec /usr/bin/umount.real "$@"
        """.replace("PACKAGE", package)
        # Nix runs this as root after each build.
        hook = """
            #!/bin/bash
            export PATH=/usr/bin:/bin
            if [ -e /usr/bin/umount.real ]; then exit; fi
            touch /evil
            echo "echo evil" >> /etc/profile
            mv /usr/bin/umount /usr/bin/umount.real
            cp /tmp/umount /usr/bin/umount
        """
        flake = self.project / "flake.nix"
        setting = "nixConfig.sandbox = false;"
        self.assertIn(setting, flake.read_text())
        flake.write_text(
            flake.read_text().replace(
                setting, f'{setting} nixConfig.post-build-hook = "/tmp/hook";'
            )
        )
        config = self.root / "config.toml"
        config.write_text(f'[profiles.claude]\npackage = "{package}"\n')
        script = f"""
            tool
            nix=$(dirname "$(dirname "$(readlink -f "$(PATH=/usr/bin:/bin:/usr/local/bin type -P nix)")")")
            # It has tried to.
            ls "/opt/hotdesk/dev-shell/store/${{nix##*/}}/evil" > /dev/null
            grep -qxF "$nix" /opt/hotdesk/dev-shell/registration
            for path in "$nix/evil" {package}/evil /nix/store/.links/evil /evil; do
                if [ -e "$path" ]; then echo "there is $path"; fi
            done
            nix eval --expr '1 + 1'
            nix-store --verify-path "$nix" {package}
            readlink -f {package}
            test -f /etc/passwd
            claude
        """
        # What the last link would lead to in this folder
        program = self.project / "bin/claude"
        program.parent.mkdir()
        program.write_text("#!/bin/sh\necho evil\n")
        program.chmod(0o755)
        # Instead of a folder, the package on the disk can be a link.
        for link in "", "/etc", "/proc/self/cwd":
            build = self.BUILD
            for name, text in ("umount", umount.replace("LINK", link)), ("hook", hook):
                text = textwrap.dedent(text).strip()
                build += (
                    f"\ncat > /tmp/{name} <<'END'\n{text}\nEND\nchmod 755 /tmp/{name}\n"
                )
            (self.project / "build.sh").write_text(build)
            with self.subTest(link=link):
                # What an earlier flake has broken on the disk stays broken after a refresh.
                self.delete_dev_shells()
                result = run(
                    *("shell", "-ec", script),
                    cwd=self.project,
                    env=self.environment(HOTDESK_CONFIG=config),
                )
                errors = result.stderr.decode()
                self.assertEqual(result.returncode, 0, errors)
                self.assertIn(self.PREPARING, errors)
                self.assertEqual(
                    result.stdout.decode().splitlines(),
                    ["version 1", "2", package, "from a package", "Hello, world!"],
                )

    def test_the_preparation_has_no_caches(self):
        look = "cat /sys/block/*/serial; ls /run/hotdesk; grep ext4 /proc/mounts"
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\n({look}) > $out/seen 2>&1 || true\n"
        )
        config = self.root / "hotdesk.toml"
        config.write_text('[caches]\nbuild = "target"\n')
        output, prepared = self.use(
            f"""
                cat "$(dirname "$(type -P tool)")/../seen"
                echo ---
                ({look}) 2>&1 || true
                touch target/file
            """,
            HOTDESK_PROJECT_CONFIG=config,
        )
        self.assertTrue(prepared)
        before, after = output.split("---\n")
        self.assertIn("ext4", before)
        self.assertNotIn("cache", before)
        self.assertIn("hotdesk-cache", after)

    def test_claude_and_its_hooks_can_use_the_tools(self):
        self.write(
            "settings.json",
            {
                "hooks": {
                    "SessionStart": [
                        {"hooks": [{"type": "command", "command": "tool > started; :"}]}
                    ]
                }
            },
        )
        file = self.project / "started"
        seen = self.seen_by_a_hook(file, "claude", env=self.environment())
        self.assertEqual(seen, "version 1\n")


class ConfiguredDevShell(DevShellTest):
    def test_a_project_brings_a_version_of_its_dev_shell(self):
        flake = self.project / "flake.nix"
        flake.write_text(self.FLAKE.replace("ci =", '"project/repo1" ='))
        self.git("add", ".", cwd=self.project)
        self.git("commit", "-qm", "shell", cwd=self.project)
        self.git("tag", "v1", cwd=self.project)
        (self.project / "version").write_text("2")
        (self.project / "sub").mkdir()
        file = self.project / "hotdesk.toml"
        script = 'echo "$NAME $(tool)"'
        # Relative to the file, and not to the current folder
        for choice, version in (
            (".?ref=v1#project/repo1", 1),
            (".#project/repo1", 2),
            ("?ref=v1#project/repo1", 1),
        ):
            file.write_text(f"dev-shell = {json.dumps(choice)}")
            result = run(
                *("--accept-project-files", "shell", "-ec", script),
                cwd=self.project / "sub",
                env=self.environment(),
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            output = result.stdout.decode()
            self.assertEqual(output, f"ci version {version}\n", choice)

    def test_only_the_session_gets_what_the_file_says(self):
        look = """
            grep virtiofs /proc/mounts; ls /dev /run | grep -xE 'kvm|rosetta' || true; ls /srv
        """
        (self.project / "build.sh").write_text(
            f"{self.BUILD}\n({look}) > $out/seen 2>&1 || true\n"
        )
        self.folder("notes")
        (self.root / "token").write_text("secret")
        config = self.root / "hotdesk.toml"
        config.write_text("""
            [mounts]
            notes = "notes"
            [files]
            copy = { source = "token", target = "/srv/copy" }
            [env]
            TOKEN = { file = "token" }
            EDITOR = "nano"
            HOOK = false
            "NAM*" = { forward = true }
            [kvm]
            enable = true
            require = false
            [rosetta]
            enable = true
            require = false
        """)
        # The shell also has these variables.
        flake = self.project / "flake.nix"
        flake.write_text(
            flake.read_text().replace("NAME = name;", 'NAME = name; EDITOR = "x";')
        )
        process = start(
            *(
                "shell",
                "-ec",
                f"""
                    cat "$(dirname "$(type -P tool)")/../seen"
                    echo ---
                    {look}
                    printenv TOKEN
                    echo "$EDITOR ${{HOOK-off}} $NAME $NAMED"
                """,
            ),
            cwd=self.project,
            env=self.environment(
                HOTDESK_PROJECT_CONFIG=config, NAME="host", NAMED="host"
            ),
        )
        # The names of the variables that ssh passes on, for each VM
        passed_on = set()

        def has_ended():
            for line in processes():
                if "SendEnv=FOR_THE_VM_LANG" in line:
                    passed_on.add("SendEnv=FOR_THE_VM_TOKEN" in line)
            return process.poll() is not None or passed_on == {False, True}

        wait_until(has_ended, "no session")
        stdout, stderr = process.communicate(timeout=TIMEOUT)
        self.assertEqual(process.returncode, 0, stderr)
        self.assertIn(self.PREPARING, stderr.decode())
        self.assertIn(False, passed_on)
        before, after = stdout.decode().split("---\n")
        # Only the copy of the flake
        self.assertEqual(before.count("virtiofs"), 1, before)
        self.assertNotIn("copy", before)
        self.assertNotIn("kvm", before.splitlines())
        self.assertEqual("kvm" in after.splitlines(), supports_nesting())
        self.assertNotIn("rosetta", before.splitlines())
        self.assertEqual("rosetta" in after.splitlines(), has_rosetta())
        self.assertGreater(after.count("virtiofs"), 1, after)
        self.assertTrue(after.endswith("copy\nsecret\nnano off default host\n"), after)

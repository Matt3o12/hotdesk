"""Repositories, worktrees and commits."""

import os
import shlex
import shutil
import time

from harness.cases import ONLY_A_FEW, ProjectTest, manual
from harness.hotdesk import TIMEOUT, environment, quoted, run, start
from harness.places import GIT_CONFIG, ROOT
from harness.system import HYPERVISOR, IS_MAC, only_on_linux, only_on_macos

from e2e.folders import OTHER_FOLDERS, Folders


class GitTest(ProjectTest):
    def test_commits_are_correct_on_the_host(self):
        main = self.repository()
        linked = self.worktree(main, "linked")
        # Would need a program and a key that only the host has
        for key in "commit.gpgSign", "tag.gpgSign":
            self.git("config", key, "true", cwd=main)
        for folder in main, linked:
            with self.subTest(folder.name):
                self.script(
                    """
                    git status --porcelain
                    echo second >> file
                    git commit -qam "from the VM"
                    git tag -m tag "$1"
                    """,
                    f"tag-{folder.name}",
                    cwd=folder,
                )
                log = self.git("log", "-1", "--format=%an|%ae|%cn|%s", cwd=folder)
                self.assertEqual(log, "Global|global@example.com|Global|from the VM")
                self.assertEqual(
                    self.git("show", "HEAD:file", cwd=folder), "first\nsecond"
                )
                self.assertEqual(self.git("status", "--porcelain", cwd=folder), "")
                for name in "HEAD", f"tag-{folder.name}":
                    content = self.git("cat-file", "-p", name, cwd=folder)
                    self.assertNotIn("SIGNATURE", content)
                self.assertEqual(self.git("fsck", "--strict", cwd=folder), "")

    def test_large_files_with_git_lfs(self):
        output = self.script(
            """
            hooks() { ls .git/hooks | grep -v sample || true; }
            git commit -q --allow-empty -m new; git checkout -q HEAD~1; git checkout -q main; hooks
            echo '*.bin filter=lfs diff=lfs merge=lfs -text' > .gitattributes
            echo large > a.bin; git add .; hooks; git commit -qm large
            git cat-file -p HEAD:a.bin | head -n 1; git log -1 --format=%an
            git status --porcelain
            # A folder can also be a server.
            git init -q --bare ~/store; git push -q "file://$HOME/store" main > /dev/null 2>&1
            git clone -q -b main "file://$HOME/store" ~/clone; cat ~/clone/a.bin
            # Without a login, the server refuses the files.
            rm -r ~/store/lfs
            git clone -q -b main "file://$HOME/store" ~/without 2> /dev/null; cd ~/without
            cat file; head -n 1 a.bin; git status --porcelain
            # The configuration of the user has priority.
            git config --global lfs.skipDownloadErrors false; rm a.bin
            git checkout a.bin 2> /dev/null || echo refused
            """,
            cwd=self.repository(),
        )
        pointer = "version https://git-lfs.github.com/spec/v1"
        self.assertEqual(
            output.splitlines(),
            [
                *("post-checkout", "post-commit", "post-merge", "pre-push"),
                *(pointer, "Global", "large", "first", pointer, "refused"),
            ],
        )

    def test_other_worktrees_are_read_only(self):
        main = self.repository()
        project = self.worktree(main, "project")
        nested = self.worktree(main, "main/nested")
        inside = self.worktree(main, "project/inside")
        other = self.worktree(main, "other")
        self.script(
            """
            for folder; do
                cat "$folder/file" > /dev/null
                ! sudo touch "$folder/new" 2> /dev/null
            done
            # Belongs to the project
            touch inside/new
            """,
            main,
            nested,
            other,
            cwd=project,
        )
        self.assertTrue((inside / "new").exists())

    def test_worktrees_stay_registered(self):
        main = self.repository()
        project = self.worktree(main, "project")
        self.worktree(main, "main/nested")
        self.worktree(main, "project/inside")
        many = [self.worktree(main, f"many/{number}") for number in range(12)]
        registered = self.git("worktree", "list", cwd=main)
        script = """
            git worktree prune -v; git gc -q; git worktree list
            for folder; do cat "$folder/file"; done
        """
        settings = self.root / "settings.toml"
        settings.write_text("[git]\nother-worktrees = false\n")
        hidden = environment(HOTDESK_PROJECT_CONFIG=settings)
        for folder, env, contents in (
            (project, None, ["first"] * 12),
            (main, None, ["first"] * 12),
            (project, hidden, []),
        ):
            with self.subTest(folder.name, contents=contents):
                result = run("shell", "-c", script, "sh", *many, cwd=folder, env=env)
                self.assertNotIn(b"hotdesk:", result.stderr)
                lines = result.stdout.decode().splitlines()
                self.assertEqual(lines[16:], contents)
                self.assertEqual(self.git("worktree", "list", cwd=main), registered)
                self.git("fsck", "--strict", cwd=main)

    def test_worktrees_that_are_replaced_during_the_start(self):
        """An agent could do that in a VM that already runs."""
        main = self.repository("trees/main")
        other = self.worktree(main, "trees/other")
        secret = self.folder("trees/secret")
        (secret / "file").write_text("secret\n")
        parent, moved = shlex.quote(str(main.parent)), main.parent / "moved"
        # Only once
        change = (
            f"(cd {parent}; [ -e moved ] || {{ mv other moved; ln -s secret other; }})"
        )
        # hotdesk looks for this after it has found the worktrees, and before it opens them.
        before = {"git": f'case "$*" in *excludesfile*) {change} ;; esac'}
        # It holds them open by then.
        program, task = (HYPERVISOR, "run") if IS_MAC else ("hotdesk-start-vm", "vm")
        after = {program: f"case $1 in {task}) {change} ;; esac"}
        for name, scripts, output in (
            ("before", before, b""),
            ("after", after, b"first\n"),
        ):
            with self.subTest(name):
                tools = self.tools_after(scripts)
                env = environment(HOTDESK_TOOLS=tools)
                result = run(
                    "shell", "-c", 'cat "$1/file"', "sh", other, cwd=main, env=env
                )
                shutil.rmtree(tools)
                self.assertEqual(result.stdout, output, result.stderr)
                message = f"cannot open {other}. If it was just removed or replaced"
                self.assertEqual(message in result.stderr.decode(), name == "before")
                self.assertEqual(result.returncode == 0, name == "after")
                other.unlink()
                moved.rename(other)

    @only_on_linux
    def test_a_system_that_allows_only_a_few_worktrees(self):
        main = self.repository()
        for number in range(12):
            self.worktree(main, f"trees/{number}")
        tools = self.tools_after({"hotdesk-start-vm": ONLY_A_FEW})
        script = """
            grep -c /trees/ /proc/mounts
            for folder in ../trees/*/file; do
                if sudo touch "${folder%/*}/new" 2> /dev/null; then echo written; fi
            done
            git worktree prune; git worktree list | wc -l
        """
        env = environment(HOTDESK_TOOLS=tools)
        result = run("shell", "-ec", script, cwd=main, env=env)
        self.assertEqual(result.stdout.split(), [b"10", b"13"], result.stderr)
        self.assertIn(b"2 other worktrees cannot be read", result.stderr)

    def test_root_cannot_leave_or_change_the_worktrees(self):
        main = self.repository()
        other = self.worktree(main, "other")
        (other / "empty").mkdir()
        (self.root / "secret").write_text("secret")

        def files():
            found = self.snapshot().items()
            return {name: file for name, file in found if name.startswith("other")}

        before = files()
        script = """
            attack "$1"
            mount -o remount,rw "$1"
            attack "$1"
            # Otherwise, Linux shows one of them again instead of the device.
            umount -R "$1" "$2"
            mount -t virtiofs -o rw together /mnt
            # Under their positions among all mounts
            ls -A /mnt
            attack /mnt/2
            cat /mnt/secret /mnt/../secret /mnt/2/../secret /mnt/2/../../secret 2> /dev/null || true
            # Was in one of them. At the end, the VM stores what is in there.
            mkdir -p "$2/.git"
        """
        output = self.script(
            'sudo sh -c "$1" sh "$2" "$3"',
            Folders.TRY + script,
            *(other, main),
            cwd=self.worktree(main, "project"),
        )
        self.assertEqual(output, "0\n2\n")
        self.assertEqual(files(), before)

    @manual("a change of how worktrees are shared, or of what shares them")
    def test_as_many_worktrees_as_possible(self):
        main = self.repository()
        trees = [self.worktree(main, f"trees/{number}") for number in range(200)]
        for number, tree in enumerate(trees):
            (tree / "file").write_text(f"{number}\n")
        script = """
            for folder; do
                cat "$folder/file"
                if sudo touch "$folder/new" 2> /dev/null; then echo written; fi
                if sudo touch "$folder/file" 2> /dev/null; then echo touched; fi
            done
            git worktree prune -v; git gc -q; git worktree list | wc -l
        """
        output = self.script(script, *trees, cwd=main)
        self.assertEqual(output.split(), [*map(str, range(200)), "201"])
        self.git("fsck", "--strict", cwd=main)
        self.assertEqual(self.git("status", "--short", cwd=trees[-1]), "M file")

    def test_two_sessions_at_once(self):
        """Each of them is a worktree of the other."""
        main = self.repository()
        one, two = self.worktree(main, "one"), self.worktree(main, "two")
        script = """
            echo ready; read -r _
            cat "$1/new"
            if sudo touch "$1/file" 2> /dev/null; then echo written; fi
            git worktree prune
        """
        sessions = []
        for folder, other in (one, two), (two, one):
            process = start(
                "shell",
                "-ec",
                f"echo {folder.name} > new; {script}",
                "sh",
                other,
                cwd=folder,
            )
            sessions.append(process)
        for process in sessions:
            self.assertEqual(process.stdout.readline(), b"ready\n")
        outputs = [process.communicate(b"\n", timeout=TIMEOUT) for process in sessions]
        self.assertEqual(outputs, [(b"two\n", b""), (b"one\n", b"")])
        self.assertEqual(len(self.git("worktree", "list", cwd=main).splitlines()), 3)

    def test_identities_and_ignored_files(self):
        project, own, included, main = (
            self.repository(name)
            for name in ("project", "own", "in*[cluded]", "in*[cluded] main")
        )
        # Only its shared Git folder has a name that matches.
        linked = self.worktree(main, "linked")
        self.git("config", "user.name", 'Own "x" \\ ä', cwd=own)
        (self.root / "identity").write_text("[user]\n\temail = included@example.com\n")
        ignore = self.root / "ignore"
        ignore.write_text("*.ignored\n")
        config = self.root / "gitconfig"
        self.git("config", "--file", config, "include.path", GIT_CONFIG, cwd=ROOT)
        self.git("config", "--file", config, "core.excludesFile", ignore, cwd=ROOT)
        # The pattern has a quote and brackets.
        pattern = "gitdir:**/in[*][[]cluded[]]*/**"
        key = f"includeIf.{pattern}.path"
        self.git("config", "--file", config, key, self.root / "identity", cwd=ROOT)
        output = self.script(
            """
            touch a.ignored b; git status --porcelain
            for folder; do
                git -C "$folder" commit -q --allow-empty -m new
                git -C "$folder" log -1 --format='%an|%ae'
            done
            git init -q ~/new; cd ~/new; git commit -q --allow-empty -m new
            git log -1 --format='%an|%ae'
            """,
            project,
            own,
            included,
            linked,
            cwd=project,
            options=[f"--add-dir={folder}" for folder in (own, included, linked)],
            env=environment(GIT_CONFIG_GLOBAL=config),
        )
        self.assertEqual(
            output.splitlines(),
            [
                "?? b",
                "Global|global@example.com",
                'Own "x" \\ ä|global@example.com',
                "Global|included@example.com",
                "Global|included@example.com",
                "Global|global@example.com",
            ],
        )

    def test_an_agent_cannot_choose_the_ignore_file_or_the_user(self):
        """The next VM would get a copy of any file, or a name from any that looks like a configuration. The tests of
        hotdesk-git and hotdesk-folders have more ways to try that."""
        project = self.repository("work")
        (self.root / "to-project").symlink_to(project)
        state, own = self.folder("state"), self.folder("own")
        (own / "private").write_text("secret\n")
        (own / "link").symlink_to("private")
        names = f'[core]\n\texcludesFile = "{quoted(own / "private")}"\n'
        for name in "user", "other":
            (own / name).write_text(f"[user]\n\tname = {name}\n")
        # What an agent can leave behind
        (state / "ignore").symlink_to(own / "private")
        (state / "names").write_text(names)
        (project / "link").symlink_to(own / "other")
        config = self.root / "gitconfig"
        script = """
            file=$(git config core.excludesFile) && cat "$file"
            git commit -q --allow-empty -m new; git log -1 --format='%an|%ae'
        """

        def check(content, key, path, is_refused):
            config.unlink(missing_ok=True)
            for setting, value in (
                ("include.path", GIT_CONFIG),
                ("includeIf.gitdir:**/work/**.path", own / "user"),
                (key, path),
            ):
                self.git("config", "--file", config, "--add", setting, value, cwd=ROOT)
            result = run(
                *("--profile", "claude", "shell", "-ec", script),
                cwd=self.root / "to-project",
                env=environment(GIT_CONFIG_GLOBAL=config, CLAUDE_CONFIG_DIR=state),
            )
            self.assertEqual(
                (result.returncode, result.stdout.decode()),
                (0, f"{content}user|global@example.com\n"),
                result.stderr,
            )
            for message in (
                b"does not get your global ignore file",
                b"do not get the name or e-mail address",
            ):
                self.assertEqual(message in result.stderr, is_refused, result.stderr)

        with self.subTest("allowed"):
            check("secret\n", "core.excludesFile", own / "link", False)
        with self.subTest("a link"):
            self.git("config", "include.path", "../link", cwd=project)
            check("", "core.excludesFile", state / "ignore", True)
        with self.subTest("an include"):
            self.git("config", "include.path", own / "other", cwd=project)
            check("", "include.path", state / "names", True)

    def test_without_an_identity_commits_fail(self):
        result = run(
            "shell",
            "-c",
            "git commit --allow-empty -m new",
            cwd=self.repository(),
            env=environment(GIT_CONFIG_GLOBAL="/dev/null"),
        )
        self.assertEqual(result.returncode, 128)
        self.assertIn(b"auto-detection is disabled", result.stderr)

    def test_a_repository_cannot_run_programs_on_the_host(self):
        project = self.repository()
        # So that hotdesk lists the files for a dev shell
        (project / "flake.nix").write_text("{ outputs = _: { }; }")
        self.git("add", ".", cwd=project)
        self.git("commit", "-q", "-m", "flake", cwd=project)
        linked = self.worktree(project, "linked")
        trace = ROOT / "trace"
        program = self.root / "program"
        program.write_text(f"#!/bin/sh\necho \"$0 $@\" >> '{trace}'\n")
        program.chmod(0o755)
        hooks = project / ".git/hooks"
        hooks.mkdir(exist_ok=True)
        for hook in "post-index-change", "reference-transaction", "post-checkout":
            shutil.copy(program, hooks / hook)
        for key in (
            "core.fsmonitor",
            "core.pager",
            "pager.config",
            "alias.config",
            "core.sshCommand",
            "core.editor",
            "credential.helper",
            "gpg.program",
            "diff.external",
        ):
            value = f"!{program}" if key.startswith("alias") else program
            self.git("config", key, value, cwd=project)
        # This does run them.
        self.git("status", cwd=project)
        self.assertTrue(trace.exists())
        trace.unlink()
        for folder in project, linked:
            result = run("shell", "-c", "true", cwd=folder)
            self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(trace.exists())

    def test_a_vm_cannot_make_the_next_one_see_more(self):
        secret = self.folder("documents")
        (secret / "secret").write_text("top-secret")
        other = self.repository("other")
        other_tree = self.worktree(other, "other-tree")
        main = self.repository()
        linked = self.worktree(main, "linked")
        count = f"{OTHER_FOLDERS}; sudo grep -r top-secret /etc /home || true"

        # What an agent could do in a session
        self.script(
            """
            git config core.worktree "$1"
            git config core.excludesFile "$1/secret"
            cd .git/worktrees
            mkdir a b
            echo "$1/.git" > a/gitdir
            echo "$2/.git" > b/gitdir
            ln -s "$3/.git/worktrees/other-tree" other-tree
            """,
            secret,
            other_tree,
            other,
            cwd=main,
        )
        # The project and the linked worktree
        self.assertEqual(self.script(count, cwd=main), "2\n")
        self.git(
            "config", "--file", ".git/config", "--unset", "core.worktree", cwd=main
        )

        for target in other / ".git", other / ".git/worktrees/other-tree":
            with self.subTest(target):
                self.script('echo "gitdir: $1" > .git', target, cwd=linked)
                self.assert_refused("does not refer back", cwd=linked)
                self.git("worktree", "repair", linked, cwd=main)

    def test_a_project_in_a_folder_called_worktrees_stays_alone(self):
        outside = self.folder("code")
        (outside / "file").write_text("old\n")
        project = self.worktree(self.repository(), "code/worktrees/tree")
        # The project passes for its own entry in a Git folder, which would be the one around `worktrees`.
        self.script(
            "echo 'gitdir: .' > .git; echo .git > gitdir; echo ../.. > commondir",
            cwd=project,
        )
        change = 'echo new > "$1/file"'
        result = run("shell", "-c", change, "sh", outside, cwd=project)
        self.assertEqual((outside / "file").read_text(), "old\n")
        self.assertIn(b"does not refer back", result.stderr)

    def test_a_configuration_that_never_ends(self):
        project = self.repository()
        os.mkfifo(self.root / "fifo")
        self.git("config", "include.path", self.root / "fifo", cwd=project)
        begin = time.monotonic()
        self.assert_refused("does not finish", cwd=project)
        self.assertLess(time.monotonic() - begin, 15)

    def test_a_project_does_not_grow_when_its_git_file_is_lost(self):
        main = self.repository()
        nested = self.worktree(main, "main/nested")
        allow = ["-c", "protocol.file.allow=always"]
        source = self.repository("source")
        self.git(*allow, "submodule", "add", "-q", source, "module", cwd=main)
        self.git("commit", "-qam", "module", cwd=main)
        for folder, *repair in (
            (nested, "worktree", "repair"),
            (main / "module", *allow, "submodule", "update", "--init"),
        ):
            with self.subTest(folder.name):
                self.script("rm .git", cwd=folder)
                self.assert_refused("without its .git", cwd=folder)
                self.git(*repair, cwd=main)
                self.script("git status", cwd=folder)

    def test_added_worktrees(self):
        source = self.repository()
        bare = self.root / "bare.git"
        self.git("clone", "-q", "--bare", source, bare, cwd=self.root)
        tree = self.worktree(bare, "tree")
        project = self.folder("project")
        added = [["--add-dir", f"{bare}:ro"], ["--add-dir", str(tree)]]
        for first, second in added, reversed(added):
            self.assert_refused(
                f"{tree} needs to write to {bare}", *first, *second, cwd=project
            )

        # Git also works in a read-only one, no matter how many worktrees the project has.
        main = self.repository("many")
        for number in range(11):
            self.worktree(main, f"trees/{number}")
        result = run(
            *("--add-dir", f"{tree}:ro", "shell", "-c", 'git -C "$1" log --format=%s'),
            *("sh", tree),
            cwd=main,
        )
        self.assertEqual(result.stdout, b"first\n", result.stderr)

        # Without usable Git data, the files are still there.
        shutil.move(tree, self.root / "moved")
        result = run(
            *("--add-dir", f"{self.root}/moved:ro", "shell", "-c", 'cat "$1/file"'),
            *("sh", self.root / "moved"),
            cwd=project,
        )
        self.assertEqual(result.stdout, b"first\n")
        self.assertIn(b"Git will not work in", result.stderr)
        self.assert_refused(
            "does not refer back", "--add-dir", f"{self.root}/moved", cwd=project
        )

    @only_on_macos
    def test_other_cases_lead_to_the_same_folder(self):
        main = self.repository()
        project = self.worktree(main, "project")
        self.worktree(main, "other")
        self.worktree(main, "main/nested")
        entries = main / ".git/worktrees"
        for path in *entries.glob("*/gitdir"), project / ".git":
            text = path.read_text()
            head, _, tail = text.partition(str(self.root))
            path.write_text(
                f"{head}{self.root}{tail.swapcase()}".replace(".GIT", ".git")
            )
        expected = sorted(p.name for p in entries.iterdir())
        # In the last case, the host resolves the paths, because the VM sees everything.
        for folder, *options in (project,), (main,), (project, "--add-dir", self.root):
            with self.subTest(folder.name, options=options):
                self.script(
                    "git worktree prune; git commit -q --allow-empty -m new",
                    cwd=folder,
                    options=map(str, options),
                )
                self.assertEqual(sorted(p.name for p in entries.iterdir()), expected)
                self.assertEqual(
                    self.git("log", "-1", "--format=%s", cwd=folder), "new"
                )

    def test_very_many_worktrees(self):
        main = self.repository()
        self.many_worktrees(main, 1300)
        begin = time.monotonic()
        script = """
            git worktree prune; ls .git/worktrees | wc -l
            grep -c /trees/ /proc/mounts
            ls -d ../trees/*/.git | wc -l
        """
        result = run("shell", "-c", script, cwd=main)
        self.assertEqual(result.stdout.split(), [b"1300", b"200", b"1300"])
        self.assertLess(time.monotonic() - begin, 10)
        self.assertIn(b"1100 other worktrees cannot be read", result.stderr)

    def test_a_submodule_is_a_project_of_its_own(self):
        source = self.repository("source")
        main = self.repository()
        allow = ["-c", "protocol.file.allow=always"]
        self.git(*allow, "submodule", "add", "-q", source, "module", cwd=main)
        self.script(
            "git commit -q --allow-empty -m new; ! ls ../file 2> /dev/null",
            cwd=main / "module",
        )
        log = self.git("log", "-1", "--format=%an %s", cwd=main / "module")
        self.assertEqual(log, "Global new")
        # Also as a part of the whole
        self.script("git -C module commit -q --allow-empty -m again", cwd=main)

    def test_a_bare_repository_with_worktrees(self):
        folder = self.folder("project")
        self.git("clone", "-q", "--bare", self.repository(), ".bare", cwd=folder)
        (folder / ".git").write_text("gitdir: ./.bare\n")
        one = self.worktree(folder, "project/one")
        two = self.worktree(folder, "project/two")
        (folder / "notes").touch()
        self.script(
            """
            git commit -q --allow-empty -m new
            git worktree prune
            ! sudo touch "$1/new" 2> /dev/null
            ! ls ../notes 2> /dev/null
            """,
            two,
            cwd=one,
        )
        self.assertEqual(self.git("log", "-1", "--format=%s", cwd=one), "new")
        self.script("git worktree prune", cwd=folder / ".bare")
        listed = self.git("worktree", "list", cwd=folder)
        self.assertEqual(len(listed.splitlines()), 3)

    def test_a_separate_git_folder_has_to_be_allowed(self):
        folder = self.folder("project")
        git_dir = self.root / "data"
        self.git("init", "-q", "--separate-git-dir", git_dir, cwd=folder)
        self.assert_refused("--add-dir", cwd=folder)
        self.script(
            "git commit -q --allow-empty -m new",
            cwd=folder,
            options=["--add-dir", str(git_dir)],
        )

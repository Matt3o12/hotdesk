"""Docker in a VM."""

import json
import os
import shutil
import time
import unittest

from harness.cases import CacheTest, DevShellTest, in_bytes, manual
from harness.hotdesk import TIMEOUT, environment, run, start, wait_until
from harness.places import CACHE
from harness.system import IS_MAC, IS_X86_64, has_rosetta
from harness.vendors import FileServer

from e2e.network import Network
from e2e.rosetta import program_for_x86_64


class Docker(CacheTest):
    """There is no registry, so the image consists of programs from the VM."""

    PREPARE = """
        make_image() {
            root=$(mktemp -d)
            mkdir -p "$root/tmp" "$root/usr/bin" "$root/usr/lib"
            ln -s usr/bin usr/lib "$root"
            for program in sh cat chmod curl date getent grep id ls mkdir rm sleep socat touch; do
                file=$(type -P "$program")
                cp -L "$file" "$root/usr/bin/"
                ldd "$file" | grep -o '/[^ ]*' | xargs cp -L --parents --target-directory "$root"
            done
            tar -C "$root" --owner 0 --group 0 -c . | docker import - small > /dev/null
        }
        make_image
    """
    # What a container runs to answer each connection to port 80 with a line
    SERVER = "socat TCP-LISTEN:80,fork,reuseaddr SYSTEM:'echo from the server'"
    ASK = "socat -u TCP:$NAME:80,retry=100,interval=0.05 -"

    def docker(self, script, *arguments):
        """Runs a script in a VM with Docker and the image."""
        result = run(
            *("--docker", "shell", "-ec", self.PREPARE + script, "sh"),
            *map(str, arguments),
            cwd=self.main,
            env=environment(),
        )
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        return result.stdout.decode()

    def test_it_only_runs_if_it_is_wanted(self):
        script = """
            running() { pgrep 'dockerd|containerd' > /dev/null && echo runs || echo off; }
            ls /run/docker.sock 2> /dev/null || echo no socket
            running
            docker info --format '{{ .DockerRootDir }}' 2> /dev/null | grep . || echo no Docker
            running
        """
        on = "/run/docker.sock\noff\n/var/lib/docker\nruns\n"
        for content, options, expected in (
            ("", (), "no socket\noff\nno Docker\noff\n"),
            ("[docker]\nenable = true\n", (), on),
            ("[docker]\nenable = false\n", ("--docker",), on),
        ):
            with self.subTest(content, options=options):
                self.configure(content)
                result = run(
                    *(*options, "shell", "-c", script),
                    cwd=self.main,
                    env=self.variables(),
                )
                self.assertEqual(
                    (result.stdout.decode(), result.stderr), (expected, b"")
                )

    def test_files_in_the_project_belong_to_the_user(self):
        (self.main / "private").write_text("private\n")
        (self.main / "private").chmod(0o600)
        # On Linux, all files belong to the agent for everyone, so another user could not read this one.
        user = 1234 if IS_MAC else 1000
        output = self.docker(
            """
            for user in 0 $1; do
                docker run --rm --user $user -v "$PWD:/work" -w /work small sh -ec '
                    id -u; cat private; mkdir "$0"; echo "$0" > "$0/file"; chmod 600 "$0/file"' "by-$user"
            done
            cat by-*/file
            echo more >> by-0/file
            rm "by-$1/file"
            # Elsewhere, they belong to the user of the container.
            docker run --rm -v /tmp:/work small touch /work/file
            stat -c %U /tmp/file
            """,
            user,
        )
        self.assertEqual(
            output, f"0\nprivate\n{user}\nprivate\nby-0\nby-{user}\nroot\n"
        )
        self.assertEqual((self.main / "by-0/file").read_text(), "by-0\nmore\n")
        for name in "by-0", "by-0/file", f"by-{user}":
            self.assertEqual((self.main / name).stat().st_uid, os.getuid())

    def test_every_network_reaches_the_host_and_names(self):
        folder = self.folder("files")
        (folder / "file").write_text("from the host\n")
        server = FileServer(folder)
        self.addCleanup(server.stop)
        output = self.docker(
            f"""{Network.TUNNEL}
            # As the VM does, the DNS invents an address for each name.
            ask='curl -sS "$0"; getent ahostsv4 example.com | grep -q "^198\\.1[89]\\." && echo has names
                echo "proxy: $HTTPS_PROXY$https_proxy"'
            docker network create own > /dev/null
            for network in bridge own host; do
                docker run --rm --network $network small sh -c "$ask" "http://$ip:$1/file"
            done
            printf 'FROM small\nARG URL\nRUN curl -sS "$URL" > /copy\nCMD ["cat", "/copy"]\n' > Dockerfile
            docker build -q -t built --build-arg "URL=http://$ip:$1/file" . > /dev/null
            docker run --rm built
            # localhost is the container.
            docker run --rm small curl -s http://localhost:1080 || echo refused
            """,
            server.server_port,
        )
        once = "from the host\nhas names\nproxy: \n"
        self.assertEqual(output, once * 3 + "from the host\nrefused\n")

    def test_a_missing_registry_is_explained(self):
        output = self.docker("docker pull does-not-exist.invalid/image 2>&1 || true")
        self.assertRegex(output, "lookup")

    def test_containers_reach_each_other_by_name(self):
        (self.main / "compose.yaml").write_text(f"""
            services:
              server:
                image: small
                init: true
                command: {json.dumps(["sh", "-c", self.SERVER])}
                ports: ["127.0.0.1:8080:80"]
              client:
                build: client
                depends_on: [server]
        """)
        self.folder("main/client")
        ask = json.dumps(["sh", "-c", self.ASK.replace("$NAME", "server")])
        (self.main / "client/Dockerfile").write_text(f"FROM small\nCMD {ask}\n")
        output = self.docker(
            """
            docker network create own > /dev/null
            docker run -d --init --network own --name one small sh -c "$1" > /dev/null
            docker run --rm --network own small sh -c "$2"
            docker compose build --quiet
            docker compose run --rm -T client 2> /dev/null
            socat -u TCP:localhost:8080 -
            """,
            self.SERVER,
            self.ASK.replace("$NAME", "one"),
        )
        self.assertEqual(output, "from the server\n" * 3)

    def test_a_dns_server_in_a_container_can_be_reached(self):
        # The tunnel takes everything else for port 53.
        output = self.docker("""
            serve() {
                docker run -d --init --name "$1" -p "127.0.0.1:5353:53/$1" small \\
                    socat "$1-LISTEN:53,fork,reuseaddr" "SYSTEM:read -r _; echo $1 from the container" > /dev/null
            }
            ask() { echo question | socat -t 5 -T 5 - "$1" | grep . || echo "no answer: $1"; }
            serve tcp
            serve udp
            sleep 1
            for round in first second; do
                for protocol in tcp udp; do
                    ask "$protocol:127.0.0.1:5353"
                    ask "$protocol:$(docker inspect -f '{{ .NetworkSettings.IPAddress }}' $protocol):53"
                done
                getent ahostsv4 example.com | grep -q '^198\\.1[89]\\.' && echo names
                [ $round = second ] || sudo systemctl restart hotdesk-tunnel
            done
        """)
        answers = "tcp from the container\n" * 2 + "udp from the container\n" * 2
        self.assertEqual(output, (answers + "names\n") * 2)

    @unittest.skipUnless(IS_X86_64 or has_rosetta(), "this computer has no Rosetta")
    def test_images_for_x86_64(self):
        program = self.main / "program"
        program.write_bytes(program_for_x86_64(b"it runs\n"))
        program.chmod(0o755)
        (self.main / "Dockerfile").write_text(
            'FROM scratch\nCOPY program /\nRUN ["/program"]\nCMD ["/program"]\n'
        )
        platform = "--platform linux/amd64"
        script = f"""
            docker build -q {platform} -t program . > /dev/null
            docker run --rm {platform} program
        """
        translated = () if IS_X86_64 else ("--rosetta",)
        command = "--docker", *translated, "shell", "-ec", script
        result = run(*command, cwd=self.main, env=environment())
        self.assertEqual(result.stdout, b"it runs\n", result.stderr.decode())

    def test_caches_that_a_container_uses_are_saved(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        # One that ignores requests to end, and is started again when it is gone
        process = self.start(f"""{self.PREPARE}
            docker run -d --restart always -v "$PWD:/work" -w /work/rust/target small sh -c '
                trap "" TERM; echo complete > file; while :; do date >> log; sleep 0.01; done' > /dev/null
            until [ -s rust/target/log ]; do sleep 0.01; done
            echo ready; read -r _
        """)
        begin = time.monotonic()
        self.assertEqual(self.end(process), "")
        # Docker itself would wait 10 seconds for this container.
        self.assertLess(time.monotonic() - begin, 8)
        output = self.use("cat rust/target/file; [ -s rust/target/log ] && echo log")
        self.assertEqual(output, "complete\nlog\n")
        self.assertEqual(list((self.main / "rust/target").iterdir()), [])


class DockerImages(CacheTest):
    """Images and the build cache are kept like a cache, and nothing else of Docker is."""

    IMAGES = "docker images --format '{{ .Repository }}' | sort | xargs"

    def setUp(self):
        super().setUp()
        self.configure("[docker]\nenable = true")
        self.use(f"{Docker.PREPARE}{self.IMAGES}")

    def saved(self):
        """The space that the images of the project use, if any are saved."""
        size = self.row().get("DOCKER", "-")
        return None if size == "-" else in_bytes(size)

    def test_only_images_and_builds_come_back(self):
        (self.main / "Dockerfile").write_text(
            "FROM small\nRUN date +%s%N > /built\nCMD cat /built\n"
        )
        build = "docker build -q -t built . > /dev/null; docker run --rm built"
        settings = """
            docker info --format '{{ .Labels }} {{ .Swarm.LocalNodeState }}'
            docker ps -aq | wc -l
            docker volume ls -q | wc -l
            docker network ls -q | wc -l
            sudo ls /var/lib/docker/image/overlay2/layerdb/mounts | wc -l
            cat ~/.docker/config.json /etc/docker/daemon.json 2> /dev/null | wc -l
        """
        before = self.use(f"""{build}
            {settings}
            mkdir -p ~/.docker
            echo '{{"psFormat": "table"}}' > ~/.docker/config.json
            sudo mkdir -p /etc/docker
            echo '{{"labels": ["own=1"]}}' | sudo tee /etc/docker/daemon.json > /dev/null
            sudo systemctl restart docker
            docker volume create volume > /dev/null
            docker network create network > /dev/null
            docker swarm init --advertise-addr 127.0.0.1 > /dev/null
            # It ignores requests to end, and Docker starts it again when it is gone.
            docker run -d --name old --restart always -v volume:/v -v "$PWD:/work" small sh -c '
                trap "" TERM; touch /v/file /work/started; while :; do sleep 0.1; done' > /dev/null
            until [ -e started ]; do sleep 0.05; done
        """)
        after = self.use(f"""{build}
            {settings}
            docker run --name old -v volume:/v small ls /v
        """)
        # The same layer, so nothing was built again
        self.assertEqual(after, before)
        self.assertEqual(before.splitlines()[1:], ["[] inactive", *"00300"])

    def test_who_wins(self):
        tree = self.worktree(self.main, "tree")
        other = self.repository("other")
        wait = "docker info > /dev/null; echo ready; read -r _; docker tag small"
        one, two = self.start(f"{wait} one"), self.start(f"{wait} two", cwd=tree)
        # It runs containers, but changes no image.
        reader = self.start(
            "docker run -d small sleep 100 > /dev/null; echo ready; read -r _"
        )
        self.assertEqual(self.end(two), "")
        self.assertEqual(self.end(one), "")
        self.assertEqual(self.end(reader), "")
        # Sessions without Docker have nothing to do with them.
        self.configure(self.TWO)
        self.use("touch rust/target/file; [ ! -e /var/lib/docker/image ]")
        self.configure("[docker]\nenable = true")
        self.assertEqual(self.use(self.IMAGES, cwd=tree), "one small\n")
        self.assertEqual(self.use(self.IMAGES, cwd=other), "\n")

    def test_space_is_given_back(self):
        before = self.saved()
        self.use("""
            head -c 300M /dev/urandom > /tmp/large
            tar -C /tmp -c large | docker import - large > /dev/null
        """)
        self.assertGreater(self.saved(), before + 300e6)
        # Only an image that nobody uses can be deleted, which includes containers that are gone.
        self.use("docker run -d large nothing > /dev/null 2>&1 || true")
        self.use("docker rmi small > /dev/null; docker image prune -af > /dev/null")
        self.assertLess(self.saved(), 100e6)

    def test_the_command(self):
        self.assertIsNotNone(self.saved())
        # One that still runs does not bring them back.
        process = self.start(
            "docker tag small new; echo ready; read -r _",
        )
        _, message = self.storage("delete")
        self.assertRegex(
            message, r"deleted for .*: (caches, )?Docker(, Nix builds)? \("
        )
        self.assertIn("the Docker images were deleted during this", self.end(process))
        self.assertIsNone(self.saved())
        # Without an image, there is nothing to save.
        self.use("docker info > /dev/null")
        self.assertIsNone(self.saved())
        self.use("docker volume create volume > /dev/null")
        self.assertIsNone(self.saved())

    def test_a_link_at_the_end(self):
        process = self.start("""
            docker tag small new
            sudo systemctl stop docker.socket docker
            mkdir -p ~/outside/folder
            sudo sh -c 'cd /var/lib/docker/image/overlay2/layerdb; rm -r mounts; ln -s "$0" mounts' ~/outside
            echo ready; read -r _
        """)
        self.assertIn("there is a link instead of Docker's folder", self.end(process))
        self.assertEqual(self.use(self.IMAGES), "small\n")

    def test_which_builds_are_changes(self):
        def build(name, *lines):
            (self.main / name).write_text("\n".join(["FROM small", *lines]))
            return f"docker build -q -t {name} -f {name} . > /dev/null 2>&1 || true"

        def is_saved(script):
            def disks():
                return {file.stat().st_ino for file in CACHE.glob("caches/*/copy.img")}

            before = disks()
            self.assertNotEqual(before, set())
            self.use(script)
            return disks() != before

        (self.main / "file").write_text("a")
        mount = "RUN --mount=type=cache,target=/c"
        good = build("good", "COPY file /file", f"{mount} echo a > /c/a")
        self.assertTrue(is_saved(good))
        self.assertFalse(is_saved(good))
        self.assertFalse(is_saved(f"touch file; {good}; docker run --rm good ls"))
        # It fails after it has filled a cache that was there before.
        self.assertTrue(is_saved(build("bad", f"{mount} echo b > /c/b; false")))
        self.assertTrue(
            is_saved(build("other", f"{mount},id=new echo b > /c/b; false"))
        )
        self.assertTrue(is_saved(build("layer", "RUN echo > /new", "RUN false")))
        self.assertTrue(is_saved(build("label", "LABEL a=b")))
        # Docker only remembers the last Dockerfile of a folder, which can count once.
        is_saved(good)
        self.assertFalse(is_saved(good))

    @manual("a change of how a VM is ended, or of when Docker images are saved")
    def test_a_vm_that_cannot_be_ended(self):
        tools, end = self.tools_with_a_stuck_vm()
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        self.use("echo old > rust/target/file")
        both = "the caches and the Docker images"
        cases = {both: "; echo new > rust/target/file", "the Docker images": ""}
        started = {}
        for lost, change in cases.items():
            script = f"docker tag small new{change}; echo ready; read -r _"
            started[lost] = start(
                *("shell", "-ec", script),
                cwd=self.main,
                env=self.variables(HOTDESK_TOOLS=tools),
            )
            started[lost].expect("ready")
        for process in started.values():
            process.enter()
        for lost, process in started.items():
            with self.subTest(lost):
                message = process.communicate(timeout=TIMEOUT)[1].decode()
                self.assertEqual(process.returncode, 0)
                self.assertIn("cannot end the VM's process", message)
                line = f"hotdesk: {lost} of this session are not saved: "
                self.assertEqual(message.count(line), 1, message)
                self.assertEqual(message.count("not saved"), 1, message)
        end()
        output = self.use(f"{self.IMAGES}; cat rust/target/file")
        self.assertEqual(output, "small\nold\n")

    def test_containers_in_other_groups(self):
        process = self.start("""
            docker tag small new
            docker run -d --cgroup-parent my.slice small sh -c '
                trap "" TERM; while :; do sleep 0.1; done' > /dev/null
            echo ready; read -r _
        """)
        begin = time.monotonic()
        self.assertEqual(self.end(process), "")
        self.assertLess(time.monotonic() - begin, 8)
        self.assertEqual(self.use(self.IMAGES), "new small\n")

    def test_cleanup(self):
        other = self.repository("other")
        self.use(
            "tar -C /etc -c hostname | docker import - other > /dev/null", cwd=other
        )
        # What other tests have left behind
        self.storage("cleanup", "--force")
        self.assertEqual(self.doctor(), (0, []))
        shutil.rmtree(other)
        status, lines = self.doctor()
        self.assertEqual((status, len(lines)), (0, 1), lines)
        self.assertRegex(lines[0], r"[1-9][0-9.]*MB")
        for how in "--dry-run", "--force":
            (line,) = self.storage("cleanup", how)[0].splitlines()
            gone = f"  {other}  Docker  the folder no longer exists"
            self.assertTrue(line.endswith(gone), line)
        self.assertEqual(self.doctor(), (0, []))
        self.assertNotIn(str(other), self.storage()[0])
        self.assertIsNotNone(self.saved())

    def test_docker_that_does_not_stop_properly(self):
        self.configure(f"{self.TWO}\n[docker]\nenable = true")
        killed = """
            sudo mkdir -p /run/systemd/system/docker.service.d
            printf '[Service]\\nRestart=no\\n' | sudo tee /run/systemd/system/docker.service.d/a.conf > /dev/null
            sudo systemctl daemon-reload
            sudo pkill -KILL dockerd
        """
        replace = """
            replace() {
                printf '#!/bin/sh\\n%s\\n' "$2" | sudo tee "/usr/local/bin/$1" > /dev/null
                sudo chmod +x "/usr/local/bin/$1"
            }
        """
        # Nobody wants to wait for a minute here.
        hangs = f"""{replace}
            replace systemctl 'sleep 100'
            replace timeout 'shift; exec /usr/bin/timeout 1 "$@"'
        """
        for name, script, reason in (
            ("killed", killed, "Docker has not stopped properly"),
            ("hangs", hangs, "it took too long"),
            (
                "silent",
                f"{replace} replace systemctl 'exit 1'",
                "the service has not stopped",
            ),
        ):
            with self.subTest(name):
                process = self.start(f"""
                    docker tag small new
                    echo {name} > rust/target/file
                    {script}
                    echo ready; read -r _
                """)
                stderr = self.end(process)
                self.assertIn(
                    "hotdesk: the Docker images of this session are not saved: the VM could not "
                    f"finish them ({reason}). The next one starts with those from before\n",
                    stderr,
                )
                self.assertEqual(stderr.count("\n"), 1, stderr)
        output = self.use(f"{self.IMAGES}; cat rust/target/file")
        self.assertEqual(output, "small\nsilent\n")


class DockerInDevShell(DevShellTest):
    def test_only_the_session_and_all_of_its_programs_have_it(self):
        (self.project / "build.sh").write_text(f"{self.BUILD}\nls /run > $out/seen\n")
        info = "docker info --format '{{ .DockerRootDir }}'"
        script = f'{info}; cat "$(dirname "$(type -P tool)")/../seen"'
        output, prepared = self.use(script, "--docker")
        self.assertTrue(prepared)
        root, *before = output.splitlines()
        self.assertEqual(root, "/var/lib/docker")
        self.assertIn("hotdesk", before)
        self.assertNotIn("docker.sock", before)

        hook = {"type": "command", "command": f"{info} > started 2>&1; :"}
        self.write("settings.json", {"hooks": {"SessionStart": [{"hooks": [hook]}]}})
        process = start(
            *("--docker", "claude", "-p", "hi"),
            cwd=self.project,
            env=self.environment(),
        )
        result = self.project / "started"
        wait_until(lambda: result.exists() and result.read_text(), "no hook")
        process.terminate()
        process.communicate(timeout=TIMEOUT)
        self.assertEqual(result.read_text(), "/var/lib/docker\n")

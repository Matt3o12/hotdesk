"""Servers in the VM that programs and browsers on this computer use."""

import hashlib
import os
import resource
import shutil
import signal
import socket
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from harness.cases import SessionTest
from harness.hotdesk import TIMEOUT, start
from harness.system import IS_MAC, free_ports, own_address


class ServerTest(SessionTest):
    """Sessions with servers."""

    # Answers a connection, whose first line says what to do. The connection is its input and output.
    SERVER = """
        cat > /tmp/server <<'END'
#!/bin/bash
read -r what size
case $what in
    name) cat /tmp/name ;;
    send) yes 0123456789 | head -c "$size" ;;
    endless) exec yes endless ;;
    hash) sha256sum | cut -c 1-64 ;;
    echo) cat ;;
    reset) perl -MSocket -e '
        setsockopt(STDOUT, SOL_SOCKET, SO_LINGER, pack("ii", 1, 0)) or die;
        print "x" x 100000' ;;
esac
END
        chmod +x /tmp/server
        serve() {
            # Otherwise, the session would wait for its output.
            socat "$2-LISTEN:$1,fork,reuseaddr,backlog=1000$3" EXEC:/tmp/server,nofork \\
                < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
        }
    """

    def free(self, count):
        """Ports that nothing uses."""
        return free_ports(count)

    def configure(self, *ports):
        lines = [f"p{port} = {port}\n" for port in ports]
        self.file.write_text("[ports]\n" + "".join(lines))

    def serve(self, script, *ports, options=()):
        """A session that runs a script with these arguments, and waits for a line."""
        script = f"{self.SERVER}\n{script}\necho ready; read -r _"
        process = start(
            *(*options, "shell", "-c", script, "sh", *map(str, ports)),
            cwd=self.main,
            env=self.variables(),
        )
        line = process.stdout.readline()
        if line != b"ready\n":
            self.fail(process.communicate(b"\n", timeout=TIMEOUT))
        return process

    def connect(self, port, address="127.0.0.1"):
        try:
            client = socket.create_connection((address, port), timeout=TIMEOUT)
        except ConnectionRefusedError as error:
            error.add_note(str(self.list_with_ports()))
            raise
        self.addCleanup(client.close)
        return client

    def read(self, client):
        """Everything until the end. Fails after a reset."""
        found = bytearray()
        while data := client.recv(1 << 20):
            found += data
        return bytes(found)

    def ask(self, port, question, data=b"", address="127.0.0.1"):
        """Finishes the question before it reads the answer."""
        with self.connect(port, address) as client:
            client.sendall(f"{question}\n".encode())
            sender = threading.Thread(
                target=lambda: (client.sendall(data), client.shutdown(socket.SHUT_WR))
            )
            sender.start()
            answer = self.read(client)
            sender.join()
            return answer


class PortsWithServers(ServerTest):
    """Servers in the VM that programs on this computer use."""

    def test_a_server_can_use_any_address(self):
        ports = self.free(4)
        self.configure(*ports)
        session = self.serve(
            """
            serve "$1" TCP4 ,bind=127.0.0.1
            serve "$2" TCP6 ',bind=[::1]'
            serve "$3" TCP4
            serve "$4" TCP6 ,ipv6only=0
            """,
            *ports,
        )
        for port in ports:
            for address in "127.0.0.1", "::1":
                with self.subTest(position=ports.index(port), address=address):
                    self.assertEqual(self.ask(port, "echo", b"hi", address), b"hi")
        self.end(session)

    def test_a_server_that_others_can_reach(self):
        self.needs_the_network()
        (inside, wide, one) = self.free(3)
        session = self.serve('serve "$1" TCP4 ,bind=127.0.0.1', inside)
        own = own_address()
        for address, port in ("0.0.0.0", wide), (own, one):
            # Without a network, only one of them is possible.
            if not address:
                continue
            command = start(
                *("forward", f"{address}:{port}:{inside}"),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertIn("anyone on the network", command.line())
            self.assertIn(f"localhost:{port}", command.line())
            for reached in filter(None, ("127.0.0.1", "::1", own)):
                with self.subTest(address=address, reached=reached):
                    self.assertEqual(self.ask(port, "echo", b"hi", reached), b"hi")
            command.terminate()
            command.communicate(timeout=TIMEOUT)
        self.end(session)

    def test_a_server_that_starts_later(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('echo ready; read -r _; serve "$1" TCP4', port)
        begin = time.monotonic()
        for _ in range(3):
            # An empty answer would look as if the server had sent it.
            with self.assertRaises(ConnectionResetError):
                self.connect(port).recv(100)
        self.assertLess(time.monotonic() - begin, 5)
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
        self.end(session)

    def test_everything_arrives(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        size = 20_000_000
        expected = (b"0123456789\n" * (size // 11 + 1))[:size]
        for _ in range(3):
            # The client has finished, and the server closes the connection right after the last byte.
            self.assertEqual(self.ask(port, f"send {size}") == expected, True)
        data = os.urandom(size)
        found = self.ask(port, "hash", data).decode().strip()
        self.assertEqual(found, hashlib.sha256(data).hexdigest())
        # Both directions are busy at the same time.
        self.assertEqual(self.ask(port, "echo", data) == data, True)
        self.end(session)

    def test_an_answer_that_is_cut_off_is_an_error(self):
        (port, chosen) = self.free(2)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        with self.assertRaises(ConnectionResetError):
            self.ask(port, "reset")

        command = start(
            "forward", f"{chosen}:{port}", cwd=self.main, env=self.variables()
        )
        self.assertIn(f"localhost:{chosen}", command.line())

        def download(host):
            client = self.connect(host)
            client.sendall(b"endless\n")
            self.assertNotEqual(client.recv(100), b"")
            return client

        def read_slowly(client):
            while client.recv(1 << 20):
                time.sleep(0.001)

        def downloads(host):
            """One that is read fast, one slowly, and one not at all"""
            fast = pool.submit(self.read, download(host))
            return fast, pool.submit(read_slowly, download(host)), download(host)

        def assert_cut_off(fast, slow, waiting):
            for reader in fast, slow:
                with self.assertRaises(ConnectionResetError):
                    reader.result(TIMEOUT)
            # If the buffer of a client is full, macOS can lose the reset, no matter which program sends it. The client
            # then waits until it gives up. At least, it never looks like a normal end.
            waiting.settimeout(3)
            errors = (
                (ConnectionResetError, TimeoutError) if IS_MAC else ConnectionResetError
            )
            with self.assertRaises(errors):
                self.read(waiting)

        with ThreadPoolExecutor() as pool:
            clients = downloads(chosen)
            command.send_signal(signal.SIGINT)
            command.communicate(timeout=TIMEOUT)
            assert_cut_off(*clients)

            # Now the session ends.
            clients = downloads(port)
            begin = time.monotonic()
            self.end(session)
            self.assertLess(time.monotonic() - begin, 5)
            assert_cut_off(*clients)

    def test_downloads_that_nobody_reads(self):
        """Like a paused one in a browser. Nothing else may notice them."""
        (port,) = self.free(1)
        self.configure(port)
        here = socket.create_server(("127.0.0.1", 0))
        here.settimeout(TIMEOUT)
        self.addCleanup(here.close)
        session = self.serve(
            """
            serve "$1" TCP4
            while echo ready; read -r _; do
                curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY" "http://localhost:$2/"
            done
            """,
            port,
            here.getsockname()[1],
        )
        clients = []
        for count in 1, 20, 150:
            while len(clients) < count:
                clients.append(self.connect(port))
                clients[-1].sendall(b"endless\n")
                self.assertNotEqual(clients[-1].recv(100), b"")
            # Until everything on the way is full
            time.sleep(1)
            with self.subTest(count=count):
                begin = time.monotonic()
                self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
                # The proxy, and SSH
                session.stdin.write(b"\n")
                session.stdin.flush()
                with here.accept()[0] as client:
                    client.recv(1000)
                    client.sendall(b"HTTP/1.0 200 OK\r\n\r\nfrom the host\n")
                self.assertEqual(session.stdout.readline(), b"from the host\n")
                self.assertEqual(session.stdout.readline(), b"ready\n")
                self.assertLess(time.monotonic() - begin, 5)
            # It continues where it stopped. If much more than 60 are paused, macOS can take a while until it passes on
            # their data again.
            if count == 20:
                found = bytearray()
                while len(found) < 20_000_000:
                    found += clients[0].recv(1 << 20)
                self.assertEqual(set(found), set(b"endless\n"))
        begin = time.monotonic()
        session.terminate()
        session.communicate(timeout=TIMEOUT)
        self.assertLess(time.monotonic() - begin, 5)

    def test_a_program_in_the_vm_sees_the_end(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve(
            """
            serve "$1" TCP4
            echo ready; read -r _
            pgrep -x yes > /dev/null || echo it does not run
            echo ready; read -r _
            for _ in $(seq 500); do pgrep -x yes > /dev/null || break; sleep 0.01; done
            pgrep -x yes || true
            """,
            port,
        )
        client = self.connect(port)
        client.sendall(b"endless\n")
        client.recv(100)
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        client.close()
        session.stdin.write(b"\n")
        session.stdin.flush()
        self.assertEqual(session.stdout.readline(), b"ready\n")
        self.end(session)

    def test_a_long_connection(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve('serve "$1" TCP4', port)
        client = self.connect(port)
        client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        client.sendall(b"echo\n")
        for pause in 0, 1, 3:
            time.sleep(pause)
            begin = time.monotonic()
            for number in range(200):
                message = b"%03d" % number
                client.sendall(message)
                self.assertEqual(client.recv(100), message)
            # Small messages do not wait for others.
            self.assertLess(time.monotonic() - begin, 4)
        client.shutdown(socket.SHUT_WR)
        self.assertEqual(self.read(client), b"")
        self.end(session)

    def test_many_connections(self):
        (port,) = self.free(1)
        self.configure(port)
        here = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(here.close)
        session = self.serve(
            """
            serve "$1" TCP4
            echo ready; read -r _
            curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY" "http://localhost:$2/"
            """,
            port,
            here.getsockname()[1],
        )
        data = os.urandom(5000)
        # 200 have a place, and the others wait. macOS lets only 128 wait, and resets further ones.
        with ThreadPoolExecutor(300) as pool:
            answers = pool.map(lambda _: self.ask(port, "echo", data), range(300))
            self.assertEqual({answer == data for answer in answers}, {True})

        # All places are taken, which does not affect the network of the VM.
        clients = [self.connect(port) for _ in range(200)]
        for client in clients:
            client.sendall(b"echo\nhi")
        for client in clients:
            self.assertEqual(client.recv(100), b"hi")
        further = self.connect(port)
        further.sendall(b"echo\nhi")
        further.settimeout(0.5)
        with self.assertRaises(TimeoutError):
            further.recv(100)
        session.stdin.write(b"\n")
        session.stdin.flush()
        here.settimeout(TIMEOUT)
        with here.accept()[0] as client:
            client.recv(1000)
            client.sendall(b"HTTP/1.0 200 OK\r\n\r\nfrom the host\n")
        self.assertEqual(session.stdout.readline(), b"from the host\n")
        self.assertEqual(session.stdout.readline(), b"ready\n")
        clients.pop().close()
        further.settimeout(TIMEOUT)
        self.assertEqual(further.recv(100), b"hi")
        begin = time.monotonic()
        self.end(session)
        self.assertLess(time.monotonic() - begin, 5)

    def test_few_open_files(self):
        (port,) = self.free(1)
        self.configure(port)
        host = socket.create_server(("127.0.0.1", 0), backlog=128)
        self.addCleanup(host.close)
        host.settimeout(TIMEOUT)
        script = f"""{self.SERVER}
            serve "$1" TCP4
            # More than there can be at once
            for _ in $(seq 150); do
                socat -u "PROXY:127.0.0.1:localhost:$2,proxyport=1080" - \\
                    < /dev/null > /dev/null 2>&1 &
            done
            echo ready; read -r _
        """
        limit = (1024, 1024)
        session = start(
            *("shell", "-c", script, "sh", str(port), str(host.getsockname()[1])),
            cwd=self.main,
            env=self.variables(),
            preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_NOFILE, limit),
        )
        self.assertEqual(session.stdout.readline(), b"ready\n")
        for _ in range(50):
            self.addCleanup(host.accept()[0].close)
        # The other direction has places of its own.
        clients = [self.connect(port) for _ in range(30)]
        for client in clients[:10]:
            client.sendall(b"echo\nhi")
            self.assertEqual(client.recv(2, socket.MSG_WAITALL), b"hi")
        self.assertEqual(self.list_with_ports()[0][3], str(port))
        begin = time.monotonic()
        self.end(session)
        self.assertLess(time.monotonic() - begin, 10)

    def test_each_session_has_its_own_server(self):
        (port,) = self.free(1)
        self.configure(port)
        script = 'echo "$2" > /tmp/name; serve "$1" TCP4'
        sessions = [self.serve(script, port, name) for name in ("first", "second")]
        ports = {row[0]: row[3] for row in self.list_with_ports()}
        other = int(ports["main-2"].split(":")[0])
        self.assertEqual(self.ask(port, "name"), b"first\n")
        self.assertEqual(self.ask(other, "name"), b"second\n")
        # The first is gone without a word, and the second is not affected.
        sessions[0].kill()
        sessions[0].wait()
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT)
        self.assertEqual(self.ask(other, "name"), b"second\n")
        # The next one gets the port. It stops the VM of the first.
        third = self.serve(script, port, "third")
        self.assertEqual(self.ask(port, "name"), b"third\n")
        self.assertEqual(self.ask(other, "name"), b"second\n")
        sessions[0].communicate(timeout=TIMEOUT)
        self.end(third)
        self.end(sessions[1])

    def test_the_vm_cannot_use_it(self):
        (port,) = self.free(1)
        self.configure(port)
        session = self.serve(
            """
            serve "$1" TCP4
            for number in $(seq 0 9) 4294967295; do
                ! sudo socat -T 1 -u /dev/null "VSOCK-CONNECT:$number:1081" 2> /dev/null ||
                    echo "reached $number"
            done
            sudo find / -xdev -name "ctl.sock" -o -xdev -name "fwd.sock" -o -xdev -name "tun.sock"
            # Nobody has asked for these tunnels, so the host closes them. Some have a secret, others wait.
            tunnels=()
            for number in $(seq 300); do
                if ((number % 2)); then head -c 100 /dev/urandom; fi |
                    sudo timeout 20 socat -t 20 - VSOCK-CONNECT:2:1082 > /tmp/tunnel 2> /dev/null &
                tunnels+=($!)
            done
            begin=$SECONDS
            wait "${tunnels[@]}"
            ((SECONDS - begin < 15)) || echo "they stay open"
            cat /tmp/tunnel
            echo ready; read -r _
            # Something else takes the place of the program.
            sudo systemctl stop hotdesk-ports.socket hotdesk-ports.service
            sudo socat VSOCK-LISTEN:1081,fork,reuseaddr "$2" < /dev/null > /dev/null 2>&1 &
            sleep 0.5
            echo ready; read -r _
            # It says that there is a tunnel, but there is none.
            sudo pkill -x socat
            sudo socat VSOCK-LISTEN:1081,fork,reuseaddr "$3" < /dev/null > /dev/null 2>&1 &
            sleep 0.5
            """,
            port,
            "SYSTEM:cat /dev/zero",
            "SYSTEM:printf '\\\\001'; sleep 60",
        )
        self.assertEqual(self.ask(port, "echo", b"hi"), b"hi")
        for _ in range(2):
            session.stdin.write(b"\n")
            session.stdin.flush()
            self.assertEqual(session.stdout.readline(), b"ready\n")
            for _ in range(3):
                with self.assertRaises(ConnectionResetError):
                    self.connect(port).recv(100)
        ports = [row[3] for row in self.list_with_ports()]
        self.assertEqual(ports, [str(port)])
        self.end(session)


class Websites(ServerTest):
    """Servers in the VM that a browser uses."""

    # Answers one request.
    WEBSITE = """
        cat > /tmp/website <<'END'
#!/bin/bash
read -r method path _
while read -r line && [ "$line" != $'\\r' ]; do
    case $line in Host:*) host=$line ;; esac
done
answer() { printf 'HTTP/1.1 %s\\r\\n\\r\\n' "$1"; }
case $path in
    /upgrade) answer "101 Switching Protocols"; exec cat ;;
    /events) answer "200 OK"; for i in $(seq 1000); do echo "data: $i"; sleep 0.1; done ;;
    /large) answer "200 OK"; exec head -c 300000000 /dev/zero ;;
    *) answer "200 OK"; echo "$(cat /tmp/name) got $host" ;;
esac
END
        chmod +x /tmp/website
        website() {
            socat "TCP4-LISTEN:$1,fork,reuseaddr,backlog=1000" EXEC:/tmp/website,nofork \\
                < /dev/null > /dev/null 2>&1 &
            until ss -Hltn "sport = :$1" | grep -q .; do sleep 0.01; done
        }
    """

    def website(self, name, port):
        """A session with this name whose server says the name. Returns it with its port on this computer."""
        script = f"{self.WEBSITE}\necho {name} > /tmp/name\nwebsite {port}"
        session = self.serve(script, options=("--name", name))
        ports = {row[0]: row[3] for row in self.list_with_ports()}
        return session, int(ports[name].split(":")[0])

    def request(self, port, path="/", host="localhost"):
        client = self.connect(port)
        client.sendall(f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
        return client

    def head(self, client):
        found = b""
        while not found.endswith(b"\r\n\r\n"):
            data = client.recv(1)
            self.assertNotEqual(data, b"", found)
            found += data
        return found.decode()

    def assert_answers(self, port, name, host="localhost"):
        # Otherwise, it would keep its place.
        with self.request(port, host=host) as client:
            answer = self.read(client).decode().split("\r\n\r\n")[1].strip()
        self.assertEqual(answer, f"{name} got Host: {host}:{port}")

    def test_two_sessions_with_the_same_port(self):
        (port,) = self.free(1)
        self.configure(port)
        first, one = self.website("first", port)
        second, other = self.website("second", port)
        self.assertEqual(one, port)
        self.assertNotEqual(other, port)
        ports = {"first": one, "second": other}
        for name, number in ports.items():
            address = f"http://{name}.localhost:{number}"
            self.assertEqual(self.addresses[name], address)
            # Every name arrives, and only the port decides who gets it.
            hosts = "first.localhost", "second.localhost", "api.localhost"
            for host in (*hosts, "app.example.test"):
                self.assert_answers(number, name, host)
            # curl knows what such a name means, like browsers.
            if curl := shutil.which("curl", path="/usr/bin"):
                command = [curl, "-sS", "--noproxy", "*", address]
                result = subprocess.run(
                    command, capture_output=True, check=True, env={}
                )
                self.assertTrue(result.stdout.startswith(name.encode()), result)

        # The port is free, and nobody else gets it by itself.
        self.end(first)
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT)
        self.assert_answers(other, "second")
        command = start(
            *("forward", "--vm", "second", f"{port}:{port}"), env=self.variables()
        )
        self.assertIn(f"localhost:{port}, and", command.line())
        for number in port, other:
            self.assert_answers(number, "second")
        self.end(second)
        command.communicate(timeout=TIMEOUT)
        third, number = self.website("third", port)
        self.assertEqual(number, port)
        self.end(third)

    def test_long_connections(self):
        (port,) = self.free(1)
        self.configure(port)
        session, _ = self.website("main", port)
        # Browsers open some in advance.
        early = self.connect(port)
        # As a WebSocket, in both directions
        client = self.request(port, "/upgrade")
        self.assertIn(" 101 ", self.head(client))
        for data in b"\x81\x05hello", os.urandom(1000):
            client.sendall(data)
            self.assertEqual(client.recv(len(data), socket.MSG_WAITALL), data)
        # Each event arrives at once. All of them would take much longer than the client waits.
        events = self.request(port, "/events")
        self.head(events)
        for number in range(1, 6):
            expected = f"data: {number}\n".encode()
            found = events.recv(len(expected), socket.MSG_WAITALL)
            self.assertEqual(found, expected)

        before = self.memory(session)
        large = self.request(port, "/large")
        self.head(large)
        # A slow start, so that data could pile up
        time.sleep(1)
        length = 0
        while data := large.recv(1 << 20):
            length += len(data)
        self.assertEqual(length, 300_000_000)
        self.assertLess(self.memory(session) - before, 30_000)
        early.sendall(b"GET / HTTP/1.1\r\n\r\n")
        self.assertIn(b"main got", self.read(early))
        client.sendall(b"still there")
        self.assertEqual(client.recv(11, socket.MSG_WAITALL), b"still there")
        self.end(session)
        with self.assertRaises(ConnectionResetError):
            self.read(client)

    def memory(self, session):
        """In KB"""
        # Only the one of the system may do that on a Mac.
        ps = "/bin/ps" if IS_MAC else "ps"
        command = [ps, "-o", "rss=", "-p", str(session.pid)]
        return int(subprocess.run(command, capture_output=True, check=True).stdout)

"""What a VM sees of the host, and which servers it reaches."""

import os
import queue
import shutil
import socket
import struct
import subprocess
import tempfile
import threading
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from harness.cases import Test, manual
from harness.hotdesk import environment, run
from harness.places import AGENT, HOME, ROOT


class Isolation(Test):
    def test_nothing_is_written_to_the_home_folder(self):
        # Only covers programs that find it through HOME. ssh asks the system instead, so this
        # does not show that it leaves the real ~/.ssh alone.
        run("shell", "-c", "true")
        self.assertEqual(list(HOME.iterdir()), [])

    def test_the_ssh_agent_is_not_used(self):
        # The VM accepts the login without a key, so ssh has no reason to ask for one. This
        # notices if the agent is passed on to the VM.
        run("shell", "-c", "timeout 5 ssh-add -l")
        # A connection would wait here, even after its other end was closed.
        with self.assertRaises(BlockingIOError):
            AGENT.accept()

    def test_nothing_of_the_host_is_visible(self):
        environment_in_vm = run("shell", "-c", "cd; unset OLDPWD; env").stdout.decode()
        self.assertNotIn(str(ROOT), environment_in_vm)
        self.assertNotIn("SSH_AUTH_SOCK", environment_in_vm)
        # No network card, only the way to the proxy
        devices = run("shell", "-c", "ls /sys/class/net").stdout
        self.assertEqual(devices, b"lo\ntun0\n")


class Network(Test):
    """The servers are on the host, and only listen on its own local address."""

    # Asks the DNS for the address of a name, without /etc/hosts and without understanding the name.
    LOOKUP = r"""
        lookup() {
            perl -MIO::Socket::INET -e '
                my $s = IO::Socket::INET->new(Proto => "udp", PeerAddr => "198.51.100.2:53") or die;
                my $name = join "", map { pack "C/a*", $_ } split /\./, $ARGV[0];
                print $s pack("n6", 1, 256, 1, 0, 0, 0) . "$name\0" . pack("n2", 1, 1);
                alarm 10;
                sysread $s, my $answer, 512;
                # One answer, at the end
                print join(".", unpack "C4", substr $answer, -4), "\n"
                    if unpack("x6 n", $answer) == 1' "$1"
        }
    """
    # Programs that do not know the proxy also have to reach servers on the host. "localhost" always
    # is the VM, but the host takes "127.1" for its own address, and for the VM's DNS it is a name.
    # $ip becomes the address that the VM has invented for it.
    TUNNEL = f"""{LOOKUP}
        ip=$(lookup 127.1)
    """
    # curl would not use the proxy for this name.
    PROXY = 'curl -sS --noproxy "" --proxytunnel --proxy "$HTTPS_PROXY"'

    # Connects to an address, sends "hello", stops sending, and prints the answer. With a port as the
    # second argument, the address is that of the proxy, and the port belongs to a server on the host.
    HALF_CLOSE = """
        use IO::Socket::INET;
        my ($address, $port) = @ARGV;
        my $s = IO::Socket::INET->new($address) or die "connect: $@";
        if ($port) {
            print $s "CONNECT localhost:$port HTTP/1.1\r\n\r\n"; $s->flush;
            while (<$s>) { last if /^\r/ }
        }
        print $s "hello"; $s->flush; $s->shutdown(1);
        print while <$s>;
    """

    @classmethod
    def setUpClass(cls):
        # Prepares the disk, which hotdesk mentions.
        run("shell", "-c", "true")

    def script(self, script, *arguments, env=None):
        command = ["shell", "-ec", script, "sh", *map(str, arguments)]
        result = run(*command, env=env)
        self.assertEqual(result.returncode, 0, (result.stdout, result.stderr))
        return result.stdout.decode()

    def server(self, handle):
        """Handles each connection in a thread, and returns the port."""
        listener = socket.create_server(("127.0.0.1", 0), backlog=128)
        self.addCleanup(listener.close)

        def accept():
            while True:
                try:
                    connection = listener.accept()[0]
                except OSError:
                    return
                threading.Thread(target=handle, args=(connection,), daemon=True).start()

        threading.Thread(target=accept, daemon=True).start()
        return listener.getsockname()[1]

    def files(self, folder):
        """Serves a folder over HTTP. The end of the connection is the end of a file."""

        class Handler(SimpleHTTPRequestHandler):
            def log_message(self, *_):
                pass

        class Server(ThreadingHTTPServer):
            # Otherwise, only 5 connections can wait.
            request_queue_size = 128

        server = Server(("127.0.0.1", 0), partial(Handler, directory=folder))
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server.server_port

    def folder(self):
        folder = Path(tempfile.mkdtemp(dir=ROOT))
        self.addCleanup(shutil.rmtree, folder)
        (folder / "file").write_text("from the host\n")
        return folder

    def test_programs_with_and_without_support_for_the_proxy(self):
        port = self.files(self.folder())
        # The first command already needs the network.
        output = self.script(
            f"""{self.TUNNEL}
            curl -sS "http://$ip:$1/file"
            sudo curl -sS "http://$ip:$1/file"
            {self.PROXY} "http://localhost:$1/file"
            {self.PROXY} "http://127.0.0.1:$1/file"
            """,
            port,
        )
        self.assertEqual(output, "from the host\n" * 4)

    def test_git_ssh_and_nix(self):
        folder = self.folder()
        env = environment()
        git = partial(subprocess.run, check=True, env=env, capture_output=True)
        git(["git", "init", "-q", "-b", "main", folder / "work"])
        (folder / "work/file").write_text("from a repository\n")
        git(["git", "-C", folder / "work", "add", "."])
        git(["git", "-C", folder / "work", "commit", "-q", "-m", "x"])
        git(["git", "clone", "-q", "--bare", folder / "work", folder / "bare"])
        git(["git", "-C", folder / "bare", "update-server-info"])
        port = self.files(folder)

        greetings = []

        def greet(connection):
            connection.sendall(b"SSH-2.0-test\r\n")
            greetings.append(connection.recv(8))
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            cd
            git clone -q "http://$ip:$1/bare" clone
            cat clone/file
            ssh -o BatchMode=yes -p "$2" "$ip" 2> /dev/null || true
            # The daemon loads it.
            hash=$(printf 'from the host\\n' | sha256sum | cut -d ' ' -f 1)
            cat "$(nix-build --no-out-link -E "import <nix/fetchurl.nix> {{
                url = \\"http://$ip:$1/file\\"; sha256 = \\"$hash\\"; }}" 2> /dev/null)"
            """,
            port,
            self.server(greet),
        )
        self.assertEqual(output, "from a repository\nfrom the host\n")
        self.assertEqual(greetings, [b"SSH-2.0-"])

    def test_reasons_for_failures(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            unused = server.getsockname()[1]
        output = self.script(
            """
            for host in "localhost:$1" does-not-exist.invalid:1; do
                printf 'CONNECT %s HTTP/1.1\\r\\n\\r\\n' "$host" |
                    socat -t 30 - TCP:127.0.0.1:1080 | head -1
            done
            """,
            unused,
        )
        refused, unknown = output.splitlines()
        self.assertRegex(refused, "^HTTP/1.1 502 .*refused")
        self.assertRegex(unknown, "^HTTP/1.1 502 .*lookup")

    def test_each_side_can_finish_first(self):
        def answer_late(connection):
            data = b""
            while part := connection.recv(100):
                data += part
            time.sleep(2)
            connection.sendall(data + b" to you\n")
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            perl -e "$1" "$ip:$2"
            perl -e "$1" 127.0.0.1:1080 "$2"
            """,
            self.HALF_CLOSE,
            self.server(answer_late),
        )
        self.assertEqual(output, "hello to you\n" * 2)

    # Connects like HALF_CLOSE. Sends its input and stops sending. At the same time, it prints what comes
    # back until the other side has finished too. It never gives up.
    PIPE = r"""
        use IO::Socket::INET;
        my ($address, $port) = @ARGV;
        my $s = IO::Socket::INET->new($address) or die "connect: $@";
        if ($port) {
            syswrite $s, "CONNECT localhost:$port HTTP/1.1\r\n\r\n";
            my $header = "";
            until ($header =~ /\r\n\r\n/) { sysread $s, $header, 1, length $header or die }
        }
        sub copy {
            my ($from, $to) = @_;
            while (sysread $from, my $data, 65536) { print $to $data or die "write: $!" }
            $to->flush;
        }
        if (my $child = fork) { copy(*STDIN, $s); $s->shutdown(1); waitpid $child, 0; exit $? >> 8 }
        copy($s, *STDOUT);
    """

    @manual(
        "a change in how the proxy or the tunnel passes on data, or a new hypervisor"
    )
    def test_much_data_in_both_directions(self):
        delays = []

        def echo(connection):
            last = time.monotonic()
            while part := connection.recv(1 << 16):
                connection.sendall(part)
                last = time.monotonic()
            delays.append(time.monotonic() - last)
            connection.close()

        data = os.urandom(50_000_000)
        port = self.server(echo)
        for command in (
            f'{self.TUNNEL} perl -e "$1" "$ip:$2"',
            'perl -e "$1" 127.0.0.1:1080 "$2"',
        ):
            with self.subTest(command):
                arguments = ["-ec", command, "sh", self.PIPE, str(port)]
                result = run("shell", *arguments, stdin=data)
                self.assertEqual(result.stderr, b"")
                self.assertTrue(result.stdout == data)
        # The end must not wait for a timeout anywhere.
        self.assertEqual([delay for delay in delays if delay > 2], [])

    def test_the_end_of_an_upload_arrives(self):
        """macOS can forget it if data is still on the way. The answer depends on it."""

        def count(connection):
            size = 0
            while part := connection.recv(1 << 16):
                size += len(part)
            connection.sendall(b"%d\n" % size)
            connection.close()

        sizes = [1, 20_000, 100_000, 1_000_000, 20_000_000]
        output = self.script(
            f"""{self.TUNNEL}
            for size in {" ".join(map(str, sizes))}; do
                head -c "$size" /dev/zero | timeout 5 perl -e "$1" "$ip:$2"
                head -c "$size" /dev/zero | timeout 5 perl -e "$1" 127.0.0.1:1080 "$2"
            done
            """,
            self.PIPE,
            self.server(count),
        )
        self.assertEqual(output, "".join(f"{size}\n" * 2 for size in sizes))

    # Connects to servers on the host through the proxy.
    CONNECT = r"""
        use IO::Socket::INET;
        $| = 1;
        sub connection {
            my $s = IO::Socket::INET->new("127.0.0.1:1080") or die "connect: $@";
            syswrite $s, "CONNECT localhost:$_[0] HTTP/1.1\r\n\r\n";
            my $header = "";
            until ($header =~ /\r\n\r\n/) { sysread $s, $header, 1, length $header or die }
            $s
        }
    """

    def test_everything_arrives_after_the_other_side_has_finished(self):
        """The last one to send closes the connection at once. macOS can drop what is still on the way."""

        # They run at the same time, so a small upload can overtake a large one.
        sizes = sorted([1, 20_000, 1_000_000, 20_000_000] * 5)
        uploads = queue.Queue()

        def count(connection):
            connection.shutdown(socket.SHUT_WR)
            size = 0
            while part := connection.recv(1 << 16):
                size += len(part)
            uploads.put(size)
            connection.close()

        def send(connection):
            size = b""
            while part := connection.recv(100):
                size += part
            connection.sendall(bytes(int(size)))
            connection.close()

        upload = r"""
            my ($port, @sizes) = @ARGV;
            for my $size (@sizes) {
                my $s = connection($port);
                sysread $s, my $data, 1 and die "not the end";
                print $s "x" x $size or die "write: $!";
                close $s or die "close: $!";
            }
        """
        download = r"""
            my ($port, @sizes) = @ARGV;
            for my $size (@sizes) {
                my $s = connection($port);
                syswrite $s, $size;
                $s->shutdown(1);
                # Until the server has finished
                select undef, undef, undef, 0.1;
                my ($sum, $length) = 0;
                $sum += $length while $length = sysread $s, my $data, 65536;
                print defined $length ? "$sum\n" : "$sum and $!\n";
            }
        """
        run_perl = 'perl -e "$@"'
        self.script(run_perl, self.CONNECT + upload, self.server(count), *sizes)
        self.assertEqual(sorted(uploads.get(timeout=30) for _ in sizes), sizes)
        output = self.script(
            run_perl, self.CONNECT + download, self.server(send), *sizes
        )
        self.assertEqual(output.split("\n"), [*map(str, sizes), ""])

    def test_a_connection_that_is_cut_off_does_not_look_complete(self):
        """The program that passes on connections crashes, more often than systemd allows by default."""
        ends = queue.Queue()

        def receive(connection):
            connection.sendall(b"some")
            try:
                while connection.recv(100):
                    pass
                ends.put("complete")
            except ConnectionResetError:
                ends.put("reset")
            connection.close()

        crash = r"""
            for (1 .. 12) {
                my $s = connection($ARGV[0]);
                sysread $s, my $data, 4;
                syswrite $s, "some";
                my @old = split " ", `pgrep -f ^/usr/lib/hotdesk/bridge`;
                system "sudo", "pkill", "-9", "-f", "^/usr/lib/hotdesk/bridge" and die;
                # pkill does not wait for the end. Until then, the old one can still accept the next connection.
                select undef, undef, undef, 0.01 while grep { -e "/proc/$_" } @old;
            }
        """
        output = self.script(
            f"""perl -e "$1" "$2"
            {self.PROXY} "http://127.0.0.1:$3/file"
            """,
            self.CONNECT + crash,
            self.server(receive),
            self.files(self.folder()),
        )
        self.assertEqual(output, "from the host\n")
        self.assertEqual([ends.get(timeout=30) for _ in range(12)], ["reset"] * 12)

    def test_a_server_that_is_gone_ends_an_upload(self):
        def reset(connection):
            connection.recv(100_000)
            linger = struct.pack("ii", 1, 0)
            connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, linger)
            connection.close()

        output = self.script(
            f"""{self.TUNNEL}
            for address in "$ip:$2" 127.0.0.1:1080; do
                perl -e "$1" "$address" "$2" < /dev/zero 2> /dev/null || echo failed &
            done
            wait
            """,
            self.PIPE,
            self.server(reset),
        )
        self.assertEqual(output, "failed\nfailed\n")

    @manual(
        "a change of how the proxy or the tunnel accepts and limits connections, or a new hypervisor"
    )
    def test_too_many_connections_and_nonsense(self):
        # The second group goes around the limit in the VM. The session itself goes on, and once they
        # are gone, everything works again.
        output = self.script(
            f"""
            perl -e 'use IO::Socket::INET; use IO::Select;
                my @later = map {{ IO::Socket::INET->new("127.0.0.1:1080") or die "$_: $@" }} 1 .. 950;
                print $_ "GET / HTTP/1.1\\r\\n\\r\\n" for @later;
                sub answers {{ for (@_) {{ sysread $_, my $answer, 1 or die "no answer" }} }}
                # The host waits for the end of those that it has refused, so they still count.
                my @first = splice @later, 0, 900;
                answers(@first);
                print "open\\n";
                print "too many\\n" if IO::Select->new(@later)->can_read(0.5);
                @first = ();
                answers(@later)'
            {self.PROXY} "http://127.0.0.1:$1/file"
            for i in $(seq 1300); do
                socat -u VSOCK-CONNECT:2:1080 /dev/null 2> /dev/null &
            done
            sleep 3
            echo waiting
            kill $(jobs -p) 2> /dev/null || true
            wait
            for i in 1 2 3 4 5; do
                head -c 200000 /dev/urandom | socat - VSOCK-CONNECT:2:1080 > /dev/null 2>&1 || true
            done
            {self.PROXY} --retry 5 --retry-all-errors "http://127.0.0.1:$1/file"
            """,
            self.files(self.folder()),
        )
        self.assertEqual(output, "open\nfrom the host\nwaiting\nfrom the host\n")

    def test_nothing_else_is_reachable(self):
        output = self.script(
            """
            # Servers in the VM, without those for the tunnel itself
            ss -Hltn | awk '$4 !~ /^(198\\.51\\.100\\.1|\\[fdfe:)/ { print $4 }'
            sudo sh -c '
                for port in $(seq 1 1200) 2375 3000 5000 5432 8000 8080 9000; do
                    ! socat -T 1 -u /dev/null "VSOCK-CONNECT:2:$port" 2> /dev/null || echo "$port"
                done
                systemctl stop hotdesk-tunnel
                ! curl -s --noproxy "*" --connect-timeout 2 http://192.0.2.1 || echo reached'
            """
        )
        # The proxy, and where the host waits for connections to ports of the VM that it has asked for. It closes
        # all others, see PortsWithServers.test_the_vm_cannot_use_it.
        self.assertEqual(output, "127.0.0.1:1080\n1080\n1082\n")

    LOCAL = """
        perl -MIO::Socket::INET -e '
            my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0],
                Listen => 5, ReuseAddr => 1) or die;
            open my $ready, ">", "/tmp/ready";
            while (my $c = $s->accept) {
                <$c>; print $c "HTTP/1.0 200 OK\\r\\n\\r\\nfrom the VM\\n"; close $c }' "$1" &
        until [ -e /tmp/ready ]; do sleep 0.01; done
        curl -sS "http://localhost:$1/"
        curl -sS "http://hotdesk:$1/"
        getent hosts app.localhost || echo no address
        kill $!
        lookup localhost
    """

    def test_localhost_is_the_vm(self):
        port = self.files(self.folder())
        output = self.script(self.LOOKUP + self.LOCAL, port)
        self.assertEqual(output, "from the VM\nfrom the VM\nno address\n127.0.0.1\n")

    def test_an_early_answer_arrives(self):
        # The server closes the connection, although the client still sends and only reads later.
        def refuse(connection):
            connection.recv(1000)
            connection.sendall(b"x" * 50_000)
            connection.close()

        client = """
            my $s = IO::Socket::INET->new($ARGV[0]) or die "connect: $@";
            $SIG{PIPE} = "IGNORE";
            if ($ARGV[1]) {
                print $s "CONNECT localhost:$ARGV[1] HTTP/1.1\r\n\r\n"; $s->flush;
                while (<$s>) { last if /^\r/ }
            }
            for (1 .. 50) { print $s "y" x 100_000 or last }
            sleep 1;
            my $answer = join "", <$s>;
            print length $answer, "\n";
        """
        output = self.script(
            f"""{self.TUNNEL}
            perl -MIO::Socket::INET -e "$1" "$ip:$2"
            perl -MIO::Socket::INET -e "$1" 127.0.0.1:1080 "$2"
            """,
            client,
            self.server(refuse),
        )
        self.assertEqual(output, "50000\n" * 2)

    def test_a_proxy_of_the_host_is_not_used(self):
        port = self.files(self.folder())
        script = f'echo $https_proxy; {self.PROXY} "http://127.0.0.1:$1/file"'
        env = environment(HTTPS_PROXY="http://127.0.0.1:1", all_proxy="socks5://x")
        result = run("shell", "-ec", script, "sh", str(port), env=env)
        self.assertEqual(result.stdout, b"http://127.0.0.1:1080\nfrom the host\n")
        self.assertRegex(result.stderr, b"(HTTPS_PROXY|all_proxy) is not used")

    def test_connections_end_with_the_session(self):
        ended = threading.Event()

        def wait(connection):
            connection.sendall(b"connected\n")
            connection.recv(1)
            ended.set()

        script = f"""{self.TUNNEL}
            nohup socat "TCP4:$ip:$1" "OPEN:/tmp/out,creat" > /dev/null 2>&1 &
            until grep -s connected /tmp/out; do sleep 0.01; done
        """
        self.assertEqual(self.script(script, self.server(wait)), "connected\n")
        self.assertTrue(ended.wait(10))

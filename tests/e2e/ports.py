"""Ports of the VM on this computer. servers.py uses them."""

import errno
import signal
import socket
import threading
from contextlib import suppress

from harness.cases import SessionTest
from harness.hotdesk import TIMEOUT, run, runs, start, wait_until
from harness.system import IS_MAC, free_ports, own_address
from harness.terminal import Terminal


class Ports(SessionTest):
    """Ports of the VM on this computer."""

    def free(self):
        """A port that nothing uses."""
        return free_ports(1)[0]

    def takes(self, address, port=0):
        """A program of the user that has this address. Returns it with its port."""
        family = socket.AF_INET6 if ":" in address else socket.AF_INET
        if IS_MAC and address in ("0.0.0.0", "::"):
            # It does not listen, because macOS could ask the user about that. The port is taken anyway.
            server = socket.socket(family)
            self.addCleanup(server.close)
            server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            server.bind((address, port))
        else:
            server = socket.create_server((address, port), family=family)
            self.addCleanup(server.close)
        return server, server.getsockname()[1]

    def is_open(self, port):
        """Whether somebody listens, on both addresses or on none."""
        found = set()
        for address in "127.0.0.1", "::1":
            try:
                socket.create_connection((address, port), timeout=TIMEOUT).close()
                found.add(True)
            except ConnectionRefusedError:
                found.add(False)
        self.assertEqual(len(found), 1)
        return found.pop()

    def forward(self, *arguments, cwd=None):
        """Starts the command, and returns it with what it says at first."""
        process = start(
            "forward", *arguments, cwd=cwd or self.main, env=self.variables()
        )
        return process, process.line()

    def refused(self, *arguments, cwd=None):
        """What the command says that does not succeed."""
        result = run("forward", *arguments, cwd=cwd or self.main, env=self.variables())
        self.assertEqual((result.returncode, result.stdout), (1, b""))
        return result.stderr.decode()

    def ports(self):
        """What the list says about the ports of each session."""
        return {row[0]: row[3] for row in self.list_with_ports()}

    def test_ports_in_the_configuration(self):
        port, off = self.free(), self.free()
        self.global_file.write_text(f"[ports]\nweb = {port}\noff = {off}")
        self.file.write_text(f"[ports]\noff = false\nagain = {port}")
        shown = run("config", cwd=self.main, env=self.variables()).stdout.decode()
        self.assertIn(f"web = {port}  # {self.global_file}\n", shown)
        self.assertIn(f"off = false  # {self.file}\n", shown)
        self.assertFalse(self.is_open(port))

        first = self.begin()
        self.assertEqual(self.ports(), {"main": str(port)})
        self.assertTrue(self.is_open(port))
        self.assertFalse(self.is_open(off))
        # Not under the address that other computers use
        if address := own_address():
            # macOS does not answer at all.
            with self.assertRaises((ConnectionRefusedError, TimeoutError)):
                socket.create_connection((address, port), timeout=2).close()
        # The next one cannot have the same.
        second = self.begin()
        other = self.ports()["main-2"]
        self.assertRegex(other, rf"^\d+:{port}$")
        other = int(other.split(":")[0])
        self.assertTrue(self.is_open(other))
        ((status, text),) = self.sessions_in_doctor("ports")
        self.assertEqual(status, "info")
        self.assertRegex(text, rf"^port {port} .* is used by the session 'main'\. ")

        output, errors = second.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((second.returncode, output), (0, b""))
        self.assertEqual(
            errors.decode(),
            f"hotdesk: port {port} of this computer is not available, "
            f"so port {port} of the VM is available as "
            f"localhost:{other}, and for browsers as http://main-2.localhost:{other}. "
            "'hotdesk list' shows the ports of all sessions\n",
        )
        self.assertFalse(self.is_open(other))
        self.assertTrue(self.is_open(port))
        _, errors = first.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual((first.returncode, errors), (0, b""))
        self.assertFalse(self.is_open(port))

    def test_programs_of_the_user_keep_their_ports(self):
        for address in "127.0.0.1", "::1", "0.0.0.0", "::":
            with self.subTest(address):
                server, port = self.takes(address)
                self.file.write_text(f"[ports]\nweb = {port}")
                ((status, text),) = self.sessions_in_doctor("ports")
                self.assertEqual(status, "info")
                self.assertIn("is used by another program", text)
                session = self.begin()
                self.assertNotEqual(self.ports()["main"], str(port))
                message = f"hotdesk: port {port} is in use on this computer\n"
                self.assertEqual(self.refused(f"{port}:1"), message)
                self.end(session)
                server.close()
        # Also a program that starts later cannot get half of a port.
        self.file.write_text(f"[ports]\nweb = {port}")
        session = self.begin()
        self.assertEqual(self.ports()["main"], str(port))
        for address in "127.0.0.1", "::1", "0.0.0.0", "::":
            with self.subTest(later=address), self.assertRaises(OSError) as caught:
                self.takes(address, port)
            self.assertEqual(caught.exception.errno, errno.EADDRINUSE)
        self.end(session)
        self.takes("0.0.0.0", port)

    def needs_rights(self):
        with suppress(PermissionError):
            socket.create_server(("127.0.0.1", 81)).close()
            self.skipTest("this computer allows it")

    def test_a_port_that_needs_rights(self):
        self.needs_rights()
        self.file.write_text("[ports]\nweb = 81")
        ((status, text),) = self.sessions_in_doctor("ports")
        self.assertEqual(status, "info")
        self.assertIn("needs special rights", text)
        session = self.begin()
        found = self.ports()["main"]
        self.assertRegex(found, r"^\d+:81$")
        other = found.split(":")[0]
        self.assertTrue(self.is_open(int(other)))
        self.assertIn("'hotdesk forward 8081:3000'", self.refused("81:3000"))
        # It fails before anything is open.
        message = self.refused("0.0.0.0:81:3000")
        self.assertIn("'hotdesk forward 0.0.0.0:8081:3000'", message)
        _, errors = session.communicate(b"\n", timeout=TIMEOUT)
        self.assertEqual(session.returncode, 0)
        self.assertEqual(
            errors.decode(),
            "hotdesk: port 81 of this computer is in use, or needs special rights, so port 81 of the VM is available as "
            f"localhost:{other}, and for browsers as http://main.localhost:{other}. "
            "'hotdesk list' shows the ports of all sessions\n",
        )

    def test_forward_until_ctrl_c(self):
        # Otherwise, each folder is a project of its own.
        self.git("init", cwd=self.main)
        session = self.begin()
        port = self.free()
        command, text = self.forward(str(port), cwd=self.folder("dev/main/deep/in it"))
        self.assertEqual(
            text,
            f"hotdesk: port {port} of the session 'main' is available as localhost:{port}, "
            f"and for browsers as http://main.localhost:{port}. Ctrl-C ends this\n",
        )
        self.assertTrue(self.is_open(port))
        self.assertEqual(self.ports(), {"main": str(port)})
        # Once more changes nothing, also when only one of them is left.
        again, same = self.forward(str(port))
        self.assertEqual(same, text)
        self.assertEqual(self.ports(), {"main": str(port)})
        again.send_signal(signal.SIGINT)
        again.communicate(timeout=TIMEOUT)
        self.assertTrue(self.is_open(port))

        command.send_signal(signal.SIGINT)
        command.communicate(timeout=TIMEOUT)
        self.assertEqual(command.returncode, -signal.SIGINT)
        wait_until(lambda: self.ports() == {"main": "-"}, "still open")
        self.assertFalse(self.is_open(port))
        # Also if nothing can end in an orderly way
        command, text = self.forward(f"{port}:80")
        address = f"http://main.localhost:{port}"
        self.assertIn(
            f" as localhost:{port}, and for browsers as {address}. Ctrl-C", text
        )
        self.assertEqual(self.ports(), {"main": f"{port}:80"})
        command.kill()
        command.communicate(timeout=TIMEOUT)
        wait_until(lambda: self.ports() == {"main": "-"}, "still open")
        self.end(session)

    def test_forward_ends_with_the_session(self):
        for end in self.end, lambda session: (session.kill(), session.communicate()):
            session = self.begin()
            port = self.free()
            command, _ = self.forward(str(port))
            end(session)
            output, errors = command.communicate(timeout=TIMEOUT)
            self.assertEqual((command.returncode, output), (0, b""))
            self.assertIn(b"hotdesk: the session '", errors)
            self.assertIn(b"' has ended\n", errors)
            self.assertFalse(self.is_open(port))
        self.end(self.begin())

    def test_forward_needs_one_session(self):
        port = str(self.free())
        other = self.folder("other")
        self.assertRegex(
            self.refused(port), "^hotdesk: no session of .*/main is running"
        )
        self.assertIn("no other one runs either", self.refused("--vm", "main", port))
        first, second = self.begin(), self.begin()
        self.assertEqual(
            self.refused(port),
            "hotdesk: several sessions of this project are running, and --vm chooses one of them: "
            "main, main-2\n",
        )
        self.assertRegex(
            self.refused(port, cwd=other), "^hotdesk: no session of .*/other is running"
        )
        self.assertEqual(
            self.refused("--vm", "wrong", port),
            "hotdesk: there is no session 'wrong'. Running are: main, main-2\n",
        )
        command, text = self.forward("--vm", "main-2", port, cwd=other)
        self.assertIn("of the session 'main-2'", text)
        self.assertEqual(self.ports(), {"main": "-", "main-2": port})
        # The other one gets another one.
        next_one, text = self.forward(port, "--vm", "main")
        found = self.ports()["main"]
        self.assertRegex(found, rf"^\d+:{port}$")
        address = f"http://main.localhost:{found.split(':')[0]}"
        self.assertIn(
            f", not as localhost:{port}, which the session 'main-2' uses, "
            f"and for browsers as {address}. ",
            text,
        )
        for process in command, next_one:
            process.terminate()
            process.communicate(timeout=TIMEOUT)

        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "cache": self.cache,
        }
        with Terminal("forward", port, cwd=self.main, **variables) as terminal:
            terminal.expect("Which one?\n  1  main\n  2  main-2\nNumber:")
            terminal.send("2\r")
            terminal.expect("of the session 'main-2'")
            # With the line break, which the screen does not show. Otherwise, the end lands in the same line.
            message = b"Ctrl-C ends this\r\n"
            terminal.wait_for(lambda: message in terminal.raw, "no line break")
            terminal.send("\x03")
            terminal.expect_end(130)
        self.end(first)
        self.end(second)

    def test_a_session_that_ends_during_the_question(self):
        first, second = self.begin(), self.begin()
        folders = sorted(runs(self.cache))
        variables = {
            "HOME": self.home,
            "HOTDESK_PROJECT_CONFIG": self.file,
            "cache": self.cache,
        }
        port = str(self.free())
        with Terminal("forward", port, cwd=self.main, **variables) as terminal:
            terminal.expect("Which one?\n  1  main\n  2  main-2\nNumber:")
            self.end(first)
            # Another project gets the same name, and the folder of the first one.
            other = self.begin("--name", "main", cwd=self.folder("other"))
            self.assertEqual(sorted(runs(self.cache)), folders)
            terminal.send("1\r")
            terminal.expect("the session 'main' has ended")
            terminal.expect_end(1)
        self.assertEqual(self.ports(), {"main": "-", "main-2": "-"})
        self.end(second)
        self.end(other)

    def test_an_address_needs_the_command(self):
        """The warning, the list and what is refused. Nothing listens in the VM."""
        port = str(self.free())
        session = self.begin()
        for wrong in f"0.0.0.0:{port}", f"[::]:{port}:{port}", f"a.org:{port}:{port}":
            result = run("forward", wrong, cwd=self.main, env=self.variables())
            self.assertEqual((result.returncode, result.stdout), (2, b""), wrong)
        # Nobody has this address, which is only for documentation.
        self.assertEqual(
            self.refused(f"192.0.2.1:{port}:{port}"),
            "hotdesk: this computer does not have the address 192.0.2.1\n",
        )
        self.assertFalse(self.is_open(port))

        # These mean the same, so there is no warning.
        for address in "localhost", "127.0.0.1":
            command, text = self.forward(f"{address}:{port}:{port}")
            self.assertIn(f"is available as localhost:{port}, ", text)
            self.assertEqual(self.ports(), {"main": port})
            # It stays as it is, whoever else asks.
            message = self.refused(f"0.0.0.0:{port}:{port}")
            self.assertIn("only for this computer", message)
            self.assertRegex(
                message, rf"'hotdesk forward 0\.0\.0\.0:\d+:{port}' chooses"
            )
            self.assertEqual(self.ports(), {"main": port})
            command.terminate()
            command.communicate(timeout=TIMEOUT)
            wait_until(lambda: self.ports() == {"main": "-"}, "still open")

        with self.subTest("open to the network"):
            self.needs_the_network()
            wide = f"0.0.0.0:{port}:{port}"
            command, text = self.forward(wide)
            self.assertEqual(
                text,
                "hotdesk: anyone on the network can use this server in the VM now, "
                f"with port {port} on all IPv4 addresses of this computer\n",
            )
            self.assertIn(f"is available as localhost:{port}, ", command.line())
            self.assertEqual(self.ports(), {"main": wide})
            message = self.refused(f"{port}:{port}")
            self.assertIn("under the address 0.0.0.0", message)
            command.terminate()
            command.communicate(timeout=TIMEOUT)
            wait_until(lambda: self.ports() == {"main": "-"}, "still open")
            self.assertFalse(self.is_open(port))
        self.end(session)

        self.file.write_text(f'[ports]\nweb = "0.0.0.0:{port}:{port}"')
        result = run("shell", "-c", "true", cwd=self.main, env=self.variables())
        self.assertEqual(result.returncode, 1)
        self.assertFalse(self.is_open(port))

    def test_a_session_that_does_not_answer(self):
        session = self.begin()
        session.send_signal(signal.SIGSTOP)
        try:
            self.assertEqual(self.ports(), {"main": "?"})
            self.assertEqual(
                self.refused("3000"), "hotdesk: the session 'main' does not answer\n"
            )
            who = f"the session 'main' in {self.main} runs, but does not answer"
            self.assert_starts(self.sessions_in_doctor(), [("warning", who)])
        finally:
            session.send_signal(signal.SIGCONT)
        self.assertEqual(self.ports(), {"main": "-"})
        self.end(session)

    def test_a_session_of_another_version(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        control = run_folder / "ctl.sock"
        control.unlink()
        self.assertEqual(self.ports(), {"main": "-"})
        self.assertIn("it runs with an older hotdesk", self.refused("3000"))
        self.assertEqual(self.sessions_in_doctor(), [])

        def answer(server):
            for _ in range(3):
                client = server.accept()[0]
                client.makefile("r").readline()
                client.sendall(b'{"version":2,"something":"else"}\n')
                client.close()

        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(control))
            server.listen()
            thread = threading.Thread(target=answer, args=(server,))
            thread.start()
            self.assertEqual(self.ports(), {"main": "?"})
            self.assertIn("another version of hotdesk", self.refused("3000"))
            self.assertEqual(self.sessions_in_doctor(), [])
            thread.join(TIMEOUT)
        self.end(session)

    def test_only_the_user_reaches_a_session(self):
        session = self.begin()
        (run_folder,) = runs(self.cache)
        self.assertTrue((run_folder / "ctl.sock").is_socket())
        for folder in run_folder, run_folder.parent:
            self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
        self.end(session)
        # No VM can get the folder.
        for folder in self.cache, self.cache / "runs":
            result = run(
                *("--add-dir", str(folder), "shell", "-c", "true"),
                cwd=self.main,
                env=self.variables(),
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"hotdesk keeps its own data", result.stderr)

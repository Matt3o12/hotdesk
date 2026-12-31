"""Stand-ins for servers on the internet, and the agents that all tests share."""

import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import threading
import time
from contextlib import suppress
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from harness.hotdesk import TIMEOUT, TOOLS, VENDOR
from harness.places import AGENTS, ROOT
from harness.system import IS_X86_64, ONLY_LOCAL

# The archive with the real Antigravity
ANTIGRAVITY = Path(os.environ["HOTDESK_E2E_ANTIGRAVITY"])


class FileServer(ThreadingHTTPServer):
    """Serves a folder over HTTP, for example in place of the server of an agent's vendor."""

    # Otherwise, only 5 connections can wait.
    request_queue_size = 128

    def __init__(self, folder):
        self.folder = folder
        self.asked = []
        # Answers to the programs start, but do not go on before this is set.
        self.go_on = threading.Event()
        self.go_on.set()
        # Until then, a little comes all the time.
        self.is_slow = False
        super().__init__(("127.0.0.1", 0), self.Handler)
        self.url = f"http://127.0.0.1:{self.server_port}"
        threading.Thread(target=self.serve_forever, daemon=True).start()

    class Handler(SimpleHTTPRequestHandler):
        def __init__(self, *arguments):
            super().__init__(*arguments, directory=arguments[2].folder)

        def log_message(self, *_):
            """Would disturb the output of the tests."""

        def do_GET(self):
            self.server.asked.append(self.path)
            super().do_GET()

        def copyfile(self, source, outputfile):
            if self.path.endswith((".zst", ".gz", ".deb")):
                outputfile.write(source.read(10))
                outputfile.flush()
                with suppress(ConnectionError):
                    while self.server.is_slow and not self.server.go_on.wait(0.3):
                        outputfile.write(source.read(1))
                        outputfile.flush()
                self.server.go_on.wait(TIMEOUT)
            # hotdesk may have given up.
            with suppress(ConnectionError):
                super().copyfile(source, outputfile)

    def stop(self):
        self.go_on.set()
        self.shutdown()
        self.server_close()


def install_claude():
    """Installs the real Claude once for all tests, in the way in which hotdesk updates it."""
    server = FileServer(VENDOR / "site")
    try:
        install_from(server.url, VENDOR / "key.asc", ONLY_LOCAL)
    finally:
        server.stop()


def install_from(url, key, prefix=()):
    subprocess.run(
        [
            *(*prefix, TOOLS / "hotdesk-update-agent"),
            *("claude", "latest", AGENTS),
            *(TOOLS / "mke2fs", url, key),
            *(TOOLS / "curl", TOOLS / "zstd", TOOLS / "sqv"),
        ],
        check=True,
    )
    version = (AGENTS / "claude-latest").read_text().split("\n")[1]
    print(f"Claude Code {version}", file=sys.stderr)


def publish_antigravity(site, server, version, archive, **changes):
    """Makes this version the newest one on a server, with an archive that is already there."""
    with (site / archive).open("rb") as file:
        checksum = hashlib.file_digest(file, "sha512").hexdigest()
    manifest = {"version": version, "url": f"{server}/{archive}", "sha512": checksum}
    (site / "manifests").mkdir(exist_ok=True)
    for platform_name in "arm64", "amd64":
        file = site / f"manifests/linux_{platform_name}.json"
        file.write_text(json.dumps(manifest | changes))


def install_antigravity():
    """The same for the real Antigravity."""
    site = ROOT / "antigravity-site"
    site.mkdir()
    (site / "cli.tar.gz").symlink_to(ANTIGRAVITY)
    server = FileServer(site)
    version = os.environ["HOTDESK_E2E_ANTIGRAVITY_VERSION"]
    publish_antigravity(site, server.url, version, "cli.tar.gz")
    try:
        subprocess.run(
            [
                *(*ONLY_LOCAL, TOOLS / "hotdesk-update-agent"),
                *("antigravity", "latest", AGENTS),
                *(TOOLS / "mke2fs", server.url, TOOLS / "curl", TOOLS / "zstd"),
            ],
            check=True,
        )
    finally:
        server.stop()
    print(f"Antigravity {version}", file=sys.stderr)


class DebianArchive:
    """Stands in for Debian's servers, with a few packages that are newer than those in the image."""

    ARCHITECTURE = "amd64" if IS_X86_64 else "arm64"

    def __init__(self, folder):
        self.site = folder / "site"
        # The path of a socket in there must not become too long. Only one archive exists at a time.
        self.keys = ROOT / "k"
        self.keys.mkdir(mode=0o700)
        self.key = folder / "key"
        self.packages = {"debian-security": [], "debian": []}
        self.gpg("--quick-generate-key", "archive", "ed25519", "sign", "never")
        self.gpg("--output", self.key, "--export", "archive")
        self.publish()
        self.server = FileServer(self.site)

    def gpg(self, *arguments, stdin=b""):
        command = ["gpg", "--homedir", self.keys, "--batch", "--quiet", "--yes"]
        command += ["--pinentry-mode", "loopback", "--passphrase", "", *arguments]
        result = subprocess.run(command, input=stdin, capture_output=True, check=False)
        if result.returncode:
            raise AssertionError(result.stderr.decode())
        return result.stdout

    def stop(self):
        self.server.stop()
        command = ["gpgconf", "--homedir", self.keys, "--kill", "all"]
        subprocess.run(command, check=True)
        shutil.rmtree(self.keys)

    def add(self, name, version, files=None, script="", relations="", place=None):
        """A package with these files, and with relations to others. The script runs when it is installed. Without a place, it is a security update."""
        control = f"Package: {name}\nVersion: {version}\nArchitecture: all\nMaintainer: test\n"
        control += f"{relations}\n" if relations else ""
        control += "Description: for a test\n"
        inner = {"control": (control, 0o644)}
        if script:
            inner["postinst"] = (f"#!/bin/sh\nset -e\n{script}\n", 0o755)
        files = {path: (content, 0o755) for path, content in (files or {}).items()}
        content = b"!<arch>\n"
        for member, data in (
            ("debian-binary", b"2.0\n"),
            ("control.tar.gz", self.tar(inner)),
            ("data.tar.gz", self.tar(files)),
        ):
            content += (
                f"{member:16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n".encode()
            )
            content += data + b"\n" * (len(data) % 2)
        place = place or "debian-security"
        path = f"pool/{name}_{version}_all.deb"
        file = self.site / place / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(content)
        digest = hashlib.sha256(content).hexdigest()
        entry = f"{control}Filename: {path}\nSize: {len(content)}\nSHA256: {digest}\n"
        self.packages[place].append(entry)
        self.publish()
        return file

    @staticmethod
    def tar(files):
        """Contains the folders as well, because dpkg does not create them."""
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w:gz") as tar:
            folders = {str(p) for path in files for p in Path(path).parents} - {"."}
            for folder in sorted(folders):
                entry = tarfile.TarInfo(f"./{folder}")
                entry.type, entry.mode = tarfile.DIRTYPE, 0o755
                tar.addfile(entry)
            for path, (content, mode) in files.items():
                entry = tarfile.TarInfo(f"./{path}")
                entry.size, entry.mode = len(content.encode()), mode
                tar.addfile(entry, io.BytesIO(content.encode()))
        return archive.getvalue()

    def publish(self, days=7):
        """Signs the lists of packages. Those of security updates are valid for some days."""
        for place, suite in (
            ("debian-security", "trixie-security"),
            ("debian", "trixie"),
            ("debian", "trixie-updates"),
        ):
            entries = self.packages[place] if suite != "trixie-updates" else []
            packages = "\n".join(entries).encode()
            folder = self.site / place / "dists" / suite
            name = f"main/binary-{self.ARCHITECTURE}/Packages"
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            (folder / name).write_bytes(packages)
            time_format = "%a, %d %b %Y %H:%M:%S UTC"
            now = time.time() - 10 * 24 * 3600
            release = f"Origin: Debian\nSuite: {suite}\nCodename: {suite}\n"
            release += f"Date: {time.strftime(time_format, time.gmtime(now))}\n"
            if place == "debian-security":
                end = time.gmtime(time.time() + days * 24 * 3600)
                release += f"Valid-Until: {time.strftime(time_format, end)}\n"
            release += (
                f"Architectures: {self.ARCHITECTURE}\nComponents: main\nSHA256:\n"
            )
            digest = hashlib.sha256(packages).hexdigest()
            release += f" {digest} {len(packages)} {name}\n"
            signed = self.gpg("--clear-sign", stdin=release.encode())
            (folder / "InRelease").write_bytes(signed)

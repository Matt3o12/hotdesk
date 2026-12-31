"""Updates nixpkgs and the date of the Debian packages in the checkout of hotdesk in the current folder.

This only changes files, and says what changed. If something fails, all files stay as they were.

The first argument is a file with the keys of Debian. Its archive is only trusted as far as these have signed it: the
signature covers the hash of each package index, and an index has the hashes of its packages.
"""

import argparse
import base64
import json
import re
import subprocess
import sys
import tempfile
from datetime import UTC, datetime, timedelta
from email.utils import parsedate_to_datetime
from pathlib import Path

SNAPSHOTS = "https://snapshot.debian.org"
# The folder of each archive, and the name of the release in it
SUITES = {
    "release": ("debian", "trixie"),
    "security": ("debian-security", "trixie-security"),
}
LOCK = Path("flake.lock")
PINNED = Path("nix/vm-image/debian-archive.json")
LISTS = {
    "amd64": Path("nix/vm-image/packages-amd64.nix"),
    "arm64": Path("nix/vm-image/packages.nix"),
}
FILES = [LOCK, PINNED, *LISTS.values()]

# How much newer nixpkgs has to be with --if-due, unless something urgent changed
INTERVAL = timedelta(days=7)


class Failure(Exception):
    """Something that the user has to know, without a stack trace."""


class NotDue(Exception):
    """Nothing urgent changed, and the last update is not old enough."""


def run(*command):
    """Returns what a program prints. Its messages go to the terminal."""
    result = subprocess.run(command, check=False, stdout=subprocess.PIPE, text=True)
    if result.returncode != 0:
        raise Failure(f"{command[0]} failed")
    return result.stdout


def nix(*arguments):
    return run("nix", "--extra-experimental-features", "nix-command flakes", *arguments)


def download(address):
    options = ["--proto", "=https", "--fail", "--silent", "--show-error", "--location"]
    return run("curl", *options, "--retry", "5", "--max-time", "300", address)


def day(date):
    return f"{date.day} {date:%B %Y}"


def parse_snapshot(date):
    return datetime.strptime(date, "%Y%m%dT%H%M%SZ").replace(tzinfo=UTC)


def locked_nixpkgs():
    """The commit of nixpkgs in the lock file, and its date."""
    locked = json.loads(LOCK.read_text())["nodes"]["nixpkgs"]["locked"]
    return locked["rev"], datetime.fromtimestamp(locked["lastModified"], UTC)


def urgent_packages():
    return json.loads(nix("eval", "--json", ".#update.urgent"))


def urgent_changes(old, new):
    """A line for each urgent package that is not the same as before."""
    lines = []
    for name in sorted(new):
        before, after = old[name], new[name]
        if before["version"] != after["version"]:
            lines.append(f"  {name} {before['version']} -> {after['version']}")
        elif before != after:
            lines.append(f"  {name} {after['version']} with other patches")
    return lines


def newest_snapshot(current):
    """The newest date for which nothing can be added any more to either archive, or None if there is no newer one."""
    newest = []
    for archive, _ in SUITES.values():
        answer = download(f"{SNAPSHOTS}/mr/timestamp?archive={archive}&after={current}")
        dates = json.loads(answer)["result"].get(archive, [])
        for date in dates:
            if not re.fullmatch(r"\d{8}T\d{6}Z", date):
                raise Failure(f"{SNAPSHOTS} gave a strange date: {date!r}")
        newest.append(max(dates, default=current))
    # An archive can still get a snapshot from between its newest one and now.
    date = min(newest)
    return date if date > current else None


def read_release(text, suite, date):
    """The hashes of all files in the text of an InRelease whose signature is right, by their names."""
    fields, _, files = text.partition("\nSHA256:\n")
    fields = dict(re.findall(r"^([\w-]+): (.*)$", fields, re.MULTILINE))
    # Debian signs all of its releases with the same keys.
    if fields.get("Codename") != suite:
        raise Failure(f"the InRelease of {suite} is for {fields.get('Codename')!r}")
    # Only security updates have a last day. This only notices a file that is too old for its snapshot: the date comes from the
    # same server, which could also hide newer snapshots.
    until = fields.get("Valid-Until")
    if until and parsedate_to_datetime(until) < parse_snapshot(date):
        raise Failure(f"the InRelease of {suite} was only valid until {until}")
    hashes = {}
    for line in files.splitlines():
        if not line.startswith(" "):
            break
        value, _, name = line.split()
        hashes[name] = value
    return hashes


def signed_text(address, keys):
    """What Debian has signed in a file with a signature."""
    with tempfile.TemporaryDirectory() as folder:
        message, output = Path(folder, "InRelease"), Path(folder, "signed")
        message.write_text(download(address))
        command = ["sqv", "--keyring", keys, "--output", output, "--cleartext", message]
        result = subprocess.run(command, check=False, capture_output=True, text=True)
        if result.returncode != 0:
            raise Failure(f"Debian has not signed {address}:\n{result.stderr.strip()}")
        return output.read_text()


def pin_debian(date, keys):
    """The content of the file with the date and the hashes of the package indexes."""
    pinned = {"date": date, **{architecture: {} for architecture in LISTS}}
    for key, (archive, suite) in SUITES.items():
        address = f"{SNAPSHOTS}/archive/{archive}/{date}/dists/{suite}/InRelease"
        hashes = read_release(signed_text(address, keys), suite, date)
        for architecture in LISTS:
            name = f"main/binary-{architecture}/Packages.xz"
            if name not in hashes:
                raise Failure(f"{address} does not name {name}")
            value = base64.b64encode(bytes.fromhex(hashes[name])).decode()
            pinned[architecture][key] = f"sha256-{value}"
    return json.dumps(pinned, indent=2) + "\n"


def packages(text):
    """The version of each package in a generated list. The name of a file is NAME_VERSION_ARCHITECTURE.deb."""
    files = re.findall(r'url = ".*/([^/"]+)_([^/"]+)_[^/_"]+\.deb"', text)
    return dict(files)


def package_changes(old, new):
    lines = set()
    for architecture in LISTS:
        before, after = packages(old[architecture]), packages(new[architecture])
        for name in before.keys() | after.keys():
            if name not in after:
                lines.add(f"  {name} removed")
            elif name not in before:
                lines.add(f"  {name} {after[name]} added")
            elif before[name] != after[name]:
                lines.add(f"  {name} {before[name]} -> {after[name]}")
    return sorted(lines)


def update_debian(keys):
    """Moves the packages to the newest date if any of them changed, and returns what did."""
    current = json.loads(PINNED.read_text())["date"]
    date = newest_snapshot(current)
    if date is None:
        return []
    before = {path: path.read_text() for path in [PINNED, *LISTS.values()]}
    PINNED.write_text(pin_debian(date, keys))
    for architecture, path in LISTS.items():
        # Nix downloads the indexes, and refuses them if they have other hashes.
        attribute = f".#update.packageLists.{architecture}"
        built = nix("build", "--no-link", "--print-out-paths", attribute)
        path.write_text(Path(built.strip()).read_text())
    old = {key: before[path] for key, path in LISTS.items()}
    new = {key: path.read_text() for key, path in LISTS.items()}
    # Another date alone would only make a new image with the same content.
    if all(old[key].replace(current, date) == new[key] for key in LISTS):
        for path, text in before.items():
            path.write_text(text)
        return []
    dates = [day(parse_snapshot(text)) for text in (current, date)]
    return [f"Debian: {dates[0]} -> {dates[1]}", *package_changes(old, new)]


def update(keys, only_if_due):
    """Updates everything and returns what changed, as lines."""
    old_commit, old_date = locked_nixpkgs()
    old_urgent = urgent_packages()
    nix("flake", "update", "nixpkgs")
    commit, date = locked_nixpkgs()
    urgent = urgent_changes(old_urgent, urgent_packages())
    if only_if_due and not urgent and date - old_date < INTERVAL:
        raise NotDue
    lines = []
    if commit != old_commit:
        lines.append(
            f"nixpkgs: {old_commit[:12]} ({day(old_date)}) -> {commit[:12]} ({day(date)})"
        )
        lines += urgent
    return lines + update_debian(keys)


def main():
    parser = argparse.ArgumentParser(
        prog="nix run .#update --",
        description="Update nixpkgs and the Debian packages of the VM image. Only changes files.",
    )
    parser.add_argument("keys", help=argparse.SUPPRESS)
    parser.add_argument(
        "--if-due",
        action="store_true",
        help="change nothing unless nixpkgs is a week newer, or has another kernel, Cloud Hypervisor or virtiofsd",
    )
    arguments = parser.parse_args()
    missing = [str(path) for path in FILES if not path.exists()]
    if missing:
        sys.exit(f"Run this in the main folder of hotdesk. Missing: {missing[0]}")

    before = {path: path.read_bytes() for path in FILES}

    def restore():
        for path, content in before.items():
            path.write_bytes(content)

    try:
        lines = update(arguments.keys, arguments.if_due)
    except NotDue:
        restore()
        print("No update is due.")
    except Failure as failure:
        restore()
        sys.exit(f"Nothing was updated: {failure}")
    except BaseException:
        restore()
        raise
    else:
        print("\n".join(lines) or "Nothing has changed.")


if __name__ == "__main__":
    main()

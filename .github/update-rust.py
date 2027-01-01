"""Updates the Rust libraries with a known security hole in the Cargo.lock of the current folder, and says what changed.

GitHub's public list of security holes says which ones these are, and the first version without the hole. This takes exactly
that version, because a newer one could be malicious without anybody having noticed yet. It only changes Cargo.lock, and runs
nothing of the libraries. It needs `gh` and `cargo`.
"""

import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path


def order(version):
    """A key that sorts versions. A pre-release comes before its release."""
    version, _, pre = version.partition("+")[0].partition("-")
    numbers = [int(number) for number in version.split(".")]
    numbers += [0] * (3 - len(numbers))
    parts = [(0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split(".")]
    return numbers, not pre, parts


def affected(version, versions):
    """Whether a version is in a range of GitHub, such as `>= 1.2.0, < 1.4.1`."""
    compare = {
        "=": lambda a, b: a == b,
        "<": lambda a, b: a < b,
        "<=": lambda a, b: a <= b,
        ">": lambda a, b: a > b,
        ">=": lambda a, b: a >= b,
    }
    conditions = [condition.split() for condition in versions.split(",")]
    return all(compare[sign](order(version), order(end)) for sign, end in conditions)


def locked():
    """The names and versions of all libraries. There can be several versions of one."""
    packages = tomllib.loads(Path("Cargo.lock").read_text())["package"]
    # Our own crates have no source.
    return {(p["name"], p["version"]) for p in packages if "source" in p}


def known_holes(libraries):
    """What GitHub's list says about these libraries. One entry can also be about others, or about other versions."""
    names = [f"{name}@{version.partition('+')[0]}" for name, version in libraries]
    query = {
        "ecosystem": "rust",
        "is_withdrawn": "false",
        "per_page": "100",
        "affects": ",".join(names),
    }
    command = ["gh", "api", "--method=GET", "--paginate", "advisories"]
    command += [f"--raw-field={key}={value}" for key, value in query.items()]
    command.append("--jq=.[].vulnerabilities[]")
    answer = subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True)
    return [json.loads(line) for line in answer.stdout.splitlines()]


def fix(name, versions, fixed):
    # GitHub sometimes leaves out the last number, but Cargo needs it.
    if re.fullmatch(r"\d+\.\d+", fixed):
        fixed += ".0"
    for version in sorted(v for n, v in locked() if n == name):
        if not affected(version, versions):
            continue
        command = ["cargo", "update", f"{name}@{version}", f"--precise={fixed}"]
        if not fixed or subprocess.run(command, check=False).returncode != 0:
            # The others should not wait for this one.
            reason = f"cannot be updated to {fixed}" if fixed else "there is no fix yet"
            print(
                f"::warning::{name} {version} has a security hole, but {reason}.",
                file=sys.stderr,
            )


def main():
    before = locked()
    for hole in known_holes(sorted(before)):
        fix(
            hole["package"]["name"],
            hole["vulnerable_version_range"],
            hole["first_patched_version"] or "",
        )
    after = locked()
    for name in sorted({name for name, _ in before ^ after}):
        old, new = (
            ", ".join(sorted(v for n, v in libraries if n == name)) or "nothing"
            for libraries in (before, after)
        )
        print(f"{name}: {old} -> {new}")


if __name__ == "__main__":
    main()

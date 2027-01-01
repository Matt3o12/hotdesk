"""Checks that bash, fish and zsh complete hotdesk's command line with the files that the package installs.

The first argument is the folder `share` of the package. The shells and hotdesk are found through PATH.
"""

import hashlib
import os
import pty
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SHARE = Path(sys.argv[1])
TIMEOUT = 30

CONFIG = """
[project-groups]
client = ["~/client"]

[profiles.claude]
enable = false

[profiles.work]
inherits = "claude"
aliases = ["daily"]

[profiles.personal]
inherits = "claude"
"""

BASH = """
source "$1"
COMP_WORDS=(${2% *} "${2##* }")
COMP_CWORD=$((${#COMP_WORDS[@]} - 1))
_clap_complete_hotdesk hotdesk "${COMP_WORDS[COMP_CWORD]}" 2> /dev/null
printf '%s\\n' "${COMPREPLY[@]}"
"""


def output(environment, *command):
    result = subprocess.run(command, env=environment, check=True, capture_output=True)
    return [line.split("\t")[0].strip() for line in result.stdout.decode().splitlines()]


def bash(environment, line):
    script = SHARE / "bash-completion/completions/hotdesk.bash"
    return output(environment, "bash", "-c", BASH, "bash", str(script), line)


def fish(environment, line):
    script = SHARE / "fish/vendor_completions.d/hotdesk.fish"
    command = 'source $argv[1]; complete --do-complete "$argv[2]"'
    return output(environment, "fish", "--no-config", "-c", command, str(script), line)


def zsh(environment, line, expected):
    functions = SHARE / "zsh/site-functions"
    setup = f"fpath=({functions} $fpath); autoload -U compinit; compinit -u -D"
    press_tab(environment, ["zsh", "-f", "-i"], f"{setup}; PROMPT=", line, expected)


def interactive_bash(environment, line, expected):
    """Only this shows how Bash divides the line into words."""
    script = SHARE / "bash-completion/completions/hotdesk.bash"
    command = ["bash", "--norc", "--noprofile", "-i"]
    press_tab(environment, command, f"source {script}; PS1=", line, expected)


def press_tab(environment, shell, setup, line, expected):
    """Presses the tab key once in a new shell, as somebody would do who has just opened a terminal."""
    pid, terminal = pty.fork()
    if pid == 0:
        os.execvpe(shell[0], shell, environment)
    end = time.monotonic() + TIMEOUT
    seen = ""

    def wait_for(text):
        nonlocal seen
        while text not in seen:
            if time.monotonic() > end:
                sys.exit(f"{shell[0]} does not complete {line!r} to {text!r}: {seen!r}")
            if select.select([terminal], [], [], 0.1)[0]:
                seen += os.read(terminal, 65536).decode(errors="replace")
        seen = ""

    # The marks are not what is typed, because the terminal shows that as well.
    os.write(terminal, f"{setup}; echo rea''dy\n".encode())
    wait_for("ready")
    os.write(terminal, f"{line}\t".encode())
    wait_for(expected)
    os.write(terminal, b"\x15exit\n")
    os.close(terminal)
    os.waitpid(pid, 0)


def main():
    with tempfile.TemporaryDirectory() as folder:
        config = Path(folder) / "config.toml"
        config.write_text(CONFIG)
        for name in ":global", "team":
            owner = hashlib.sha3_256(f"\0key\0{name}".encode()).hexdigest()
            cache = Path(folder) / "caches" / f"v1-{owner}"
            cache.mkdir(parents=True)
            (cache / "key").write_text(name)
            (cache / "copy.img").write_text("")
        environment = {
            "HOTDESK_CACHE_DIR": folder,
            "HOME": folder,
            "HOTDESK_CONFIG": str(config),
            "PATH": os.environ["PATH"],
            "TERM": "dumb",
        }
        for line, word in (
            ("hotdesk wo", "work"),
            ("hotdesk --profile pe", "personal"),
            ("hotdesk dai", "daily"),
            ("hotdesk --profile da", "daily"),
            ("hotdesk projects set c", "client"),
            ("hotdesk --mem", "--memory"),
            ("hotdesk --kv", "--kvm"),
            ("hotdesk --ro", "--rosetta"),
            ("hotdesk --do", "--docker"),
            ("hotdesk --ac", "--accept-project-files"),
            ("hotdesk do", "doctor"),
            ("hotdesk li", "list"),
            ("hotdesk list --j", "--json"),
            ("hotdesk lo", "log"),
            ("hotdesk log --jo", "--journal"),
            ("hotdesk for", "forward"),
            ("hotdesk ex", "exec"),
            ("hotdesk exec --v", "--vm"),
            ("hotdesk forward --v", "--vm"),
            ("hotdesk --na", "--name"),
            ("hotdesk doctor --c", "--config"),
            ("hotdesk storage cl", "cleanup"),
            ("hotdesk storage delete --key t", "team"),
        ):
            for shell in bash, fish:
                found = shell(environment, line)
                if found != [word]:
                    sys.exit(f"{shell.__name__} completes {line!r} to {found}")
            zsh(environment, line, f"{line[: line.rindex(' ')]} {word}")

        # Bash ends a word at the colon.
        line = "hotdesk storage delete --key"
        if fish(environment, f"{line} :") != [":global"]:
            sys.exit("fish does not complete a key with a colon")
        for shell in zsh, interactive_bash:
            for start in ":", ":gl":
                shell(environment, f"{line} {start}", f"{line} :global")
            shell(environment, f"{line} te", f"{line} team")

        # A mistake in the file must not disturb somebody who types.
        config.write_text("[profiles")
        if bash(environment, "hotdesk sh") != ["shell"]:
            sys.exit("a damaged file prevents completion")


main()

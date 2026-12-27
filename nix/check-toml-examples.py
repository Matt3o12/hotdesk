"""Check that hotdesk accepts every ```toml block in the Markdown files below a folder, on any computer."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

BLOCK = re.compile(r"^```toml\n(.*?)^```$", re.MULTILINE | re.DOTALL)
# What hotdesk says about parts of examples that are only ideas for later.
EXPECTED = {
    "[nix.caches.private]": "logins for binary caches are not possible yet",
    "[dialogs]": "unknown field `dialogs`",
    "[paste]": "unknown field `paste`",
    'version = "stable"': "unknown field `version`",
    'package = "/nix/store/': "unknown field `package`",
}

hotdesk, folder = sys.argv[1:]
names = sorted(Path(folder).rglob("*.md"))
if not names:
    sys.exit(f"no Markdown files found in {folder}")

count = 0
failed = False
for name in names:
    text = name.read_text()
    for block in BLOCK.finditer(text):
        count += 1
        with tempfile.NamedTemporaryFile(suffix=".toml") as file:
            file.write(block[1].encode())
            file.flush()
            command = [hotdesk, "doctor", "--config", file.name]
            result = subprocess.run(
                command, capture_output=True, text=True, env={}, check=False
            )
        output = result.stdout + result.stderr
        expected = [text for part, text in EXPECTED.items() if part in block[1]]
        is_right = result.returncode == bool(expected)
        if not is_right or any(text not in output for text in expected):
            line = text.count("\n", 0, block.start()) + 1
            print(f"{name}: example at line {line}:\n{output}", file=sys.stderr)
            failed = True

# Finding nothing more likely means that this check is broken.
if count == 0:
    sys.exit("no TOML examples found")
if failed:
    sys.exit(1)
print(f"{count} TOML examples are valid")

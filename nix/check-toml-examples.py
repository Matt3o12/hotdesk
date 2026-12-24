"""Check that every ```toml block in the given Markdown files is valid TOML."""

import re
import sys
import tomllib
from pathlib import Path

BLOCK = re.compile(r"^```toml\n(.*?)^```$", re.MULTILINE | re.DOTALL)

count = 0
failed = False
for name in sys.argv[1:]:
    text = Path(name).read_text()
    for block in BLOCK.finditer(text):
        count += 1
        try:
            tomllib.loads(block[1])
        except tomllib.TOMLDecodeError as error:
            line = text.count("\n", 0, block.start()) + 1
            print(f"{name}: example at line {line}: {error}", file=sys.stderr)
            failed = True

# Finding nothing more likely means that this check is broken.
if count == 0:
    sys.exit("no TOML examples found")
if failed:
    sys.exit(1)
print(f"{count} TOML examples are valid")

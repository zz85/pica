"""Puts what tests said into notices on a run's page, where it can be read without signing
in to GitHub. `python3 said.py name output.txt`"""
import pathlib
import re
import sys

name, file = sys.argv[1:]
# Windows would write in its own encoding, which doesn't have every letter.
sys.stdout.reconfigure(encoding="utf-8")
text = pathlib.Path(file).read_text(encoding="utf-8", errors="replace")
text = re.sub(r"\x1b\[[0-9;]*m", "", text)
lines = text.splitlines()
kept = []
for at, line in enumerate(lines):
    if re.match(r"test result|test .*FAILED|error|\s+Running|ld: |.*undefined|.*process didn't exit", line):
        kept.append(line[:300])
    elif "panicked at" in line:
        kept += [part[:400] for part in lines[at : at + 5]]
if not kept or not any(line.startswith("test result") for line in kept):
    kept += lines[-40:]
said = "%0A".join(line.replace("%", "%25") for line in kept)
for part in [said[at : at + 3800] for at in range(0, len(said), 3800)][:9]:
    print(f"::notice title={name}::{part}")

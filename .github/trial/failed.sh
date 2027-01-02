#!/bin/bash
# Puts the last picture of a test that failed into notices, if there are so many:
# .github/trial/failed.sh <number>
python=$(command -v python3 || command -v python)
if [ "${RUNNER_OS:-}" = Windows ]; then python=python; fi

picture=$("$python" -c '
import pathlib, sys, tempfile
all = sorted(pathlib.Path(tempfile.gettempdir()).glob("pica-window-*/window.png"))
print(*[p.as_posix() for p in all[int(sys.argv[1]) - 1 :][:1]])
' "$1" | tr -d '\r')
if [ -z "$picture" ]; then exit 0; fi
"$python" -m pip install --quiet --disable-pip-version-check pillow
"$python" .github/trial/show.py "$(basename "$(dirname "$picture")")" "$picture"

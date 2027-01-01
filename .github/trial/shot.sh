#!/bin/bash
# Does something in Pica, and puts a picture of it into notices:
# .github/trial/shot.sh <name> "<steps>"
#
# Each picture needs a step of its own in the workflow, because GitHub only keeps ten
# notices of each.
name=$1
python=$(command -v python3 || command -v python)
if [ "${RUNNER_OS:-}" = Windows ]; then python=python; fi

started=$SECONDS
timeout 150 target/release/pica photos --library try-library \
  --press "$2" --shot "$name.png" > shot.txt 2>&1 || echo "it ended with $?" >> shot.txt
echo "it took $((SECONDS - started)) s" >> shot.txt
"$python" .github/trial/said.py "$name" shot.txt
"$python" .github/trial/show.py "$name" "$name.png"

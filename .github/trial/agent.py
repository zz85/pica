"""Answers polkit in place of a desktop: `python3 agent.py <process>` waits until somebody is
asked for a password because of that process, and types the one in PICA_PASSWORD, once."""
import os
import pty
import sys
import time

process = sys.argv[1]
told, tells = os.pipe()
os.set_inheritable(tells, True)
child, terminal = pty.fork()
if child == 0:
    os.execvp("pkttyagent", ["pkttyagent", "--process", process, "--notify-fd", str(tells)])
os.close(tells)
# It closes that as soon as it can be asked.
os.read(told, 1)
print("ready", flush=True)
said, typed, since = "", False, time.time()
while "COMPLETE" not in said and "FAILED" not in said and time.time() - since < 60:
    said += os.read(terminal, 4096).decode(errors="replace")
    if not typed and "assword" in said:
        # It empties what was typed before it asked.
        time.sleep(0.5)
        os.write(terminal, os.environ["PICA_PASSWORD"].encode() + b"\n")
        typed = True
print(said, flush=True)
# Polkit has to hear of it before this goes away.
time.sleep(1)
os.kill(child, 15)
os.waitpid(child, 0)

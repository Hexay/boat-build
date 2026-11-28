"""Record real commands into an asciicast v2 file, with a typed prompt for each.

usage: python3 -I rec.py <out.cast> <cwd> <cmd> [<cmd> ...]

All commands run in one bash in a 100x30 pty, so shell state carries over. `REC_SETUP` (env) runs first,
unrecorded: the demo uses it for what boat's shell integration does in a real terminal (export BOAT_CURRENT_ID
from BOAT_CURRENT_ID_FILE before each prompt). Typing is simulated on a virtual clock; output keeps its real
timing (agg's --idle-time-limit squeezes waits)."""
import codecs, fcntl, json, os, pty, random, struct, sys, termios, time

COLS, ROWS = 100, 30
DONE = "\x1e\x1e"
out_path, cwd, cmds = sys.argv[1], sys.argv[2], sys.argv[3:]
events, clock = [], 0.0
random.seed(7)


def emit(text, dt=0.0):
    global clock
    clock += dt
    events.append([round(clock, 4), "o", text])


pid, fd = pty.fork()
if pid == 0:
    os.chdir(cwd)
    os.environ.update(TERM="xterm-256color", PS1="", PS2="")
    os.execvp("bash", ["bash", "--norc", "--noprofile"])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
attrs = termios.tcgetattr(fd)
attrs[3] &= ~termios.ECHO
termios.tcsetattr(fd, termios.TCSANOW, attrs)


decoder = codecs.getincrementaldecoder("utf-8")("replace")


def read_until_done(record):
    last, held = time.monotonic(), ""
    while True:
        chunk = held + decoder.decode(os.read(fd, 65536))
        done = DONE in chunk
        text, held = chunk.split(DONE)[0], ""
        if not done and text.endswith("\x1e"):  # sentinel split across reads
            text, held = text[:-1], "\x1e"
        if record and text:
            now = time.monotonic()
            emit(text, now - last)
            last = now
        if done:
            return


def send(cmd):
    os.write(fd, f"{cmd}; printf '\\036\\036'\n".encode())


send("stty -echo")
read_until_done(record=False)
if os.environ.get("REC_SETUP"):
    send(os.environ["REC_SETUP"])
    read_until_done(record=False)
for i, cmd in enumerate(cmds):
    emit("\x1b[1;32m$\x1b[0m ", 0.4 if i else 0.2)
    for ch in cmd:
        emit(ch, random.uniform(0.02, 0.045))
    emit("\r\n", 0.25)
    send(cmd)
    read_until_done(record=True)
    emit("", 0.9)
emit("\x1b[1;32m$\x1b[0m ", 0.3)
emit("", 2.5)
os.write(fd, b"exit\n")

with open(out_path, "w") as f:
    f.write(json.dumps({"version": 2, "width": COLS, "height": ROWS, "env": {"TERM": "xterm-256color"}}) + "\n")
    for e in events:
        f.write(json.dumps(e) + "\n")
print(f"{len(events)} events, {clock:.0f}s raw -> {out_path}")

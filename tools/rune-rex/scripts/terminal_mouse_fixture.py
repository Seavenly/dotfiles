"""Build a raw terminal test process that records exactly what Rex sends."""


def write_receiver(root):
    program = root / "mouse-fixture.py"
    program.write_text(r'''
import os, sys, tty
tty.setraw(0)
with open(sys.argv[1], "wb", buffering=0) as trace:
    os.write(1, b"\x1b[?1049h\x1b[?1002h\x1b[?1006h\x1b[1;1H" + sys.argv[2].encode() +
             b"\x1b[2;1HSelect this text")
    while data := os.read(0, 4096):
        trace.write(data)
''')
    return program

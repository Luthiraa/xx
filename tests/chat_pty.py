"""Run the encrypted chat demo in a POSIX terminal: python3 tests/chat_pty.py ./xx."""
import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time


def test_chat(executable):
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 640, 384))
        original = termios.tcgetattr(slave)
        with subprocess.Popen(
            [executable, "demo", "--renderer", "blocks", "--fps", "4"],
            stdin=slave, stdout=slave, stderr=slave,
        ) as child:
            pending = bytearray()

            def expect(marker):
                deadline = time.monotonic() + 5
                while marker not in pending:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise AssertionError(f"terminal did not show {marker!r}")
                    pending.extend(os.read(master, 65536))
                del pending[:pending.index(marker) + len(marker)]

            try:
                expect(b"c Chat")
                os.write(master, b"c")
                expect(b"Enter send")
                os.write(master, b"\x1b[200~quick question?\x1b[201~\r")
                expect(b"You  quick question?")
                expect(b"Demo  quick question?")
                os.write(master, b"\x1b")
                expect(b"c Chat")
                os.write(master, b"q")
                expect(b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
                assert termios.tcgetattr(slave) == original
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    test_chat(sys.argv[1] if len(sys.argv) > 1 else "./xx")
    print("Chat echo, return to pixels, disconnect and terminal restoration passed.")

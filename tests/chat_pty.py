"""Exercise the graphical chat, keyboard controls, and cleanup in a POSIX terminal."""

from contextlib import contextmanager
import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time


@contextmanager
def terminal(program, *args):
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 640, 384))
        original = termios.tcgetattr(slave)
        with subprocess.Popen([program, *args], stdin=slave, stdout=slave, stderr=slave) as child:
            pending = bytearray()

            def expect(marker):
                deadline = time.monotonic() + 8
                while marker not in pending:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise AssertionError(f"terminal did not show {marker!r}")
                    pending.extend(os.read(master, 65536))
                end = pending.index(marker)
                before = bytes(pending[:end])
                del pending[:end + len(marker)]
                return before

            try:
                yield lambda data: os.write(master, data), expect
                expect(b"\x1b[?1049l")
                assert child.wait(timeout=5) == 0
                assert termios.tcgetattr(slave) == original
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


def test_demo(program):
    with terminal(program, "demo", "--renderer", "blocks", "--fps", "4") as (send, expect):
        expect(b"c Chat")
        send(b"c")
        expect(b"Enter send")
        send(b"\x1b[200~quick question?\x1b[201~\r")
        expect(b"You  quick question?")
        expect(b"Demo  quick question?")
        send(b"\x1b")
        expect(b"c Chat")
        send(b"q")


def test_direct(program):
    # No capture source or media devices are available to these chat peers.
    with terminal(program, "chat", "--listen", "127.0.0.1:0") as (host, host_view):
        host_view(b"xx://")
        ticket = b"xx://" + host_view(b"\r\n")
        with terminal(program, "join") as (guest, guest_view):
            guest_view(b"Join a session")
            guest(b"\x1b[200~" + ticket + b"\x1b[201~\r")
            host_view(b"DIRECT CHAT")
            guest_view(b"DIRECT CHAT")
            host(b"hello from host\r")
            guest_view(b"Peer  hello from host")
            guest(b"hello from guest\r")
            host_view(b"Peer  hello from guest")
            guest(b"\x1b")


if __name__ == "__main__":
    executable = sys.argv[1] if len(sys.argv) > 1 else "./xx"
    test_demo(executable)
    if "--direct" in sys.argv[2:]:
        test_direct(executable)
    print("Chat, disconnect, and terminal restoration passed.")

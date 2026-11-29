"""Exercise join from a shell pipeline and a real terminal using a disposable loopback peer."""

import os
import socket
import subprocess
import sys
from pathlib import Path


def expect_handshake(listener):
    with listener.accept()[0] as peer:
        peer.settimeout(5)
        assert peer.recv(1) == b'\x16', "viewer did not start a TLS handshake"


def windows_join(program, ticket, listener):
    # A new console gives xx a real CONIN$ after PowerShell redirects its stdin.
    command = "$env:XX_TEST_INVITE | & $env:XX_TEST_PROGRAM join --renderer blocks; exit $LASTEXITCODE"
    env = dict(os.environ, XX_TEST_INVITE=ticket, XX_TEST_PROGRAM=program)
    with subprocess.Popen(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command],
        creationflags=subprocess.CREATE_NEW_CONSOLE, env=env,
    ) as child:
        try:
            expect_handshake(listener)
            child.wait(timeout=10)
        finally:
            if child.poll() is None:
                subprocess.run(["taskkill.exe", "/PID", str(child.pid), "/T", "/F"], check=False)


def unix_join(program, ticket, listener, piped):
    import fcntl
    import pty
    import select
    import termios
    import time

    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [program, "join", "--renderer", "blocks"],
            stdin=subprocess.PIPE if piped else slave, stdout=slave, stderr=slave,
            start_new_session=True, preexec_fn=lambda: fcntl.ioctl(1, termios.TIOCSCTTY, 0),
        ) as child:
            screen = bytearray()

            def expect(marker):
                deadline = time.monotonic() + 5
                while marker not in screen:
                    left = deadline - time.monotonic()
                    if left <= 0 or not select.select([master], [], [], left)[0]:
                        raise AssertionError(f"missing {marker!r} on the join screen")
                    screen.extend(os.read(master, 65536))
            try:
                if piped:
                    child.stdin.write(ticket.encode() + b"\r\n")
                    child.stdin.close()
                else:
                    expect(b"Join a share")
                    os.write(master, b"wrong clipboard value\r")
                    expect(b"Try again")
                    os.write(master, b"\x16\x1b[200~" + ticket.encode() + b"\x1b[201~\r")
                expect(b"Connecting directly")
                expect_handshake(listener)
                child.wait(timeout=5)
                assert ticket.rsplit("/", 1)[1].encode() not in screen
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    executable = str(Path(sys.argv[1]).resolve())
    with socket.create_server(("127.0.0.1", 0)) as server:
        server.settimeout(10)
        invitation = f"xx://127.0.0.1:{server.getsockname()[1]}/" + "A" * 86
        if os.name == "nt":
            windows_join(executable, invitation, server)
        else:
            unix_join(executable, invitation, server, piped=True)
            unix_join(executable, invitation, server, piped=False)
    print("Terminal join reached TLS with a synthetic invitation.")

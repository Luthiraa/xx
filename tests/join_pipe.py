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
                try:
                    subprocess.run(["taskkill.exe", "/PID", str(child.pid), "/T", "/F"],
                                   check=False, timeout=5)
                finally:
                    if child.poll() is None:
                        child.kill()


def unix_join(program, ticket, listener, piped):
    import pty
    import select
    import signal
    import time

    # forkpty gives the child a controlling terminal even when stdin is a pipe.
    pipe = os.pipe() if piped else None
    pid, master = pty.fork()
    if pid == 0:
        try:
            if pipe:
                os.dup2(pipe[0], 0)
                os.close(pipe[0])
                os.close(pipe[1])
            os.execv(program, [program, "join", "--renderer", "blocks"])
        finally:
            os._exit(127)

    screen = bytearray()

    def expect(marker):
        deadline = time.monotonic() + 5
        while marker not in screen:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([master], [], [], left)[0]:
                raise AssertionError(f"missing {marker!r} on the join screen")
            screen.extend(os.read(master, 65536))

    reaped = False
    try:
        if pipe:
            os.close(pipe[0])
            try:
                os.write(pipe[1], ticket.encode() + b"\r\n")
            finally:
                os.close(pipe[1])
        else:
            expect(b"Join a session")
            os.write(master, b"wrong clipboard value\r")
            expect(b"Try again")
            os.write(master, b"\x16\x1b[200~" + ticket.encode() + b"\x1b[201~\r")
        expect(b"Connecting directly")
        expect_handshake(listener)
        assert ticket.rsplit("/", 1)[1].encode() not in screen
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if os.waitpid(pid, os.WNOHANG)[0]:
                reaped = True
                break
            time.sleep(0.02)
        assert reaped, "join stayed open after the peer disconnected"
    finally:
        os.close(master)
        if not reaped:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)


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

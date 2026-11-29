"""Package a locked native release build. Run from the repository root."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile


PLATFORMS = {
    "aarch64-apple-darwin": "macos-arm64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-apple-darwin": "macos-x86_64",
    "x86_64-unknown-linux-gnu": "linux-x86_64",
    "x86_64-pc-windows-msvc": "windows-x86_64",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=Path("dist"))
    args = parser.parse_args()

    rustc = subprocess.check_output(["rustc", "-vV"], text=True)
    target = next(line[6:] for line in rustc.splitlines() if line.startswith("host: "))
    if target not in PLATFORMS:
        parser.error(f"no release archive configured for {target}")

    windows = target == "x86_64-pc-windows-msvc"
    program = "xx.exe" if windows else "xx"
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    if os.environ.get("CARGO_BUILD_TARGET"):
        if os.environ["CARGO_BUILD_TARGET"] != target:
            parser.error("the packaged executable must run on this machine")
        target_dir /= target
    binary = target_dir / "release" / program
    identity = subprocess.check_output([binary.resolve(), "--version"], text=True).strip()
    name, version = identity.split()
    if name != "xx":
        parser.error(f"unexpected executable: {identity}")
    filename = f"xx-{version}-{PLATFORMS[target]}" + (".zip" if windows else ".tar.gz")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output_dir) as tmp:
        stage = Path(tmp)
        notices = stage / "THIRD-PARTY-NOTICES.txt"
        subprocess.run([sys.executable, "scripts/third_party_notices.py", target, notices], check=True)
        members = [
            (binary, program),
            (Path("README.md"), "README.md"),
            (Path("docs/GUIDE.md"), "docs/GUIDE.md"),
            (notices, notices.name),
        ]
        archive = stage / filename
        if windows:
            with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
                for path, member in members:
                    bundle.write(path, member)
        else:
            with tarfile.open(archive, "w:gz") as bundle:
                for path, member in members:
                    bundle.add(path, arcname=member)

        # Smoke-test the exact executable a user will unpack.
        if windows:
            with zipfile.ZipFile(archive) as bundle:
                bundle.extract(program, stage)
        else:
            with tarfile.open(archive) as bundle:
                bundle.extract(program, stage)
        extracted = (stage / program).resolve()
        if subprocess.check_output([extracted, "--version"], text=True).strip() != identity:
            raise RuntimeError("archived executable reports a different version")
        subprocess.run([sys.executable, "tests/join_pipe.py", extracted], check=True, timeout=45)
        if not windows:
            subprocess.run([sys.executable, "tests/chat_pty.py", extracted, "--direct"], check=True, timeout=45)
        destination = args.output_dir / filename
        archive.replace(destination)
        print(destination)


if __name__ == "__main__":
    main()

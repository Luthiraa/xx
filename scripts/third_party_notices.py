"""Collect the license files distributed with the crates in a locked release build."""
import argparse
import json
import re
import subprocess
from pathlib import Path


NOTICE = re.compile(r"^(license|licence|copying|copyright|notice)(?:$|[._-])", re.I)


def collect(target, output):
    host = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
    build = ["cargo", "build", "--release", "--locked", "--offline", "--message-format=json"]
    if target != host:
        build.extend(["--target", target])
    messages = subprocess.check_output(build, text=True).splitlines()
    crates = {}
    for message in map(json.loads, messages):
        if message["reason"] == "compiler-artifact":
            manifest = Path(message["manifest_path"])
            if manifest.resolve() != Path("Cargo.toml").resolve():
                crates[message["package_id"]] = manifest.parent

    with output.open("wb") as out:
        out.write(b"Third-party license and notice files from the xx release build.\n")
        for package, root in sorted(crates.items()):
            notices = sorted(p for p in root.rglob("*") if NOTICE.match(p.name) and p.is_file())
            if not notices:
                raise ValueError(f"No license files found for {package}")
            for notice in notices:
                path = notice.relative_to(root).as_posix()
                out.write(f"\n=== {package} / {path} ===\n\n".encode())
                out.write(notice.read_bytes())
                out.write(b"\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    collect(args.target, args.output)

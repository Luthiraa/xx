"""Collect the license files distributed with the crates in a locked release build."""
import argparse
import json
import re
import subprocess
from pathlib import Path


NOTICE = re.compile(r"^(license|licence|copying|copyright|notice)(?:$|[._-])", re.I)


# These workspace crates omit the repository-root license files from their
# published archives. Review upstream notices when updating these revisions.
WORKSPACE_NOTICES = {
    "7b1abfd750a2cacaea71d6a56ecfb83cb7de560b": "objc2.txt",  # framework crates
    "b4167b582b2f75f9a1be75495c41b765344fd03c": "objc2.txt",  # block2
    "8852b424193ca41602281b3d7540d7c8ed51e49a": "objc2.txt",  # dispatch2
    "d7d2fa23ceaa5e6096c923b081040e5d81b3b9df": "objc2.txt",  # objc2
    "8d214f5477365ffcbcbb7de058c86ed9a518efb7": "objc2.txt",  # objc2-encode
    "97c3bb9b2363c0b46ac1633858bf1054fd02a980": "dasp_sample.txt",
}

def host_target():
    return subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]


def collect(target, output):
    build = ["cargo", "build", "--release", "--locked", "--offline", "--message-format=json"]
    if target != host_target():
        build.extend(["--target", target])
    messages = subprocess.check_output(build, text=True).splitlines()
    crates = {}
    binary = None
    project = Path("Cargo.toml").resolve()
    for message in map(json.loads, messages):
        if message["reason"] == "compiler-artifact":
            manifest = Path(message["manifest_path"])
            if manifest.resolve() != project:
                crates[message["package_id"]] = manifest.parent
            elif message.get("executable") and message["target"]["name"] == "xx":
                binary = Path(message["executable"])
    if binary is None:
        raise ValueError("Cargo did not produce the xx executable")

    workspace_notices = {}
    with output.open("wb") as out:
        out.write(b"Third-party license and notice files from the xx release build.\n")
        out.write(b"This software is based in part on the work of the Independent JPEG Group.\n")
        for package, root in sorted(crates.items()):
            notices = sorted(p for p in root.rglob("*") if NOTICE.match(p.name) and p.is_file())
            if not notices:
                vcs = root / ".cargo_vcs_info.json"
                if vcs.is_file():
                    name = WORKSPACE_NOTICES.get(json.loads(vcs.read_text())["git"]["sha1"])
                    if name:
                        workspace_notices.setdefault(name, []).append(package)
                        continue
                raise ValueError(f"No license files found for {package}")
            for notice in notices:
                path = notice.relative_to(root).as_posix()
                out.write(f"\n=== {package} / {path} ===\n\n".encode())
                out.write(notice.read_bytes())
                out.write(b"\n")
        for name, packages in sorted(workspace_notices.items()):
            out.write((f"\n=== {name} ===\n" + "\n".join(packages) + "\n\n").encode())
            out.write((Path(__file__).parent / "licenses" / name).read_bytes())

    return binary


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    collect(args.target, args.output)

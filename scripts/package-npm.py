"""Pack the five native binaries and notices for an npm release.

Commit the platform archives first, then pin the optional dependency URLs in
package.json to that commit. Run this script again, copy npm-shrinkwrap.json
from the output directory into the checkout, and run npm pack. Distribute
the resulting launcher as xx.tgz alongside the archives in dist-v<VERSION>.
"""

import argparse
import base64
import gzip
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "darwin-arm64": "macos-arm64",
    "darwin-x64": "macos-x86_64",
    "linux-arm64": "linux-arm64",
    "linux-x64": "linux-x64",
    "win32-x64": "windows-x64",
}


def pack(destination, target, source, project, guide):
    system, arch = target.split("-")
    program = "xx.exe" if system == "win32" else "xx"
    name = f"@luthiraa/xx-{target}"
    manifest = {"name": name, "version": project["version"], "os": [system], "cpu": [arch]}
    if system == "linux":
        manifest["libc"] = ["glibc"]
    readme = f"# {name}\n\nNative binary for [xx]({project['repository']}).\n"
    members = {
        "package.json": (json.dumps(manifest, indent=2) + "\n").encode(),
        program: (source / program).read_bytes(),
        "README.md": readme.encode(),
        "docs/GUIDE.md": guide,
        "THIRD-PARTY-NOTICES.txt": (source / "THIRD-PARTY-NOTICES.txt").read_bytes(),
    }
    with destination.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            for filename, content in members.items():
                if not content:
                    raise ValueError(f"empty {filename} for {target}")
                entry = tarfile.TarInfo(f"package/{filename}")
                entry.size = len(content)
                entry.mode = 0o755 if filename == program else 0o644
                archive.addfile(entry, io.BytesIO(content))
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input_dir", type=Path, help="directory containing " + ", ".join(TARGETS.values()))
    parser.add_argument("output_dir", type=Path, help="destination for tarballs, npm-shrinkwrap.json and SHA256SUMS")
    args = parser.parse_args()
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked", "--offline"], cwd=ROOT
    )
    project = next(p for p in json.loads(metadata)["packages"] if p["name"] == "xx")
    launcher = json.loads((ROOT / "package.json").read_bytes())
    if launcher["version"] != project["version"]:
        parser.error("package.json version must match Cargo.toml")
    dependencies = launcher["optionalDependencies"]
    if set(dependencies) != {f"@luthiraa/xx-{target}" for target in TARGETS}:
        parser.error("optionalDependencies must list exactly the native platform packages")
    root_fields = ("name", "version", "cpu", "license", "os", "bin", "engines", "optionalDependencies")
    packages = {"": {field: launcher[field] for field in root_fields if field in launcher}}
    shrinkwrap = {
        "name": launcher["name"], "version": launcher["version"], "lockfileVersion": 3,
        "requires": True, "packages": packages,
    }
    guide = (ROOT / "docs/GUIDE.md").read_bytes()
    args.output_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output_dir) as temp:
        stage = Path(temp)
        checksums = []
        for target, directory in TARGETS.items():
            archive = stage / f"{target}.tgz"
            native = pack(archive, target, args.input_dir / directory, project, guide)
            name = native.pop("name")
            url = urlsplit(dependencies[name])
            if url.scheme != "https" or not url.netloc or not url.path.endswith("/" + archive.name):
                parser.error(f"expected an HTTPS URL for {archive.name} in optionalDependencies")
            data = archive.read_bytes()
            checksums.append(f"{hashlib.sha256(data).hexdigest()}  {archive.name}\n")
            integrity = base64.b64encode(hashlib.sha512(data).digest()).decode()
            packages["node_modules/" + name] = {
                **native, "resolved": dependencies[name], "integrity": "sha512-" + integrity, "optional": True,
            }
        manifest = stage / "SHA256SUMS"
        manifest.write_bytes("".join(checksums).encode())
        lock = stage / "npm-shrinkwrap.json"
        lock.write_bytes((json.dumps(shrinkwrap, indent=2) + "\n").encode())
        for archive in sorted(stage.glob("*.tgz")):
            archive.replace(args.output_dir / archive.name)
        lock.replace(args.output_dir / lock.name)
        manifest.replace(args.output_dir / manifest.name)


if __name__ == "__main__":
    main()

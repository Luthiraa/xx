#!/bin/sh
# Exercise the public installer against a local copy of its platform tarball.
set -eu
archive=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/tools" "$root/assets"
name=$(basename "$archive")
cp "$archive" "$root/assets/$name"
(cd "$root/assets"; if command -v sha256sum >/dev/null; then sha256sum "$name"; else shasum -a 256 "$name"; fi) > "$root/assets/SHA256SUMS"
cat > "$root/tools/curl" <<'MOCK'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) dest=$2; shift 2;;
        --retry) shift 2;;
        -*) shift;;
        https://raw.githubusercontent.com/Luthiraa/xx/dist-v0.3.1/*) name=${1##*/}; shift;;
        *) exit 1;;
    esac
done
cp "$XX_FIXTURE/$name" "$dest"
MOCK
chmod +x "$root/tools/curl"
for app in gst-inspect-1.0 gst-launch-1.0; do ln -s /usr/bin/true "$root/tools/$app"; done
export XX_FIXTURE="$root/assets" XX_BIN_DIR="$root/bin" XX_DATA_DIR="$root/data"
export PATH="$root/tools:$XX_BIN_DIR:$PATH"
sh scripts/install.sh
sh scripts/install.sh
[ "$("$XX_BIN_DIR/xx" --version)" = 'xx 0.3.1' ]
[ -s "$XX_DATA_DIR/docs/GUIDE.md" ]
[ -s "$XX_DATA_DIR/THIRD-PARTY-NOTICES.txt" ]
printf 'invalid\n' >> "$root/assets/$name"
if sh scripts/install.sh; then echo 'corrupt archive accepted' >&2; exit 1; fi
[ "$("$XX_BIN_DIR/xx" --version)" = 'xx 0.3.1' ]

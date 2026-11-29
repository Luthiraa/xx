#!/bin/sh
# Exercise a release install with a private-download fixture and existing media tools.
set -eu
archive=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/tools" "$root/assets"
name=$(basename "$archive")
cp "$archive" "$root/assets/$name"
(cd "$root/assets"; if command -v sha256sum >/dev/null; then sha256sum "$name"; else shasum -a 256 "$name"; fi) > "$root/assets/SHA256SUMS"
cat > "$root/tools/gh" <<'MOCK'
#!/bin/sh
set -eu
[ "$1" = release ] && [ "$2" = download ] && [ "$3" = v0.2.2 ] || exit 1
shift 3
while [ "$#" -gt 0 ]; do
    case "$1" in
        --dir) dest=$2;;
        --repo) [ "$2" = github.com/Luthiraa/xx ];;
        --pattern) [ -f "$XX_FIXTURE/$2" ];;
        *) exit 1;;
    esac
    shift 2
done
cp "$XX_FIXTURE/"* "$dest/"
MOCK
chmod +x "$root/tools/gh"
for app in ffmpeg ffplay gst-inspect-1.0 gst-launch-1.0; do ln -s /usr/bin/true "$root/tools/$app"; done
export XX_FIXTURE="$root/assets" XX_BIN_DIR="$root/bin" XX_DATA_DIR="$root/data"
export PATH="$root/tools:$XX_BIN_DIR:$PATH"
sh scripts/install.sh
sh scripts/install.sh
[ "$("$XX_BIN_DIR/xx" --version)" = 'xx 0.2.2' ] && [ -s "$XX_DATA_DIR/docs/GUIDE.md" ]
printf 'invalid\n' > "$root/assets/SHA256SUMS"
if sh scripts/install.sh; then echo 'corrupted checksum accepted' >&2; exit 1; fi
[ "$("$XX_BIN_DIR/xx" --version)" = 'xx 0.2.2' ]

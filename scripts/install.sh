#!/bin/sh
# Install the public xx release for the current user.
set -eu

fail() { printf 'xx installer: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
audio_library() {
    ! ldd "$tmp/xx" 2>/dev/null | grep -q 'libasound.so.2 => not found'
}
capture_tools() {
    have gst-launch-1.0 && have gst-inspect-1.0 || return 1
    for plugin in pipewiresrc queue videorate videoconvert videoscale pnmenc fdsink; do
        gst-inspect-1.0 "$plugin" >/dev/null 2>&1 || return 1
    done
}

linux_dependencies() {
    audio_library && capture_tools && return 0
    if have apt-get; then
        set --
        as_root apt-get update
        if ! audio_library; then
            if apt-cache show libasound2t64 >/dev/null 2>&1; then set -- "$@" libasound2t64; else set -- "$@" libasound2; fi
        fi
        capture_tools || set -- "$@" gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-base gstreamer1.0-plugins-bad xdg-desktop-portal
        as_root apt-get install -y "$@"
    elif have dnf; then
        set --
        audio_library || set -- "$@" alsa-lib
        capture_tools || set -- "$@" gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-bad-free pipewire-gstreamer xdg-desktop-portal
        as_root dnf install -y "$@"
    elif have pacman; then
        set --
        audio_library || set -- "$@" alsa-lib
        capture_tools || set -- "$@" gstreamer gst-plugins-base gst-plugins-bad gst-plugin-pipewire xdg-desktop-portal
        as_root pacman -S --needed --noconfirm "$@"
    else
        fail "install libasound.so.2 and the GStreamer PipeWire/base/bad plug-ins with your distribution's package manager, then rerun"
    fi
    audio_library && capture_tools || fail "the ALSA library or GStreamer capture plug-ins are still unavailable"
}

main() {
    version=0.3.1
    base="https://raw.githubusercontent.com/Luthiraa/xx/dist-v$version"
    case "$(uname -s)/$(uname -m)" in
        Darwin/arm64) platform=darwin-arm64;;
        Darwin/x86_64) platform=darwin-x64;;
        Linux/x86_64) platform=linux-x64;;
        Linux/aarch64|Linux/arm64) platform=linux-arm64;;
        *) fail 'no native archive for this platform; see the source build instructions in docs/GUIDE.md';;
    esac
    have curl || fail 'install curl to download xx'
    binary_dir=${XX_BIN_DIR:-"$HOME/.local/bin"}
    data_dir=${XX_DATA_DIR:-"${XDG_DATA_HOME:-$HOME/.local/share}/xx"}
    [ ! -d "$binary_dir/xx" ] || fail "$binary_dir/xx is a directory"
    archive="$platform.tgz"
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/xx-install.XXXXXXXX")
    staged=''
    trap 'rm -rf "$tmp"; if [ -n "$staged" ]; then rm -f "$staged"; fi' EXIT
    trap 'exit 1' HUP INT TERM
    for file in SHA256SUMS "$archive"; do
        curl -fsSL --retry 2 -o "$tmp/$file" "$base/$file" || fail "could not download $base/$file"
    done
    expected=$(awk -v name="$archive" '$2 == name { print $1 }' "$tmp/SHA256SUMS")
    if have sha256sum; then digest=$(sha256sum "$tmp/$archive"); else digest=$(shasum -a 256 "$tmp/$archive"); fi
    [ "${digest%% *}" = "$expected" ] || fail "SHA-256 verification failed for $archive"
    tar -xzf "$tmp/$archive" -C "$tmp" --strip-components=1 package/xx package/README.md package/docs/GUIDE.md package/THIRD-PARTY-NOTICES.txt
    case "$platform" in linux-*) linux_dependencies;; esac
    [ "$("$tmp/xx" --version)" = "xx $version" ] || fail "this executable could not run on this OS"

    mkdir -p "$binary_dir" "$data_dir/docs"
    install -m 644 "$tmp/README.md" "$tmp/THIRD-PARTY-NOTICES.txt" "$data_dir/"
    install -m 644 "$tmp/docs/GUIDE.md" "$data_dir/docs/"
    staged=$(mktemp "$binary_dir/.xx.XXXXXXXX")
    install -m 755 "$tmp/xx" "$staged"
    mv -f "$staged" "$binary_dir/xx"
    staged=''
    printf 'Installed xx %s at %s/xx\n' "$version" "$binary_dir"

    case ":$PATH:" in *":$binary_dir:"*) return;; esac
    if [ -z "${XX_BIN_DIR:-}" ]; then
        shell_name=${SHELL:-sh}
        case "${shell_name##*/}" in
            zsh) profile="${ZDOTDIR:-$HOME}/.zshrc";;
            bash) if [ "$(uname -s)" = Darwin ]; then profile="$HOME/.bash_profile"; else profile="$HOME/.bashrc"; fi;;
            fish) fish -c 'fish_add_path "$HOME/.local/bin"'; profile="";;
            *) profile="$HOME/.profile";;
        esac
        if [ -n "$profile" ]; then
            line='export PATH="$HOME/.local/bin:$PATH"'
            if ! grep -Fqx "$line" "$profile" 2>/dev/null; then printf '\n%s\n' "$line" >> "$profile"; fi
        fi
    fi
    printf 'Try it now with "%s/xx" chat\n' "$binary_dir"
}

main "$@"

#!/bin/sh
# Install the private xx release for the current user.
set -eu

fail() { printf 'xx installer: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
voice_tools() { have ffmpeg && have ffplay; }
capture_tools() {
    have gst-launch-1.0 && have gst-inspect-1.0 || return 1
    for plugin in pipewiresrc queue videorate videoconvert videoscale pnmenc fdsink; do
        gst-inspect-1.0 "$plugin" >/dev/null 2>&1 || return 1
    done
}

mac_dependencies() {
    voice_tools && return 0
    for prefix in /opt/homebrew /usr/local; do
        if [ -x "$prefix/bin/brew" ]; then PATH="$prefix/bin:$PATH"; break; fi
    done
    voice_tools && return 0
    if ! have brew; then
        printf '%s\n' 'Installing Homebrew to provide ffmpeg and ffplay.'
        curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh -o "$tmp/homebrew.sh"
        /bin/bash "$tmp/homebrew.sh" </dev/tty
        case "$platform" in macos-arm64) PATH="/opt/homebrew/bin:$PATH";; *) PATH="/usr/local/bin:$PATH";; esac
    fi
    brew install ffmpeg
    voice_tools || fail "the FFmpeg package must provide both ffmpeg and ffplay"
}

linux_dependencies() {
    voice_tools && capture_tools && return 0
    if have apt-get; then
        set --
        voice_tools || set -- "$@" ffmpeg
        capture_tools || set -- "$@" gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-base gstreamer1.0-plugins-bad xdg-desktop-portal
        as_root apt-get update
        as_root apt-get install -y "$@"
    elif have dnf; then
        set --
        voice_tools || set -- "$@" ffmpeg-free
        capture_tools || set -- "$@" gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-bad-free pipewire-gstreamer xdg-desktop-portal
        as_root dnf install -y "$@"
    elif have pacman; then
        set --
        voice_tools || set -- "$@" ffmpeg
        capture_tools || set -- "$@" gstreamer gst-plugins-base gst-plugins-bad gst-plugin-pipewire xdg-desktop-portal
        as_root pacman -S --needed --noconfirm "$@"
    else
        fail "install ffmpeg, ffplay and the GStreamer PipeWire/base/bad plug-ins with your distribution's package manager, then rerun"
    fi
    voice_tools && capture_tools || fail "the FFmpeg tools or GStreamer capture plug-ins are still unavailable"
}

main() {
    tag=v0.2.0
    case "$(uname -s)/$(uname -m)" in
        Darwin/arm64) platform=macos-arm64;;
        Darwin/x86_64) platform=macos-x86_64;;
        Linux/x86_64) platform=linux-x86_64;;
        Linux/aarch64|Linux/arm64) platform=linux-arm64;;
        *) fail 'no native archive for this platform; see the source build instructions in docs/GUIDE.md';;
    esac
    have gh || fail 'install the GitHub CLI and sign in with an account that can read Luthiraa/xx'
    binary_dir=${XX_BIN_DIR:-"$HOME/.local/bin"}
    data_dir=${XX_DATA_DIR:-"${XDG_DATA_HOME:-$HOME/.local/share}/xx"}
    [ ! -d "$binary_dir/xx" ] || fail "$binary_dir/xx is a directory"
    archive="xx-${tag#v}-$platform.tar.gz"
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/xx-install.XXXXXXXX")
    staged=''
    trap 'rm -rf "$tmp"; if [ -n "$staged" ]; then rm -f "$staged"; fi' EXIT
    trap 'exit 1' HUP INT TERM
    gh release download "$tag" --repo github.com/Luthiraa/xx --pattern "$archive" --pattern SHA256SUMS --dir "$tmp" ||
        fail "could not download $tag; check gh auth status and your access to Luthiraa/xx"
    expected=$(awk -v name="$archive" '$2 == name { print $1 }' "$tmp/SHA256SUMS")
    if have sha256sum; then digest=$(sha256sum "$tmp/$archive"); else digest=$(shasum -a 256 "$tmp/$archive"); fi
    [ "${digest%% *}" = "$expected" ] || fail "SHA-256 verification failed for $archive"
    tar -xzf "$tmp/$archive" -C "$tmp" xx README.md docs/GUIDE.md THIRD-PARTY-NOTICES.txt
    [ "$("$tmp/xx" --version)" = "xx ${tag#v}" ] || fail "this executable could not run on this OS"

    original_path=$PATH
    case "$platform" in macos-*) mac_dependencies;; linux-*) linux_dependencies;; esac
    mkdir -p "$binary_dir" "$data_dir/docs"
    # A newly installed Homebrew may not be on this user's shell path yet.
    if [ "$original_path" != "$PATH" ]; then
        for tool in ffmpeg ffplay; do
            if ! (PATH=$original_path; have "$tool") && [ ! -e "$binary_dir/$tool" ]; then
                ln -s "$(command -v "$tool")" "$binary_dir/$tool"
            fi
        done
    fi
    install -m 644 "$tmp/README.md" "$tmp/THIRD-PARTY-NOTICES.txt" "$data_dir/"
    install -m 644 "$tmp/docs/GUIDE.md" "$data_dir/docs/"
    staged=$(mktemp "$binary_dir/.xx.XXXXXXXX")
    install -m 755 "$tmp/xx" "$staged"
    mv -f "$staged" "$binary_dir/xx"
    staged=''
    printf 'Installed %s at %s/xx\n' "$tag" "$binary_dir"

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
    printf 'Try it now with "%s/xx" demo\n' "$binary_dir"
}

main "$@"

#!/bin/sh
# Installs bt on macOS and Linux:
#   curl -fsSL https://raw.githubusercontent.com/BackTape-Language/backtape/main/install.sh | sh
# BT_VERSION picks a release (default: latest). BT_INSTALL_DIR picks the folder (default: ~/.local/bin).
set -eu

main() {
    repo="BackTape-Language/backtape"
    dir="${BT_INSTALL_DIR:-$HOME/.local/bin}"

    case "$(uname -s)" in
        Darwin) os=macos ;;
        Linux) os=linux ;;
        *) fail "this script is for macOS and Linux; on Windows use install.ps1, elsewhere 'cargo install backtape'" ;;
    esac
    case "$(uname -m)" in
        arm64 | aarch64) cpu=arm64 ;;
        x86_64 | amd64) cpu=x64 ;;
        *) fail "no prebuilt bt for $(uname -m); use 'cargo install backtape'" ;;
    esac

    name="bt-$os-$cpu.tar.gz"
    if [ -n "${BT_VERSION:-}" ]; then
        base="https://github.com/$repo/releases/download/v${BT_VERSION#v}"
    else
        base="https://github.com/$repo/releases/latest/download"
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $name"
    curl -fsSL --proto '=https' "$base/$name" -o "$tmp/$name" || fail "download failed: $base/$name"
    curl -fsSL --proto '=https' "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail "could not fetch checksums"

    want=$(awk -v n="$name" '$2 == n { print $1 }' "$tmp/SHA256SUMS")
    if command -v sha256sum >/dev/null 2>&1; then
        got=$(sha256sum "$tmp/$name" | awk '{ print $1 }')
    else
        got=$(shasum -a 256 "$tmp/$name" | awk '{ print $1 }')
    fi
    [ -n "$want" ] && [ "$want" = "$got" ] || fail "checksum of $name does not match; nothing was installed"

    tar -xzf "$tmp/$name" -C "$tmp" bt
    mkdir -p "$dir"
    # Replace rather than overwrite: macOS kills a program rewritten in place.
    rm -f "$dir/bt"
    mv "$tmp/bt" "$dir/bt"
    chmod +x "$dir/bt"
    echo "Installed $("$dir/bt" --version) to $dir/bt"
    echo "For the Rust, C and C++ translators run:  bt setup toolchain"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) echo "Add it to your PATH:  export PATH=\"$dir:\$PATH\"" ;;
    esac
}

fail() {
    echo "bt install: $*" >&2
    exit 1
}

main

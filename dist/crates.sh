#!/usr/bin/env bash
# How many popular small crates `bt add` can translate. Needs the network and cargo, so it is a
# script and not a test. Usage: dist/crates.sh [DIR WITH bt AND bt-feature-rust] (default target/debug)
# Prints one line per crate, then the counts and the reasons. Progress is the number it prints.
set -u
bin=$(cd "${1:-target/debug}" && pwd)
version=$("$bin/bt" --version | awk '{print $2}')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export BT_HOME="$work/home"
mkdir -p "$BT_HOME/features/$version/rust"
cp "$bin/bt-feature-rust" "$BT_HOME/features/$version/rust/"

crates="fnv heck memchr ryu byteorder once_cell semver bytes strsim tinyvec itoa bitflags fastrand hex
unicode-segmentation log base64 itertools either cfg-if unicode-width smallvec arrayvec indexmap md5
lazy_static adler crc32fast textwrap levenshtein"

worked=0
refused=0
: >"$work/reasons"
for name in $crates; do
    dir="$work/p-$name"
    mkdir -p "$dir"
    if (cd "$dir" && "$bin/bt" add "$name" >"$dir/out" 2>"$dir/err"); then
        worked=$((worked + 1))
        printf '%-22s ok\n' "$name"
    else
        refused=$((refused + 1))
        # The first line that says what is wrong, without the file name and line.
        why=$(grep -m1 -E 'error|refused|cannot|not supported|does not' "$dir/err" | sed -E 's/^[^ ]*:[0-9]+(:[0-9]+)?: //; s/^error: //' | cut -c1-110)
        printf '%-22s refused: %s\n' "$name" "${why:-$(head -1 "$dir/err" | cut -c1-110)}"
        echo "$why" >>"$work/reasons"
    fi
done
echo
echo "worked $worked, refused $refused, of $((worked + refused))"
echo
echo "reasons:"
sort "$work/reasons" | uniq -c | sort -rn

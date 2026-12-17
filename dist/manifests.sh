#!/bin/sh
# Writes the Homebrew formula and the Scoop manifest for a release.
#   dist/manifests.sh VERSION SHA256SUMS OUTDIR
set -eu
version=$1 sums=$2 out=$3
repo="BackTape-Language/backtape"
url="https://github.com/$repo/releases/download/v$version"

sum() {
    value=$(awk -v n="$1" '$2 == n { print $1 }' "$sums")
    [ -n "$value" ] || { echo "no checksum for $1" >&2; exit 1; }
    echo "$value"
}
mac_arm=$(sum bt-macos-arm64.tar.gz)
mac_x64=$(sum bt-macos-x64.tar.gz)
linux_arm=$(sum bt-linux-arm64.tar.gz)
linux_x64=$(sum bt-linux-x64.tar.gz)
windows=$(sum bt-windows-x64.zip)
windows_arm=$(sum bt-windows-arm64.zip)

mkdir -p "$out"
cat > "$out/backtape.rb" <<EOF
class Backtape < Formula
  desc "Small compiled language that can be decompiled back into itself"
  homepage "https://github.com/$repo"
  version "$version"
  license "BSD-3-Clause"

  on_macos do
    on_arm do
      url "$url/bt-macos-arm64.tar.gz"
      sha256 "$mac_arm"
    end
    on_intel do
      url "$url/bt-macos-x64.tar.gz"
      sha256 "$mac_x64"
    end
  end

  on_linux do
    on_arm do
      url "$url/bt-linux-arm64.tar.gz"
      sha256 "$linux_arm"
    end
    on_intel do
      url "$url/bt-linux-x64.tar.gz"
      sha256 "$linux_x64"
    end
  end

  def install
    bin.install "bt"
  end

  test do
    (testpath/"hi.bt").write "print! \"hi\"\n"
    assert_equal "hi\n", shell_output("#{bin}/bt run hi.bt")
  end
end
EOF

cat > "$out/backtape.json" <<EOF
{
    "version": "$version",
    "description": "Small compiled language that can be decompiled back into itself",
    "homepage": "https://github.com/$repo",
    "license": "BSD-3-Clause",
    "architecture": {
        "64bit": {
            "url": "$url/bt-windows-x64.zip",
            "hash": "$windows"
        },
        "arm64": {
            "url": "$url/bt-windows-arm64.zip",
            "hash": "$windows_arm"
        }
    },
    "bin": "bt.exe",
    "checkver": "github",
    "autoupdate": {
        "architecture": {
            "64bit": {
                "url": "https://github.com/$repo/releases/download/v\$version/bt-windows-x64.zip"
            },
            "arm64": {
                "url": "https://github.com/$repo/releases/download/v\$version/bt-windows-arm64.zip"
            }
        },
        "hash": {
            "url": "\$baseurl/SHA256SUMS"
        }
    }
}
EOF

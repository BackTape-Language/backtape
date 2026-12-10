//! One file that is both a `.cmd` batch script and a `sh` script, carrying a native program
//! for each system.

use crate::compile::Target;
use crate::sha256::sha256;

const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let mut b = [0u8; 4];
        b[1..1 + chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes(b);
        for i in 0..4 {
            out.push(if i <= chunk.len() { DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub fn script(programs: &[(Target, Vec<u8>)]) -> String {
    let all: Vec<u8> = programs.iter().flat_map(|p| p.1.iter().copied()).collect();
    let id: String = sha256(&all)[..8].iter().map(|b| format!("{b:02x}")).collect();

    // cmd reads from the top. To sh the same lines are a here-document it throws away.
    let windows = [
        "@echo off",
        "setlocal",
        &format!("set \"BT_DIR=%LOCALAPPDATA%\\backtape\\{id}\""),
        "set \"BT_SELF=%~f0\"",
        "if not exist \"%BT_DIR%\\p.exe\" (",
        "  mkdir \"%BT_DIR%\" 2>nul",
        "  powershell -NoProfile -ExecutionPolicy Bypass -Command \"$t = [IO.File]::ReadAllText($env:BT_SELF); $m = [regex]::Match($t, '(?s)\\n#<windows-x64>\\r?\\n(.*?)#</windows-x64>'); if (-not $m.Success) { exit 1 }; [IO.File]::WriteAllBytes($env:BT_DIR + '\\p.exe', [Convert]::FromBase64String(($m.Groups[1].Value -replace '[#\\s]', '')))\"",
        ")",
        "if not exist \"%BT_DIR%\\p.exe\" (echo this file carries no Windows program 1>&2 & exit /b 1)",
        "\"%BT_DIR%\\p.exe\" %*",
        "exit /b %errorlevel%",
    ]
    .join("\r\n");

    let unix = format!(
        r##"set -e
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) t=macos-arm64 ;;
  Darwin-x86_64) t=macos-x64 ;;
  Linux-x86_64) t=linux-x64 ;;
  Linux-aarch64 | Linux-arm64) t=linux-arm64 ;;
  *) t=unknown ;;
esac
d="${{XDG_CACHE_HOME:-$HOME/.cache}}/backtape/{id}"
if [ ! -x "$d/$t" ]; then
  grep -q "^#<$t>$" "$0" || {{ echo "$0 carries no program for this system ($t)" >&2; exit 1; }}
  mkdir -p "$d"
  sed -n "/^#<$t>$/,/^#<\/$t>$/p" "$0" | sed '1d;$d;s/^#//' | base64 --decode > "$d/$t.$$"
  chmod +x "$d/$t.$$"
  mv "$d/$t.$$" "$d/$t"
fi
exec "$d/$t" "$@"
"##
    );

    let mut out = format!(": <<'::END'\n{windows}\r\n::END\n{unix}");
    for (target, program) in programs {
        let name = target.name();
        out.push_str(&format!("#<{name}>\n"));
        let text = base64(program);
        for line in text.as_bytes().chunks(76) {
            out.push('#');
            out.push_str(std::str::from_utf8(line).unwrap());
            out.push('\n');
        }
        out.push_str(&format!("#</{name}>\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_known_values() {
        for (plain, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(super::base64(plain.as_bytes()), coded);
        }
    }
}

//! `rust! { .. }`, `c! { .. }` and `cpp! { .. }`: foreign code in a `.bt` file, translated before
//! anything else reads the file. The block stays where it was, as comments, and its translation is
//! appended behind a `//bt:inline LINE` mark. So line numbers do not move, and the text a program
//! carries is BackTape that needs no feature to build again.

use crate::{feature, package, sha256};
use std::path::Path;

/// Starts the translation of the blocks: the rest of the line is where the first block is.
pub const MARK: &str = "//bt:inline ";

struct Language {
    word: &'static str,
    name: &'static str,
    feature: &'static str,
    extension: &'static str,
    /// Keeps one language's generated helpers apart from another's.
    tag: &'static str,
}

const LANGUAGES: [Language; 3] = [
    Language { word: "rust!", name: "Rust", feature: "rust", extension: "rs", tag: "r" },
    Language { word: "c!", name: "C", feature: "cpp", extension: "c", tag: "c" },
    Language { word: "cpp!", name: "C++", feature: "cpp", extension: "cpp", tag: "x" },
];

struct Block {
    language: usize,
    /// Byte range of the whole block, from the word to the closing brace.
    from: usize,
    to: usize,
    /// Byte range between the braces.
    inside: (usize, usize),
    line: u32,
}

/// Where the block opened at `open` closes, reading strings and comments as the language does.
fn closing(text: &[u8], open: usize, rust: bool) -> Option<usize> {
    let (mut depth, mut i) = (0usize, open);
    let find = |from: usize, what: &[u8]| text.get(from..)?.windows(what.len()).position(|w| w == what).map(|p| from + p);
    while i < text.len() {
        let c = text[i];
        let next = text.get(i + 1).copied().unwrap_or(0);
        // The name or number this byte is stuck to: `u8` in `u8R"`, `1` in `1'000`.
        let word = &text[text[..i].iter().rposition(|b| !b.is_ascii_alphanumeric() && *b != b'_').map_or(0, |p| p + 1)..i];
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'/' if next == b'/' => i = find(i, b"\n")?,
            b'/' if next == b'*' => {
                let mut deep = 0;
                while i < text.len() {
                    if text[i..].starts_with(b"/*") && (rust || deep == 0) {
                        deep += 1;
                        i += 2;
                    } else if text[i..].starts_with(b"*/") {
                        deep -= 1;
                        i += 2;
                        if deep == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            // Raw strings: `r#".."#` and `R"x(..)x"`.
            b'r' if rust && matches!(word, b"" | b"b" | b"c") && (next == b'"' || next == b'#') => {
                let hashes = text[i + 1..].iter().take_while(|h| **h == b'#').count();
                if text.get(i + 1 + hashes) == Some(&b'"') {
                    let mut end = vec![b'"'];
                    end.resize(hashes + 1, b'#');
                    i = find(i + hashes + 2, &end)? + hashes;
                }
            }
            b'R' if !rust && matches!(word, b"" | b"L" | b"u" | b"U" | b"u8") && next == b'"' => {
                let paren = find(i + 2, b"(")?;
                let mut end = vec![b')'];
                end.extend_from_slice(&text[i + 2..paren]);
                end.push(b'"');
                i = find(paren, &end)? + end.len() - 1;
            }
            b'"' => {
                i += 1;
                while i < text.len() && text[i] != b'"' {
                    i += if text[i] == b'\\' { 2 } else { 1 };
                }
            }
            // A character, but not a lifetime or the `'` in `1'000`.
            b'\'' if rust || !word.first().is_some_and(u8::is_ascii_digit) => {
                if next == b'\\' {
                    i = find(i + 3, b"'")?;
                } else if let Some(end) = find(i + 2, b"'").filter(|e| *e <= i + 5) {
                    // At most one character, of up to four bytes.
                    if std::str::from_utf8(&text[i + 1..end]).is_ok_and(|s| s.chars().count() == 1) {
                        i = end;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The byte ranges of the blocks of other languages, from the start of their first line to their closing brace.
pub fn spans(source: &str) -> Result<Vec<(usize, usize)>, String> {
    Ok(blocks(source, "")?.iter().map(|b| (b.from, b.to)).collect())
}

fn blocks(source: &str, label: &str) -> Result<Vec<Block>, String> {
    // A program's own `fn c!` keeps meaning that function.
    let taken: Vec<bool> = LANGUAGES.iter().map(|l| source.contains(&format!("fn {}", l.word))).collect();
    let mut out: Vec<Block> = Vec::new();
    let (mut at, mut line) = (0, 1u32);
    for l in source.split_inclusive('\n') {
        let start = at;
        at += l.len();
        line += 1;
        if out.last().is_some_and(|b| start < b.to) {
            continue;
        }
        let found = LANGUAGES.iter().enumerate().find(|(i, lang)| !taken[*i] && l.strip_prefix(lang.word).is_some_and(|r| r.trim_start().starts_with('{')));
        let Some((language, lang)) = found else { continue };
        let open = start + l.find('{').unwrap_or(0);
        let fail = |why: &str| format!("{label}:{}: error: {why}", line - 1);
        let close = closing(source.as_bytes(), open, lang.extension == "rs").ok_or_else(|| fail(&format!("this {} block never closes", lang.name)))?;
        let rest = source[close + 1..].split('\n').next().unwrap_or("").trim();
        if !rest.is_empty() && !rest.starts_with("//") {
            return Err(fail("nothing can follow the closing brace of an inline block"));
        }
        out.push(Block { language, from: start, to: close + 1, inside: (open + 1, close), line: line - 1 });
    }
    Ok(out)
}

fn line_of(source: &str, at: usize) -> u32 {
    source[..at].matches('\n').count() as u32 + 1
}

/// Renames what the translators generate, which all ends in `__`, leaving strings alone.
fn tag_helpers(code: &str, tag: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut word = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in code.chars().chain(['\n']) {
        if !quoted && (c.is_alphanumeric() || c == '_') {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            out.push_str(&word);
            if word.ends_with("__") {
                out.push_str(tag);
            }
            word.clear();
        }
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
        out.push(c);
    }
    out.pop();
    out
}

/// What a translation depends on besides the block's text: the bytes of every header it includes by
/// name, and the headers of those, found beside the program like `-I` does. `None` when that cannot be
/// known (an include through a macro, or a file that is not there), so nothing is cached.
fn header_bytes(unit: &str, dir: &Path) -> Option<Vec<u8>> {
    let (mut seen, mut bytes) = (Vec::new(), Vec::new());
    let mut todo = vec![(unit.to_string(), dir.to_path_buf())];
    while let Some((text, from)) = todo.pop() {
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix('#').map(str::trim_start).and_then(|d| d.strip_prefix("include")) else { continue };
            let rest = rest.trim_start();
            // `<name>` is searched only in the `-I` folder, and a name that is not there is the system's.
            let (name, angle) = match rest.strip_prefix('<') {
                Some(r) => (r.split_once('>')?.0, true),
                None => (rest.strip_prefix('"')?.split_once('"')?.0, false),
            };
            // The including file's own folder first (not for `<name>`), then the program's, as a C compiler does.
            let mut places = vec![dir.join(name)];
            if !angle {
                places.insert(0, from.join(name));
            }
            let Some(path) = places.into_iter().find(|p| p.is_file()) else {
                if angle {
                    continue;
                }
                return None;
            };
            if seen.contains(&path) {
                continue;
            }
            let raw = std::fs::read(&path).ok()?;
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(&raw);
            todo.push((String::from_utf8_lossy(&raw).into_owned(), path.parent()?.to_path_buf()));
            seen.push(path);
        }
    }
    Some(bytes)
}

/// The BackTape for every block of one language, which `source` holds at the same line numbers.
fn translate(source: &str, label: &str, blocks: &[&Block], lang: &Language) -> Result<String, String> {
    let first = blocks[0].line;
    let fail = |line: u32, why: String| format!("{label}:{line}: error: {why}");
    // The foreign code on the lines it is on in the `.bt` file, so the translator's lines are right.
    let mut unit = String::new();
    for b in blocks {
        let open = line_of(source, b.inside.0);
        while (unit.matches('\n').count() as u32) + 1 < open {
            unit.push('\n');
        }
        unit.push_str(&source[b.inside.0..b.inside.1]);
        unit.push('\n');
    }
    // `#include "x.h"` looks beside the `.bt` file, which is what the translator is told with `-I`.
    let folder = std::path::absolute(Path::new(label).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))).map_err(|e| fail(first, format!("cannot find the folder of {label}: {e}")))?;
    let headers = if lang.feature == "cpp" { header_bytes(&unit, &folder) } else { Some(Vec::new()) };
    let mut key = format!("{}\0{}\0{unit}\0", lang.word, env!("CARGO_PKG_VERSION")).into_bytes();
    key.extend(headers.iter().flatten());
    let cache = feature::home().ok().filter(|_| headers.is_some());
    let cache = cache.map(|h| h.join("cache/inline").join(format!("{}.bt", package::hex(&sha256::sha256(&key)))));
    if let Some(text) = cache.as_ref().and_then(|c| std::fs::read_to_string(c).ok()) {
        return Ok(text);
    }
    if feature::path(lang.feature).is_err() {
        return Err(fail(first, format!("inline {} needs the {} feature: run bt feature add {}", lang.name, lang.feature, lang.feature)));
    }
    let work = package::Scratch::new()?;
    let file = work.0.join(format!("inline.{}", lang.extension));
    std::fs::write(&file, &unit).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    let mut args = vec!["translate".to_string(), "--out".into(), work.0.join("out").display().to_string()];
    if lang.feature == "rust" {
        args.push("--all".into());
    } else {
        args.extend(["-I".into(), folder.display().to_string()]);
    }
    args.push(file.display().to_string());
    let report = package::feature_translate(lang.feature, &args).map_err(|why| {
        // A compiler's first complaint, at the line of this file it is about.
        let marker = format!("inline.{}:", lang.extension);
        let said = why.lines().find_map(|l| {
            let (line, rest) = l.split_once(&marker)?.1.split_once(':')?;
            Some((line.parse().ok()?, rest.split_once("error: ")?.1))
        });
        match said {
            Some((line, what)) => fail(line, format!("in inline {}: {what}", lang.name)),
            None => fail(first, why),
        }
    })?;
    if let Some(r) = report.refused.first() {
        let line = if r.line == 0 { first } else { r.line };
        return Err(fail(line, format!("in inline {}: {}", lang.name, r.what())));
    }
    let written = report.written.first().ok_or_else(|| fail(first, format!("the {} feature wrote nothing", lang.feature)))?;
    let text = std::fs::read_to_string(written).map_err(|e| format!("cannot read {written}: {e}"))?;
    let entry = |l: &str| matches!(l.trim(), "main()" | "main__()" | "main!()") || l.starts_with("status := main__") || l.starts_with("result := main");
    if text.lines().any(entry) {
        return Err(fail(first, "an inline block cannot have a main".into()));
    }
    let text = tag_helpers(&text, lang.tag);
    // A header edited while the translator ran was read in a state the key does not describe.
    let cache = cache.filter(|_| lang.feature != "cpp" || header_bytes(&unit, &folder) == headers);
    if let Some(c) = cache {
        // Only a convenience, so nothing to report if it cannot be kept.
        let _ = c.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(c, &text);
    }
    Ok(text)
}

/// Where translated lines came from: each pair is a line of `text` and, from that line on, the line
/// of the same file to report. It is the function's, or before any function the first block's.
pub fn origins(text: &str) -> impl Iterator<Item = (u32, u32)> {
    let mut translated = false;
    text.lines().zip(1..).filter_map(move |(l, at)| {
        let line = if let Some(line) = l.strip_prefix(MARK) {
            translated = true;
            line
        } else if translated {
            l.strip_prefix("// from inline.")?.split_once(':')?.1
        } else {
            return None;
        };
        Some((at, line.trim().parse().ok()?))
    })
}

/// `source` with its inline blocks translated. Unchanged when it has none.
pub fn expand(source: String, label: &str) -> Result<String, String> {
    let found = blocks(&source, label)?;
    if found.is_empty() {
        return Ok(source);
    }
    let mut translated = String::new();
    for (i, lang) in LANGUAGES.iter().enumerate() {
        let these: Vec<&Block> = found.iter().filter(|b| b.language == i).collect();
        if !these.is_empty() {
            translated.push_str(&translate(&source, label, &these, lang)?);
        }
    }
    let mut out = String::new();
    let mut at = 0;
    for b in &found {
        out.push_str(&source[at..b.from]);
        let commented: Vec<String> = source[b.from..b.to].split('\n').map(|l| format!("// {l}").trim_end().to_string()).collect();
        out.push_str(&commented.join("\n"));
        at = b.to;
    }
    out.push_str(&source[at..]);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{MARK}{}\n{translated}", found[0].line));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braces_in_strings_comments_and_characters_do_not_close_a_block() {
        let rust = "rust! {\n    // }\n    /* } /* } */ */\n    pub fn f<'a>(s: &'a str) -> char { let _ = (r#\"}\"#, \"\\\"}\"); '}' }\n}\nprint! 1\n";
        let found = blocks(rust, "a.bt").unwrap();
        assert_eq!((found.len(), found[0].line, &rust[found[0].to..]), (1, 1, "\nprint! 1\n"));
        let cpp = "cpp! {\n    int n = 1'000'000; char c = '{';\n    const char *s = R\"x(})\" )x\";\n    auto w = u'}'; auto r = u8R\"(\"})\";\n}\n";
        let found = blocks(cpp, "a.bt").unwrap();
        assert_eq!(&cpp[found[0].to..], "\n");
        assert!(blocks("c! {\n", "a.bt").is_err());
        assert!(blocks("fn c!(m: {str: int}) {}\nc! {\"a\": 1}\n", "a.bt").unwrap().is_empty());
    }

    #[test]
    fn generated_names_are_tagged_and_strings_are_not() {
        assert_eq!(tag_helpers("fit_i32__(x) + \"a__\\\"b__\"", "c"), "fit_i32__c(x) + \"a__\\\"b__\"");
    }

    #[test]
    fn headers_found_by_name_are_part_of_what_a_translation_depends_on() {
        let dir = std::env::temp_dir().join(format!("bt-headers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.h"), "#include \"sub/b.h\"\n").unwrap();
        std::fs::write(dir.join("sub/b.h"), "one").unwrap();
        let with = |unit: &str| header_bytes(unit, &dir);
        let first = with("#include \"a.h\"").unwrap();
        std::fs::write(dir.join("sub/b.h"), "two").unwrap();
        assert_ne!(first, with("#include  \"a.h\"").unwrap(), "a header of a header changed");
        assert_eq!(with("#include <stdio.h>\n  #include<math.h>\nconst char *s = \"#include\";"), Some(Vec::new()));
        // `<name>` finds a header beside the program, because the translator is given `-I` for that folder.
        std::fs::write(dir.join("cfg.h"), "one").unwrap();
        let angle = with("#include <cfg.h>").unwrap();
        assert!(!angle.is_empty());
        std::fs::write(dir.join("cfg.h"), "two").unwrap();
        assert_ne!(angle, with("#include <cfg.h>").unwrap(), "a header found with <> changed");
        // What cannot be known is not cached.
        for unit in ["#include \"gone.h\"", "#define H \"a.h\"\n#include H", "#include_next \"a.h\""] {
            assert!(with(unit).is_none(), "{unit}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

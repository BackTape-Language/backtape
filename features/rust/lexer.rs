//! Rust source into tokens. Comments (nested block comments too) and doc comments are dropped.

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Lifetime(String),
    /// Digits as written without underscores or suffix, and the suffix (`u8`, `f64`, ...).
    Int(String, String),
    Float(String, String),
    Str(String),
    Char(char),
    Byte(u8),
    ByteStr(Vec<u8>),
    /// An operator or punctuation, longest match: `..=`, `::`, `=>`.
    P(&'static str),
    Open(char),
    Close(char),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    /// Whether whitespace came right before it; macros need that to tell `a b` from `ab`.
    pub space: bool,
}

const PUNCT: &[&str] = &[
    "<<=", ">>=", "...", "..=", "::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=",
    "^=", "&=", "|=", "<<", ">>", "..", "+", "-", "*", "/", "%", "^", "!", "&", "|", "=", "<", ">", "@", ".", ",",
    ";", ":", "#", "$", "?", "~", "_",
];

pub fn lex(src: &str) -> Result<Vec<Token>, (u32, String)> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut line = 1u32;
    let mut out: Vec<Token> = Vec::new();
    let mut space = true;
    macro_rules! fail {
        ($($arg:tt)*) => {
            return Err((line, format!($($arg)*)))
        };
    }
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            space = true;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            space = true;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            space = true;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            let mut depth = 1;
            i += 2;
            while depth > 0 {
                match (chars.get(i), chars.get(i + 1)) {
                    (None, _) => fail!("an unclosed block comment"),
                    (Some('/'), Some('*')) => {
                        depth += 1;
                        i += 2;
                    }
                    (Some('*'), Some('/')) => {
                        depth -= 1;
                        i += 2;
                    }
                    (Some('\n'), _) => {
                        line += 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            space = true;
            continue;
        }
        let start_line = line;
        let push = |tok: Tok, out: &mut Vec<Token>, space: &mut bool| {
            out.push(Token { tok, line: start_line, space: *space });
            *space = false;
        };
        // Raw strings and raw identifiers, byte strings: r"..", r#".."#, b"..", br"..", b'x', r#name.
        if c == 'r' || c == 'b' {
            let mut j = i;
            let byte = chars[j] == 'b';
            if byte {
                j += 1;
            }
            if chars.get(j) == Some(&'r') && matches!(chars.get(j + 1), Some('"') | Some('#')) {
                j += 1;
                let mut hashes = 0;
                while chars.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if chars.get(j) == Some(&'"') {
                    j += 1;
                    let mut text = String::new();
                    loop {
                        match chars.get(j) {
                            None => fail!("an unclosed raw string"),
                            Some('"') if (0..hashes).all(|k| chars.get(j + 1 + k) == Some(&'#')) => {
                                j += 1 + hashes;
                                break;
                            }
                            Some(&ch) => {
                                if ch == '\n' {
                                    line += 1;
                                }
                                text.push(ch);
                                j += 1;
                            }
                        }
                    }
                    i = j;
                    let tok = if byte { Tok::ByteStr(text.into_bytes()) } else { Tok::Str(text) };
                    push(tok, &mut out, &mut space);
                    continue;
                } else if !byte && hashes == 1 {
                    // r#ident
                    let begin = j;
                    while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    let name: String = chars[begin..j].iter().collect();
                    i = j;
                    push(Tok::Ident(name), &mut out, &mut space);
                    continue;
                }
            }
            if byte && chars.get(i + 1) == Some(&'\'') {
                let (ch, next) = char_literal(&chars, i + 2).ok_or((line, "a bad byte literal".to_string()))?;
                i = next;
                push(Tok::Byte(ch as u8), &mut out, &mut space);
                continue;
            }
            if byte && chars.get(i + 1) == Some(&'"') {
                let (text, next, lines) = string_literal(&chars, i + 2).ok_or((line, "an unclosed string".to_string()))?;
                line += lines;
                i = next;
                push(Tok::ByteStr(text.chars().map(|c| c as u8).collect()), &mut out, &mut space);
                continue;
            }
        }
        if c.is_alphabetic() || c == '_' {
            let begin = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[begin..i].iter().collect();
            if word == "_" {
                push(Tok::P("_"), &mut out, &mut space);
            } else {
                push(Tok::Ident(word), &mut out, &mut space);
            }
            continue;
        }
        if c.is_ascii_digit() {
            let begin = i;
            let radix = match (c, chars.get(i + 1)) {
                ('0', Some('x')) => 16,
                ('0', Some('o')) => 8,
                ('0', Some('b')) => 2,
                _ => 10,
            };
            if radix != 10 {
                i += 2;
            }
            let digits_from = i;
            while i < chars.len() && (chars[i].is_digit(radix) || chars[i] == '_') {
                i += 1;
            }
            let mut float = false;
            if radix == 10 {
                // `1.5`, but not `1..2` and not `1.max(2)`.
                if chars.get(i) == Some(&'.')
                    && chars.get(i + 1) != Some(&'.')
                    && !chars.get(i + 1).is_some_and(|c| c.is_alphabetic() || *c == '_')
                {
                    float = true;
                    i += 1;
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                        i += 1;
                    }
                }
                if matches!(chars.get(i), Some('e') | Some('E'))
                    && (chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())
                        || (matches!(chars.get(i + 1), Some('+') | Some('-')) && chars.get(i + 2).is_some_and(|c| c.is_ascii_digit())))
                {
                    float = true;
                    i += 2;
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                        i += 1;
                    }
                }
            }
            let digits: String = chars[digits_from..i].iter().filter(|c| **c != '_').collect();
            let sfx_from = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let suffix: String = chars[sfx_from..i].iter().collect();
            let _ = begin;
            let digits = match radix {
                10 => digits,
                16 => format!("0x{digits}"),
                8 => format!("0o{digits}"),
                _ => format!("0b{digits}"),
            };
            if float || suffix == "f64" || suffix == "f32" {
                push(Tok::Float(digits, suffix), &mut out, &mut space);
            } else {
                push(Tok::Int(digits, suffix), &mut out, &mut space);
            }
            continue;
        }
        if c == '"' {
            let (text, next, lines) = string_literal(&chars, i + 1).ok_or((line, "an unclosed string".to_string()))?;
            line += lines;
            i = next;
            push(Tok::Str(text), &mut out, &mut space);
            continue;
        }
        if c == '\'' {
            // A character, or a lifetime like 'a or 'static.
            if let Some((ch, next)) = char_literal(&chars, i + 1) {
                i = next;
                push(Tok::Char(ch), &mut out, &mut space);
                continue;
            }
            let begin = i + 1;
            let mut j = begin;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j == begin {
                fail!("a stray quote");
            }
            let name: String = chars[begin..j].iter().collect();
            i = j;
            push(Tok::Lifetime(name), &mut out, &mut space);
            continue;
        }
        if matches!(c, '(' | '[' | '{') {
            i += 1;
            push(Tok::Open(c), &mut out, &mut space);
            continue;
        }
        if matches!(c, ')' | ']' | '}') {
            i += 1;
            push(Tok::Close(c), &mut out, &mut space);
            continue;
        }
        let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
        match PUNCT.iter().find(|p| rest.starts_with(**p)) {
            Some(p) => {
                i += p.chars().count();
                push(Tok::P(p), &mut out, &mut space);
            }
            None => fail!("the character '{c}'"),
        }
    }
    out.push(Token { tok: Tok::Eof, line, space: true });
    Ok(out)
}

/// The text of a string whose opening quote came before `i`; its end, and the lines it spans.
fn string_literal(chars: &[char], mut i: usize) -> Option<(String, usize, u32)> {
    let mut text = String::new();
    let mut lines = 0;
    loop {
        match *chars.get(i)? {
            '"' => return Some((text, i + 1, lines)),
            '\\' => match *chars.get(i + 1)? {
                '\n' => {
                    // A backslash at the end of a line eats the newline and the next line's indent.
                    lines += 1;
                    i += 2;
                    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                        if chars[i] == '\n' {
                            lines += 1;
                        }
                        i += 1;
                    }
                }
                _ => {
                    let (c, next) = escape(chars, i)?;
                    text.push(c);
                    i = next;
                }
            },
            c => {
                if c == '\n' {
                    lines += 1;
                }
                text.push(c);
                i += 1;
            }
        }
    }
}

/// A character literal whose opening quote came before `i`, if one is there.
fn char_literal(chars: &[char], i: usize) -> Option<(char, usize)> {
    let (c, next) = match *chars.get(i)? {
        '\\' => escape(chars, i)?,
        '\'' | '\n' => return None,
        c => (c, i + 1),
    };
    (chars.get(next) == Some(&'\'')).then_some((c, next + 1))
}

/// The escape starting at the backslash at `i`.
fn escape(chars: &[char], i: usize) -> Option<(char, usize)> {
    Some(match *chars.get(i + 1)? {
        'n' => ('\n', i + 2),
        'r' => ('\r', i + 2),
        't' => ('\t', i + 2),
        '\\' => ('\\', i + 2),
        '0' => ('\0', i + 2),
        '\'' => ('\'', i + 2),
        '"' => ('"', i + 2),
        'x' => {
            let hex: String = chars.get(i + 2..i + 4)?.iter().collect();
            (char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?, i + 4)
        }
        'u' => {
            if chars.get(i + 2) != Some(&'{') {
                return None;
            }
            let mut j = i + 3;
            let mut hex = String::new();
            while *chars.get(j)? != '}' {
                if chars[j] != '_' {
                    hex.push(chars[j]);
                }
                j += 1;
            }
            (char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?, j + 1)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        lex(src).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn numbers_keep_their_suffix_and_ranges_are_not_floats() {
        assert_eq!(toks("1_000u64 0xFF 2.5e3 1..2 3..=4 7.max(1) 1f64")[..4], [
            Tok::Int("1000".into(), "u64".into()),
            Tok::Int("0xFF".into(), "".into()),
            Tok::Float("2.5e3".into(), "".into()),
            Tok::Int("1".into(), "".into()),
        ]);
        let t = toks("1..2 3..=4 7.max(1) 1f64");
        assert!(t.contains(&Tok::P("..")) && t.contains(&Tok::P("..=")));
        assert!(t.contains(&Tok::Int("7".into(), "".into())) && t.contains(&Tok::Float("1".into(), "f64".into())));
    }

    #[test]
    fn a_quote_is_a_char_or_a_lifetime() {
        assert_eq!(toks("'a' '\\n' '\\u{e9}' 'static &'a str"), vec![
            Tok::Char('a'),
            Tok::Char('\n'),
            Tok::Char('é'),
            Tok::Lifetime("static".into()),
            Tok::P("&"),
            Tok::Lifetime("a".into()),
            Tok::Ident("str".into()),
            Tok::Eof
        ]);
    }

    #[test]
    fn strings_raw_strings_and_nested_comments() {
        let t = toks("\"a\\tb\" r#\"x\"y\"# b\"hi\" b'z' /* a /* nested */ still */ x // gone\ny");
        assert_eq!(t[0], Tok::Str("a\tb".into()));
        assert_eq!(t[1], Tok::Str("x\"y".into()));
        assert_eq!(t[2], Tok::ByteStr(b"hi".to_vec()));
        assert_eq!(t[3], Tok::Byte(b'z'));
        assert_eq!(t[4], Tok::Ident("x".into()));
        assert_eq!(t[5], Tok::Ident("y".into()));
    }

    #[test]
    fn lines_are_counted_through_comments_and_strings() {
        let t = lex("a\n/* x\ny */ b \"p\nq\" c").unwrap();
        assert_eq!(t.iter().map(|t| t.line).collect::<Vec<_>>(), vec![1, 3, 3, 4, 4]);
    }

    #[test]
    fn longest_punctuation_wins() {
        assert_eq!(toks("a ..= b >>= c => d :: e -> f")
            .into_iter()
            .filter_map(|t| if let Tok::P(p) = t { Some(p) } else { None })
            .collect::<Vec<_>>(), vec!["..=", ">>=", "=>", "::", "->"]);
    }
}

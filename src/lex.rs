//! Source text to tokens.

use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Lit(String),
    /// Source of an interpolated `{...}`, with the position where it starts.
    Code(String, u32, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i64),
    Float(f64),
    Str(Vec<Part>),
    Ident(String),
    Punct(&'static str),
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    pub col: u32,
    /// Whitespace came before this token. Tells `f(x)` from `f (x)`.
    pub space: bool,
}

// Longest first.
pub const PUNCT: &[&str] = &[
    "**=", "**", "[<", ">]", ":=", "==", "!=", "<=", ">=", "<<", ">>", "->", "=>", "+=", "-=", "*=", "/=", "%=",
    "&=", "|=", "^=", "..", "??", "?", "+", "-", "*", "/", "%", "&", "|", "^", "<", ">", "=", "(", ")", "[",
    "]", "{", "}", ",", ".", ":", ";", "$", "~",
];

pub fn lex(src: &str, line: u32, col: u32) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut lx = Lexer { chars, pos: 0, line, col };
    let mut out = Vec::new();
    // A script may start with '#!/usr/bin/env bt'.
    if col == 1 && src.starts_with("#!") {
        while lx.peek().is_some_and(|c| c != '\n') {
            lx.bump();
        }
    }
    loop {
        let space = lx.skip_blank();
        let (line, col) = (lx.line, lx.col);
        let mut push = |tok| out.push(Token { tok, line, col, space });
        let Some(c) = lx.peek() else {
            push(Tok::Newline);
            push(Tok::Eof);
            return Ok(out);
        };
        if c == '\n' {
            lx.bump();
            push(Tok::Newline);
        } else if c.is_ascii_digit() {
            push(lx.number()?);
        } else if c.is_alphabetic() || c == '_' {
            let mut s = String::new();
            while let Some(c) = lx.peek().filter(|c| c.is_alphanumeric() || *c == '_') {
                s.push(c);
                lx.bump();
            }
            // `read!` is a name; `x!=1` is not.
            if lx.peek() == Some('!') && lx.peek_at(1) != Some('=') {
                s.push('!');
                lx.bump();
            }
            push(Tok::Ident(s));
        } else if c == '"' {
            push(Tok::Str(lx.string()?));
        } else {
            let found = PUNCT
                .iter()
                .find(|p| p.chars().enumerate().all(|(i, ch)| lx.peek_at(i) == Some(ch)));
            match found {
                Some(p) => {
                    for _ in 0..p.len() {
                        lx.bump();
                    }
                    push(Tok::Punct(p));
                }
                None if c == '\'' => {
                    return Err(Error::new(line, col, "text goes between double quotes".into()).help("write \"tape\", not 'tape'"));
                }
                None => {
                    let hint = if c == '!' { ": write 'not x' to negate ('!' only ends effect names)" } else { "" };
                    let shown = if c.is_control() { format!("{c:?}") } else { format!("'{c}'") };
                    return Err(Error::new(line, col, format!("unexpected character {shown}{hint}")));
                }
            }
        }
    }
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    col: u32,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn err(&self, msg: &str) -> Error {
        Error::new(self.line, self.col, msg.to_string())
    }

    fn skip_blank(&mut self) -> bool {
        let mut skipped = self.pos == 0;
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r') => {
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.bump();
                    }
                }
                _ => return skipped,
            }
            skipped = true;
        }
    }

    fn number(&mut self) -> Result<Tok, Error> {
        let start = self.pos;
        let mut s = String::new();
        // `p.0.1` is part 1 of part 0, not 0.1. `0..2.5` has two dots, and the 2 of "{x:.2}" counts decimals.
        let before = |end: usize| self.chars[..end].iter().rev().find(|c| !matches!(c, ' ' | '\t'));
        let part = start > 1 && self.chars[start - 1] == '.' && !matches!(before(start - 1), Some('.' | ':'));
        if !part && self.peek() == Some('0') && matches!(self.peek_at(1), Some('x' | 'b')) {
            self.bump();
            let radix = if self.bump() == Some('x') { 16 } else { 2 };
            while let Some(c) = self.peek().filter(|c| c.is_ascii_alphanumeric() || *c == '_') {
                self.bump();
                if c != '_' {
                    s.push(c);
                }
            }
            let v = u64::from_str_radix(&s, radix).map_err(|_| self.err("bad number"))?;
            return Ok(Tok::Int(v as i64));
        }
        let mut float = false;
        while let Some(c) = self.peek().filter(|c| !part || c.is_ascii_digit()) {
            let exp_sign = matches!(c, '+' | '-') && s.ends_with(['e', 'E']);
            if c.is_ascii_digit() || exp_sign {
                s.push(c);
            } else if (c == '.' && !float && self.peek_at(1).is_some_and(|d| d.is_ascii_digit()))
                || (matches!(c, 'e' | 'E') && self.peek_at(1).is_some_and(|d| d.is_ascii_digit() || d == '-' || d == '+'))
            {
                float = true;
                s.push(c);
            } else if c != '_' {
                break;
            }
            self.bump();
        }
        if part && s.len() > 1 && s.starts_with('0') {
            return Err(self.err("a part has no zeros in front").help("the first part is .0, the second .1"));
        }
        if float {
            s.parse().map(Tok::Float).map_err(|_| self.err("bad number"))
        } else {
            // 9223372036854775808 only fits as the smallest int, after a minus.
            let v: u64 = s.parse().map_err(|_| self.err("number too large"))?;
            let negated = self.chars[..start].iter().rev().find(|c| !matches!(c, ' ' | '\t')) == Some(&'-');
            if v > 1 << 63 || (v == 1 << 63 && !negated) {
                return Err(self.err("number too large"));
            }
            Ok(Tok::Int(v as i64))
        }
    }

    fn string(&mut self) -> Result<Vec<Part>, Error> {
        let (line, col) = (self.line, self.col);
        self.bump();
        let mut parts = Vec::new();
        let mut lit = String::new();
        loop {
            match self.bump() {
                None | Some('\n') => return Err(Error::new(line, col, "string is not closed".into()).help("end it with a second '\"' on the same line")),
                Some('"') => break,
                Some('\\') => match self.bump() {
                    Some('n') => lit.push('\n'),
                    Some('t') => lit.push('\t'),
                    Some('r') => lit.push('\r'),
                    Some('0') => lit.push('\0'),
                    Some(c @ ('"' | '\\' | '{' | '}')) => lit.push(c),
                    _ => return Err(self.err("unknown escape")),
                },
                Some('{') => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(std::mem::take(&mut lit)));
                    }
                    let (line, col) = (self.line, self.col);
                    let mut code = String::new();
                    let mut depth = 0;
                    let mut quoted = false;
                    loop {
                        let c = self.bump().filter(|c| *c != '\n').ok_or_else(|| self.err("'{' is not closed in string"))?;
                        match c {
                            '\\' if quoted => {
                                code.push(c);
                                code.extend(self.bump());
                                continue;
                            }
                            '"' => quoted = !quoted,
                            '{' if !quoted => depth += 1,
                            '}' if !quoted && depth == 0 => break,
                            '}' if !quoted => depth -= 1,
                            _ => {}
                        }
                        code.push(c);
                    }
                    parts.push(Part::Code(code, line, col));
                }
                Some(c) => lit.push(c),
            }
        }
        if !lit.is_empty() || parts.is_empty() {
            parts.push(Part::Lit(lit));
        }
        Ok(parts)
    }
}

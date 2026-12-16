//! The little JSON that `bt` and the feature programs pass around.

use std::fmt::Write;

pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A whole document. For the reports and `cargo metadata`, which are small enough to hold.
#[derive(Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> &Value {
        match self {
            Value::Object(o) => o.iter().find(|e| e.0 == key).map_or(&Value::Null, |e| &e.1),
            _ => &Value::Null,
        }
    }
    pub fn str(&self) -> &str {
        match self {
            Value::Str(s) => s,
            _ => "",
        }
    }
    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
    pub fn num(&self) -> f64 {
        match self {
            Value::Num(n) => *n,
            _ => 0.0,
        }
    }
}

/// Deeper than any of these documents go; further would overflow the stack.
const DEEPEST: u32 = 200;

pub fn parse(text: &str) -> Result<Value, String> {
    let mut at = 0;
    let v = value(text.as_bytes(), &mut at, 0)?;
    space(text.as_bytes(), &mut at);
    if at < text.len() {
        return Err(format!("more after the JSON value at byte {at}"));
    }
    Ok(v)
}

fn space(t: &[u8], at: &mut usize) {
    while t.get(*at).is_some_and(|c| c.is_ascii_whitespace()) {
        *at += 1;
    }
}

fn value(t: &[u8], at: &mut usize, depth: u32) -> Result<Value, String> {
    let bad = |at: usize| format!("not JSON at byte {at}");
    if depth > DEEPEST {
        return Err("JSON nested too deeply".into());
    }
    space(t, at);
    match t.get(*at) {
        Some(b'"') => string(t, at).map(Value::Str),
        Some(&open @ (b'{' | b'[')) => {
            let close = if open == b'{' { b'}' } else { b']' };
            *at += 1;
            let (mut list, mut object) = (Vec::new(), Vec::new());
            loop {
                space(t, at);
                if t.get(*at) == Some(&close) {
                    *at += 1;
                    break;
                }
                if open == b'{' {
                    let key = string(t, at)?;
                    space(t, at);
                    if t.get(*at) != Some(&b':') {
                        return Err(bad(*at));
                    }
                    *at += 1;
                    object.push((key, value(t, at, depth + 1)?));
                } else {
                    list.push(value(t, at, depth + 1)?);
                }
                space(t, at);
                match t.get(*at) {
                    Some(b',') => *at += 1,
                    Some(c) if *c == close => {}
                    _ => return Err(bad(*at)),
                }
            }
            Ok(if open == b'{' { Value::Object(object) } else { Value::List(list) })
        }
        _ => {
            let start = *at;
            while t.get(*at).is_some_and(|c| c.is_ascii_alphanumeric() || b"+-.".contains(c)) {
                *at += 1;
            }
            match std::str::from_utf8(&t[start..*at]).unwrap_or("") {
                "null" => Ok(Value::Null),
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                n => n.parse().map(Value::Num).map_err(|_| bad(start)),
            }
        }
    }
}

fn string(t: &[u8], at: &mut usize) -> Result<String, String> {
    let bad = |at: usize| format!("not a JSON string at byte {at}");
    if t.get(*at) != Some(&b'"') {
        return Err(bad(*at));
    }
    *at += 1;
    let mut out = Vec::new();
    let hex = |t: &[u8], at: &mut usize| {
        let n = t.get(*at..*at + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
        *at += 4;
        n
    };
    loop {
        match t.get(*at) {
            Some(b'"') => {
                *at += 1;
                return String::from_utf8(out).map_err(|_| bad(*at));
            }
            Some(b'\\') => {
                *at += 2;
                let c = match t.get(*at - 1) {
                    Some(b'n') => '\n',
                    Some(b't') => '\t',
                    Some(b'r') => '\r',
                    Some(b'b') => '\u{8}',
                    Some(b'f') => '\u{c}',
                    Some(b'u') => {
                        let mut n = hex(t, at).ok_or_else(|| bad(*at))?;
                        if (0xd800..0xdc00).contains(&n) && t.get(*at..*at + 2) == Some(b"\\u") {
                            *at += 2;
                            let low = hex(t, at).ok_or_else(|| bad(*at))?;
                            n = 0x10000 + ((n - 0xd800) << 10) + (low.wrapping_sub(0xdc00) & 0x3ff);
                        }
                        char::from_u32(n).unwrap_or('\u{fffd}')
                    }
                    Some(&c) => c as char,
                    None => return Err(bad(*at)),
                };
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            Some(&c) => {
                out.push(c);
                *at += 1;
            }
            None => return Err(bad(*at)),
        }
    }
}

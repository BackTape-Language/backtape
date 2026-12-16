//! Reads Clang's JSON AST as it arrives. A three-line file that includes `<vector>` dumps half a
//! gigabyte, nearly all of it headers, so only the declarations from the user's own folder are kept.
//!
//! Clang writes a `file` or a `line` only when it differs from the last one it wrote, anywhere in the
//! dump. So every location has to be looked at, the skipped ones too.

use crate::json::Value;
use std::io::{ErrorKind, Read};

/// ASTs nest one level per term of a long expression.
const DEEPEST: u32 = 20_000;

pub struct Reader<R> {
    from: R,
    buf: Vec<u8>,
    at: usize,
    end: usize,
    /// The last `file` and `line` any location named.
    file: String,
    line: u32,
}

type Outcome<T> = Result<T, String>;

impl<R: Read> Reader<R> {
    pub fn new(from: R) -> Self {
        Reader { from, buf: vec![0; 1 << 16], at: 0, end: 0, file: String::new(), line: 0 }
    }

    fn peek(&mut self) -> Outcome<u8> {
        while self.at == self.end {
            match self.from.read(&mut self.buf) {
                Ok(0) => return Err("clang's output ended early".into()),
                Ok(n) => (self.at, self.end) = (0, n),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("cannot read clang's output: {e}")),
            }
        }
        Ok(self.buf[self.at])
    }

    fn next(&mut self) -> Outcome<u8> {
        let c = self.peek()?;
        self.at += 1;
        Ok(c)
    }

    /// The next byte that is not space.
    fn sign(&mut self) -> Outcome<u8> {
        loop {
            let c = self.peek()?;
            if !c.is_ascii_whitespace() {
                return Ok(c);
            }
            self.at += 1;
        }
    }

    fn expect(&mut self, c: u8) -> Outcome<()> {
        let got = self.sign()?;
        self.at += 1;
        if got == c {
            Ok(())
        } else {
            Err(format!("clang's output is not the JSON expected: wanted '{}', found '{}'", c as char, got as char))
        }
    }

    /// Steps over the separator of an object or array. False at its end.
    fn more(&mut self, close: u8) -> Outcome<bool> {
        match self.sign()? {
            b',' => {
                self.at += 1;
                self.more(close)
            }
            c if c == close => {
                self.at += 1;
                Ok(false)
            }
            _ => Ok(true),
        }
    }

    /// A string; its contents only if `keep`.
    fn string(&mut self, keep: bool) -> Outcome<String> {
        self.expect(b'"')?;
        let mut raw = vec![b'"'];
        loop {
            let c = self.next()?;
            if keep {
                raw.push(c);
            }
            if c == b'"' {
                break;
            }
            if c == b'\\' {
                let e = self.next()?;
                if keep {
                    raw.push(e);
                }
            }
        }
        if !keep {
            return Ok(String::new());
        }
        let text = String::from_utf8_lossy(&raw);
        match crate::json::parse(&text)? {
            Value::Str(s) => Ok(s),
            _ => Err("clang's output has a broken string".into()),
        }
    }

    fn key(&mut self) -> Outcome<String> {
        let k = self.string(true)?;
        self.expect(b':')?;
        Ok(k)
    }

    /// A location object. Returns false for the empty one, which implicit declarations have.
    fn location(&mut self) -> Outcome<bool> {
        self.expect(b'{')?;
        let mut any = false;
        while self.more(b'}')? {
            any = true;
            match self.key()?.as_str() {
                "file" => self.file = self.string(true)?,
                "line" => self.line = self.value(false, 0)?.num() as u32,
                "spellingLoc" | "expansionLoc" => {
                    self.location()?;
                }
                _ => {
                    self.value(false, 0)?;
                }
            }
        }
        Ok(any)
    }

    /// Any value. When not `keep`, it is read for its locations and dropped.
    fn value(&mut self, keep: bool, depth: u32) -> Outcome<Value> {
        if depth > DEEPEST {
            return Err("the program nests too deeply to translate".into());
        }
        match self.sign()? {
            b'"' => Ok(Value::Str(self.string(keep)?)),
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                let mut place = None;
                while self.more(b'}')? {
                    let key = self.key()?;
                    self.member(&key, keep, depth, &mut members, &mut place)?;
                }
                finish(&mut members, place);
                Ok(Value::Object(members))
            }
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                while self.more(b']')? {
                    let v = self.value(keep, depth + 1)?;
                    if keep {
                        list.push(v);
                    }
                }
                Ok(Value::List(list))
            }
            _ => {
                let mut word = String::new();
                while matches!(self.peek()?, c if c.is_ascii_alphanumeric() || b"+-.".contains(&c)) {
                    word.push(self.next()? as char);
                }
                Ok(match word.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    "null" => Value::Null,
                    w => Value::Num(w.parse().map_err(|_| format!("clang's output has '{w}' for a number"))?),
                })
            }
        }
    }

    /// One member of a node, noting where the node is as its location goes by.
    fn member(&mut self, key: &str, keep: bool, depth: u32, members: &mut Vec<(String, Value)>, place: &mut Option<(String, u32)>) -> Outcome<()> {
        match key {
            "loc" | "begin" | "end" | "spellingLoc" | "expansionLoc" if self.sign()? == b'{' => {
                if self.location()? && place.is_none() && key != "end" {
                    *place = Some((self.file.clone(), self.line));
                }
            }
            "range" if self.sign()? == b'{' => {
                self.at += 1;
                while self.more(b'}')? {
                    let inner = self.key()?;
                    self.member(&inner, false, depth, members, place)?;
                }
            }
            "includedFrom" => {
                self.value(false, depth)?;
            }
            _ => {
                let v = self.value(keep, depth + 1)?;
                if keep {
                    members.push((key.to_string(), v));
                }
            }
        }
        Ok(())
    }

    /// Calls `each` with every top-level declaration that `wanted` says is in a file to translate.
    pub fn declarations(&mut self, mut wanted: impl FnMut(&str) -> bool, mut each: impl FnMut(Value)) -> Outcome<()> {
        self.expect(b'{')?;
        while self.more(b'}')? {
            if self.key()? != "inner" {
                self.value(false, 0)?;
                continue;
            }
            self.expect(b'[')?;
            while self.more(b']')? {
                self.expect(b'{')?;
                let mut members = Vec::new();
                let mut place = None;
                let mut keep = true;
                while self.more(b'}')? {
                    let key = self.key()?;
                    self.member(&key, keep, 0, &mut members, &mut place)?;
                    // The location comes before the body, so a header's declaration is not built.
                    if keep && place.as_ref().is_some_and(|p| !wanted(&p.0)) {
                        keep = false;
                        members.clear();
                    }
                }
                if keep && place.is_some() {
                    finish(&mut members, place);
                    each(Value::Object(members));
                }
            }
        }
        Ok(())
    }
}

fn finish(members: &mut Vec<(String, Value)>, place: Option<(String, u32)>) {
    if let Some((file, line)) = place {
        members.push(("@file".into(), Value::Str(file)));
        members.push(("@line".into(), Value::Num(line as f64)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_carry_over_from_skipped_declarations() {
        let dump = r#"{"id":"0x1","kind":"TranslationUnitDecl","inner":[
            {"kind":"A","loc":{"file":"/sys/x.h","line":3},"inner":[{"loc":{"file":"/me/a.c","line":7,"includedFrom":{"file":"/me/no"}}}]},
            {"kind":"B","loc":{"col":1},"name":"mine"},
            {"kind":"C","loc":{},"name":"implicit"},
            {"kind":"D","loc":{"spellingLoc":{"file":"/sys/x.h","line":1},"expansionLoc":{"file":"/me/a.c","line":9}},"name":"macro"}
        ]}"#;
        let mut got = Vec::new();
        Reader::new(dump.as_bytes())
            .declarations(|f| f.starts_with("/me/"), |v| got.push((v.get("name").str().to_string(), v.get("@line").num() as u32)))
            .unwrap();
        assert_eq!(got, [("mine".to_string(), 7), ("macro".to_string(), 9)]);
    }
}

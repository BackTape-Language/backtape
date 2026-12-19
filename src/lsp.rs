//! `bt lsp`: the Language Server Protocol, so an editor can underline mistakes while you type.
//!
//! The editor starts `bt lsp` and talks to it over standard input and output: each message is a
//! `Content-Length: N` line, an empty line, then N bytes of JSON. The editor sends the text of each open
//! file; `bt lsp` runs the same checks as `bt check` on that text and sends back every mistake with its
//! place. It also formats a file on request, with the same layout as `bt fmt`.

use crate::compile::{self, Target};
use crate::json::{self, Value, quote};
use crate::{fmt, git, lex, modules};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const USAGE: &str = "usage: bt lsp   (speaks the Language Server Protocol on standard input and output)";

/// How long after the last change to a file its mistakes are looked for again.
const QUIET: Duration = Duration::from_millis(150);

/// The largest message taken: a source file is far smaller, and a bigger number is a broken stream.
const LARGEST: usize = 64 << 20;

/// One message of the stream, without its header; `None` at the end of the stream.
fn read_message(input: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().map_err(|_| format!("bad Content-Length: {}", value.trim()))?);
        }
    }
    let length = length.ok_or("a message without Content-Length")?;
    if length > LARGEST {
        return Err(format!("a message of {length} bytes is too large"));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

fn send(out: &mut impl Write, body: &str) -> Result<(), String> {
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|()| out.flush()).map_err(|e| format!("cannot write to the editor: {e}"))
}

/// A request's `id` as it must be sent back: a number or a string, kept as it came.
fn id_of(message: &Value) -> Option<String> {
    match message.get("id") {
        Value::Num(n) => Some(format!("{}", *n as i64)),
        Value::Str(s) => Some(quote(s)),
        _ => None,
    }
}

fn reply(out: &mut impl Write, id: &str, result: &str) -> Result<(), String> {
    send(out, &format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{result}}}"))
}

fn fail(out: &mut impl Write, id: &str, code: i32, message: &str) -> Result<(), String> {
    send(out, &format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":{code},\"message\":{}}}}}", quote(message)))
}

/// A mistake, placed in the file the way the editor counts: line from 0, columns in UTF-16 units.
struct Mark {
    line: u32,
    from: u32,
    to: u32,
    /// 1 is an error, 3 is information.
    severity: u8,
    message: String,
}

/// Where the `chars`-th character of `line` is, in UTF-16 units.
fn utf16_at(line: &str, chars: usize) -> u32 {
    line.chars().take(chars).map(|c| c.len_utf16() as u32).sum()
}

/// A mark under the word at `line` (from 1) and `col` (from 1, in characters) of `text`.
fn mark_at(text: &str, line: u32, col: u32, message: String) -> Mark {
    let row = text.lines().nth((line as usize).saturating_sub(1)).unwrap_or("");
    let (len, at) = (row.chars().count(), (col as usize).saturating_sub(1));
    // The word that starts there, or the one character when it does not start a word; at or past the end
    // of the line, the last character, because an editor does not draw an empty range.
    let (start, width) = if at >= len {
        (len.saturating_sub(1), len.min(1))
    } else {
        let word = row.chars().skip(at).take_while(|c| c.is_alphanumeric() || *c == '_').count();
        (at, word.max(1))
    };
    Mark {
        line: line.saturating_sub(1),
        from: utf16_at(row, start),
        to: utf16_at(row, start + width),
        severity: 1,
        message,
    }
}

/// `file:line: error: why`, as the module reader writes it, cut into the line and the why. The line is 1 when
/// the message is about another file.
fn parse_reported(message: &str, own: &Path) -> (u32, String) {
    let Some((head, why)) = message.split_once(": error: ") else { return (1, message.to_string()) };
    let line = head.strip_prefix(&own.display().to_string()).and_then(|rest| rest.strip_prefix(':')).and_then(|n| n.parse().ok());
    (line.unwrap_or(1), why.to_string())
}

/// The path a `file:` address names; anything else is a file with no place on disk.
fn path_of(uri: &str) -> PathBuf {
    let Some(rest) = uri.strip_prefix("file://") else { return PathBuf::from("untitled.bt") };
    let bytes = rest.as_bytes();
    let mut raw = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1).and_then(|b| hex(*b)), bytes.get(i + 2).and_then(|b| hex(*b))) {
            (b'%', Some(hi), Some(lo)) => {
                raw.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (b, ..) => {
                raw.push(b);
                i += 1;
            }
        }
    }
    let path = String::from_utf8_lossy(&raw).into_owned();
    // `/C:/dir/file.bt` is `C:/dir/file.bt` on Windows.
    let drive = path.as_bytes().get(2) == Some(&b':') && path.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic);
    PathBuf::from(if drive { path[1..].to_string() } else { path })
}

/// Every mistake in `text`, the contents of the file at `uri`. The checks are the ones of `bt check`.
fn check(uri: &str, text: &str) -> Vec<Mark> {
    let path = path_of(uri);
    let mut source = text.to_string();
    modules::strip_mark(&mut source);
    // An import from an address is fetched and kept by the first build; that is not done at every key.
    if let Ok(toks) = lex::lex(&source, 1, 1)
        && let Some((line, _)) = modules::imports(&toks).into_iter().find(|(_, p)| p.starts_with(git::HOST))
    {
        let message = "an import from an address is not checked by bt lsp; run bt check to fetch it and check the file".to_string();
        return vec![Mark { severity: 3, ..mark_at(text, line, 1, message) }];
    }
    let bundled = match modules::bundle(&path, source) {
        Ok(bundled) => bundled,
        Err(message) => {
            let (line, why) = parse_reported(&message, &path);
            return vec![mark_at(text, line, 1, why)];
        }
    };
    let Err(error) = compile::compile(&bundled, &path, Target::Vm) else { return Vec::new() };
    let (mut marks, mut elsewhere) = (Vec::new(), None);
    for e in std::iter::once(&error).chain(&error.more) {
        match modules::locate(&bundled, e.line) {
            (None, line) => marks.push(mark_at(text, line, e.col, e.msg.clone())),
            // A mistake in a file this one imports is shown once, at the top of this one.
            (Some(spec), line) => {
                elsewhere.get_or_insert((0, format!("{spec}.bt:{line}: {}", e.msg))).0 += 1;
            }
        }
    }
    if let Some((count, first)) = elsewhere {
        let more = if count > 1 { format!(" (and {} more there)", count - 1) } else { String::new() };
        marks.insert(0, mark_at(text, 1, 1, format!("in an imported file, {first}{more}")));
    }
    marks
}

fn publish(out: &mut impl Write, uri: &str, marks: &[Mark]) -> Result<(), String> {
    let list: Vec<String> = marks
        .iter()
        .map(|m| {
            format!(
                "{{\"range\":{{\"start\":{{\"line\":{0},\"character\":{1}}},\"end\":{{\"line\":{0},\"character\":{2}}}}},\"severity\":{3},\"source\":\"bt\",\"message\":{4}}}",
                m.line,
                m.from,
                m.to,
                m.severity,
                quote(&m.message)
            )
        })
        .collect();
    send(
        out,
        &format!("{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{{\"uri\":{},\"diagnostics\":[{}]}}}}", quote(uri), list.join(",")),
    )
}

/// What the server knows between messages.
#[derive(Default)]
struct State {
    /// The text of each open file, by address.
    open: HashMap<String, String>,
    /// When each changed file is looked at again.
    due: HashMap<String, Instant>,
    shutdown: bool,
}

impl State {
    /// A file may import the one that changed, and then its mistakes change too. Which files import which is not
    /// tracked: with a few files open, looking at all of them again is cheaper than knowing.
    fn look_again_at_others(&mut self, changed: &str) {
        let at = Instant::now() + QUIET;
        for uri in self.open.keys().filter(|u| u.as_str() != changed) {
            self.due.entry(uri.clone()).or_insert(at);
        }
    }
}

/// Answers one message; `Some(code)` when the program is to end with that exit code.
fn handle(body: &str, state: &mut State, out: &mut impl Write) -> Result<Option<i32>, String> {
    let message = match json::parse(body) {
        Ok(m @ Value::Object(_)) => m,
        Ok(_) => return fail(out, "null", -32600, "a message must be a JSON object").map(|()| None),
        Err(why) => return fail(out, "null", -32700, &format!("broken JSON: {why}")).map(|()| None),
    };
    let (method, id) = (message.get("method").str(), id_of(&message));
    let params = message.get("params");
    let uri = params.get("textDocument").get("uri").str().to_string();
    match method {
        "initialize" => {
            let capabilities = "{\"capabilities\":{\"textDocumentSync\":{\"openClose\":true,\"change\":1,\"save\":{}},\"documentFormattingProvider\":true},\"serverInfo\":{\"name\":\"bt lsp\",\"version\":\"";
            reply(out, id.as_deref().unwrap_or("null"), &format!("{capabilities}{}\"}}}}", env!("CARGO_PKG_VERSION")))?;
        }
        "shutdown" => {
            state.shutdown = true;
            reply(out, id.as_deref().unwrap_or("null"), "null")?;
        }
        "exit" => return Ok(Some(if state.shutdown { 0 } else { 1 })),
        "textDocument/didOpen" if !uri.is_empty() => {
            state.open.insert(uri.clone(), params.get("textDocument").get("text").str().to_string());
            state.due.insert(uri.clone(), Instant::now());
            state.look_again_at_others(&uri);
        }
        // The file on disk is what an importing file reads, so a save is when the others are looked at.
        "textDocument/didSave" if !uri.is_empty() => state.look_again_at_others(&uri),
        "textDocument/didChange" if !uri.is_empty() => {
            // The whole text is sent each time (`change: 1`), so the last change is the file.
            if let Some(last) = params.get("contentChanges").list().last() {
                state.open.insert(uri.clone(), last.get("text").str().to_string());
                state.due.insert(uri.clone(), Instant::now() + QUIET);
                state.look_again_at_others(&uri);
            }
        }
        "textDocument/didClose" if !uri.is_empty() => {
            state.open.remove(&uri);
            state.due.remove(&uri);
            publish(out, &uri, &[])?;
        }
        "textDocument/formatting" => {
            let id = id.as_deref().unwrap_or("null");
            match state.open.get(&uri).map(|text| (text, fmt::format(text))) {
                None => reply(out, id, "null")?,
                Some((_, Err(why))) => fail(out, id, -32803, &why)?,
                Some((text, Ok(done))) if *text == done => reply(out, id, "[]")?,
                Some((text, Ok(done))) => {
                    let last = text.rsplit('\n').next().unwrap_or("");
                    let end = format!("{{\"line\":{},\"character\":{}}}", text.matches('\n').count(), utf16_at(last, usize::MAX));
                    reply(out, id, &format!("[{{\"range\":{{\"start\":{{\"line\":0,\"character\":0}},\"end\":{end}}},\"newText\":{}}}]", quote(&done)))?;
                }
            }
        }
        // A request nobody here answers is told so; a notification is left alone.
        _ => {
            if let (Some(id), false) = (id, method.is_empty()) {
                fail(out, &id, -32601, &format!("method not found: {method}"))?;
            }
        }
    }
    Ok(None)
}

/// Looks again at every file whose quiet time is over.
fn flush(state: &mut State, out: &mut impl Write) -> Result<(), String> {
    let now = Instant::now();
    let ready: Vec<String> = state.due.iter().filter(|(_, at)| **at <= now).map(|(uri, _)| uri.clone()).collect();
    for uri in ready {
        state.due.remove(&uri);
        if let Some(text) = state.open.get(&uri) {
            publish(out, &uri, &check(&uri, text))?;
        }
    }
    Ok(())
}

/// `bt lsp`: serves the editor on standard input and output until it says `exit` or goes away.
pub fn cli(args: &[String]) -> Result<i32, String> {
    if !args.is_empty() {
        return Err(USAGE.into());
    }
    // Reading waits for the editor, so it is done on its own thread; then the loop can also wait for the
    // quiet time of a file to end.
    let (sender, messages) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::BufReader::new(std::io::stdin());
        while let Ok(Some(body)) = read_message(&mut input) {
            if sender.send(body).is_err() {
                break;
            }
        }
    });
    // Never fetch an import from an address while someone types, however deep in the imports it is.
    git::OFFLINE.store(true, std::sync::atomic::Ordering::Relaxed);
    let (mut state, mut out) = (State::default(), std::io::stdout().lock());
    loop {
        flush(&mut state, &mut out)?;
        let next = state.due.values().min().map(|at| at.saturating_duration_since(Instant::now()));
        let body = match next {
            Some(wait) => messages.recv_timeout(wait),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match body {
            Ok(body) => {
                if let Some(code) = handle(&body, &mut state, &mut out)? {
                    return Ok(code);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            // The editor went away without `exit`.
            Err(RecvTimeoutError::Disconnected) => return Ok(i32::from(!state.shutdown)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_counted_in_utf16_units() {
        // 𝄞 is one character and two UTF-16 units; the word after it starts at character 3.
        let mark = mark_at("𝄞 x := nope\n", 1, 8, "gone".into());
        assert_eq!((mark.from, mark.to), (8, 12));
        assert_eq!(utf16_at("a𝄞b", 2), 3);
    }

    #[test]
    fn a_mark_at_the_end_of_a_line_still_has_a_width() {
        let mark = mark_at("x := \n", 1, 6, "missing".into());
        assert_eq!((mark.from, mark.to), (4, 5));
        let empty = mark_at("", 1, 1, "empty".into());
        assert_eq!((empty.from, empty.to), (0, 0));
    }

    #[test]
    fn addresses_become_paths() {
        assert_eq!(path_of("file:///Users/me/my%20dir/a.bt"), PathBuf::from("/Users/me/my dir/a.bt"));
        assert_eq!(path_of("file:///C:/dir/a.bt"), PathBuf::from("C:/dir/a.bt"));
        assert_eq!(path_of("untitled:Untitled-1"), PathBuf::from("untitled.bt"));
    }

    #[test]
    fn messages_are_read_by_their_length() {
        let mut stream: &[u8] = b"Content-Length: 2\r\n\r\n{}Content-Type: x\r\ncontent-length: 3\r\n\r\n[1]";
        assert_eq!(read_message(&mut stream).unwrap().as_deref(), Some("{}"));
        assert_eq!(read_message(&mut stream).unwrap().as_deref(), Some("[1]"));
        assert_eq!(read_message(&mut stream).unwrap(), None);
        assert!(read_message(&mut &b"\r\n{}"[..]).is_err(), "no length");
    }
}

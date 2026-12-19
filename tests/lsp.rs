//! `bt lsp`: an editor's conversation, played from a script over the real program.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Server {
    fn start() -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_bt"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (to, from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Server { child, to, from }
    }

    fn send(&mut self, body: &str) {
        write!(self.to, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.to.flush().unwrap();
    }

    /// The next message the server sends, as text.
    fn next(&mut self) -> String {
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "the server closed its output");
            match line.trim_end().strip_prefix("Content-Length: ") {
                Some(n) => length = n.parse().unwrap(),
                None if line.trim_end().is_empty() => break,
                None => {}
            }
        }
        let mut body = vec![0; length];
        self.from.read_exact(&mut body).unwrap();
        String::from_utf8(body).unwrap()
    }

    fn open(&mut self, uri: &str, text: &str) {
        let text = text.replace('"', "\\\"").replace('\n', "\\n");
        self.send(&format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{{\"textDocument\":{{\"uri\":\"{uri}\",\"languageId\":\"bt\",\"version\":1,\"text\":\"{text}\"}}}}}}"
        ));
    }

    fn initialize(&mut self) {
        self.send("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{}}}");
        let reply = self.next();
        assert!(reply.contains("\"id\":1") && reply.contains("textDocumentSync"), "{reply}");
    }

    /// `shutdown`, `exit`, and the exit code.
    fn finish(mut self) -> Option<i32> {
        self.send("{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"shutdown\"}");
        assert!(self.next().contains("\"result\":null"));
        self.send("{\"jsonrpc\":\"2.0\",\"method\":\"exit\"}");
        self.child.wait().unwrap().code()
    }
}

#[test]
fn a_bad_file_gets_its_mistakes_with_places_and_a_fixed_file_gets_none() {
    let mut s = Server::start();
    s.initialize();
    s.open("file:///tmp/lsp_demo.bt", "x := 1\nx := 2\ny := nope + 1\n");
    let marks = s.next();
    assert!(marks.contains("\"method\":\"textDocument/publishDiagnostics\""), "{marks}");
    assert!(marks.contains("\"uri\":\"file:///tmp/lsp_demo.bt\""), "{marks}");
    // Line 2 (counted from 0 as 1) at column 0, the word `x`; line 3 the word `nope` at columns 5 to 9.
    assert!(marks.contains("\"start\":{\"line\":1,\"character\":0},\"end\":{\"line\":1,\"character\":1}"), "{marks}");
    assert!(marks.contains("\"start\":{\"line\":2,\"character\":5},\"end\":{\"line\":2,\"character\":9}"), "{marks}");
    assert!(marks.contains("'x' already exists here") && marks.contains("'nope' does not exist"), "{marks}");
    assert_eq!(marks.matches("\"severity\":1").count(), 2, "two mistakes, two marks: {marks}");

    s.send("{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":{\"textDocument\":{\"uri\":\"file:///tmp/lsp_demo.bt\",\"version\":2},\"contentChanges\":[{\"text\":\"x := 1\\nprint!(x)\\n\"}]}}");
    let fixed = s.next();
    assert!(fixed.contains("\"diagnostics\":[]"), "{fixed}");
    assert_eq!(s.finish(), Some(0));
}

#[test]
fn quick_typing_is_looked_at_once() {
    let mut s = Server::start();
    s.initialize();
    s.open("file:///tmp/lsp_quick.bt", "x := \n");
    let _ = s.next();
    // Three changes in a row: only the last text is checked, and only one answer comes back.
    // Sent in one write, so a slow machine cannot spread them over more than the quiet time.
    let mut frames = String::new();
    for text in ["a := nope1\\n", "a := nope2\\n", "a := 1\\n"] {
        let body = format!("{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":{{\"textDocument\":{{\"uri\":\"file:///tmp/lsp_quick.bt\"}},\"contentChanges\":[{{\"text\":\"{text}\"}}]}}}}");
        frames.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    }
    s.to.write_all(frames.as_bytes()).unwrap();
    s.to.flush().unwrap();
    assert!(s.next().contains("\"diagnostics\":[]"));
    assert_eq!(s.finish(), Some(0));
}

#[test]
fn closing_a_file_clears_its_marks() {
    let mut s = Server::start();
    s.initialize();
    s.open("file:///tmp/lsp_close.bt", "y := nope\n");
    assert!(s.next().contains("does not exist"));
    s.send("{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didClose\",\"params\":{\"textDocument\":{\"uri\":\"file:///tmp/lsp_close.bt\"}}}");
    assert!(s.next().contains("\"diagnostics\":[]"));
    assert_eq!(s.finish(), Some(0));
}

#[test]
fn formatting_returns_the_layout_of_bt_fmt() {
    let mut s = Server::start();
    s.initialize();
    s.open("file:///tmp/lsp_fmt.bt", "x:=1\nprint!(x)\n");
    let _ = s.next();
    s.send("{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"textDocument/formatting\",\"params\":{\"textDocument\":{\"uri\":\"file:///tmp/lsp_fmt.bt\"},\"options\":{\"tabSize\":4,\"insertSpaces\":true}}}");
    let edits = s.next();
    assert!(edits.contains("\"id\":7") && edits.contains("\"newText\":\"x := 1\\nprint!(x)\\n\""), "{edits}");
    // Text already in the layout needs no edit.
    s.send("{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didChange\",\"params\":{\"textDocument\":{\"uri\":\"file:///tmp/lsp_fmt.bt\"},\"contentChanges\":[{\"text\":\"x := 1\\n\"}]}}");
    let _ = s.next();
    s.send("{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"textDocument/formatting\",\"params\":{\"textDocument\":{\"uri\":\"file:///tmp/lsp_fmt.bt\"}}}");
    assert!(s.next().contains("\"result\":[]"));
    assert_eq!(s.finish(), Some(0));
}

#[test]
fn bad_input_gets_an_error_and_the_server_goes_on() {
    let mut s = Server::start();
    s.initialize();
    s.send("{ this is not json");
    let broken = s.next();
    assert!(broken.contains("\"code\":-32700"), "{broken}");
    s.send("[1,2]");
    assert!(s.next().contains("\"code\":-32600"));
    s.send("{\"jsonrpc\":\"2.0\",\"id\":\"abc\",\"method\":\"textDocument/hover\",\"params\":{}}");
    let unknown = s.next();
    assert!(unknown.contains("\"id\":\"abc\"") && unknown.contains("\"code\":-32601"), "{unknown}");
    // An unknown notification (no id) is ignored, and the next request is still answered.
    s.send("{\"jsonrpc\":\"2.0\",\"method\":\"$/setTrace\",\"params\":{}}");
    s.send("{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"initialize\",\"params\":{}}");
    assert!(s.next().contains("\"id\":3"));
    assert_eq!(s.finish(), Some(0));
}

#[test]
fn exit_without_shutdown_is_code_1_and_a_closed_stream_ends_the_program() {
    let mut s = Server::start();
    s.initialize();
    s.send("{\"jsonrpc\":\"2.0\",\"method\":\"exit\"}");
    assert_eq!(s.child.wait().unwrap().code(), Some(1));

    let mut s = Server::start();
    s.initialize();
    drop(s.to);
    assert_eq!(s.child.wait().unwrap().code(), Some(1));
}

#[test]
fn a_mistake_in_an_imported_file_is_shown_at_the_top_of_this_one() {
    let dir = std::env::temp_dir().join(format!("bt-lsp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("helper.bt"), "fn broken() -> int {\n    return nope\n}\n").unwrap();
    let main = dir.join("main.bt");
    // What an editor sends: forward slashes, and `/C:/...` for a Windows drive.
    let path = main.display().to_string().replace('\\', "/");
    let uri = format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" });
    let mut s = Server::start();
    s.initialize();
    s.open(&uri, "import \"helper\"\nprint!(1)\n");
    let marks = s.next();
    assert!(marks.contains("in an imported file, helper.bt:2: ") && marks.contains("'nope' does not exist"), "{marks}");
    assert_eq!(s.finish(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn uri_of(path: &std::path::Path) -> String {
    let path = path.display().to_string().replace('\\', "/");
    format!("file://{}{path}", if path.starts_with('/') { "" } else { "/" })
}

#[test]
fn saving_an_imported_file_checks_the_files_that_import_it_again() {
    let dir = std::env::temp_dir().join(format!("bt-lsp-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("helper.bt"), "fn one() -> int { 1 }\n").unwrap();
    let (main, helper) = (uri_of(&dir.join("main.bt")), uri_of(&dir.join("helper.bt")));
    let mut s = Server::start();
    s.initialize();
    s.open(&main, "import \"helper\"\nprint!(helper.one())\n");
    assert!(s.next().contains("\"diagnostics\":[]"));
    // The function goes away on disk and the editor says it saved: main.bt is wrong now.
    std::fs::write(dir.join("helper.bt"), "fn two() -> int { 2 }\n").unwrap();
    s.send(&format!("{{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didSave\",\"params\":{{\"textDocument\":{{\"uri\":\"{helper}\"}}}}}}"));
    let marks = s.next();
    assert!(marks.contains(&format!("\"uri\":\"{main}\"")) && marks.contains("unknown function"), "{marks}");
    assert_eq!(s.finish(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_address_import_inside_an_imported_file_is_not_fetched_while_typing() {
    let dir = std::env::temp_dir().join(format!("bt-lsp-offline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("helper.bt"), "import \"github.com/no-such-user-bt/no-such-repo/lib@v1\"\nfn one() -> int { 1 }\n").unwrap();
    let main = uri_of(&dir.join("main.bt"));
    let mut s = Server::start();
    s.initialize();
    s.open(&main, "import \"helper\"\nprint!(helper.one())\n");
    let marks = s.next();
    assert!(marks.contains("not fetched while you type"), "{marks}");
    assert_eq!(s.finish(), Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

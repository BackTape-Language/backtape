//! `bt fmt`: one standard layout for a `.bt` file.
//!
//! It works on the file cut into words, symbols and comments, not on the parsed program, so a comment
//! cannot be lost and the meaning cannot change. Only the white space between words is rewritten:
//! indentation, spaces around operators and after commas, blank lines, the end of the file. Before a
//! result is given, the real lexer reads the old and the new text, and they must have the same words,
//! and the same spacing wherever the parser looks at spacing (`f(x)` and `f (x)` are not the same).

use crate::lex::{self, PUNCT, Part, Tok};
use crate::parse::KEYWORDS;
use std::io::Write;
use std::path::Path;

const INDENT: &str = "    ";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Word,
    Num,
    Str,
    Punct,
    Comment,
    Newline,
    /// A `rust!`, `c!` or `cpp!` block: another language, left exactly as written.
    Foreign,
}

#[derive(Clone, Debug)]
struct Piece {
    kind: Kind,
    text: String,
    /// White space came before it.
    space: bool,
    /// How many characters into its line it started in the text that was read.
    col: usize,
}

impl Piece {
    fn is(&self, text: &str) -> bool {
        self.kind == Kind::Punct && self.text == text
    }
}

/// A mistake that stops the formatting: where it is, and what.
type Failure = String;

/// Cuts `src` into pieces. `foreign` are the character ranges of the blocks of other languages.
fn pieces(src: &str, foreign: &[(usize, usize)]) -> Result<Vec<Piece>, Failure> {
    let chars: Vec<char> = src.chars().collect();
    let (mut at, mut line, mut line_start) = (0usize, 1u32, 0usize);
    let mut out: Vec<Piece> = Vec::new();
    let mut space = true;
    if src.starts_with("#!") {
        let end = chars.iter().position(|c| *c == '\n').unwrap_or(chars.len());
        out.push(Piece { kind: Kind::Comment, text: chars[..end].iter().collect::<String>().trim_end().to_string(), space: false, col: 0 });
        at = end;
    }
    let bad = |line: u32, col: usize, why: &str| format!("{line}:{}: error: {why}", col + 1);
    while at < chars.len() {
        let c = chars[at];
        let col = at - line_start;
        let peek = |n: usize| chars.get(at + n).copied();
        if let Some(&(from, to)) = foreign.iter().find(|(from, _)| *from == at) {
            // The rest of the line may hold a comment; it stays with the block.
            let end = chars[to..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| to + p);
            let text: String = chars[from..end].iter().collect();
            line += text.matches('\n').count() as u32;
            out.push(Piece { kind: Kind::Foreign, text: text.trim_end().to_string(), space: false, col: 0 });
            at = end;
            space = true;
            continue;
        }
        match c {
            ' ' | '\t' | '\r' => {
                space = true;
                at += 1;
                continue;
            }
            '\n' => {
                out.push(Piece { kind: Kind::Newline, text: String::new(), space, col });
                at += 1;
                line += 1;
                line_start = at;
                space = true;
                continue;
            }
            _ => {}
        }
        let start = at;
        let kind = if c == '/' && peek(1) == Some('/') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            Kind::Comment
        } else if c.is_ascii_digit() {
            number(&chars, &mut at);
            Kind::Num
        } else if c.is_alphabetic() || c == '_' {
            while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_') {
                at += 1;
            }
            // `read!` is a name; `x!=1` is not.
            if chars.get(at) == Some(&'!') && chars.get(at + 1) != Some(&'=') {
                at += 1;
            }
            Kind::Word
        } else if c == '"' {
            string(&chars, &mut at).map_err(|why| bad(line, col, why))?;
            Kind::Str
        } else if let Some(p) = PUNCT.iter().find(|p| p.chars().enumerate().all(|(i, ch)| chars.get(at + i) == Some(&ch))) {
            at += p.len();
            Kind::Punct
        } else {
            let shown = if c.is_control() { format!("{c:?}") } else { format!("'{c}'") };
            return Err(bad(line, col, &format!("unexpected character {shown}")));
        };
        let text: String = chars[start..at].iter().collect();
        out.push(Piece { kind, text: text.trim_end().to_string(), space, col });
        space = false;
    }
    out.push(Piece { kind: Kind::Newline, text: String::new(), space, col: 0 });
    Ok(out)
}

/// Reads a number as the lexer does, without working out its value.
fn number(chars: &[char], at: &mut usize) {
    let get = |i: usize| chars.get(i).copied();
    let part = *at > 1 && chars[*at - 1] == '.' && chars[*at - 2] != '.';
    if !part && get(*at) == Some('0') && matches!(get(*at + 1), Some('x' | 'b')) {
        *at += 2;
        while get(*at).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            *at += 1;
        }
        return;
    }
    let (mut float, mut digits) = (false, String::new());
    while let Some(c) = get(*at).filter(|c| !part || c.is_ascii_digit()) {
        let exp_sign = matches!(c, '+' | '-') && digits.ends_with(['e', 'E']);
        if c.is_ascii_digit() || exp_sign {
            digits.push(c);
        } else if (c == '.' && !float && get(*at + 1).is_some_and(|d| d.is_ascii_digit()))
            || (matches!(c, 'e' | 'E') && get(*at + 1).is_some_and(|d| d.is_ascii_digit() || d == '-' || d == '+'))
        {
            float = true;
            digits.push(c);
        } else if c != '_' {
            break;
        }
        *at += 1;
    }
}

/// Reads a string, with the `{...}` inside it, as the lexer does.
fn string(chars: &[char], at: &mut usize) -> Result<(), &'static str> {
    const OPEN: &str = "string is not closed";
    *at += 1;
    loop {
        let c = chars.get(*at).copied().filter(|c| *c != '\n').ok_or(OPEN)?;
        *at += 1;
        match c {
            '"' => return Ok(()),
            '\\' => *at += 1,
            '{' => {
                let (mut depth, mut quoted) = (0, false);
                loop {
                    let c = chars.get(*at).copied().filter(|c| *c != '\n').ok_or("'{' is not closed in string")?;
                    *at += 1;
                    match c {
                        '\\' if quoted => {
                            *at += 1;
                            continue;
                        }
                        '"' => quoted = !quoted,
                        '{' if !quoted => depth += 1,
                        '}' if !quoted && depth == 0 => break,
                        '}' if !quoted => depth -= 1,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

const OPENERS: [&str; 4] = ["{", "(", "[", "[<"];
const CLOSERS: [&str; 4] = ["}", ")", "]", ">]"];
/// Symbols that take two operands and nothing else, so a space on each side is always right. Not `-`
/// (it can stand alone), not `<` and `>` (they also close a type), not `..` and `.`.
const SPACED: [&str; 28] = [
    "=", ":=", "==", "!=", "<=", ">=", "->", "=>", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "**=", "+", "*", "/", "%", "**", "<<", ">>", "??",
    "&", "|", "^",
];
/// A line that ends with one of these goes on in the next line.
const CONTINUES: [&str; 25] = [
    "=", ":=", "==", "!=", "<=", ">=", "->", "=>", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "**=", "+", "*", "/", "%", "**", "<<", ">>", "??",
];

/// Can a `-` after this be the subtraction sign?
fn ends_a_value(p: &Piece) -> bool {
    match p.kind {
        Kind::Num | Kind::Str => true,
        Kind::Word => !KEYWORDS.contains(&p.text.as_str()) && !p.text.ends_with('!') || p.text == "true" || p.text == "false",
        Kind::Punct => p.text == ")" || p.text == "]",
        _ => false,
    }
}

/// Is there a space between two pieces of one line?
fn spaced(p: &Piece, n: &Piece, binary_minus: bool) -> bool {
    let punct = |piece: &Piece, set: &[&str]| piece.kind == Kind::Punct && set.contains(&piece.text.as_str());
    if punct(n, &[",", ";", ")", "]"]) || punct(p, &["(", "["]) {
        return false;
    }
    if punct(p, &[",", ";"]) {
        return true;
    }
    // `{ a }` and `[< a >]` have a space inside, `{}` has none.
    if punct(p, &["{", "[<"]) {
        return !punct(n, &["}", ">]"]);
    }
    if punct(n, &["}", ">]", "{", "[<"]) {
        return true;
    }
    // `} else`, not `}else`.
    if punct(p, &["}", ">]"]) && n.kind == Kind::Word {
        return true;
    }
    if n.is(":") {
        return false;
    }
    if p.is(":") {
        return true;
    }
    if punct(p, &SPACED) || punct(n, &SPACED) || binary_minus {
        return true;
    }
    n.space
}

/// The text of the pieces of one line, with the spaces between them.
fn join(line: &[Piece]) -> String {
    // A `-` between two values, joined to both, is a subtraction: it gets a space on each side.
    let minus: Vec<bool> = (0..line.len())
        .map(|i| i > 0 && i + 1 < line.len() && line[i].is("-") && !line[i].space && !line[i + 1].space && ends_a_value(&line[i - 1]))
        .collect();
    let mut out = String::new();
    for (i, piece) in line.iter().enumerate() {
        if i > 0 && spaced(&line[i - 1], piece, minus[i] || minus[i - 1]) {
            out.push(' ');
        }
        out.push_str(&piece.text);
    }
    out
}

/// `src` in the standard layout.
pub fn format(src: &str) -> Result<String, Failure> {
    let (bom, src) = match src.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", src),
    };
    if let Some(n) = src.lines().position(|l| l.contains("//bt:")) {
        return Err(format!("{}: error: this has //bt: marks, so bt made it; format the file it came from", n + 1));
    }
    let crlf = src.find('\n').is_some_and(|n| src[..n].ends_with('\r'));
    let spans = crate::inline::spans(src).map_err(|e| e.trim_start_matches(':').to_string())?;
    let chars_before = |byte: usize| src[..byte].chars().count();
    let foreign: Vec<(usize, usize)> = spans.iter().map(|&(a, b)| (chars_before(a), chars_before(b))).collect();
    let all = pieces(src, &foreign)?;
    let text = layout(&all, if crlf { "\r\n" } else { "\n" });
    check(src, &text, &spans)?;
    Ok(format!("{bom}{text}"))
}

/// The pieces of each line, and the comment that ends it.
struct Line {
    code: Vec<Piece>,
    comment: Option<Piece>,
    /// Empty, or only white space.
    blank: bool,
}

/// `eol` ends the lines that bt fmt writes; a block of another language keeps the line ends it had.
fn layout(all: &[Piece], eol: &str) -> String {
    let mut lines: Vec<Line> = Vec::new();
    let mut now = Line { code: Vec::new(), comment: None, blank: true };
    for piece in all {
        match piece.kind {
            Kind::Newline => lines.push(std::mem::replace(&mut now, Line { code: Vec::new(), comment: None, blank: true })),
            Kind::Comment => {
                now.comment = Some(piece.clone());
                now.blank = false;
            }
            _ => {
                now.code.push(piece.clone());
                now.blank = false;
            }
        }
    }
    let mut out = String::new();
    let (mut depth, mut blanks) = (0usize, 0);
    let mut before_end: Option<&Piece> = None;
    for line in &lines {
        if line.blank {
            blanks += 1;
            continue;
        }
        if blanks > 0 && !out.is_empty() {
            out.push_str(eol);
        }
        blanks = 0;
        let first = line.code.first();
        if let Some(block) = first.filter(|p| p.kind == Kind::Foreign) {
            // Starts at the left edge, as it did, and the lines after the first stay as they were.
            out.push_str(&block.text);
            out.push_str(eol);
            before_end = None;
            continue;
        }
        let closes = first.is_some_and(|p| CLOSERS.iter().any(|c| p.is(c)));
        let carried = !closes && before_end.is_some_and(|p| p.kind == Kind::Punct && CONTINUES.contains(&p.text.as_str()));
        let level = depth.saturating_sub(closes as usize) + carried as usize;
        let mut text = INDENT.repeat(level);
        text.push_str(&join(&line.code));
        if let Some(comment) = &line.comment {
            if line.code.is_empty() {
                text.push_str(&comment.text);
            } else {
                // A comment that was set apart by two spaces or more keeps its column, if the code allows.
                let width = text.chars().count();
                let apart = if comment.space && comment.col >= 2 { comment.col.saturating_sub(width).max(1) } else { 1 };
                text.push_str(&" ".repeat(apart));
                text.push_str(&comment.text);
            }
        }
        out.push_str(&text);
        out.push_str(eol);
        for p in &line.code {
            if OPENERS.iter().any(|o| p.is(o)) {
                depth += 1;
            } else if CLOSERS.iter().any(|c| p.is(c)) {
                depth = depth.saturating_sub(1);
            }
        }
        if !line.code.is_empty() {
            before_end = line.code.last();
        }
    }
    out
}

/// The safety net: the new text has the same words as the old, and the spacing that matters.
fn check(old: &str, new: &str, spans: &[(usize, usize)]) -> Result<(), Failure> {
    let bug = |what: &str| format!("bt fmt would have changed the program ({what}); nothing was written. This is a bug in bt fmt");
    let again = crate::inline::spans(new).map_err(|e| bug(&e))?;
    // The first line can turn wrapping arithmetic on; dropping blank lines above it would do that.
    if crate::parse::wraps_by_header(old) != crate::parse::wraps_by_header(new) {
        return Err("the first line is a header that sets how arithmetic behaves, and it is not at the very start of the file, so moving it would change the program; put it on line 1 by hand".into());
    }
    // A block of another language is copied, never rewritten.
    let blocks = |text: &str, at: &[(usize, usize)]| at.iter().map(|&(a, b)| text[a..b].to_string()).collect::<Vec<_>>();
    if blocks(old, spans) != blocks(new, &again) {
        return Err(bug("a block of another language was changed"));
    }
    let (a, b) = (skeleton(old, spans), skeleton(new, &again));
    let (before, after) = (lex::lex(&a, 1, 1).map_err(|e| format!("{}:{}: error: {}", e.line, e.col, e.msg))?, lex::lex(&b, 1, 1).map_err(|e| bug(&e.msg))?);
    let (before, after) = (without_runs(before), without_runs(after));
    if before.len() != after.len() || before.iter().zip(&after).any(|(x, y)| !alike(&x.tok, &y.tok)) {
        let at = before.iter().zip(&after).position(|(x, y)| !alike(&x.tok, &y.tok)).unwrap_or(before.len().min(after.len()));
        return Err(bug(&format!("the words differ at line {}: {:?} and {:?}", before.get(at).map_or(0, |t| t.line), before.get(at).map(|t| &t.tok), after.get(at).map(|t| &t.tok))));
    }
    for i in 1..before.len() {
        let (p, x, y) = (&before[i - 1], &before[i], &after[i]);
        if p.tok == Tok::Newline || x.space == y.space {
            continue;
        }
        let after_value = matches!(p.tok, Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Punct(")" | "]"));
        let after_name = matches!(p.tok, Tok::Ident(_));
        // Where the parser asks whether there was a space: `f(x)` and `f (x)`, `xs[0]` and `xs [0]`, a
        // `.` after a name, `f -1` and `f - 1`, and the start of an argument after a name (`print! x`).
        let sensitive = match &x.tok {
            Tok::Punct("(" | "[" | "." | "-") => after_value,
            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Ident(_) | Tok::Punct("[<" | "$") => after_name,
            _ => false,
        };
        // What follows a `-` that follows a name: `f -1` is an argument, `f - 1` is a subtraction.
        let after_minus = matches!(p.tok, Tok::Punct("-")) && i >= 2 && matches!(before[i - 2].tok, Tok::Ident(_));
        // `x-1` and `x - 1` are the same.
        let subtraction = (matches!(x.tok, Tok::Punct("-")) && binary_both_sides(&before, &after, i)) || (after_minus && binary_both_sides(&before, &after, i - 1));
        if (sensitive || after_minus) && !subtraction {
            return Err(bug(&format!("the space before '{}' on line {} matters", show(&x.tok), x.line)));
        }
    }
    Ok(())
}

/// A `-` that had no space on either side and now has one on each, after a value, is still the subtraction.
fn binary_both_sides(before: &[lex::Token], after: &[lex::Token], i: usize) -> bool {
    let value = |t: &Tok| matches!(t, Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Punct(")" | "]")) || matches!(t, Tok::Ident(s) if s == "true" || s == "false" || (!s.ends_with('!') && !KEYWORDS.contains(&s.as_str())));
    i + 1 < before.len() && value(&before[i - 1].tok) && !before[i].space && !before[i + 1].space && after[i].space && after[i + 1].space
}

/// The same word, wherever it stands: the code inside a string remembers its place, which is not part of it.
fn alike(a: &Tok, b: &Tok) -> bool {
    match (a, b) {
        (Tok::Str(x), Tok::Str(y)) => {
            x.len() == y.len()
                && x.iter().zip(y).all(|pair| match pair {
                    (Part::Lit(p), Part::Lit(q)) | (Part::Code(p, ..), Part::Code(q, ..)) => p == q,
                    _ => false,
                })
        }
        _ => a == b,
    }
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Punct(p) => (*p).into(),
        other => format!("{other:?}"),
    }
}

/// The text with each block of another language replaced by one word, so the lexer can read it.
fn skeleton(text: &str, spans: &[(usize, usize)]) -> String {
    let (mut out, mut at) = (String::new(), 0);
    for &(from, to) in spans {
        out.push_str(&text[at..from]);
        out.push_str("foreign_block");
        at = to;
    }
    out.push_str(&text[at..]);
    out
}

/// Without a line break that follows another.
fn without_runs(tokens: Vec<lex::Token>) -> Vec<lex::Token> {
    let mut out: Vec<lex::Token> = Vec::new();
    for t in tokens {
        if t.tok == Tok::Newline && out.last().is_none_or(|p| p.tok == Tok::Newline) {
            continue;
        }
        out.push(t);
    }
    out
}

/// Writes to the output. A reader that has gone is a failure here: the text did not arrive.
fn say(out: &mut impl Write, text: &str) -> Result<(), String> {
    out.write_all(text.as_bytes()).and_then(|()| out.flush()).map_err(|e| format!("cannot write the output: {e}"))
}

/// A new file with the mode the old one has from the first moment, so a private file's text is never readable by
/// others in the new file before its mode is set.
fn new_file_like(path: &Path, perms: &std::fs::Permissions) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(perms.mode());
    }
    #[cfg(not(unix))]
    let _ = perms;
    options.open(path)
}

/// Puts `text` in the place of the file, if it still holds `old`. The text goes into a new file beside it
/// first, so a write that fails or stops halfway leaves the file as it was. A link stays a link.
fn replace(path: &Path, old: &str, text: &str) -> Result<(), String> {
    let real = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    let perms = std::fs::metadata(&real).map_err(|e| e.to_string())?.permissions();
    let name = real.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let tmp = real.with_file_name(format!(".{name}.fmt-{}.tmp", std::process::id()));
    let mut out = new_file_like(&tmp, &perms).map_err(|e| e.to_string())?;
    let done = (|| -> Result<(), String> {
        out.write_all(text.as_bytes()).and_then(|()| out.sync_all()).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&tmp, perms).map_err(|e| e.to_string())?;
        // shortcut: a save by another program in the instant after this read is still lost; a lock file would close it
        if std::fs::read_to_string(&real).map_err(|e| e.to_string())? != old {
            return Err("the file changed while it was being formatted, so nothing was written".into());
        }
        std::fs::rename(&tmp, &real).map_err(|e| e.to_string())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// For a `.ez` file the program is what it becomes as plain BackTape, so that must keep the same words too.
fn same_in_plain(old: &str, new: &str, path: &Path) -> Result<(), Failure> {
    let folder = path.parent().unwrap_or(Path::new(""));
    let (Some(a), Some(b)) = (crate::ezwrap::plain(old, folder), crate::ezwrap::plain(new, folder)) else {
        return Err("the brackets in this file do not match, so bt fmt cannot check that it keeps its meaning; nothing was written".into());
    };
    let spans = crate::inline::spans(&a).map_err(|e| e.trim_start_matches(':').to_string())?;
    check(&a, &b, &spans)
}

const USAGE: &str = "usage: bt fmt [--check] FILE|FOLDER...   (a folder means every .bt and .ez file below it; bt fmt - reads the standard input and writes the standard output)";

/// `bt fmt`: rewrites the files, or with `--check` only says which would change.
pub fn cli(args: &[String]) -> Result<i32, String> {
    let check_only = args.iter().any(|a| a == "--check");
    let files: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    if files.is_empty() {
        return Err(USAGE.into());
    }
    if files.len() == 1 && files[0] == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map_err(|e| format!("cannot read the standard input: {e}"))?;
        let done = format(&text).map_err(|why| located("<stdin>", &why))?;
        if !check_only {
            say(&mut std::io::stdout().lock(), &done)?;
        }
        return Ok(i32::from(check_only && done != text));
    }
    let (mut changed, mut failed) = (0, 0);
    // A folder stands for the `.bt` files below it, as for `bt test`.
    let mut named: Vec<String> = Vec::new();
    for file in files {
        if Path::new(file).is_dir() {
            let (mut found, mut problems) = (Vec::new(), Vec::new());
            crate::testrun::bt_files_below(Path::new(file), true, &mut found, &mut problems);
            problems.iter().for_each(|p| eprintln!("bt: {p}"));
            failed += problems.len();
            named.extend(found.iter().map(|p| p.display().to_string()));
        } else {
            named.push(file.clone());
        }
    }
    for file in &named {
        let path = Path::new(file);
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("bt: cannot read {file}: {e}");
                failed += 1;
                continue;
            }
        };
        let formatted = format(&text).and_then(|done| if path.extension().is_some_and(|e| e == "ez") { same_in_plain(&text, &done, path).map(|()| done) } else { Ok(done) });
        match formatted {
            Ok(done) if done == text => {}
            Ok(done) => {
                changed += 1;
                if check_only {
                    if let Err(e) = say(&mut std::io::stdout().lock(), &format!("{file}\n")) {
                        eprintln!("bt: {e}");
                        failed += 1;
                    }
                } else if let Err(e) = replace(path, &text, &done) {
                    eprintln!("bt: cannot write {file}: {e}");
                    failed += 1;
                }
            }
            Err(why) => {
                eprintln!("bt: {}", located(file, &why));
                failed += 1;
            }
        }
    }
    Ok(if failed > 0 { 2 } else { i32::from(check_only && changed > 0) })
}

/// `file:line:col: error: what`, or `file: what` when the mistake has no place.
fn located(file: &str, why: &str) -> String {
    if why.starts_with(|c: char| c.is_ascii_digit()) { format!("{file}:{why}") } else { format!("{file}: {why}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_net_catches_a_changed_word_and_a_changed_space() {
        // A word that is not the same.
        assert!(check("x := 1\n", "x := 2\n", &[]).unwrap_err().contains("the words differ"));
        // The spaces that the parser reads: a call and a call-like word, an index, a command's argument.
        for (old, new) in [("f(x)\n", "f (x)\n"), ("xs[0]\n", "xs [0]\n"), ("print! x\n", "print!x\n"), ("f -1\n", "f - 1\n")] {
            assert!(check(old, new, &[]).unwrap_err().contains("matters"), "{old:?} to {new:?}");
        }
        // And what is free is let through: a subtraction, a space after a comma.
        assert!(check("x-1\n", "x - 1\n", &[]).is_ok());
        assert!(check("f(a,b)\n", "f(a, b)\n", &[]).is_ok());
    }

    #[test]
    fn a_block_of_another_language_keeps_its_own_line_ends() {
        let text = "rust! {\r\n    fn f() {}\r\n}\r\nx:=1\r\n";
        let once = format(text).unwrap();
        assert_eq!(once, "rust! {\r\n    fn f() {}\r\n}\r\nx := 1\r\n");
        assert_eq!(format(&once).unwrap(), once);
        // And the net refuses a rewrite that touched the block.
        let old = "rust! {\n    a\n}\n";
        let at = crate::inline::spans(old).unwrap();
        assert!(check(old, "rust! {\r\n    a\n}\n", &at).unwrap_err().contains("another language"));
    }

    #[test]
    fn a_header_that_sets_wrapping_must_stay_on_the_first_line() {
        assert_eq!(format("// bt: wrapping\nx:=1\n").unwrap(), "// bt: wrapping\nx := 1\n");
        for moved in ["\n// bt: wrapping\nx := 1\n", "  // bt: wrapping\nx := 1\n", "\n// Translated from a.rs\nx := 1\n"] {
            let why = format(moved).unwrap_err();
            assert!(why.contains("header"), "{moved:?}: {why}");
        }
    }

    #[test]
    fn true_and_false_are_values_for_a_minus() {
        assert_eq!(format("x:=true-1\ny:=false-1\n").unwrap(), "x := true - 1\ny := false - 1\n");
    }

    #[test]
    fn a_file_is_replaced_whole_and_only_if_it_is_unchanged() {
        let dir = std::env::temp_dir().join(format!("bt-fmt-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bt");
        std::fs::write(&file, "x:=1\n").unwrap();
        // Someone saved the file after it was read: refuse, leave their text, leave nothing behind.
        let why = replace(&file, "an older text\n", "x := 1\n").unwrap_err();
        assert!(why.contains("changed"), "{why}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x:=1\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        replace(&file, "x:=1\n", "x := 1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x := 1\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_new_file_has_the_old_mode_from_the_start() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bt-fmt-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let made = new_file_like(&dir.join("private"), &std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(made.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn output_that_does_not_arrive_is_an_error() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(say(&mut Gone, "x := 1\n").unwrap_err().contains("cannot write the output"));
    }

    #[test]
    fn a_line_is_laid_out_by_its_brackets() {
        let text = format("fn f(){\nif a{\nb\n}else{\nc\n}\n}\n").unwrap();
        assert_eq!(text, "fn f() {\n    if a {\n        b\n    } else {\n        c\n    }\n}\n");
    }
}

//! EZwrap: an easier way to write BackTape. A `.ez` file is rewritten into plain BackTape before the compiler
//! reads it. Only the spelling changes and no line is added or removed, so every line number stays the same.
//!
//! 1. No `!` on names: `print x` and `fn greet()`; the `!` goes on I/O names and on every function that
//!    (directly or not) calls one.
//! 2. `x = 5` makes the variable when `x` is new (`x := 5`) and changes it when it exists, as in Python.
//! 3. `def` is another word for `fn`.
//!
//! A file that is already plain BackTape comes out unchanged, so the rules are safe to leave on.

use crate::lex::{self, Part, Tok, Token};
use crate::{git, modules};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

/// Names that do I/O. `lines` is left out: `lines(text)` is pure and `lines!(file)` is not, and a name
/// alone cannot tell them apart, so it keeps its `!`.
const EFFECTS: &[&str] = &["print", "show", "read", "write", "open", "create", "append", "chunks", "input", "exists", "eof", "args", "exit", "clock", "sleep", "random"];

/// One change to the text: `old` characters from column `col` (1-based, in characters) of line `line`
/// become `text`. An insertion has `old == 0`.
#[derive(Clone)]
struct Edit {
    line: u32,
    col: u32,
    old: u32,
    text: String,
}

/// A token, and whether it came from inside a `"{...}"` of a string.
type Item = (Token, bool);

/// The files rewritten (the main file and each `.ez` module), so that a mistake in one can be shown against the
/// text that was written.
struct Written {
    path: String,
    text: String,
    edits: Vec<Edit>,
}

static LAST: Mutex<Vec<Written>> = Mutex::new(Vec::new());

/// The text of the file at `path` as plain BackTape: rewritten when it is a `.ez` file, else as it is.
pub fn read(path: &Path, text: String) -> String {
    if path.extension().is_none_or(|e| e != "ez") {
        return text;
    }
    read_module(path, &text).unwrap_or(text)
}

/// The plain BackTape of the `.ez` file at `path`, remembered so that a mistake in it is shown as it was
/// written; `None` when its brackets do not balance.
pub fn read_module(path: &Path, text: &str) -> Option<String> {
    let (done, edits) = translate(text, path.parent().unwrap_or(Path::new("")))?;
    let name = path.display().to_string();
    let mut all = LAST.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|w| w.path != name);
    all.push(Written { path: name, text: text.to_string(), edits });
    Some(done)
}

/// A mistake found at `col` of `line` of the rewritten file `path`, as it reads in the `.ez` text: that
/// text, the column and the length to underline. `None` for any other file.
pub fn as_written(path: &str, line: u32, col: u32, len: u32) -> Option<(String, u32, u32)> {
    let all = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let w = all.iter().find(|w| w.path == path)?;
    let (start, end) = (back(&w.edits, line, col), back(&w.edits, line, col + len));
    Some((w.text.clone(), start, end.saturating_sub(start).max(1)))
}

/// Where the character at column `g` of a rewritten line was in the written line.
fn back(edits: &[Edit], line: u32, g: u32) -> u32 {
    let mut here: Vec<&Edit> = edits.iter().filter(|e| e.line == line).collect();
    here.sort_by_key(|e| e.col);
    // How far the rewritten line has moved to the right of the written one so far.
    let mut shift = 0;
    for e in here {
        let (start, new) = (e.col as i64 + shift, e.text.chars().count() as i64);
        if (g as i64) < start {
            break;
        }
        if (g as i64) < start + new {
            return e.col;
        }
        shift += new - e.old as i64;
    }
    (g as i64 - shift) as u32
}

/// The plain BackTape of `.ez` text, or `None` when its brackets do not balance.
pub fn plain(text: &str, folder: &Path) -> Option<String> {
    translate(text, folder).map(|t| t.0)
}

fn translate(text: &str, folder: &Path) -> Option<(String, Vec<Edit>)> {
    translate_at(text, folder, 0)
}

/// How many `.ez` modules may import `.ez` modules: a module that imports itself, or two that import each
/// other, must not be followed for ever.
const DEPTH: u32 = 8;

fn translate_at(text: &str, folder: &Path, depth: u32) -> Option<(String, Vec<Edit>)> {
    let items = flatten(text)?;
    let funcs = functions(&items);
    let modular = imported_effects(&items, folder, depth);
    let bang = effect_names(&items, &funcs, &modular);
    // The names `with` opens as files: `lines(f)` of one is the file's lines, `lines!(f)`, not the lines of a text.
    let handles: HashSet<&str> = items
        .iter()
        .zip(items.iter().skip(1))
        .filter_map(|(a, b)| match (&a.0.tok, &b.0.tok) {
            (Tok::Ident(k), Tok::Ident(n)) if k == "with" => Some(n.as_str()),
            _ => None,
        })
        .collect();
    let at = |t: &Token, chars: usize, old: u32, text: &str| Edit { line: t.line, col: t.col + chars as u32, old, text: text.to_string() };
    let source: Vec<&str> = text.split('\n').collect();
    // How many files `for x in lines("path")` has been rewritten to open, for the names of their handles.
    let mut opened = 0;
    let mut edits = Vec::new();
    // The names made so far, one set for each block. A function sees only its own sets, from `floor` on.
    let mut scopes: Vec<HashSet<&str>> = vec![HashSet::new()];
    let mut floor = 0;
    // For each function being read: how deep its `{` is, and the `floor` outside it.
    let mut marks: Vec<(i32, usize)> = Vec::new();
    let mut depth = 0;
    // Each open `[`: is it a rewind block `[<` (true), or a list, an index or a type (false)? `>]` ends the
    // block or closes a type like `[Pair<int, int>]`.
    let mut brackets: Vec<bool> = Vec::new();
    // The variable of a loop belongs to its body, so it waits for the `{`.
    let mut waiting: HashSet<&str> = HashSet::new();
    for (i, (t, inner)) in items.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| &items[p].0.tok);
        let next = items.get(i + 1).map(|n| &n.0.tok);
        match &t.tok {
            Tok::Newline => waiting.clear(),
            Tok::Punct("{") => {
                depth += 1;
                scopes.push(std::mem::take(&mut waiting));
            }
            Tok::Punct("}") => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
                leave(&mut scopes);
                while marks.last().is_some_and(|m| m.0 == depth) {
                    leave(&mut scopes);
                    floor = marks.pop()?.1;
                }
            }
            Tok::Punct("[") => brackets.push(false),
            Tok::Punct("[<") => {
                brackets.push(true);
                scopes.push(HashSet::new());
            }
            Tok::Punct("]") => {
                brackets.pop();
            }
            Tok::Punct(">]") => {
                if brackets.pop() == Some(true) {
                    leave(&mut scopes);
                }
            }
            Tok::Ident(word) => {
                let word = word.as_str();
                let after_dot = matches!(prev, Some(Tok::Punct(".")));
                if word == "def" && !inner && matches!(next, Some(Tok::Ident(_))) {
                    edits.push(at(t, 0, 3, "fn"));
                }
                if funcs.iter().any(|f| f.at == i && f.body.is_some()) {
                    marks.push((depth, floor));
                    scopes.push(HashSet::new());
                    floor = scopes.len() - 1;
                }
                // `for x in lines("path") { ... }` reads the file: `with f := open!("path") { for x in lines!(f) { ... } }`,
                // all on the lines it was written on.
                if let Some((open, close)) = reads_a_file(&items, i) {
                    opened += 1;
                    let (name, quoted) = (format!("ez_file_{opened}"), &items[i + 2].0);
                    let path: String = source[quoted.line as usize - 1].chars().skip(quoted.col as usize - 1).take((items[i + 3].0.col - quoted.col) as usize).collect();
                    edits.push(Edit { line: items[open].0.line, col: items[open].0.col, old: 0, text: format!("with {name} := open!({path}) {{ ") });
                    edits.push(at(t, 0, items[i + 3].0.col + 1 - t.col, &format!("lines!({name})")));
                    edits.push(at(&items[close].0, 1, 0, " }"));
                }
                let named_here = !matches!(next, Some(Tok::Punct(":" | ":=")));
                let of_a_handle = word == "lines"
                    && !after_dot
                    && is(items.get(i + 1), "(")
                    && matches!(items.get(i + 2).map(|x| &x.0.tok), Some(Tok::Ident(n)) if handles.contains(n.as_str()))
                    && is(items.get(i + 3), ")");
                if (bang.contains(word) && !after_dot && named_here) || of_a_handle || (after_dot && in_module(&items, i, &modular)) {
                    edits.push(at(t, word.chars().count(), 0, "!"));
                }
                let binds = named_by_a_block(&items, i);
                if starts_a_statement(&items, i) && !inner {
                    // `_` throws a value away: it is never a name that exists.
                    let new = |names: &[&str]| names.iter().all(|n| *n == "_" || !scopes.iter().skip(floor).any(|s| s.contains(n)));
                    if let Some((_, eq)) = assigned(&items, i).filter(|(names, _)| new(names)) {
                        edits.push(at(&items[eq].0, 0, 0, ":"));
                    }
                }
                // A name that is called is a function, not a variable made here.
                if !after_dot && word != "_" && !is(items.get(i + 1), "(") {
                    if binds {
                        waiting.insert(word);
                    } else if !waiting.contains(word) {
                        scopes.last_mut()?.insert(word);
                    }
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    Some((apply(text, &edits), edits))
}

/// `lines` at `i` in `for x in lines("path") {`, with the path written out as one plain string and the loop on
/// one line: where its `for` is, and its closing `}`.
fn reads_a_file(items: &[Item], i: usize) -> Option<(usize, usize)> {
    let tok = |k: usize| items.get(k).map(|x| &x.0);
    let (word, quoted, shut) = (tok(i)?, tok(i + 2)?, tok(i + 3)?);
    let plain = matches!(&quoted.tok, Tok::Str(parts) if matches!(parts.as_slice(), [Part::Lit(_)]));
    let not_a_field = !matches!(tok(i.checked_sub(2)?).map(|t| &t.tok), Some(Tok::Punct(".")));
    if !matches!(&word.tok, Tok::Ident(w) if w == "lines")
        || !matches!(&tok(i.checked_sub(1)?)?.tok, Tok::Ident(k) if k == "in")
        || !is(items.get(i + 1), "(")
        || !plain
        || !is(items.get(i + 3), ")")
        || !is(items.get(i + 4), "{")
        || !not_a_field
        || quoted.line != word.line
        || shut.line != word.line
    {
        return None;
    }
    let open = (0..i).rev().take_while(|&k| items[k].0.line == word.line && !matches!(items[k].0.tok, Tok::Punct("{" | "}"))).find(|&k| matches!(&items[k].0.tok, Tok::Ident(f) if f == "for"))?;
    let mut depth = 0;
    for (k, (t, inner)) in items.iter().enumerate().skip(i + 4) {
        match t.tok {
            Tok::Punct("{") if !inner => depth += 1,
            Tok::Punct("}") if !inner => {
                depth -= 1;
                if depth == 0 {
                    return Some((open, k));
                }
            }
            _ => {}
        }
    }
    None
}

/// A message about plain BackTape, said in EZwrap's spelling: no `!` after a name, `=` where `:=` makes one.
/// Used for the mistakes of an `.ez` file, whose writer never types either.
pub fn in_ez(message: &str) -> String {
    let chars: Vec<char> = message.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let after_a_name = i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
        match (chars[i], chars.get(i + 1)) {
            (':', Some('=')) => {
                out.push('=');
                i += 1;
            }
            ('!', next) if after_a_name && next != Some(&'=') => {}
            (c, _) => out.push(c),
        }
        i += 1;
    }
    if message.contains("make it first with") {
        out.push_str(" (a name made inside { } is gone after it: make it before the block that needs it)");
    }
    out
}

/// Ends a block, keeping the names of the whole file.
fn leave(scopes: &mut Vec<HashSet<&str>>) {
    if scopes.len() > 1 {
        scopes.pop();
    }
}

/// The tokens of the text, with those inside `"{...}"` of a string put right after the string.
fn flatten(text: &str) -> Option<Vec<Item>> {
    let mut out = Vec::new();
    for t in lex::lex(text, 1, 1).ok()? {
        let codes: Vec<(String, u32, u32)> = match &t.tok {
            Tok::Str(parts) => parts.iter().filter_map(|p| if let Part::Code(c, l, k) = p { Some((c.clone(), *l, *k)) } else { None }).collect(),
            _ => Vec::new(),
        };
        out.push((t, false));
        for (code, line, col) in codes {
            let inside = lex::lex(&code, line, col).ok()?;
            out.extend(inside.into_iter().filter(|t| !matches!(t.tok, Tok::Newline | Tok::Eof)).map(|t| (t, true)));
        }
    }
    Some(out)
}

/// A function written in the text: where its `fn` word is, its name, and the `{` and `}` of its body
/// (an `extern` function has none).
struct Func {
    at: usize,
    name: String,
    body: Option<(usize, usize)>,
}

fn is(item: Option<&Item>, punct: &str) -> bool {
    item.is_some_and(|i| matches!(&i.0.tok, Tok::Punct(p) if *p == punct))
}

fn functions(items: &[Item]) -> Vec<Func> {
    let mut out = Vec::new();
    for (i, (t, _)) in items.iter().enumerate() {
        if !matches!(&t.tok, Tok::Ident(w) if w == "fn" || w == "def") {
            continue;
        }
        let after_a_type_mark = i > 0 && matches!(&items[i - 1].0.tok, Tok::Punct(":" | "->"));
        let (name, mut j) = match items.get(i + 1).map(|x| &x.0.tok) {
            Some(Tok::Ident(n)) => (n.clone(), i + 2),
            // `fn(x: int) { ... }` is a function with no name; `fn(int)` after a `:` or `->` is a type.
            Some(Tok::Punct("(")) if !after_a_type_mark => (String::new(), i + 1),
            _ => continue,
        };
        // Up to the `(` of the parameters and past its `)`, then up to the `{` of the body on the same line.
        while items.get(j).is_some_and(|x| !matches!(x.0.tok, Tok::Newline | Tok::Eof) && !is(Some(x), "(")) {
            j += 1;
        }
        let (start, mut open, mut named) = (j, 0, false);
        while let Some(x) = items.get(j) {
            open += i32::from(is(Some(x), "(")) - i32::from(is(Some(x), ")"));
            named |= open == 1 && is(Some(x), ":");
            j += 1;
            if open == 0 {
                break;
            }
        }
        // Without a name, parameters without types are those of a closure only if its body follows.
        if name.is_empty() && !named && j - start > 2 && !body_follows(items, j) {
            continue;
        }
        while items.get(j).is_some_and(|x| !matches!(x.0.tok, Tok::Newline | Tok::Eof) && !is(Some(x), "{")) {
            j += 1;
        }
        let body = is(items.get(j), "{").then(|| {
            let mut open = 0;
            let end = (j..items.len()).find(|&k| {
                open += i32::from(is(items.get(k), "{")) - i32::from(is(items.get(k), "}"));
                open == 0
            });
            end.map(|end| (j, end))
        });
        out.push(Func { at: i, name, body: body.flatten() });
    }
    out
}

/// Is the name at `i` made by a `for`, `each` or `with`, also as the second of `for i, x in`?
fn named_by_a_block(items: &[Item], i: usize) -> bool {
    let word = |back: usize| match i.checked_sub(back).map(|k| &items[k].0.tok) {
        Some(Tok::Ident(k)) => k.as_str(),
        _ => "",
    };
    matches!(word(1), "for" | "each" | "with") || i > 0 && is(items.get(i - 1), ",") && word(3) == "for"
}

/// Does the `{` of a body follow the `)` before `j`, at once or after a result type? A type that takes a
/// function, such as `[fn(int)]`, ends first.
fn body_follows(items: &[Item], j: usize) -> bool {
    if is(items.get(j), "{") {
        return true;
    }
    let mut open = 0;
    for x in items.get(j..).unwrap_or_default().iter().skip_while(|x| is(Some(x), "->")) {
        match &x.0.tok {
            Tok::Punct("(" | "[") => open += 1,
            Tok::Punct(")" | "]") => open -= 1,
            Tok::Punct("{") if open == 0 => return is(items.get(j), "->"),
            Tok::Punct(",") if open == 0 => return false,
            Tok::Newline | Tok::Eof => return false,
            _ => {}
        }
        if open < 0 {
            return false;
        }
    }
    false
}

/// Is the name at `k`, after a `.`, a function of an imported file that does I/O (`tally.say`)?
fn in_module(items: &[Item], k: usize, modular: &HashSet<(String, String)>) -> bool {
    match (items.get(k.wrapping_sub(2)).map(|x| &x.0.tok), &items[k].0.tok) {
        (Some(Tok::Ident(m)), Tok::Ident(n)) => modular.contains(&(m.clone(), n.clone())),
        _ => false,
    }
}

/// The functions with a `!` in the files this file imports from its own folder, as (module, name without
/// the `!`). An address import is not fetched here, so its functions keep the `!` the program gives them.
fn imported_effects(items: &[Item], folder: &Path, depth: u32) -> HashSet<(String, String)> {
    let tokens: Vec<Token> = items.iter().map(|i| i.0.clone()).collect();
    let mut out = HashSet::new();
    for (_, spec) in modules::imports(&tokens).into_iter().filter(|(_, s)| !s.starts_with(git::HOST)) {
        let bt = folder.join(format!("{spec}.bt"));
        // A module written in EZwrap is read as the BackTape it becomes, which is where its `!` are.
        let text = match std::fs::read_to_string(&bt) {
            Ok(text) => text,
            Err(_) if depth < DEPTH => {
                let ez = bt.with_extension("ez");
                let Ok(text) = std::fs::read_to_string(&ez) else { continue };
                let Some((plain, _)) = translate_at(&text, ez.parent().unwrap_or(Path::new("")), depth + 1) else { continue };
                plain
            }
            Err(_) => continue,
        };
        let Ok(inside) = lex::lex(&text, 1, 1) else { continue };
        for w in inside.windows(2) {
            if let (Tok::Ident(k), Tok::Ident(n)) = (&w[0].tok, &w[1].tok)
                && k == "fn"
                && let Some(bare) = n.strip_suffix('!')
            {
                out.insert((modules::name_of(&spec).to_string(), bare.to_string()));
            }
        }
    }
    out
}

/// The names that get a `!`: the I/O names the file does not use for something else, and every function
/// written here that calls one of them or a name that already has one.
fn effect_names(items: &[Item], funcs: &[Func], modular: &HashSet<(String, String)>) -> HashSet<String> {
    // A name made as a variable, a parameter or a field is not the I/O name.
    let mut taken: HashSet<&str> = funcs.iter().map(|f| f.name.as_str()).collect();
    for (i, (t, inner)) in items.iter().enumerate() {
        // `read = 5` makes a variable too.
        if !inner && starts_a_statement(items, i) && let Some((names, _)) = assigned(items, i) {
            taken.extend(names);
        }
        if let Tok::Ident(n) = &t.tok {
            let made = matches!(items.get(i + 1).map(|x| &x.0.tok), Some(Tok::Punct(":" | ":=")));
            if made || named_by_a_block(items, i) {
                taken.insert(n);
            }
        }
    }
    // The parameters of a closure may have no `:` after them.
    for f in funcs.iter().filter(|f| f.name.is_empty()) {
        for (t, _) in items[f.at + 1..].iter().take_while(|x| !is(Some(x), ")")) {
            if let Tok::Ident(n) = &t.tok {
                taken.insert(n);
            }
        }
    }
    let mut bang: HashSet<String> = EFFECTS.iter().filter(|n| !taken.contains(**n)).map(|n| n.to_string()).collect();
    // A function written with its `!` can be called without it.
    bang.extend(funcs.iter().filter_map(|f| f.name.strip_suffix('!')).map(String::from));
    loop {
        // Found first and added after, because `bang` cannot change while the search is reading it.
        let found: Vec<String> = funcs
            .iter()
            .filter(|f| !f.name.is_empty() && !f.name.ends_with('!') && !bang.contains(&f.name))
            .filter(|f| {
                f.body.is_some_and(|(a, b)| {
                    (a..=b).any(|k| {
                        let Tok::Ident(n) = &items[k].0.tok else { return false };
                        if is(items.get(k - 1), ".") { in_module(items, k, modular) } else { n.ends_with('!') || bang.contains(n) }
                    })
                })
            })
            .map(|f| f.name.clone())
            .collect();
        if found.is_empty() {
            return bang;
        }
        bang.extend(found);
    }
}

/// Does a statement start at token `i`: after a line end, a `{`, a `;`, a `[<`, or the `for`, `each` or
/// `with` of a name being made?
fn starts_a_statement(items: &[Item], i: usize) -> bool {
    match i.checked_sub(1).map(|p| &items[p].0.tok) {
        None | Some(Tok::Newline | Tok::Punct("{" | ";" | "[<")) => true,
        Some(Tok::Ident(k)) => k == "for" || k == "each" || k == "with",
        _ => false,
    }
}

/// Is the statement at `i` a plain `name = ...`, `a, b = ...` or `name: type = ...`? Gives the names and
/// where the `=` is.
fn assigned(items: &[Item], i: usize) -> Option<(Vec<&str>, usize)> {
    let name = |k: usize| match items.get(k).map(|x| &x.0.tok) {
        Some(Tok::Ident(n)) => Some(n.as_str()),
        _ => None,
    };
    let mut names = vec![name(i)?];
    let mut k = i + 1;
    while is(items.get(k), ",") {
        names.push(name(k + 1)?);
        k += 2;
    }
    if is(items.get(k), "=") {
        return Some((names, k));
    }
    // `name: type = value`: the `=` that is not inside brackets (a map type has braces) and comes before
    // the end of the line.
    if names.len() == 1 && is(items.get(k), ":") {
        let mut open = 0;
        for (j, x) in items.iter().enumerate().skip(k + 1) {
            match &x.0.tok {
                Tok::Newline | Tok::Eof => return None,
                Tok::Punct("(" | "[" | "{") => open += 1,
                Tok::Punct(")" | "]" | "}") => open -= 1,
                Tok::Punct("=") if open == 0 => return Some((names, j)),
                _ => {}
            }
        }
    }
    None
}

/// The text with the edits made. The last edit goes first, so the columns of the others do not move.
fn apply(text: &str, edits: &[Edit]) -> String {
    let mut lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
    let mut order: Vec<&Edit> = edits.iter().collect();
    order.sort_by_key(|e| (e.line, e.col));
    for e in order.iter().rev() {
        if let Some(line) = lines.get_mut(e.line as usize - 1) {
            let at = (e.col as usize - 1).min(line.len());
            line.splice(at..(at + e.old as usize).min(line.len()), e.text.chars());
        }
    }
    lines.into_iter().map(|l| l.into_iter().collect::<String>()).collect::<Vec<_>>().join("\n")
}

const USAGE: &str = "usage: bt ezwrap FILE.ez [-o FILE.bt]   (shows the plain BackTape; bt run and bt build take .ez files too)";

/// `bt ezwrap`: the plain BackTape for an EZwrap file, to the screen or to a file.
pub fn cli(args: &[String]) -> Result<i32, String> {
    let (mut file, mut out) = (None, None);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "-o" => out = Some(rest.next().ok_or("-o needs a file name")?),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}\n{USAGE}")),
            _ if file.is_none() => file = Some(a),
            _ => return Err(USAGE.into()),
        }
    }
    let file = file.ok_or(USAGE)?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))?;
    let Some((done, _)) = translate(&text, Path::new(file).parent().unwrap_or(Path::new(""))) else {
        return Err(match lex::lex(&text, 1, 1) {
            Err(e) => e.show(file, &text),
            Ok(_) => format!("{file}: the braces do not match"),
        });
    };
    match out {
        Some(path) if path == file => Err("the output file would overwrite the input".into()),
        Some(path) => std::fs::write(path, done).map(|()| 0).map_err(|e| format!("cannot write {path}: {e}")),
        None => {
            print!("{done}");
            Ok(0)
        }
    }
}

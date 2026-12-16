//! `macro_rules!` expansion: match the call's tokens against each rule in turn and transcribe the
//! first that fits. Hygiene is not modelled: names a macro introduces are visible to its caller.

use crate::lexer::{Tok, Token};
use std::collections::HashMap;

enum M {
    Tok(Tok),
    Var(String, String),
    Rep(Vec<M>, Option<Tok>, char),
}

#[derive(Clone, Debug)]
enum Binding {
    Leaf(Vec<Token>, bool),
    Seq(Vec<Binding>),
}

type Binds = HashMap<String, Binding>;

fn parse_matcher(toks: &[Token]) -> Result<Vec<M>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i].tok {
            Tok::P("$") => match toks.get(i + 1).map(|t| &t.tok) {
                Some(Tok::Ident(name)) if toks.get(i + 2).map(|t| &t.tok) == Some(&Tok::P(":")) => {
                    let Some(Tok::Ident(frag)) = toks.get(i + 3).map(|t| &t.tok) else {
                        return Err("a macro variable needs a fragment type".into());
                    };
                    out.push(M::Var(name.clone(), frag.clone()));
                    i += 4;
                }
                Some(Tok::Open('(')) => {
                    let end = matching(toks, i + 1).ok_or("an unclosed repetition in a macro")?;
                    let inner = parse_matcher(&toks[i + 2..end])?;
                    let mut j = end + 1;
                    let mut sep = None;
                    let mut op = None;
                    if let Some(t) = toks.get(j) {
                        if let Tok::P(p @ ("*" | "+" | "?")) = &t.tok {
                            op = p.chars().next();
                            j += 1;
                        } else {
                            sep = Some(t.tok.clone());
                            if let Some(Tok::P(p @ ("*" | "+" | "?"))) = toks.get(j + 1).map(|t| &t.tok) {
                                op = p.chars().next();
                                j += 2;
                            }
                        }
                    }
                    out.push(M::Rep(inner, sep, op.ok_or("a macro repetition needs *, + or ?")?));
                    i = j;
                }
                _ => return Err("a '$' in a macro that names nothing".into()),
            },
            t => {
                out.push(M::Tok(t.clone()));
                i += 1;
            }
        }
    }
    Ok(out)
}

/// The index of the bracket closing the one at `open`.
fn matching(toks: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (k, t) in toks.iter().enumerate().skip(open) {
        match t.tok {
            Tok::Open(_) => depth += 1,
            Tok::Close(_) => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

fn match_seq(pattern: &[M], input: &[Token], mut pos: usize, binds: &mut Binds) -> Option<usize> {
    for (pi, m) in pattern.iter().enumerate() {
        match m {
            M::Tok(t) => {
                if input.get(pos).map(|x| &x.tok) != Some(t) {
                    return None;
                }
                pos += 1;
            }
            M::Var(name, frag) => {
                let n = fragment_len(frag, &input[pos.min(input.len())..])?;
                if n == 0 && frag != "vis" {
                    return None;
                }
                binds.insert(name.clone(), Binding::Leaf(input[pos..pos + n].to_vec(), frag == "expr"));
                pos += n;
            }
            M::Rep(inner, sep, op) => {
                let mut iterations: Vec<Binds> = Vec::new();
                loop {
                    if *op == '?' && iterations.len() == 1 {
                        break;
                    }
                    let mut b = Binds::new();
                    let start = pos;
                    let mut at = pos;
                    if !iterations.is_empty()
                        && let Some(s) = sep
                    {
                        if input.get(at).map(|x| &x.tok) != Some(s) {
                            break;
                        }
                        at += 1;
                    }
                    match match_seq(inner, input, at, &mut b) {
                        Some(end) if end > start => {
                            // Anything after this repetition must still be able to match; stop
                            // greedy matching when the rest starts here (a trailing separator).
                            iterations.push(b);
                            pos = end;
                        }
                        _ => break,
                    }
                }
                if *op == '+' && iterations.is_empty() {
                    return None;
                }
                // A trailing separator the pattern allows with `$(,)?` is left for the next element.
                let mut names = Vec::new();
                collect_vars(inner, &mut names);
                for n in names {
                    let seq = iterations.iter().filter_map(|b| b.get(&n).cloned()).collect();
                    binds.insert(n, Binding::Seq(seq));
                }
                let _ = pi;
            }
        }
    }
    Some(pos)
}

fn collect_vars(pattern: &[M], out: &mut Vec<String>) {
    for m in pattern {
        match m {
            M::Var(n, _) => out.push(n.clone()),
            M::Rep(inner, ..) => collect_vars(inner, out),
            M::Tok(_) => {}
        }
    }
}

/// How many tokens of `input` the fragment `kind` takes.
fn fragment_len(kind: &str, input: &[Token]) -> Option<usize> {
    match kind {
        "ident" => matches!(input.first().map(|t| &t.tok), Some(Tok::Ident(_))).then_some(1),
        "lifetime" => matches!(input.first().map(|t| &t.tok), Some(Tok::Lifetime(_))).then_some(1),
        "literal" => match input.first().map(|t| &t.tok) {
            Some(Tok::Int(..) | Tok::Float(..) | Tok::Str(_) | Tok::Char(_) | Tok::Byte(_)) => Some(1),
            Some(Tok::Ident(w)) if w == "true" || w == "false" => Some(1),
            Some(Tok::P("-")) => matches!(input.get(1).map(|t| &t.tok), Some(Tok::Int(..) | Tok::Float(..))).then_some(2),
            _ => None,
        },
        "tt" => match input.first().map(|t| &t.tok)? {
            Tok::Open(_) => matching(input, 0).map(|e| e + 1),
            Tok::Close(_) => None,
            _ => Some(1),
        },
        "vis" => {
            if matches!(input.first().map(|t| &t.tok), Some(Tok::Ident(w)) if w == "pub") {
                if input.get(1).map(|t| &t.tok) == Some(&Tok::Open('(')) { matching(input, 1).map(|e| e + 1) } else { Some(1) }
            } else {
                Some(0)
            }
        }
        "block" => (input.first().map(|t| &t.tok) == Some(&Tok::Open('{'))).then(|| matching(input, 0).map(|e| e + 1))?,
        "expr" | "ty" | "pat" | "pat_param" | "path" | "stmt" | "item" | "meta" => crate::parser::fragment_len(kind, input),
        _ => None,
    }
}

pub fn expand(name: &str, rules: &[(Vec<Token>, Vec<Token>)], input: &[Token], line: u32) -> Result<Vec<Token>, String> {
    for (matcher, body) in rules {
        let pattern = parse_matcher(matcher)?;
        let mut binds = Binds::new();
        if match_seq(&pattern, input, 0, &mut binds) == Some(input.len()) {
            let mut out = Vec::new();
            transcribe(body, &binds, &mut Vec::new(), &mut out, line)?;
            return Ok(out);
        }
    }
    Err(format!("no rule of the macro {name}! matches this call"))
}

fn lookup<'a>(binds: &'a Binds, name: &str, idx: &[usize]) -> Option<&'a Binding> {
    let mut b = binds.get(name)?;
    for &i in idx {
        match b {
            Binding::Seq(items) => b = items.get(i)?,
            Binding::Leaf(..) => break,
        }
    }
    Some(b)
}

fn transcribe(body: &[Token], binds: &Binds, idx: &mut Vec<usize>, out: &mut Vec<Token>, line: u32) -> Result<(), String> {
    let mut i = 0;
    while i < body.len() {
        match &body[i].tok {
            Tok::P("$") => match body.get(i + 1).map(|t| &t.tok) {
                Some(Tok::Ident(name)) if name == "crate" => {
                    out.push(Token { tok: Tok::Ident("crate".into()), line, space: body[i].space });
                    i += 2;
                }
                Some(Tok::Ident(name)) => {
                    match lookup(binds, name, idx) {
                        Some(Binding::Leaf(toks, wrap)) => {
                            let wrap = *wrap && toks.len() > 1;
                            if wrap {
                                out.push(Token { tok: Tok::Open('('), line, space: true });
                            }
                            out.extend(toks.iter().cloned());
                            if wrap {
                                out.push(Token { tok: Tok::Close(')'), line, space: false });
                            }
                        }
                        Some(Binding::Seq(_)) => return Err(format!("the macro variable ${name} is used outside its repetition")),
                        None => return Err(format!("the macro variable ${name} is not bound")),
                    }
                    i += 2;
                }
                Some(Tok::Open('(')) => {
                    let end = matching(body, i + 1).ok_or("an unclosed repetition in a macro body")?;
                    let inner = &body[i + 2..end];
                    let mut j = end + 1;
                    let mut sep = None;
                    if let Some(t) = body.get(j) {
                        if !matches!(t.tok, Tok::P("*" | "+" | "?")) {
                            sep = Some(t.clone());
                            j += 1;
                        }
                    }
                    j += 1; // the operator
                    // How many times: the length of the first repeating variable inside.
                    let mut count = None;
                    for t in inner.windows(2) {
                        if t[0].tok == Tok::P("$")
                            && let Tok::Ident(n) = &t[1].tok
                            && let Some(Binding::Seq(items)) = lookup(binds, n, idx)
                        {
                            count = Some(count.map_or(items.len(), |c: usize| c.min(items.len())));
                        }
                    }
                    let count = count.ok_or("a repetition in a macro body uses no repeating variable")?;
                    for k in 0..count {
                        if k > 0
                            && let Some(s) = &sep
                        {
                            out.push(s.clone());
                        }
                        idx.push(k);
                        transcribe(inner, binds, idx, out, line)?;
                        idx.pop();
                    }
                    i = j;
                }
                _ => {
                    out.push(body[i].clone());
                    i += 1;
                }
            },
            _ => {
                out.push(body[i].clone());
                i += 1;
            }
        }
    }
    Ok(())
}

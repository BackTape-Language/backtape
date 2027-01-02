//! Which loops free the text that each of their trips makes.
//!
//! Such a loop runs its body in a rewind block, and what leaves the block is copied. Nobody can tell a text from
//! its copy, but a list, map, record or closure can change later, and then its copy would not. So the body, and
//! every function it can reach, may not store one of those anywhere. Whatever is not known here counts as a no.

use crate::ast::*;
use crate::check::{Checked, body_unshareable, expr_unshareable, walk, walk_expr};
use std::collections::{HashMap, HashSet};

/// The built-in functions that keep nothing they are given. `push` is looked at by itself.
const PLAIN: &[&str] = &[
    "abs", "acos", "args!", "asin", "assert", "atan", "atan2", "bits", "ceil", "chr", "clock!", "contains", "copy", "cos",
    "ends_with", "eof!", "exists!", "exit!", "exp", "filter", "find", "float", "floor", "frombits", "get", "input!", "int",
    "join", "keys", "len", "lines", "log", "log10", "log2", "lower", "max", "min", "mulh", "ord", "pop", "pow", "print!",
    "push", "random!", "range", "read!", "remove", "repeat", "replace", "reverse", "round", "show!", "sin", "sleep!",
    "slice", "sort", "split", "sqrt", "starts_with", "str", "sum", "tan", "trim", "udiv", "ule", "ult", "umulh", "upper",
    "urem", "ushr", "values", "wadd", "words", "write!", "wmul", "wsub", "__chars", "__f_chunk!", "__f_line!", "__f_more!",
    "__filled", "__fixed", "__hex", "__keys", "__pad", "__slice", "__text_arm",
];

/// Whether a copy of such a value could be told from the value.
fn can_change(t: &Ty) -> bool {
    !matches!(t, Ty::Unit | Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Never | Ty::File)
}

/// What a function or a loop's body does itself.
#[derive(Default)]
struct Facts {
    /// Stores something that can change, or does what is not known here.
    keeps: bool,
    /// Makes text that is not freed at once.
    texts: bool,
    calls: Vec<String>,
    /// Those of `calls` whose text is not freed at once.
    loud: Vec<String>,
}

pub struct Trips {
    /// The program's own functions. The runtime's are missing, so a call of one is not known.
    funcs: HashMap<String, Facts>,
    /// Those and the runtime's.
    users: HashSet<String>,
    /// Functions of other libraries, which may have the name of a built-in one.
    externs: HashSet<String>,
}

/// `print!` and `show!` free the text they make for themselves, unless they need none.
pub fn print_frees(args: &[Expr], users: &HashSet<String>, checked: &Checked) -> bool {
    args.iter().any(|a| {
        a.ty.is_heap() && expr_unshareable(a, users, &checked.unshareable) || matches!(a.ty, Ty::List(_) | Ty::Map(..) | Ty::Rec(_))
    })
}

impl Trips {
    pub fn new(prog: &Program, checked: &Checked) -> Trips {
        let users = prog.funcs.iter().map(|f| f.name.clone()).collect();
        let externs = prog.externs.iter().map(|x| x.name.clone()).collect();
        let mut trips = Trips { funcs: HashMap::new(), users, externs };
        trips.funcs = prog.funcs.iter().filter(|f| !f.prelude).map(|f| (f.name.clone(), trips.look(&f.body, checked))).collect();
        trips
    }

    /// May each trip of a loop with this body, in the function `owner`, free its text? `outside` knows the
    /// variables from outside the loop.
    pub fn free(&self, owner: &str, body: &[Stmt], checked: &Checked, outside: impl Fn(&str) -> bool) -> bool {
        // Threads share one memory, so what may run on several of them has no rewind blocks.
        if !body_unshareable(body, &self.users, &checked.unshareable) {
            return false;
        }
        let facts = self.look(body, checked);
        if facts.keeps || leaves(body, checked, outside) {
            return false;
        }
        // Rewind blocks go only so deep, so the loop may not come back to itself.
        let reached = self.reach(&facts.calls, |f| &f.calls);
        if reached.contains(owner) || reached.iter().any(|f| self.funcs.get(*f).is_none_or(|f| f.keeps)) {
            return false;
        }
        facts.texts || self.reach(&facts.loud, |f| &f.loud).iter().any(|f| self.funcs[*f].texts)
    }

    fn reach<'a>(&'a self, from: &'a [String], next: impl Fn(&'a Facts) -> &'a Vec<String>) -> HashSet<&'a str> {
        let mut seen = HashSet::new();
        let mut work: Vec<&str> = from.iter().map(String::as_str).collect();
        while let Some(f) = work.pop() {
            if seen.insert(f)
                && let Some(facts) = self.funcs.get(f)
            {
                work.extend(next(facts).iter().map(String::as_str));
            }
        }
        seen
    }

    fn look(&self, body: &[Stmt], checked: &Checked) -> Facts {
        // A rewind block without a value, and most printing, frees all that is made inside.
        let mut freed: HashSet<*const Expr> = HashSet::new();
        walk(
            body,
            &mut |e| {
                let frees = match &e.kind {
                    ExprKind::Rewind(_) => !e.ty.is_heap(),
                    ExprKind::Call(n, args) => matches!(n.as_str(), "print!" | "show!") && !self.users.contains(n) && print_frees(args, &self.users, checked),
                    _ => false,
                };
                if frees && !freed.contains(&std::ptr::from_ref(e)) {
                    let mut targets = Vec::new();
                    walk_expr(e, &mut |x| { freed.insert(x); }, &mut |s| {
                        if let Stmt::Assign { target, .. } = s {
                            targets.push(std::ptr::from_ref(target));
                        }
                    });
                    freed.extend(targets);
                }
            },
            &mut |_| {},
        );
        let mut facts = Facts::default();
        let (mut keeps, mut texts) = (false, false);
        walk(
            body,
            &mut |e| {
                let loud = !freed.contains(&std::ptr::from_ref(e));
                match &e.kind {
                    ExprKind::Str(parts) => facts.texts |= loud && parts.iter().any(|p| matches!(p, StrPart::Expr(_))),
                    ExprKind::Binary(BinOp::Add, ..) => facts.texts |= loud && e.ty == Ty::Str,
                    ExprKind::Invoke(..) | ExprKind::Method { .. } => facts.keeps = true,
                    ExprKind::Call(n, _) if self.users.contains(n) => {
                        if loud {
                            facts.loud.push(n.clone());
                        }
                        facts.calls.push(n.clone());
                    }
                    // What the code of another library does is not known.
                    ExprKind::Call(n, _) if self.externs.contains(n) => facts.keeps = true,
                    ExprKind::Call(n, args) => {
                        let n = n.strip_prefix(BUILT_IN).unwrap_or(n);
                        facts.keeps |= !PLAIN.contains(&n)
                            || args.iter().any(|a| matches!(a.ty, Ty::Fn(..)))
                            || n == "push" && can_change(&args[1].ty);
                        let makes = e.ty == Ty::Str || e.ty == Ty::List(Box::new(Ty::Str));
                        facts.texts |= loud && makes && !matches!(n, "get" | "pop");
                    }
                    _ => {}
                }
            },
            &mut |s| match s {
                Stmt::Assign { target, op, value, .. } => {
                    texts |= op.is_some() && value.ty == Ty::Str && !freed.contains(&std::ptr::from_ref(target));
                    // A text that grows in a list, map or record would be copied twice on each trip.
                    keeps |= !matches!(target.kind, ExprKind::Var(_)) && (can_change(&value.ty) || op.is_some() && value.ty == Ty::Str);
                }
                Stmt::Unpack { targets, declare: false, value, .. } => {
                    keeps |= targets.iter().any(|t| !matches!(t.kind, ExprKind::Var(_))) && parts_can_change(&value.ty, checked);
                }
                _ => {}
            },
        );
        facts.keeps |= keeps;
        facts.texts |= texts;
        facts
    }
}

fn parts_can_change(tuple: &Ty, checked: &Checked) -> bool {
    let Ty::Rec(r) = tuple else { return true };
    checked.records[*r].fields.iter().any(|f| can_change(&f.1))
}

/// Does a trip hand something that can change to a variable from outside the loop, or return it? Or does a text
/// from outside grow, which would be copied twice then?
fn leaves(body: &[Stmt], checked: &Checked, outside: impl Fn(&str) -> bool) -> bool {
    let mut found = false;
    walk(body, &mut |_| {}, &mut |s| match s {
        Stmt::Assign { target: Expr { kind: ExprKind::Var(name), .. }, op, value, .. } if outside(name) => {
            found |= can_change(&value.ty);
            if value.ty == Ty::Str {
                found |= op.is_some();
                if !matches!(value.kind, ExprKind::Var(_)) {
                    walk_expr(value, &mut |e| found |= matches!(&e.kind, ExprKind::Var(n) if n == name), &mut |_| {});
                }
            }
        }
        Stmt::Unpack { targets, declare: false, value, .. } => {
            found |= targets.iter().any(|t| matches!(&t.kind, ExprKind::Var(n) if outside(n))) && parts_can_change(&value.ty, checked);
        }
        Stmt::Return(Some(e), _) => found |= can_change(&e.ty),
        _ => {}
    });
    found
}

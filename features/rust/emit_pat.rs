//! Patterns: a test, and the names it binds.

use super::data::field_name;
use super::*;

pub struct Bind {
    pub name: String,
    pub value: String,
    pub ty: Ty,
    pub line: u32,
}

impl<'e, 'p> F<'e, 'p> {
    pub fn apply_binds(&mut self, binds: Vec<Bind>) {
        for b in binds {
            if b.ty == Ty::Unit {
                continue;
            }
            if needs_annotation(&b.ty, &b.value) {
                let t = self.g.bt_type(&b.ty, b.line);
                self.line(format!("{}: {t} := {}", b.name, b.value));
            } else {
                self.line(format!("{} := {}", b.name, b.value));
            }
        }
    }

    /// Binds an irrefutable pattern to a value.
    pub fn destructure(&mut self, p: &Pat, v: &str, t: &Ty) {
        let (_, binds) = self.pattern(p, v, t);
        self.apply_binds(binds);
    }

    fn unwrap(&mut self, v: &str, t: &Ty, line: u32) -> String {
        let never = self.never(t, "no value", line);
        format!("({v} ?? {never})")
    }

    fn all(conds: Vec<String>) -> String {
        let conds: Vec<String> = conds.into_iter().filter(|c| c != "true").collect();
        match conds.len() {
            0 => "true".into(),
            1 => conds[0].clone(),
            _ => conds.iter().map(|c| format!("({c})")).collect::<Vec<_>>().join(" and "),
        }
    }

    /// The test for `p` against `v`, and what it binds when the test holds. Payloads are read with
    /// `??`, so a test never reads a payload of another variant.
    pub fn pattern(&mut self, p: &Pat, v: &str, t: &Ty) -> (String, Vec<Bind>) {
        let line = p.line;
        match &p.kind {
            PatKind::Wild | PatKind::Rest => ("true".into(), vec![]),
            PatKind::Bind { sub, .. } => match self.c.pat_res.get(&p.id).cloned() {
                Some(PatRes::Local(id)) => {
                    let name = self.name_local(id);
                    let ty = self.local_ty(id);
                    let mut binds = vec![Bind { name, value: v.to_string(), ty, line }];
                    let cond = match sub {
                        Some(s) => {
                            let (c, b) = self.pattern(s, v, t);
                            binds.extend(b);
                            c
                        }
                        None => "true".into(),
                    };
                    (cond, binds)
                }
                Some(r) => (self.item_test(&r, v, t, line), vec![]),
                None => ("true".into(), vec![]),
            },
            PatKind::Lit(e) => {
                let lit = self.expr(e);
                let cond = if *t == Ty::Float || t.is_int() || matches!(t, Ty::Str | Ty::Char | Ty::Bool) {
                    format!("{v} == {lit}")
                } else {
                    self.g.equal(t, v, &lit)
                };
                (cond, vec![])
            }
            PatKind::Range(lo, hi, inclusive) => {
                let mut conds = vec![];
                if let Some(lo) = lo {
                    let x = self.expr(lo);
                    conds.push(format!("{v} >= {x}"));
                }
                if let Some(hi) = hi {
                    let x = self.expr(hi);
                    conds.push(format!("{v} {} {x}", if *inclusive { "<=" } else { "<" }));
                }
                (Self::all(conds), vec![])
            }
            PatKind::Tuple(ps) => {
                let Ty::Tuple(ts) = t else { return ("true".into(), vec![]) };
                let mut conds = vec![];
                let mut binds = vec![];
                for (i, sp) in positions(ps, ts.len()) {
                    let (c, b) = self.pattern(sp, &format!("{v}.f{i}"), &ts[i]);
                    conds.push(c);
                    binds.extend(b);
                }
                (Self::all(conds), binds)
            }
            PatKind::Ref(inner) => self.pattern(inner, v, t),
            PatKind::Or(alts) => {
                let tested: Vec<(String, Vec<Bind>)> = alts.iter().map(|a| self.pattern(a, v, t)).collect();
                let cond = tested.iter().map(|(c, _)| format!("({c})")).collect::<Vec<_>>().join(" or ");
                // Every alternative binds the same names; take each from the alternative that matched.
                let mut binds: Vec<Bind> = Vec::new();
                for (k, b) in tested[0].1.iter().enumerate() {
                    let mut value = String::new();
                    for (c, other) in tested.iter().take(tested.len() - 1) {
                        let x = other.iter().find(|x| x.name == b.name).map(|x| x.value.clone()).unwrap_or_default();
                        value.push_str(&format!("if {c} {{ {x} }} else "));
                    }
                    let last = tested.last().unwrap().1.iter().find(|x| x.name == b.name).map(|x| x.value.clone()).unwrap_or_default();
                    let value = if value.is_empty() { last } else { format!("{value}{{ {last} }}") };
                    let _ = k;
                    binds.push(Bind { name: b.name.clone(), value, ty: b.ty.clone(), line: b.line });
                }
                (cond, binds)
            }
            PatKind::Slice(ps) => {
                let Ty::Vec(item) = t else { return ("true".into(), vec![]) };
                let rest = ps.iter().position(|p| matches!(p.kind, PatKind::Rest) || matches!(&p.kind, PatKind::Bind { sub: Some(s), .. } if matches!(s.kind, PatKind::Rest)));
                let fixed = ps.len() - rest.is_some() as usize;
                let mut conds = vec![match rest {
                    Some(_) => format!("len({v}) >= {fixed}"),
                    None => format!("len({v}) == {fixed}"),
                }];
                let mut binds = vec![];
                for (i, sp) in ps.iter().enumerate() {
                    if Some(i) == rest {
                        if let Some(PatRes::Local(id)) = self.c.pat_res.get(&sp.id).cloned() {
                            let name = self.name_local(id);
                            let after = ps.len() - i - 1;
                            binds.push(Bind { name, value: format!("slice({v}, {i}, len({v}) - {after})"), ty: t.clone(), line });
                        }
                        continue;
                    }
                    let at = match rest {
                        Some(r) if i > r => format!("{v}[len({v}) - {}]", ps.len() - i),
                        _ => format!("{v}[{i}]"),
                    };
                    let (c, b) = self.pattern(sp, &at, item);
                    // Elements are only read once the length test has passed.
                    conds.push(c);
                    binds.extend(b);
                }
                (Self::all(conds), binds)
            }
            PatKind::Path(_) => match self.c.pat_res.get(&p.id).cloned() {
                Some(r) => (self.item_test(&r, v, t, line), vec![]),
                None => ("true".into(), vec![]),
            },
            PatKind::TupleStruct(_, ps) => match self.c.pat_res.get(&p.id).cloned() {
                Some(PatRes::Some) => {
                    let Ty::Option(x) = t else { return ("true".into(), vec![]) };
                    let inner = self.unwrap(v, x, line);
                    let (c, b) = self.pattern(&ps[0], &inner, x);
                    (Self::all(vec![format!("{v} != none"), c]), b)
                }
                Some(r @ (PatRes::Ok | PatRes::Err)) => {
                    let Ty::Result(a, b) = t else { return ("true".into(), vec![]) };
                    let ok = matches!(r, PatRes::Ok);
                    let (field, x) = if ok { ("v", a) } else { ("e", b) };
                    let test = if ok { format!("{v}.ok") } else { format!("not {v}.ok") };
                    let inner = if **x == Ty::Unit { "0".to_string() } else { self.unwrap(&format!("{v}.{field}"), x, line) };
                    let (c, binds) = self.pattern(&ps[0], &inner, x);
                    (Self::all(vec![test, c]), binds)
                }
                Some(PatRes::Variant { adt, idx }) => {
                    let args = adt_args(t);
                    let fields = self.g.fields_of(adt, Some(idx), &args);
                    let mut conds = vec![format!("{v}.tag == {idx}")];
                    let mut binds = vec![];
                    for (i, sp) in positions(ps, fields.len()) {
                        let (n, ft) = fields[i].clone();
                        let at = self.unwrap(&format!("{v}.v{idx}_{n}"), &ft, line);
                        let (c, b) = self.pattern(sp, &at, &ft);
                        conds.push(c);
                        binds.extend(b);
                    }
                    (Self::all(conds), binds)
                }
                Some(PatRes::Struct { adt }) => {
                    let args = adt_args(t);
                    let fields = self.g.fields_of(adt, None, &args);
                    let mut conds = vec![];
                    let mut binds = vec![];
                    for (i, sp) in positions(ps, fields.len()) {
                        let (n, ft) = fields[i].clone();
                        let (c, b) = self.pattern(sp, &format!("{v}.{n}"), &ft);
                        conds.push(c);
                        binds.extend(b);
                    }
                    (Self::all(conds), binds)
                }
                _ => {
                    self.error(line, "this pattern");
                    ("true".into(), vec![])
                }
            },
            PatKind::Struct(_, pats, _) => {
                let (adt, idx) = match self.c.pat_res.get(&p.id) {
                    Some(PatRes::Variant { adt, idx }) => (*adt, Some(*idx)),
                    Some(PatRes::Struct { adt }) => (*adt, None),
                    _ => {
                        self.error(line, "this pattern");
                        return ("true".into(), vec![]);
                    }
                };
                let args = adt_args(t);
                let fields = self.g.fields_of(adt, idx, &args);
                let mut conds = vec![];
                if let Some(i) = idx {
                    conds.push(format!("{v}.tag == {i}"));
                }
                let mut binds = vec![];
                for (name, sp) in pats {
                    let want = field_name(name);
                    let Some((n, ft)) = fields.iter().find(|(n, _)| *n == want).cloned() else { continue };
                    let at = match idx {
                        Some(i) => self.unwrap(&format!("{v}.v{i}_{n}"), &ft, line),
                        None => format!("{v}.{n}"),
                    };
                    let (c, b) = self.pattern(sp, &at, &ft);
                    conds.push(c);
                    binds.extend(b);
                }
                (Self::all(conds), binds)
            }
        }
    }

    /// A pattern that names a variant, constant or `None`.
    fn item_test(&mut self, r: &PatRes, v: &str, t: &Ty, line: u32) -> String {
        match r {
            PatRes::Variant { adt, idx } => {
                if self.g.fieldless(*adt) {
                    format!("{v} == {idx}")
                } else {
                    format!("{v}.tag == {idx}")
                }
            }
            PatRes::Struct { .. } => "true".into(),
            PatRes::Const(c) => {
                let x = self.constant(*c, 0);
                self.g.equal(t, v, &x)
            }
            PatRes::None => format!("{v} == none"),
            _ => {
                self.error(line, "this pattern");
                "true".into()
            }
        }
    }

    pub fn match_expr(&mut self, e: &Expr, s: &Expr, arms: &[Arm], t: &Ty) -> String {
        let st = self.ty(s);
        let v = self.expr(s);
        let v = if st == Ty::Unit { "0".to_string() } else { self.bind_temp(v, &st, s.line) };
        let value = *t != Ty::Unit && *t != Ty::Never;
        let guarded = arms.iter().any(|a| a.guard.is_some());
        // Each arm's test, the lines that bind and check its guard, and its body.
        let mut tested = Vec::new();
        for a in arms {
            let (c, binds) = self.pattern(&a.pat, &v, &st);
            tested.push((c, binds, a));
        }
        let body_of = |f: &mut Self, a: &Arm| {
            if value {
                let x = f.expr(&a.body);
                let x = f.owned(&a.body, x);
                if x.is_empty() { None } else { Some(x) }
            } else {
                f.stmt_expr(&a.body);
                None
            }
        };
        if !guarded {
            let n = tested.len();
            if n == 1 {
                let (_, binds, a) = tested.pop().unwrap();
                self.apply_binds(binds);
                return body_of(self, a).unwrap_or_default();
            }
            let mut text = String::new();
            for (i, (c, binds, a)) in tested.into_iter().enumerate() {
                let last = i + 1 == n;
                let body = self.nested(|f| {
                    f.apply_binds(binds);
                    body_of(f, a)
                });
                if last {
                    // The arms cover everything, so the last needs no test.
                    if i == 0 {
                        text = body;
                    } else {
                        text.push_str(&format!(" else {body}"));
                    }
                } else if i == 0 {
                    text = format!("if {c} {body}");
                } else {
                    text.push_str(&format!(" else if {c} {body}"));
                }
            }
            return text;
        }
        // With guards: first find the arm, then run it.
        let found = self.fresh("arm");
        self.line(format!("{found} := -1"));
        for (i, (c, binds, a)) in tested.iter().enumerate() {
            let guard = a.guard.as_ref();
            let copy: Vec<pat::Bind> = binds.iter().map(|b| pat::Bind { name: b.name.clone(), value: b.value.clone(), ty: b.ty.clone(), line: b.line }).collect();
            let check = self.nested(|f| {
                match guard {
                    Some(g) => {
                        f.apply_binds(copy);
                        let gv = f.expr(g);
                        f.line(format!("if {gv} {{\n{found} = {i}\n}}"));
                    }
                    None => f.line(format!("{found} = {i}")),
                }
                None
            });
            self.line(format!("if {found} < 0 and ({c}) {check}"));
        }
        let n = tested.len();
        let mut text = String::new();
        for (i, (_, binds, a)) in tested.into_iter().enumerate() {
            let body = self.nested(|f| {
                // The guard's copies of these names ended with its block.
                f.apply_binds(binds);
                body_of(f, a)
            });
            if i == 0 {
                text = if n == 1 { format!("if true {body}") } else { format!("if {found} == 0 {body}") };
            } else if i + 1 == n {
                text.push_str(&format!(" else {body}"));
            } else {
                text.push_str(&format!(" else if {found} == {i} {body}"));
            }
        }
        let _ = e;
        text
    }
}

fn adt_args(t: &Ty) -> Vec<Ty> {
    match t {
        Ty::Adt(_, a) => a.clone(),
        _ => vec![],
    }
}

/// Each sub-pattern with the position it matches, allowing for one `..`.
fn positions(ps: &[Pat], n: usize) -> Vec<(usize, &Pat)> {
    match ps.iter().position(|p| matches!(p.kind, PatKind::Rest)) {
        Some(r) => {
            let after = ps.len() - r - 1;
            ps.iter()
                .enumerate()
                .filter(|(i, _)| *i != r)
                .map(|(i, p)| (if i < r { i } else { n - after + (i - r - 1) }, p))
                .collect()
        }
        None => ps.iter().enumerate().filter(|(i, _)| *i < n).collect(),
    }
}

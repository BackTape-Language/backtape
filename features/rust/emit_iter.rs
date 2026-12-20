//! Loops and iterator chains. A chain is written as loops with the closures' bodies inside them:
//! each step takes an item and passes it on, so no iterator value exists at run time.

use super::data::paren;
use super::*;

/// What a step of a chain passes on: a value, or a tuple that has not been built.
#[derive(Clone)]
pub enum Item {
    V(String, Ty),
    T(Vec<Item>),
}

pub type Sink<'s, 'e, 'p> = dyn FnMut(&mut F<'e, 'p>, Item) + 's;

impl<'e, 'p> F<'e, 'p> {
    pub fn item_value(&mut self, it: &Item, line: u32) -> (String, Ty) {
        match it {
            Item::V(v, t) => (v.clone(), t.clone()),
            Item::T(items) => {
                let parts: Vec<(String, Ty)> = items.iter().map(|i| self.item_value(i, line)).collect();
                let t = Ty::Tuple(parts.iter().map(|p| p.1.clone()).collect());
                let name = self.g.bt_type(&t, line);
                let fs: Vec<String> = parts.iter().enumerate().map(|(i, p)| format!("f{i}: {}", p.0)).collect();
                (format!("{name} {{ {} }}", fs.join(", ")), t)
            }
        }
    }

    /// Binds a closure's or loop's pattern to an item.
    pub fn bind_item(&mut self, p: &Pat, it: &Item) {
        match (&p.kind, it) {
            (PatKind::Tuple(ps), Item::T(items)) if ps.len() == items.len() && !ps.iter().any(|p| matches!(p.kind, PatKind::Rest)) => {
                for (p, i) in ps.iter().zip(items) {
                    self.bind_item(p, i);
                }
            }
            (PatKind::Ref(inner), _) => self.bind_item(inner, it),
            (PatKind::Wild, _) => {}
            _ => {
                let (v, t) = self.item_value(it, p.line);
                let v = if matches!(&p.kind, PatKind::Bind { .. }) { v } else { self.bind_temp(v, &t, p.line) };
                self.destructure(p, &v, &t);
            }
        }
    }

    /// Calls `f` with these items: a closure literal is written in place.
    pub fn apply(&mut self, f: &Expr, args: &[Item], line: u32) -> String {
        let strip_f = strip(f);
        if let ExprKind::Closure { params, body, .. } = &strip_f.kind {
            for ((p, _), a) in params.iter().zip(args) {
                self.bind_item(p, a);
            }
            let was = self.in_closure;
            self.in_closure = true;
            let v = self.expr(body);
            self.in_closure = was;
            return v;
        }
        let values: Vec<String> = args.iter().map(|a| self.item_value(a, line).0).collect();
        let types: Vec<Ty> = args.iter().map(|a| self.item_value(a, line).1).collect();
        match self.c.res.get(&strip_f.id).cloned() {
            Some(Resolved::Fn { def, targs, self_ty }) => {
                let mark = self.call_mark(def, &targs, self_ty.as_ref());
                format!("{mark}({})", values.join(", "))
            }
            Some(Resolved::Variant { adt, idx, targs }) => {
                let targs: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                self.construct(adt, &targs, Some(idx), &values, line)
            }
            Some(Resolved::Ctor { adt, targs }) => {
                let targs: Vec<Ty> = targs.iter().map(|t| self.finish(t)).collect();
                self.construct(adt, &targs, None, &values, line)
            }
            Some(Resolved::Std(key)) => {
                let ret = match self.ty(strip_f) {
                    Ty::Fn(_, r) => *r,
                    _ => Ty::Unit,
                };
                self.std_call(&key, &values, &types, &ret, line)
            }
            _ => {
                let t = self.ty(strip_f);
                let v = self.expr(strip_f);
                let v = self.bind_temp(v, &t, line);
                format!("{v}({})", values.join(", "))
            }
        }
    }

    /// Writes `f` applied to the items and keeps the result in a variable.
    pub fn apply_temp(&mut self, f: &Expr, args: &[Item], t: &Ty, line: u32) -> String {
        let v = self.apply(f, args, line);
        if *t == Ty::Unit {
            if !v.is_empty() {
                self.line(v);
            }
            return String::new();
        }
        self.bind_temp(v, t, line)
    }

    /// The type a function argument returns.
    pub fn returns(&self, f: &Expr) -> Ty {
        match self.ty(strip(f)) {
            Ty::Fn(_, r) => *r,
            _ => Ty::Unit,
        }
    }

    fn stop(&mut self, stop: &Option<String>) {
        if let Some(s) = stop {
            self.line(format!("{s} = true"));
        }
        self.line("break");
    }

    fn open_loop(&mut self, head: String, stop: &Option<String>, inner: impl FnOnce(&mut Self)) {
        let body = self.nested(|f| {
            inner(f);
            None
        });
        self.line(format!("{head} {body}"));
        if let Some(s) = stop
            && !self.loops.is_empty()
        {
            let _ = s;
        }
    }

    /// Whether a chain makes more than one loop, so that leaving early needs a flag.
    pub fn several_loops(&self, e: &Expr) -> bool {
        match &strip(e).kind {
            // A file split by hand takes one loop for the chunks and one for what is left.
            ExprKind::Method { recv, name, .. } => matches!(name.as_str(), "chain" | "flat_map" | "flatten") || name == "split" && self.ty(recv) == Ty::File || self.several_loops(recv),
            _ => false,
        }
    }

    /// Writes the loops for an iterator expression, giving each item to `sink`.
    pub fn each(&mut self, e: &Expr, stop: &Option<String>, sink: &mut Sink<'_, 'e, 'p>) {
        let e = strip(e);
        let line = e.line;
        let t = self.ty(e);
        match &e.kind {
            ExprKind::Range(lo, hi, inclusive) => {
                let item = match &t {
                    Ty::Range(i) => (**i).clone(),
                    _ => Ty::Int(IntTy::I32),
                };
                let i = self.fresh("i");
                if item == Ty::Char {
                    let lo = lo.as_ref().map(|x| self.expr(x)).unwrap_or_else(|| "\"\"".into());
                    let hi = hi.as_ref().map(|x| self.expr(x)).unwrap_or_else(|| "\"\"".into());
                    let ord = self.g.codepoint();
                    let chr = self.g.from_codepoint();
                    let end = if *inclusive { format!("{ord}({hi}) + 1") } else { format!("{ord}({hi})") };
                    let c = self.fresh("c");
                    let head = format!("for {i} in {ord}({lo})..{end}");
                    self.open_loop(head, stop, |f| {
                        f.line(format!("{c} := {chr}({i})"));
                        sink(f, Item::V(c, Ty::Char));
                    });
                    return;
                }
                let lo = lo.as_ref().map(|x| self.expr(x)).unwrap_or_else(|| "0".into());
                match hi {
                    Some(x) => {
                        let hi = self.expr(x);
                        let end = if *inclusive { format!("{} + 1", paren(&hi)) } else { hi };
                        let head = format!("for {i} in {lo}..{end}");
                        self.open_loop(head, stop, |f| sink(f, Item::V(i, item)));
                    }
                    None => {
                        let n = self.fresh("n");
                        self.line(format!("{n} := {lo}"));
                        self.open_loop("while true".into(), stop, |f| {
                            f.line(format!("{i} := {n}"));
                            f.line(format!("{n} += 1"));
                            sink(f, Item::V(i, item));
                        });
                    }
                }
            }
            ExprKind::Method { recv, name, args, .. } if matches!(self.c.res.get(&e.id), Some(Resolved::StdMethod(_))) => {
                self.each_method(e, recv, name, args, stop, sink)
            }
            _ => {
                let v = self.expr(e);
                let v = self.bind_temp(v, &t, line);
                self.each_value(&v, &t, stop, sink, line);
            }
        }
    }

    /// Loops over a list, map, set or option held in `v`.
    pub fn each_value(&mut self, v: &str, t: &Ty, stop: &Option<String>, sink: &mut Sink<'_, 'e, 'p>, line: u32) {
        match t {
            Ty::Vec(x) => {
                let item = self.fresh("item");
                let x = (**x).clone();
                self.open_loop(format!("for {item} in {v}"), stop, |f| sink(f, Item::V(item, x)));
            }
            Ty::Map(k, val, sorted) => {
                let (k, val) = ((**k).clone(), (**val).clone());
                let key = self.fresh("key");
                let over = if *sorted { self.sorted_keys(v, &k, line) } else { v.to_string() };
                let value = self.fresh("value");
                let v = v.to_string();
                self.open_loop(format!("for {key} in {over}"), stop, |f| {
                    f.line(format!("{value} := {v}[{key}]"));
                    sink(f, Item::T(vec![Item::V(key, k), Item::V(value, val)]));
                });
            }
            Ty::Set(k, sorted) => {
                let k = (**k).clone();
                let key = self.fresh("key");
                let over = if *sorted { self.sorted_keys(v, &k, line) } else { v.to_string() };
                self.open_loop(format!("for {key} in {over}"), stop, |f| sink(f, Item::V(key, k)));
            }
            Ty::Option(x) => {
                let x = (**x).clone();
                let item = self.fresh("item");
                let never = self.never(&x, "no value", line);
                let v = v.to_string();
                // A loop that runs at most once, so that `break` means the same as elsewhere.
                self.open_loop(format!("while {v} != none"), stop, |f| {
                    f.line(format!("{item} := {v} ?? {never}"));
                    sink(f, Item::V(item, x));
                    f.line("break");
                });
            }
            _ => self.error(line, "looping over this value"),
        }
    }

    fn sorted_keys(&mut self, v: &str, k: &Ty, line: u32) -> String {
        let list = self.fresh("keys_list");
        self.line(format!("{list} := keys({v})"));
        let _ = (k, line);
        self.line(format!("sort({list})"));
        list
    }

    /// Runs a chain into a list first, for steps that need it all.
    pub fn gather(&mut self, e: &Expr, item: &Ty, line: u32) -> String {
        if unbounded(e) {
            self.error(line, "this use of an iterator that never ends");
        }
        let list = self.fresh("gathered");
        let ty = self.g.bt_type(&Ty::Vec(Box::new(item.clone())), line);
        self.line(format!("{list}: {ty} := []"));
        let stop = self.several_loops(e).then(|| self.flag("done"));
        let name = list.clone();
        self.each(e, &stop, &mut |f, it| {
            let (v, _) = f.item_value(&it, line);
            f.line(format!("{name}.push({v})"));
        });
        list
    }

    pub fn flag(&mut self, base: &str) -> String {
        let s = self.fresh(base);
        self.line(format!("{s} := false"));
        s
    }

    pub fn counter(&mut self, base: &str) -> String {
        let s = self.fresh(base);
        self.line(format!("{s} := 0"));
        s
    }

    fn item_type(&self, e: &Expr) -> Ty {
        match self.ty(e) {
            Ty::Iter(t) | Ty::Vec(t) | Ty::Range(t) | Ty::Set(t, _) | Ty::Option(t) => *t,
            Ty::Map(k, v, _) => Ty::Tuple(vec![*k, *v]),
            _ => Ty::Unit,
        }
    }

    fn each_method(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr], stop: &Option<String>, sink: &mut Sink<'_, 'e, 'p>) {
        let line = e.line;
        let rt = self.ty(recv);
        let out = self.item_type(e);
        match name {
            "lines" | "split" if rt == Ty::File => {
                if name == "split" && !matches!(&strip(&args[0]).kind, ExprKind::Lit(Lit::Byte(b'\n'))) {
                    return self.error(line, "splitting a file at anything but b'\\n'");
                }
                let path = self.expr(recv);
                let path = self.bind_temp(path, &Ty::Str, line);
                // What the chain hands on: `io::Result`, with the line in it.
                let result = out.clone();
                let name_of = self.g.bt_type(&result, line);
                let file = self.fresh("file");
                self.effect = true;
                self.line(format!("with {file} := open! {path} {{"));
                if name == "lines" {
                    // shortcut: a last line ending in a bare '\r' loses it; Rust keeps it.
                    let raw = self.fresh("raw");
                    let head = format!("for {raw} in lines!({file})");
                    self.open_loop(head, stop, |f| {
                        let item = f.fresh("read");
                        f.line(format!("{item} := {name_of} {{ ok: true, v: {raw}, e: none }}"));
                        sink(f, Item::V(item, result));
                    });
                } else {
                    // `lines!` drops a '\r' before the newline and `split` keeps it, so the
                    // lines are cut from chunks here.
                    let bytes = self.bytes_of();
                    let mut each = |f: &mut Self, list: &str| {
                        let raw = f.fresh("raw");
                        let head = format!("for {raw} in {list}");
                        f.open_loop(head, stop, |f| {
                            let item = f.fresh("read");
                            f.line(format!("{item} := {name_of} {{ ok: true, v: {bytes}({raw}), e: none }}"));
                            sink(f, Item::V(item, result.clone()));
                        });
                    };
                    let (rest, chunk, parts, tail) = (self.fresh("rest"), self.fresh("chunk"), self.fresh("parts"), self.fresh("tail"));
                    self.line(format!("{rest} := \"\""));
                    let body = self.nested(|f| {
                        f.line(format!("{parts} := split({rest} + {chunk}, \"\\n\")"));
                        f.line(format!("{rest} = pop({parts}) ?? \"\""));
                        each(f, &parts);
                        if let Some(s) = stop {
                            f.line(format!("if {s} {{\nbreak\n}}"));
                        }
                        None
                    });
                    self.line(format!("for {chunk} in chunks!({file}, 65536) {body}"));
                    self.line(format!("{tail}: [str] := []\nif {rest} != \"\" {{\n{tail}.push({rest})\n}}"));
                    if let Some(s) = stop {
                        self.line(format!("if {s} {{\n{tail} = []\n}}"));
                    }
                    each(self, &tail);
                }
                self.line("}");
            }
            "iter" | "into_iter" | "iter_mut" | "keys" | "values" | "values_mut" => {
                if matches!(rt, Ty::Iter(_) | Ty::Range(_)) {
                    return self.each(recv, stop, sink);
                }
                let v = self.expr(recv);
                let v = self.bind_temp(v, &rt, line);
                match name {
                    "keys" => {
                        let Ty::Map(k, _, sorted) = &rt else { return };
                        let k = (**k).clone();
                        let over = if *sorted { self.sorted_keys(&v, &k, line) } else { v };
                        let key = self.fresh("key");
                        self.open_loop(format!("for {key} in {over}"), stop, |f| sink(f, Item::V(key, k)));
                    }
                    "values" | "values_mut" => self.each_value(&v, &rt, stop, &mut |f, it| {
                        if let Item::T(mut parts) = it {
                            sink(f, parts.pop().unwrap());
                        }
                    }, line),
                    _ => self.each_value(&v, &rt, stop, sink, line),
                }
            }
            "chars" | "char_indices" => {
                let s = self.expr(recv);
                let c = self.fresh("c");
                if name == "chars" {
                    self.open_loop(format!("for {c} in {s}"), stop, |f| sink(f, Item::V(c, Ty::Char)));
                } else {
                    let at = self.counter("at");
                    let i = self.fresh("i");
                    self.open_loop(format!("for {c} in {s}"), stop, |f| {
                        f.line(format!("{i} := {at}"));
                        f.line(format!("{at} += len({c})"));
                        sink(f, Item::T(vec![Item::V(i, Ty::Int(IntTy::Usize)), Item::V(c, Ty::Char)]));
                    });
                }
            }
            "bytes" => {
                let s = self.expr(recv);
                let s = self.bind_temp(s, &Ty::Str, line);
                let i = self.fresh("i");
                let b = self.fresh("byte");
                self.open_loop(format!("for {i} in 0..len({s})"), stop, |f| {
                    f.line(format!("{b} := {s}[{i}]"));
                    sink(f, Item::V(b, Ty::Int(IntTy::U8)));
                });
            }
            "split" | "split_whitespace" | "lines" | "splitn" => {
                let v = self.method(e, recv, name, args);
                let t = Ty::Vec(Box::new(Ty::Str));
                let v = self.bind_temp(v, &t, line);
                self.each_value(&v, &t, stop, sink, line);
            }
            "windows" | "chunks" => {
                let v = self.expr(recv);
                let v = self.bind_temp(v, &rt, line);
                let n = self.expr(&args[0]);
                let n = self.bind_temp(n, &Ty::Int(IntTy::Usize), line);
                self.line(format!("assert({n} != 0, \"window size must be non-zero\")"));
                let i = self.counter("start");
                let w = self.fresh("window");
                let windows = name == "windows";
                let cond = if windows { format!("{i} + {n} <= len({v})") } else { format!("{i} < len({v})") };
                self.open_loop(format!("while {cond}"), stop, |f| {
                    let end = if windows { format!("{i} + {n}") } else { format!("min({i} + {n}, len({v}))") };
                    f.line(format!("{w} := slice({v}, {i}, {end})"));
                    f.line(if windows { format!("{i} += 1") } else { format!("{i} += {n}") });
                    sink(f, Item::V(w, out));
                });
            }
            "map" => {
                let f_arg = &args[0];
                self.each(recv, stop, &mut |f, it| {
                    let v = f.apply(f_arg, &[it], line);
                    if out == Ty::Unit {
                        if !v.is_empty() {
                            f.line(v);
                        }
                        sink(f, Item::V("0".into(), Ty::Unit));
                    } else {
                        let v = f.bind_temp(v, &out, line);
                        sink(f, Item::V(v, out.clone()));
                    }
                });
            }
            "filter" | "take_while" => {
                let f_arg = &args[0];
                let early = name == "take_while";
                let stop2 = stop.clone();
                self.each(recv, stop, &mut |f, it| {
                    // The closure sees the item by reference.
                    let keep = f.apply(f_arg, std::slice::from_ref(&it), line);
                    if early {
                        let no = f.nested(|f| {
                            f.stop(&stop2);
                            None
                        });
                        f.line(format!("if not ({keep}) {no}"));
                        sink(f, it);
                    } else {
                        let yes = f.nested(|f| {
                            sink(f, it);
                            None
                        });
                        f.line(format!("if {keep} {yes}"));
                    }
                });
            }
            "skip_while" => {
                let f_arg = &args[0];
                let skipping = self.fresh("skipping");
                self.line(format!("{skipping} := true"));
                self.each(recv, stop, &mut |f, it| {
                    let test = f.nested(|f| {
                        let keep = f.apply(f_arg, std::slice::from_ref(&it), line);
                        f.line(format!("if not ({keep}) {{\n{skipping} = false\n}}"));
                        None
                    });
                    f.line(format!("if {skipping} {test}"));
                    let body = f.nested(|f| {
                        sink(f, it);
                        None
                    });
                    f.line(format!("if not {skipping} {body}"));
                });
            }
            "filter_map" => {
                let f_arg = &args[0];
                let ot = Ty::Option(Box::new(out.clone()));
                self.each(recv, stop, &mut |f, it| {
                    let v = f.apply(f_arg, &[it], line);
                    let o = f.fresh("found");
                    let ty = f.g.bt_type(&ot, line);
                    f.line(format!("{o}: {ty} := {v}"));
                    let never = f.never(&out, "no value", line);
                    let body = f.nested(|f| {
                        let x = f.fresh("item");
                        f.line(format!("{x} := {o} ?? {never}"));
                        sink(f, Item::V(x, out.clone()));
                        None
                    });
                    f.line(format!("if {o} != none {body}"));
                });
            }
            "flat_map" => {
                let f_arg = strip(&args[0]).clone();
                let ExprKind::Closure { params, body, .. } = &f_arg.kind else {
                    self.error(line, "flat_map with something other than a closure");
                    return;
                };
                let stop2 = stop.clone();
                self.each(recv, stop, &mut |f, it| {
                    if let Some((p, _)) = params.first() {
                        f.bind_item(p, &it);
                    }
                    f.each(body, &stop2, sink);
                    if let Some(s) = &stop2 {
                        f.line(format!("if {s} {{\nbreak\n}}"));
                    }
                });
            }
            "flatten" => {
                let stop2 = stop.clone();
                let inner = self.item_type(recv);
                self.each(recv, stop, &mut |f, it| {
                    let (v, _) = f.item_value(&it, line);
                    let v = f.bind_temp(v, &inner, line);
                    f.each_value(&v, &inner, &stop2, sink, line);
                    if let Some(s) = &stop2 {
                        f.line(format!("if {s} {{\nbreak\n}}"));
                    }
                });
            }
            "enumerate" => {
                let n = self.counter("count");
                self.each(recv, stop, &mut |f, it| {
                    let i = f.fresh("i");
                    f.line(format!("{i} := {n}"));
                    f.line(format!("{n} += 1"));
                    sink(f, Item::T(vec![Item::V(i, Ty::Int(IntTy::Usize)), it]));
                });
            }
            // Counting from a start needs no list: the value is the start plus the position.
            "zip" if matches!(strip(&args[0]).kind, ExprKind::Range(_, None, _)) => {
                let ExprKind::Range(Some(start), None, _) = &strip(&args[0]).kind else {
                    self.error(line, "zip with a range that has no start");
                    return;
                };
                let other = self.item_type(&args[0]);
                let next = self.fresh("next");
                let start = self.expr(start);
                self.line(format!("{next} := {start}"));
                self.each(recv, stop, &mut |f, it| {
                    let x = f.fresh("other");
                    f.line(format!("{x} := {next}"));
                    f.line(format!("{next} += 1"));
                    sink(f, Item::T(vec![it, Item::V(x, other.clone())]));
                });
            }
            "zip" => {
                let other = self.item_type(&args[0]);
                let list = self.gather(&args[0], &other, line);
                let n = self.counter("at");
                let stop2 = stop.clone();
                self.each(recv, stop, &mut |f, it| {
                    let done = f.nested(|f| {
                        f.stop(&stop2);
                        None
                    });
                    f.line(format!("if {n} >= len({list}) {done}"));
                    let x = f.fresh("other");
                    f.line(format!("{x} := {list}[{n}]"));
                    f.line(format!("{n} += 1"));
                    sink(f, Item::T(vec![it, Item::V(x, other.clone())]));
                });
            }
            "chain" => {
                self.each(recv, stop, sink);
                let second = self.nested(|f| {
                    f.each(&args[0], stop, sink);
                    None
                });
                match stop {
                    Some(s) => self.line(format!("if not {s} {second}")),
                    None => self.line(format!("if true {second}")),
                }
            }
            "rev" => {
                let inner = strip(recv);
                if let ExprKind::Range(Some(lo), Some(hi), inclusive) = &inner.kind
                    && self.item_type(recv) != Ty::Char
                {
                    let lo = self.expr(lo);
                    let lo = self.bind_temp(lo, &out, line);
                    let hi = self.expr(hi);
                    let top = self.fresh("top");
                    self.line(format!("{top} := {}{}", hi, if *inclusive { "" } else { " - 1" }));
                    let k = self.fresh("k");
                    let i = self.fresh("i");
                    self.open_loop(format!("for {k} in 0..{top} - {} + 1", paren(&lo)), stop, |f| {
                        f.line(format!("{i} := {top} - {k}"));
                        sink(f, Item::V(i, out));
                    });
                    return;
                }
                let list = self.gather(recv, &out, line);
                let k = self.fresh("k");
                let x = self.fresh("item");
                self.open_loop(format!("for {k} in 0..len({list})"), stop, |f| {
                    f.line(format!("{x} := {list}[len({list}) - 1 - {k}]"));
                    sink(f, Item::V(x, out));
                });
            }
            "take" | "skip" | "step_by" => {
                let n = self.expr(&args[0]);
                let n = self.bind_temp(n, &Ty::Int(IntTy::Usize), line);
                if name == "step_by" {
                    self.line(format!("assert({n} != 0, \"step_by of zero\")"));
                }
                let seen = self.counter("seen");
                let kind = name.to_string();
                let stop2 = stop.clone();
                self.each(recv, stop, &mut |f, it| match kind.as_str() {
                    "take" => {
                        let done = f.nested(|f| {
                            f.stop(&stop2);
                            None
                        });
                        f.line(format!("if {seen} >= {n} {done}"));
                        f.line(format!("{seen} += 1"));
                        sink(f, it);
                    }
                    "skip" => {
                        let body = f.nested(|f| {
                            sink(f, it);
                            None
                        });
                        f.line(format!("if {seen} >= {n} {body} else {{\n{seen} += 1\n}}"));
                    }
                    _ => {
                        let at = f.fresh("at");
                        f.line(format!("{at} := {seen}"));
                        f.line(format!("{seen} += 1"));
                        let body = f.nested(|f| {
                            sink(f, it);
                            None
                        });
                        f.line(format!("if {at} % {n} == 0 {body}"));
                    }
                });
            }
            "cloned" | "copied" => {
                self.each(recv, stop, &mut |f, it| {
                    let (v, t) = f.item_value(&it, line);
                    if f.g.is_aggregate(&t) {
                        let v = f.g.clone_value(&t, &v);
                        let v = f.bind_temp(v, &t, line);
                        sink(f, Item::V(v, t));
                    } else {
                        sink(f, it);
                    }
                });
            }
            "inspect" => {
                let f_arg = &args[0];
                self.each(recv, stop, &mut |f, it| {
                    f.apply_temp(f_arg, std::slice::from_ref(&it), &Ty::Unit, line);
                    sink(f, it);
                });
            }
            _ => {
                // Anything else gives a list, an option or a map: loop over that.
                let v = self.method(e, recv, name, args);
                let t = self.ty(e);
                let v = self.bind_temp(v, &t, line);
                self.each_value(&v, &t, stop, sink, line);
            }
        }
    }

    /// Whether `e` is a method that consumes a chain and gives one value.
    pub fn is_terminal(name: &str) -> bool {
        matches!(
            name,
            "sum" | "product" | "count" | "collect" | "min" | "max" | "min_by_key" | "max_by_key" | "min_by" | "max_by" | "any" | "all" | "find" | "position" | "fold" | "for_each" | "last" | "nth"
        )
    }

    pub fn terminal(&mut self, e: &Expr, recv: &Expr, name: &str, args: &[Expr]) -> String {
        let line = e.line;
        let item = self.item_type(recv);
        let t = self.ty(e);
        let early = matches!(name, "any" | "all" | "find" | "position" | "nth" | "collect");
        let stop = (early && self.several_loops(recv)).then(|| self.flag("done"));
        match name {
            "collect" => self.collect(recv, &item, &t, &stop, line),
            "sum" | "product" => {
                let acc = self.fresh(name);
                let start = match (&t, name) {
                    (Ty::Float, "sum") => "0.0",
                    (Ty::Float, _) => "1.0",
                    (_, "sum") => "0",
                    _ => "1",
                };
                self.line(format!("{acc} := {start}"));
                let op = if name == "sum" { "+" } else { "*" };
                self.each(recv, &stop, &mut |f, it| {
                    let (v, _) = f.item_value(&it, line);
                    let next = f.g.arith(op, &t, &acc, &v, line);
                    f.line(format!("{acc} = {next}"));
                });
                acc
            }
            "count" => {
                let n = self.counter("count");
                self.each(recv, &stop, &mut |f, it| {
                    let _ = it;
                    f.line(format!("{n} += 1"));
                });
                n
            }
            "min" | "max" | "last" | "min_by_key" | "max_by_key" | "min_by" | "max_by" => {
                let best = self.fresh("best");
                let ot = self.g.bt_type(&Ty::Option(Box::new(item.clone())), line);
                self.line(format!("{best}: {ot} := none"));
                let never = self.never(&item, "no value", line);
                let by_key = name.ends_with("_by_key");
                let key_ty = if by_key { self.returns(&args[0]) } else { item.clone() };
                let best_key = self.fresh("best_key");
                if by_key {
                    let kt = self.g.bt_type(&Ty::Option(Box::new(key_ty.clone())), line);
                    self.line(format!("{best_key}: {kt} := none"));
                }
                let is_min = name.starts_with("min");
                self.each(recv, &stop, &mut |f, it| {
                    let (v, _) = f.item_value(&it, line);
                    let v = f.bind_temp(v, &item, line);
                    if name == "last" {
                        f.line(format!("{best} = {v}"));
                        return;
                    }
                    let (key, old) = if by_key {
                        let key = f.apply_temp(&args[0], std::slice::from_ref(&it), &key_ty, line);
                        let kn = f.never(&key_ty, "no value", line);
                        (key, format!("({best_key} ?? {kn})"))
                    } else {
                        (v.clone(), format!("({best} ?? {never})"))
                    };
                    let take = f.nested(|f| {
                        f.line(format!("{best} = {v}"));
                        if by_key {
                            f.line(format!("{best_key} = {key}"));
                        }
                        None
                    });
                    // The first of equal minimums and the last of equal maximums, as in Rust.
                    let first = f.nested(|f| {
                        let order = if name.ends_with("_by") {
                            let a = Item::V(v.clone(), item.clone());
                            let b = Item::V(old.clone(), item.clone());
                            f.apply(&args[0], &[a, b], line)
                        } else {
                            f.g.compare(&key_ty, &key, &old)
                        };
                        let test = if is_min { "<" } else { ">=" };
                        f.line(format!("if {order} {test} 0 {take}"));
                        None
                    });
                    f.line(format!("if {best} == none {take} else {first}"));
                });
                best
            }
            "any" | "all" => {
                let any = name == "any";
                let r = self.fresh(name);
                self.line(format!("{r} := {}", !any));
                let stop2 = stop.clone();
                self.each(recv, &stop, &mut |f, it| {
                    let test = f.apply(&args[0], &[it], line);
                    let hit = f.nested(|f| {
                        f.line(format!("{r} = {any}"));
                        f.stop(&stop2);
                        None
                    });
                    if any {
                        f.line(format!("if {test} {hit}"));
                    } else {
                        f.line(format!("if not ({test}) {hit}"));
                    }
                });
                r
            }
            "find" | "position" => {
                let r = self.fresh("found");
                let rt = self.g.bt_type(&t, line);
                self.line(format!("{r}: {rt} := none"));
                let at = (name == "position").then(|| self.counter("at"));
                let stop2 = stop.clone();
                self.each(recv, &stop, &mut |f, it| {
                    let test = f.apply(&args[0], std::slice::from_ref(&it), line);
                    let found = match &at {
                        Some(at) => at.clone(),
                        None => f.item_value(&it, line).0,
                    };
                    let hit = f.nested(|f| {
                        f.line(format!("{r} = {found}"));
                        f.stop(&stop2);
                        None
                    });
                    f.line(format!("if {test} {hit}"));
                    if let Some(at) = &at {
                        f.line(format!("{at} += 1"));
                    }
                });
                r
            }
            "nth" => {
                let n = self.expr(&args[0]);
                let n = self.bind_temp(n, &Ty::Int(IntTy::Usize), line);
                let r = self.fresh("found");
                let rt = self.g.bt_type(&t, line);
                self.line(format!("{r}: {rt} := none"));
                let at = self.counter("at");
                let stop2 = stop.clone();
                self.each(recv, &stop, &mut |f, it| {
                    let (v, _) = f.item_value(&it, line);
                    let hit = f.nested(|f| {
                        f.line(format!("{r} = {v}"));
                        f.stop(&stop2);
                        None
                    });
                    f.line(format!("if {at} == {n} {hit}"));
                    f.line(format!("{at} += 1"));
                });
                r
            }
            "fold" => {
                let init = self.expr(&args[0]);
                let init = self.owned(&args[0], init);
                let acc = self.fresh("acc");
                if needs_annotation(&t, &init) {
                    let ty = self.g.bt_type(&t, line);
                    self.line(format!("{acc}: {ty} := {init}"));
                } else {
                    self.line(format!("{acc} := {init}"));
                }
                self.each(recv, &stop, &mut |f, it| {
                    let a = Item::V(acc.clone(), t.clone());
                    let v = f.apply(&args[1], &[a, it], line);
                    if !v.is_empty() && v != acc {
                        f.line(format!("{acc} = {v}"));
                    }
                });
                acc
            }
            "for_each" => {
                self.each(recv, &stop, &mut |f, it| {
                    f.apply_temp(&args[0], &[it], &Ty::Unit, line);
                });
                String::new()
            }
            _ => unreachable!(),
        }
    }

    fn collect(&mut self, recv: &Expr, item: &Ty, t: &Ty, stop: &Option<String>, line: u32) -> String {
        let out = self.fresh("collected");
        match t {
            Ty::Vec(_) | Ty::Str | Ty::Map(..) | Ty::Set(..) => {
                let ty = self.g.bt_type(t, line);
                let empty = self.g.zero(t, line);
                self.line(format!("{out}: {ty} := {empty}"));
                let name = out.clone();
                self.each(recv, stop, &mut |f, it| f.push_into(&name, t, &it, line));
                out
            }
            Ty::Result(inner, _) | Ty::Option(inner) => {
                // The first failure ends it and is the answer.
                let inner = (**inner).clone();
                let list = self.fresh("list");
                let ty = self.g.bt_type(&inner, line);
                let empty = self.g.zero(&inner, line);
                self.line(format!("{list}: {ty} := {empty}"));
                let ot = self.g.bt_type(t, line);
                let is_result = matches!(t, Ty::Result(..));
                if is_result {
                    let zero = self.g.zero(t, line);
                    self.line(format!("{out} := {zero}"));
                    self.line(format!("{out}.ok = true"));
                } else {
                    self.line(format!("{out} := true"));
                }
                let stop2 = stop.clone();
                let name = list.clone();
                let result = out.clone();
                let item_ty = item.clone();
                self.each(recv, stop, &mut |f, it| {
                    let (v, _) = f.item_value(&it, line);
                    let v = f.bind_temp(v, &item_ty, line);
                    let failed = if is_result { format!("not {v}.ok") } else { format!("{v} == none") };
                    let fail = f.nested(|f| {
                        if is_result {
                            f.line(format!("{result}.ok = false"));
                            f.line(format!("{result}.e = {v}.e"));
                        } else {
                            f.line(format!("{result} = false"));
                        }
                        f.stop(&stop2);
                        None
                    });
                    f.line(format!("if {failed} {fail}"));
                    let (payload, x) = match &item_ty {
                        Ty::Result(x, _) => (format!("{v}.v"), (**x).clone()),
                        Ty::Option(x) => (v.clone(), (**x).clone()),
                        _ => (v.clone(), Ty::Unit),
                    };
                    let never = f.never(&x, "no value", line);
                    let value = f.fresh("item");
                    f.line(format!("{value} := {payload} ?? {never}"));
                    f.push_into(&name, &inner, &Item::V(value, x), line);
                });
                if is_result {
                    self.line(format!("if {out}.ok {{\n{out}.v = {list}\n}}"));
                    out
                } else {
                    let r = self.fresh("collected");
                    self.line(format!("{r}: {ot} := none"));
                    self.line(format!("if {out} {{\n{r} = {list}\n}}"));
                    r
                }
            }
            _ => {
                self.error(line, "collect() into this type");
                out
            }
        }
    }

    /// Adds one item to a list, text, map or set.
    pub fn push_into(&mut self, name: &str, t: &Ty, it: &Item, line: u32) {
        match (t, it) {
            (Ty::Map(..), Item::T(parts)) if parts.len() == 2 => {
                let k = self.item_value(&parts[0], line).0;
                let v = self.item_value(&parts[1], line).0;
                self.line(format!("{name}[{k}] = {v}"));
            }
            (Ty::Map(..), _) => {
                let (v, vt) = self.item_value(it, line);
                let v = self.bind_temp(v, &vt, line);
                self.line(format!("{name}[{v}.f0] = {v}.f1"));
            }
            (Ty::Set(..), _) => {
                let v = self.item_value(it, line).0;
                self.line(format!("{name}[{v}] = 1"));
            }
            (Ty::Str, _) => {
                let v = self.item_value(it, line).0;
                self.line(format!("{name} = {name} + {v}"));
            }
            _ => {
                let v = self.item_value(it, line).0;
                self.line(format!("{name}.push({v})"));
            }
        }
    }

    pub fn for_loop(&mut self, p: &Pat, it: &Expr, body: &Block, label: Option<String>) {
        let line = it.line;
        if self.for_mutating(p, it, body, &label) {
            return;
        }
        let several = self.several_loops(it);
        let stop = several.then(|| self.flag("done"));
        self.loops.push(LoopCtx { label, result: None, brk: None, cnt: None, stop: stop.clone() });
        let saved = std::mem::take(&mut self.lines);
        let src = strip(it);
        self.each(src, &stop, &mut |f, item| {
            f.bind_item(p, &item);
            f.block_stmts(body, None);
        });
        let code = std::mem::replace(&mut self.lines, saved);
        let ctx = self.loops.pop().unwrap();
        let _ = line;
        for f in [&ctx.brk, &ctx.cnt].into_iter().flatten() {
            self.line(format!("{f} := false"));
        }
        self.lines.extend(code);
        self.propagate();
    }

    /// `for x in v.iter_mut()` over numbers or text, where the body assigns `*x`: loop over the
    /// positions and let `x` mean the element itself.
    fn for_mutating(&mut self, p: &Pat, it: &Expr, body: &Block, label: &Option<String>) -> bool {
        // `for (i, x) in v.iter_mut().enumerate()` is the same loop with its position named.
        let (it, index, p) = match (&it.kind, &p.kind) {
            (ExprKind::Method { recv, name, .. }, PatKind::Tuple(ps)) if name == "enumerate" && ps.len() == 2 => (&**recv, Some(&ps[0]), &ps[1]),
            _ => (it, None, p),
        };
        let list = match &it.kind {
            ExprKind::Method { recv, name, .. } if name == "iter_mut" => recv,
            ExprKind::Ref(inner, true) => inner,
            _ => return false,
        };
        let Ty::Vec(x) = self.ty(list) else { return false };
        if self.g.is_aggregate(&x) {
            return false;
        }
        let PatKind::Bind { .. } = p.kind else { return false };
        let Some(PatRes::Local(id)) = self.c.pat_res.get(&p.id).cloned() else { return false };
        let v = self.place(list);
        let i = self.fresh("i");
        self.names.insert(id, format!("{v}[{i}]"));
        self.decl_depth.insert(id, self.loops.len() + 1);
        self.refs.insert(id);
        self.loops.push(LoopCtx { label: label.clone(), result: None, brk: None, cnt: None, stop: None });
        let text = self.nested(|f| {
            if let Some(index) = index {
                f.bind_item(index, &Item::V(i.clone(), Ty::Int(IntTy::Usize)));
            }
            f.block_stmts(body, None);
            None
        });
        let ctx = self.loops.pop().unwrap();
        self.finish_loop(&format!("for {i} in 0..len({v})"), text, &ctx);
        true
    }
}

/// Whether a chain goes on for ever, so that it cannot be collected first.
fn unbounded(e: &Expr) -> bool {
    match &strip(e).kind {
        ExprKind::Range(_, hi, _) => hi.is_none(),
        ExprKind::Method { recv, name, args, .. } => match name.as_str() {
            "take" | "take_while" => false,
            "zip" => unbounded(recv) && args.first().is_some_and(unbounded),
            "chain" => unbounded(recv) || args.first().is_some_and(unbounded),
            _ => unbounded(recv),
        },
        _ => false,
    }
}

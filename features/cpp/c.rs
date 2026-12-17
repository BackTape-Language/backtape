//! What C does by hand: char arrays that hold text, memory from `malloc`, strings walked by a
//! pointer, and files read with `getline`. Each is read only in the forms here; the rest is refused.

use std::collections::{HashMap, HashSet};

use crate::emit::{bare, peel, F, Loop, Node, Var, INDEXED};
use crate::expr::c_string;
use crate::json::Value;
use crate::types::Ty;

/// Calls whose arguments are read as text.
const TEXT: [&str; 9] = ["strcpy", "strcat", "strcmp", "strlen", "strstr", "sprintf", "snprintf", "printf", "puts"];

/// What the whole translation unit says about its variables, found before anything is written.
#[derive(Default)]
pub struct Uses {
    /// Char arrays and `getline` buffers, which are strings here.
    pub texts: HashMap<String, Ty>,
    /// How long each of those char arrays is.
    pub sizes: HashMap<String, usize>,
    /// `FILE *` variables, which hold the path.
    pub files: HashSet<String>,
    /// How often each variable is named.
    pub named: HashMap<String, usize>,
    /// Places naming a char array after which nothing writes it, so a copy of it stays true.
    pub settled: HashSet<String>,
}

/// Where in the program the variables are named and written, in the order it is written.
#[derive(Default)]
struct Order {
    clock: u32,
    function: u32,
    /// The start of the outermost loop this is inside.
    looping: Option<u32>,
    /// The place, the variable, the function and the time.
    named: Vec<(String, String, u32, u32)>,
    written: HashMap<String, Vec<(u32, u32)>>,
}

impl Uses {
    pub fn read(declarations: &[Value]) -> Uses {
        let mut uses = Uses::default();
        let mut buffers = HashMap::new();
        let mut used = HashSet::new();
        let mut order = Order::default();
        for d in declarations {
            uses.walk(d, &mut buffers, &mut used, &mut order);
        }
        for (place, id, function, time) in order.named {
            let before = |w: &(u32, u32)| w.0 == function && w.1 < time;
            if order.written.get(&id).is_none_or(|writes| writes.iter().all(before)) {
                uses.settled.insert(place);
            }
        }
        for (id, (ty, size)) in buffers {
            if used.contains(&id) {
                uses.texts.insert(id.clone(), ty);
                uses.sizes.insert(id, size);
            }
        }
        uses
    }

    fn walk(&mut self, node: &Value, buffers: &mut HashMap<String, (Ty, usize)>, used: &mut HashSet<String>, order: &mut Order) {
        order.clock += 1;
        let looping = order.looping;
        if matches!(node.kind(), "ForStmt" | "WhileStmt" | "DoStmt" | "CXXForRangeStmt") {
            order.looping = looping.or(Some(order.clock));
        }
        if node.kind() == "FunctionDecl" {
            order.function += 1;
        }
        if let Some(target) = written_by(node) {
            order.written.entry(root(target).to_string()).or_default().push((order.function, order.clock));
        }
        match node.kind() {
            "VarDecl" => {
                let written = node.get("type").get("qualType").str();
                if matches!(written, "FILE *" | "FILE*") {
                    self.files.insert(node.id().to_string());
                }
                let init = node.children().first().copied();
                // `char w[24]` and `char keys[64][24]`: strings when something uses them as one.
                // With text written in them they are strings from the start.
                if let Some(dims) = written.strip_prefix("char[").and_then(|d| d.strip_suffix(']')) {
                    let sizes: Vec<usize> = dims.split("][").filter_map(|n| n.parse().ok()).collect();
                    let found = match sizes[..] {
                        [n] => Some((Ty::Str, n)),
                        [count, n] => Some((Ty::Array(Box::new(Ty::Str), count), n)),
                        _ => None,
                    };
                    if let Some(found) = found {
                        let rows = sizes.len() == 2;
                        if init.is_none() {
                            buffers.insert(node.id().to_string(), found);
                        } else if init.is_some_and(|i| starts_as_text(i, rows)) {
                            buffers.insert(node.id().to_string(), found);
                            used.insert(node.id().to_string());
                        }
                    }
                }
                // `char *name = "tape";`
                if matches!(written, "char *" | "const char *") && init.is_some_and(|i| peel(i).kind() == "StringLiteral" && starts_as_text(i, false)) {
                    self.texts.insert(node.id().to_string(), Ty::Str);
                }
            }
            "DeclRefExpr" => {
                let id = node.get("referencedDecl").id().to_string();
                order.named.push((node.id().to_string(), id.clone(), order.function, order.looping.unwrap_or(order.clock)));
                *self.named.entry(id).or_default() += 1;
            }
            "CallExpr" => {
                let name = peel(node.child(0)).get("referencedDecl").name();
                let args = &node.children()[1.min(node.children().len())..];
                if TEXT.contains(&name) {
                    for a in args {
                        let a = peel(a);
                        let a = if a.kind() == "ArraySubscriptExpr" { peel(a.child(0)) } else { a };
                        used.insert(a.get("referencedDecl").id().to_string());
                    }
                }
                if name == "getline" && let Some(line) = args.first().map(|a| peel(a)).filter(|a| a.op() == "&") {
                    self.texts.insert(peel(line.child(0)).get("referencedDecl").id().to_string(), Ty::Str);
                }
            }
            _ => {}
        }
        for c in node.children() {
            self.walk(c, buffers, used, order);
        }
        order.looping = looping;
    }

    /// The type of an expression that is one of the strings above, whatever C calls it.
    pub fn text_type(&self, node: &Value) -> Option<Ty> {
        match node.kind() {
            "VarDecl" => self.texts.get(node.id()).cloned(),
            _ => {
                let node = peel(node);
                match node.kind() {
                    // `char *` to C, and `%s` takes it.
                    "StringLiteral" => Some(Ty::Str),
                    "DeclRefExpr" => self.texts.get(node.get("referencedDecl").id()).cloned(),
                    "ArraySubscriptExpr" => match self.texts.get(peel(node.child(0)).get("referencedDecl").id()) {
                        Some(Ty::Array(element, _)) => Some((**element).clone()),
                        _ => None,
                    },
                    _ => None,
                }
            }
        }
    }

    /// The length of the char array an expression names.
    pub fn size(&self, node: &Value) -> Option<usize> {
        let node = peel(node);
        let node = if node.kind() == "ArraySubscriptExpr" { peel(node.child(0)) } else { node };
        self.sizes.get(node.get("referencedDecl").id()).copied()
    }
}

/// The name of the function a call calls.
pub fn called(node: &Value) -> &str {
    let call = peel(node);
    if call.kind() == "CallExpr" { peel(call.child(0)).get("referencedDecl").name() } else { "" }
}

/// `NULL`, under whatever casts the headers wrap it in.
fn is_null(node: &Value) -> bool {
    node.get("castKind").str() == "NullToPointer" || matches!(node.kind(), "ParenExpr" | "ImplicitCastExpr" | "CStyleCastExpr") && is_null(node.child(0))
}

/// A number written out, seen through the casts around it.
/// Whether an initialiser says the whole of a string: `"..."`, or nothing but zeros. With `rows`,
/// a list of them.
fn starts_as_text(init: &Value, rows: bool) -> bool {
    let init = peel(init);
    let literal = |i: &Value| c_string(peel(i).get("value").str()).is_some_and(|s| !s.contains('\0'));
    match init.kind() {
        "StringLiteral" => !rows && literal(init),
        "InitListExpr" if rows => elements(init).iter().all(|e| peel(e).kind() == "StringLiteral" && literal(e)),
        "InitListExpr" => elements(init).iter().all(|e| e.kind() == "ImplicitValueInitExpr" || number(e) == Some(0)),
        _ => false,
    }
}

/// What a braced list writes. A partly written array names its filler first.
pub fn elements(list: &Value) -> Vec<&Value> {
    let filled = list.get("array_filler").list();
    if filled.is_empty() { list.children() } else { filled.iter().skip(1).collect() }
}

fn number(node: &Value) -> Option<i64> {
    match node.kind() {
        "ParenExpr" | "ImplicitCastExpr" | "ConstantExpr" => number(node.child(0)),
        "IntegerLiteral" => node.get("value").str().parse().ok(),
        "CharacterLiteral" => Some(node.get("value").num() as i64),
        "UnaryOperator" if node.op() == "-" => number(node.child(0)).map(|n| -n),
        _ => None,
    }
}

/// `*p`, with `p` a variable: its id.
fn dereferenced(node: &Value) -> Option<&str> {
    let node = peel(node);
    if node.kind() != "UnaryOperator" || node.op() != "*" {
        return None;
    }
    let p = peel(node.child(0));
    (p.kind() == "DeclRefExpr").then(|| p.get("referencedDecl").id())
}

/// How often `id` is named in `node`, and how often it is read through there.
fn uses_of(node: &Value, id: &str) -> (usize, usize) {
    let named = usize::from(node.kind() == "DeclRefExpr" && node.get("referencedDecl").id() == id);
    let through = usize::from(node.kind() == "UnaryOperator" && dereferenced(node) == Some(id));
    node.children().iter().map(|c| uses_of(c, id)).fold((named, through), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Whether `id` is assigned through: `*p = c`.
fn written_through(node: &Value, id: &str) -> bool {
    let target = match node.kind() {
        "BinaryOperator" if node.op() == "=" => Some(node.child(0)),
        "CompoundAssignOperator" => Some(node.child(0)),
        "UnaryOperator" if matches!(node.op(), "++" | "--") => Some(node.child(0)),
        _ => None,
    };
    target.is_some_and(|t| dereferenced(t) == Some(id)) || node.children().iter().any(|c| written_through(c, id))
}

/// The variable named under `v`, `v[i]` and the casts around them.
fn place(node: &Value) -> &Value {
    let node = peel(node);
    if node.kind() == "ArraySubscriptExpr" { peel(node.child(0)) } else { node }
}

fn root(node: &Value) -> &str {
    place(node).get("referencedDecl").id()
}

/// What an assignment or a string function writes into.
fn written_by(node: &Value) -> Option<&Value> {
    match node.kind() {
        "BinaryOperator" if node.op() == "=" => Some(node.child(0)),
        "CompoundAssignOperator" => Some(node.child(0)),
        "CallExpr" if matches!(called(node), "strcpy" | "strcat" | "sprintf" | "snprintf") => Some(node.child(1)),
        // `getline(&line, ..)` fills `line`.
        "CallExpr" if called(node) == "getline" => {
            let first = peel(node.child(1));
            (first.op() == "&").then(|| first.child(0))
        }
        _ => None,
    }
}

/// Whether the char array `id` is written anywhere in `node`.
fn writes(node: &Value, id: &str) -> bool {
    written_by(node).is_some_and(|t| root(t) == id) || node.children().iter().any(|c| writes(c, id))
}

impl F<'_> {
    fn calls_program(&self, node: &Value) -> bool {
        node.kind() == "CallExpr" && self.g.funcs.contains_key(peel(node.child(0)).get("referencedDecl").id())
            || node.children().iter().any(|c| self.calls_program(c))
    }

    /// Strings are copied here, so a pointer into a char array that is kept would not see it change.
    /// `lasting`: kept past the function, so no order within it can show the array stays put.
    pub fn keeps_pointer(&mut self, node: &Value, lasting: bool) {
        let kept = match node.kind() {
            "ParenExpr" | "ImplicitCastExpr" | "CStyleCastExpr" | "ExprWithCleanups" => return self.keeps_pointer(node.child(0), lasting),
            "ConditionalOperator" => {
                self.keeps_pointer(node.child(1), lasting);
                return self.keeps_pointer(node.child(2), lasting);
            }
            "DeclRefExpr" | "ArraySubscriptExpr" => self.g.uses.text_type(node).is_some() && (lasting || !self.g.uses.settled.contains(place(node).id())),
            _ => false,
        };
        if kept {
            self.at_node(node);
            self.error("keeping a pointer into a char array");
        }
    }

    /// `malloc` and `calloc` of numbers, as a list of zeros.
    pub fn allocation(&mut self, call: &Value, to: &Ty) -> String {
        let call = peel(call);
        let args: Vec<&Value> = call.children().into_iter().skip(1).collect();
        let Ty::Pointer(element) = to else { return self.error("memory managed by hand") };
        let size = match **element {
            Ty::Bool => 1,
            Ty::Int(bits, _) => u64::from(bits / 8),
            Ty::Float => 8,
            _ => return self.error("memory managed by hand"),
        };
        let is_size = |a: &Value| {
            let a = peel(a);
            a.kind() == "UnaryExprOrTypeTraitExpr" || a.kind() == "ImplicitCastExpr" && peel(a.child(0)).kind() == "UnaryExprOrTypeTraitExpr"
        };
        let count = match (called(call), &args[..]) {
            ("calloc", [n, of]) => {
                let n = self.value(n);
                let of = self.value(of);
                match of.parse::<u64>() {
                    Ok(of) if of == size => n,
                    _ if size == 1 => format!("({n} * {of})"),
                    _ => return self.error("memory managed by hand"),
                }
            }
            ("malloc", [bytes]) => {
                let product = peel(bytes);
                let (left, right) = (product.child(0), product.child(1));
                if product.op() == "*" && (is_size(left) || is_size(right)) {
                    let (of, n) = if is_size(left) { (left, right) } else { (right, left) };
                    if self.value(of).parse() != Ok(size) {
                        return self.error("memory managed by hand");
                    }
                    self.value(n)
                } else if size == 1 {
                    self.value(bytes)
                } else {
                    return self.error("memory managed by hand");
                }
            }
            _ => return self.error("memory managed by hand"),
        };
        let zero = self.zero(element);
        let i = self.fresh("i");
        format!("each {i} in 0..{} -> {zero}", bare(&count))
    }

    /// Writes into a string: `strcpy`, `strcat`, `sprintf` and `snprintf`. The result is what the
    /// last two give back.
    pub fn text_call(&mut self, name: &str, args: &[&Value], statement: bool) -> String {
        let Some((target, rest)) = args.split_first() else { return self.error(format!("the library function {name}")) };
        let size = self.g.uses.size(target);
        let text = match (name, rest) {
            ("strcpy" | "strcat", [from]) => self.value(from),
            ("sprintf", [format, rest @ ..]) => self.format_text(format, rest),
            ("snprintf", [_, format, rest @ ..]) => self.format_text(format, rest),
            _ => return self.error(format!("the library function {name}")),
        };
        // `sprintf(text + len, ..)` into memory from `malloc`: bytes of a list.
        if self.g.uses.text_type(target).is_none() {
            let target = peel(target);
            let (list, at) = match target.op() {
                "+" => (target.child(0), Some(target.child(1))),
                _ => (target, None),
            };
            if name != "sprintf" || !matches!(self.ty(list), Ty::Pointer(e) | Ty::Array(e, _) if matches!(*e, Ty::Int(8, _))) {
                return self.error(format!("{name} into memory that is not a char array"));
            }
            let list = self.value(list);
            let at = at.map_or_else(|| "0".into(), |a| self.value(a));
            let written = self.helper("put_text__", &[&list, &at, &text]);
            return self.unless_used(written, statement);
        }
        let Some(size) = size else { return self.error(format!("{name} into a string of unknown size")) };
        let target = self.place(target);
        let full = self.fresh("text");
        let whole = if name == "strcat" { format!("{target} + {}", bare(&text)) } else { bare(&text).to_string() };
        self.line(format!("{full} := {whole}"));
        if name == "snprintf" {
            let limit = self.value(rest[0]);
            self.line(format!("assert({limit} > 0 and {limit} <= {size}, \"snprintf past the end of an array\")"));
            self.line(format!("{target} = slice({full}, 0, min(len({full}), {limit} - 1))"));
        } else {
            self.line(format!("assert(len({full}) < {size}, \"a string too long for its array\")"));
            self.line(format!("{target} = {full}"));
        }
        if statement { String::new() } else { format!("len({full})") }
    }

    fn unless_used(&mut self, call: String, statement: bool) -> String {
        if statement {
            let unused = self.fresh("unused");
            self.line(format!("{unused} := {call}"));
            String::new()
        } else {
            call
        }
    }

    /// The text a format makes; the format may be a choice between two written in place.
    fn format_text(&mut self, format: &Value, args: &[&Value]) -> String {
        let chosen = peel(format);
        if chosen.kind() == "ConditionalOperator" {
            let cond = self.condition(chosen.child(0));
            let name = self.fresh("text");
            self.line(format!("{name} := \"\""));
            let mut arms = Vec::new();
            for arm in [chosen.child(1), chosen.child(2)] {
                let (mut lines, text) = self.apart(|f| f.format_text(arm, args));
                lines.push(format!("{name} = {}", bare(&text)));
                arms.push(lines.join("\n"));
            }
            self.line(format!("if {cond} {{\n{}\n}} else {{\n{}\n}}", arms[0], arms[1]));
            return name;
        }
        self.formatted_text(format, args)
    }

    /// `if (!f)` and `f == NULL` for a file: whether it could not be opened. `strstr` as a test.
    pub fn pointer_test(&mut self, node: &Value) -> Option<String> {
        if node.kind() == "BinaryOperator" && matches!(node.op(), "==" | "!=") {
            let (left, right) = (node.child(0), node.child(1));
            let other = if is_null(right) { left } else if is_null(left) { right } else { return None };
            let found = self.pointer_test(other)?;
            return Some(if node.op() == "==" { format!("(not {found})") } else { found });
        }
        let inner = peel(node);
        if called(inner) == "strstr" {
            let args: Vec<&Value> = inner.children().into_iter().skip(1).collect();
            let (a, b) = (self.value(args[0]), self.value(args[1]));
            return Some(format!("contains({}, {})", bare(&a), bare(&b)));
        }
        if inner.kind() == "DeclRefExpr" && self.g.uses.files.contains(inner.get("referencedDecl").id()) {
            let path = self.value(inner);
            self.effect = true;
            return Some(self.helper("can_open__!", &[&path]));
        }
        None
    }

    /// `FILE *f = fopen(path, "r")`: the path is what is kept.
    pub fn open_for_reading(&mut self, init: Option<&Value>) -> String {
        let Some(call) = init.map(peel).filter(|i| called(i) == "fopen") else { return self.error("a FILE that does not come from fopen") };
        let args: Vec<&Value> = call.children().into_iter().skip(1).collect();
        let mode = args.get(1).map(|a| peel(a).get("value").str());
        if !matches!(mode, Some("\"r\"" | "\"rb\"")) {
            return self.error("writing a file");
        }
        self.value(args[0])
    }

    /// `for (const char *p = s; *p; p++)`, where the body only reads `*p`.
    pub fn walk_string(&mut self, parts: &[Value]) -> bool {
        let (init, condition, step, body) = (&parts[0], &parts[2], &parts[3], &parts[4]);
        let [variable] = init.children()[..] else { return false };
        if init.kind() != "DeclStmt" || variable.kind() != "VarDecl" || self.ty(variable) != Ty::Str {
            return false;
        }
        let id = variable.id();
        // `*p`, `*p != 0` and `*p != '\0'`.
        let condition = if condition.op() == "!=" && number(condition.child(1)) == Some(0) { condition.child(0) } else { condition };
        let condition = if condition.get("castKind").str() == "IntegralCast" { condition.child(0) } else { condition };
        let ends = dereferenced(condition) == Some(id);
        let steps = step.kind() == "UnaryOperator" && step.op() == "++" && peel(step.child(0)).get("referencedDecl").id() == id;
        let (named, through) = uses_of(body, id);
        if !ends || !steps || named != through || written_through(body, id) {
            return false;
        }
        let Some(from) = variable.children().first().copied() else { return false };
        // The walk is over a copy, which only does while the array stays as it is.
        if self.g.uses.size(from).is_some() {
            let source = root(from);
            if writes(body, source) || self.g.state_ids.contains(source) && self.calls_program(body) {
                self.error("walking a string that the loop changes");
            }
        }
        let text = self.value(from);
        let s = self.fresh("walked");
        let i = self.fresh("i");
        self.line(format!("{s} := {}", bare(&text)));
        // A `char` is signed.
        self.vars.insert(id.to_string(), Var { text: format!("{INDEXED}((wadd({s}[{i}], 128) & 255) - 128)"), ty: Ty::Str });
        self.loops.push(Loop::plain());
        let inner = self.apart(|f| f.stmt(body)).0;
        self.loops.pop();
        self.line(format!("for {i} in 0..len({s}) {{\n{}\n}}", inner.join("\n")));
        true
    }

    /// `while ((got = getline(&line, &cap, f)) > 0)`.
    pub fn getline_loop(&mut self, node: &Value) -> bool {
        let condition = node.child(0);
        if node.kind() != "WhileStmt" || !matches!(condition.op(), ">" | ">=" | "!=") {
            return false;
        }
        let mut call = condition.child(0);
        while call.kind() == "ParenExpr" {
            call = call.child(0);
        }
        let got = (call.op() == "=").then(|| call.child(0));
        if got.is_some() {
            call = call.child(1);
        }
        if called(call) != "getline" {
            return false;
        }
        // Against 0 or -1, which mean the same: there was a line.
        if !matches!(number(condition.child(1)), Some(0 | -1)) {
            return false;
        }
        let args: Vec<&Value> = peel(call).children().into_iter().skip(1).collect();
        let (Some(line), Some(file)) = (args.first().filter(|a| peel(a).op() == "&"), args.get(2)) else { return false };
        // The whole file is read here, so a second reading would start over.
        if self.opened.remove(root(file)) != Some(self.loops.len()) {
            self.error("reading a file a second time, or inside another loop");
        }
        let line = self.value(peel(line).child(0));
        let got = got.map(|g| {
            let id = peel(g).get("referencedDecl").id().to_string();
            // C leaves -1 here after the last line; nothing here does.
            let inside = uses_of(node, &id).0;
            if self.g.uses.named.get(&id) != Some(&inside) {
                self.error("what getline gave, used after the loop");
            }
            self.value(g)
        });
        let path = self.value(file);
        // shortcut: the whole file is read at once; `chunks!` would hold one piece at a time.
        let (text, lines, k) = (self.fresh("text"), self.fresh("lines"), self.fresh("k"));
        self.effect = true;
        self.line(format!("{text} := read! {path}"));
        self.line(format!("{lines} := split({text}, \"\\n\")"));
        self.loops.push(Loop::plain());
        let mut inner = vec![
            format!("if {k} == len({lines}) - 1 and {lines}[{k}] == \"\" {{\nbreak\n}}"),
            format!("{line} = {lines}[{k}]"),
            format!("if {k} < len({lines}) - 1 {{\n{line} = {line} + \"\\n\"\n}}"),
        ];
        inner.extend(got.map(|g| format!("{g} = len({line})")));
        inner.extend(self.apart(|f| f.stmt(node.child(1))).0);
        self.loops.pop();
        self.line(format!("for {k} in 0..len({lines}) {{\n{}\n}}", inner.join("\n")));
        true
    }
}

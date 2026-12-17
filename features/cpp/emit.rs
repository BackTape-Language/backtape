//! Declarations and statements. BackTape has no bare blocks and no statement-expressions, so blocks
//! are flattened (which is why every local gets a name of its own) and side effects inside an
//! expression become statements before it.

use crate::json::Value;
use crate::types::{self, Ty, INT};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What the translator asks of a node of Clang's tree.
pub trait Node {
    fn kind(&self) -> &str;
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn op(&self) -> &str;
    fn flag(&self, key: &str) -> bool;
    /// The type as Clang writes it, with typedefs seen through.
    fn type_text(&self) -> &str;
    /// Child nodes, without comments and attributes.
    fn children(&self) -> Vec<&Value>;
    fn child(&self, i: usize) -> &Value;
}

impl Node for Value {
    fn kind(&self) -> &str {
        self.get("kind").str()
    }
    fn id(&self) -> &str {
        self.get("id").str()
    }
    fn name(&self) -> &str {
        self.get("name").str()
    }
    fn op(&self) -> &str {
        self.get("opcode").str()
    }
    fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Value::Bool(true))
    }
    fn type_text(&self) -> &str {
        let t = self.get("type");
        match t.get("desugaredQualType").str() {
            "" => t.get("qualType").str(),
            d => d,
        }
    }
    fn children(&self) -> Vec<&Value> {
        self.get("inner").list().iter().filter(|c| !matches!(c.kind(), "FullComment") && !c.kind().ends_with("Attr")).collect()
    }
    fn child(&self, i: usize) -> &Value {
        self.children().get(i).copied().unwrap_or(&Value::Null)
    }
}

/// Stands before and after a function's number where its name goes, until its `!` is known.
pub const MARK: char = '\u{1}';
/// Where `g__, ` goes in a call of a function that reaches the globals.
pub const STATE: char = '\u{2}';
/// At the front of a `Var`'s text: an expression to put in place of `*p`.
pub const INDEXED: char = '\u{3}';

/// Words BackTape keeps for itself.
const RESERVED: &[&str] = &[
    "and", "or", "not", "if", "else", "while", "for", "in", "break", "continue", "return", "fn", "type", "true", "false", "each",
    "where", "gpu", "match", "extern", "os", "export", "with", "enum", "import", "none", "print", "show", "read", "write", "open",
    "create", "append", "input", "eof", "args", "exit", "clock", "sleep", "random", "syscall", "len", "push", "pop", "sum", "min",
    "max", "abs", "sqrt", "floor", "ceil", "round", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log", "log2",
    "log10", "pow", "str", "int", "float", "bool", "sort", "split", "lines", "words", "join", "trim", "upper", "lower", "find",
    "contains", "slice", "repeat", "chr", "ord", "range", "copy", "assert", "get", "remove", "keys", "values", "filter", "chunks",
    "stderr", "stdin", "stdout", "peek8", "peek16", "peek32", "peek64", "poke8", "poke16", "poke32", "poke64", "bytes", "addr",
    "ushr", "udiv", "urem", "umulh", "mulh", "wadd", "wsub", "wmul", "ult", "ule", "bits", "frombits", "File",
];

#[derive(Clone)]
pub struct Field {
    pub c_name: String,
    pub name: String,
    pub ty: Ty,
    /// The initializer written in the class.
    pub default: Option<Value>,
}

#[derive(Default)]
pub struct Record {
    pub fields: Vec<Field>,
    /// Constructors the program writes: their type text and function.
    pub ctors: Vec<(String, usize)>,
}

pub struct Func {
    /// Reaches the globals, itself or through what it calls.
    pub state: bool,
    pub name: String,
    /// The defining declaration, if any was seen.
    pub node: Option<Value>,
    pub record: Option<String>,
    pub params: Vec<Value>,
    pub constructor: bool,
    pub head: String,
    pub body: String,
    pub effect: bool,
    pub calls: Vec<usize>,
    pub c_name: String,
}

#[derive(Clone)]
pub struct Var {
    /// What the variable is in BackTape: a name, or `v[i]` for a reference into a list.
    pub text: String,
    #[allow(dead_code)]
    pub ty: Ty,
}

pub struct Emitter {
    pub uses: crate::c::Uses,
    /// Globals that change: the fields of `Globals__` and what each starts as.
    pub state: Vec<(String, Ty, String)>,
    pub state_ids: HashSet<String>,
    pub records: BTreeMap<String, Record>,
    /// The order records were declared in.
    record_order: Vec<String>,
    /// C names of records, enums and typedefs.
    named: HashMap<String, Named>,
    pub funcs: HashMap<String, usize>,
    pub fns: Vec<Func>,
    pub globals: HashMap<String, Var>,
    constants: Vec<String>,
    used: HashSet<String>,
    /// Generated copy, clear and zero functions, by name.
    pub generated: BTreeMap<String, String>,
    pub helpers: BTreeSet<&'static str>,
    errors: Vec<(String, u32, String)>,
}

#[derive(Clone)]
enum Named {
    Record(String),
    Enum,
    Alias(String),
}

impl Emitter {
    pub fn error(&mut self, node: &Value, what: impl Into<String>) {
        self.errors.push((node.get("@file").str().to_string(), node.get("@line").num() as u32, what.into()));
    }

    pub fn error_at(&mut self, at: &(String, u32), what: impl Into<String>) {
        self.errors.push((at.0.clone(), at.1, what.into()));
    }

    /// A name not yet taken, close to `base`.
    pub fn unique(used: &mut HashSet<String>, base: &str) -> String {
        let mut clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
        if clean.is_empty() || clean.starts_with(|c: char| c.is_ascii_digit()) {
            clean.insert(0, 'v');
        }
        let mut name = clean.clone();
        let mut n = 2;
        while RESERVED.contains(&name.as_str()) || used.contains(&name) {
            name = format!("{clean}_{n}");
            n += 1;
        }
        used.insert(name.clone());
        name
    }

    pub fn global_name(&mut self, base: &str) -> String {
        Self::unique(&mut self.used, base)
    }

    /// A name for a variable or constant. `if i < N {` reads `N {` as a record in BackTape.
    fn value_name(base: &str) -> String {
        if base.starts_with(|c: char| c.is_uppercase()) { format!("k_{base}") } else { base.to_string() }
    }

    fn named(&self, name: &str, depth: u32) -> Option<Ty> {
        if depth > 20 {
            return None;
        }
        match self.named.get(name)? {
            Named::Record(r) => Some(Ty::Record(r.clone())),
            Named::Enum => Some(INT),
            Named::Alias(to) => Some(types::parse(to, &|n| if n == name { None } else { self.named(n, depth + 1) })),
        }
    }

    pub fn resolve(&self, text: &str) -> Ty {
        types::parse(text, &|n| self.named(n, 0))
    }

    pub fn ty(&self, node: &Value) -> Ty {
        if let Some(text) = self.uses.text_type(node) {
            return text;
        }
        self.resolve(node.type_text())
    }

    /// The type's name in BackTape.
    pub fn bt(&mut self, t: &Ty, at: &(String, u32)) -> String {
        match t {
            Ty::Bool => "bool".into(),
            Ty::Int(..) => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "str".into(),
            Ty::List(e) | Ty::Array(e, _) | Ty::Pointer(e) => format!("[{}]", self.bt(e, at)),
            Ty::Map(k, v) => {
                if !matches!(**k, Ty::Int(..) | Ty::Str) {
                    self.error_at(at, "a map whose keys are not numbers or strings");
                }
                format!("{{{}: {}}}", self.bt(k, at), self.bt(v, at))
            }
            Ty::Record(r) => r.clone(),
            Ty::Void => {
                self.error_at(at, "a void value");
                "int".into()
            }
            Ty::Stream => {
                self.error_at(at, "a stream kept in a variable or passed to a function");
                "int".into()
            }
            Ty::Unknown(name) => {
                self.error_at(at, format!("the type {name}"));
                "int".into()
            }
        }
    }

    /// A name for a type, to build function names from.
    fn mangle(&mut self, t: &Ty, at: &(String, u32)) -> String {
        match t {
            Ty::List(e) | Ty::Array(e, _) | Ty::Pointer(e) => format!("list_{}", self.mangle(e, at)),
            Ty::Map(k, v) => format!("map_{}_{}", self.mangle(k, at), self.mangle(v, at)),
            other => self.bt(other, at),
        }
    }

    fn generate(&mut self, name: String, make: impl FnOnce(&mut Self) -> String) -> String {
        if !self.generated.contains_key(&name) {
            self.generated.insert(name.clone(), String::new());
            let text = make(self);
            self.generated.insert(name.clone(), text);
        }
        name
    }

    /// A new value that shares nothing with `v`.
    pub fn copy_of(&mut self, t: &Ty, v: &str, at: &(String, u32)) -> String {
        match t {
            Ty::List(e) | Ty::Array(e, _) if !e.aggregate() => format!("copy({v})"),
            Ty::Map(_, e) if !e.aggregate() => format!("copy({v})"),
            Ty::List(_) | Ty::Array(..) | Ty::Map(..) | Ty::Record(_) => {
                let name = format!("copy_{}__", self.mangle(t, at));
                let ty = self.bt(t, at);
                let t = t.clone();
                let name = self.generate(name.clone(), |g| {
                    let body = match &t {
                        Ty::Map(_, e) => {
                            let one = g.copy_of(e, "v[k]", at);
                            format!("out: {ty} := {{}}\nfor k in keys(v) {{\nout[k] = {one}\n}}\nout")
                        }
                        Ty::List(e) | Ty::Array(e, _) => format!("each x in v -> {}", g.copy_of(e, "x", at)),
                        Ty::Record(r) => {
                            let fields = g.records.get(r).map(|r| r.fields.clone()).unwrap_or_default();
                            let parts: Vec<String> = fields
                                .iter()
                                .map(|f| {
                                    let one = format!("v.{}", f.name);
                                    let one = if f.ty.aggregate() { g.copy_of(&f.ty, &one, at) } else { one };
                                    format!("{}: {one}", f.name)
                                })
                                .collect();
                            if parts.is_empty() { format!("{r} {{ unused__: 0 }}") } else { format!("{r} {{ {} }}", parts.join(", ")) }
                        }
                        _ => String::new(),
                    };
                    format!("fn {name}(v: {ty}) -> {ty} {{\n{body}\n}}")
                });
                format!("{name}({v})")
            }
            _ => v.to_string(),
        }
    }

    /// The function that gives the object `to` the contents of `from`, so that every name for `to`
    /// sees them, as assignment in C and C++ does.
    pub fn assigner(&mut self, t: &Ty, at: &(String, u32)) -> String {
        let name = format!("set_{}__", self.mangle(t, at));
        let ty = self.bt(t, at);
        let t = t.clone();
        self.generate(name.clone(), |g| {
            let body = match &t {
                Ty::Record(r) => {
                    let fields = g.records.get(r).map(|r| r.fields.clone()).unwrap_or_default();
                    fields.iter().map(|f| format!("to.{0} = from.{0}", f.name)).collect::<Vec<_>>().join("\n")
                }
                // `from` is taken first: it may be `to` itself.
                Ty::Map(..) => "items := copy(from)\nfor k in keys(to) {\nremove(to, k)\n}\nfor k in keys(items) {\nto[k] = items[k]\n}".to_string(),
                _ => "items := copy(from)\nwhile len(to) > 0 {\nunused := pop(to)\n}\nfor x in items {\nto.push(x)\n}".to_string(),
            };
            format!("fn {name}(to: {ty}, from: {ty}) {{\n{body}\n}}")
        })
    }

    /// A function making an empty list or map, for places that need the type spelled out.
    fn empty(&mut self, t: &Ty, at: &(String, u32)) -> String {
        let name = format!("empty_{}__", self.mangle(t, at));
        let ty = self.bt(t, at);
        let start = if matches!(t, Ty::Map(..)) { "{}" } else { "[]" };
        let name = self.generate(name.clone(), |_| format!("fn {name}() -> {ty} {{\nout: {ty} := {start}\nout\n}}"));
        format!("{name}()")
    }

    // ---- collecting declarations ----

    fn declare(&mut self, node: &Value, scope: &str, header: bool) {
        if node.flag("isImplicit") {
            return;
        }
        match node.kind() {
            "NamespaceDecl" => {
                let inner = format!("{scope}{}::", node.name());
                for c in node.children() {
                    self.declare(c, &inner, header);
                }
            }
            "LinkageSpecDecl" => {
                for c in node.children() {
                    self.declare(c, scope, header);
                }
            }
            "RecordDecl" | "CXXRecordDecl" => self.record(node, scope, header),
            "EnumDecl" => self.enumeration(node, scope),
            "TypedefDecl" | "TypeAliasDecl" => self.alias(node, scope),
            "FunctionDecl" => {
                self.function(node, scope, None);
            }
            "CXXMethodDecl" | "CXXConstructorDecl" => {
                // Written outside its class.
                let record = self.funcs.get(node.get("previousDecl").str()).and_then(|i| self.fns[*i].record.clone());
                match record {
                    Some(r) => {
                        self.function(node, scope, Some(r));
                    }
                    None => self.error(node, "a method defined apart from a class this translator read"),
                }
            }
            "FunctionTemplateDecl" => {
                for c in node.children() {
                    if c.kind() == "FunctionDecl" && c.children().iter().any(|a| a.kind() == "TemplateArgument") {
                        self.function(c, scope, None);
                    }
                }
            }
            "VarDecl" => self.global(node),
            "UsingDirectiveDecl" | "UsingDecl" | "UsingShadowDecl" | "StaticAssertDecl" | "EmptyDecl" => {}
            "ClassTemplateDecl" => self.error(node, "a class template"),
            other => {
                let what = format!("a {other}");
                self.error(node, what);
            }
        }
    }

    fn record(&mut self, node: &Value, scope: &str, header: bool) {
        if node.get("tagUsed").str() == "union" {
            self.error(node, "a union");
            return;
        }
        if !node.flag("completeDefinition") {
            return;
        }
        if !node.get("bases").list().is_empty() {
            self.error(node, "a class that inherits");
            return;
        }
        // `typedef struct { .. } P;` leaves the struct without a name; the typedef follows.
        let c_name = if node.name().is_empty() { format!("@{}", node.id()) } else { format!("{scope}{}", node.name()) };
        let name = self.global_name(&if node.name().is_empty() { "Record".to_string() } else { c_name.replace("::", "_") });
        self.named.insert(c_name, Named::Record(name.clone()));
        if !node.name().is_empty() {
            self.named.entry(node.name().to_string()).or_insert_with(|| Named::Record(name.clone()));
        }
        self.records.insert(name.clone(), Record::default());
        self.record_order.push(name.clone());
        let inside = format!("{scope}{}::", node.name());
        let mut used = HashSet::new();
        for c in node.children() {
            if c.flag("isImplicit") {
                continue;
            }
            match c.kind() {
                "FieldDecl" => {
                    let ty = self.ty(c);
                    let field = Field {
                        c_name: c.name().to_string(),
                        name: Self::unique(&mut used, c.name()),
                        ty,
                        default: if c.flag("hasInClassInitializer") { c.children().last().map(|v| (*v).clone()) } else { None },
                    };
                    if c.flag("isBitfield") {
                        self.error(c, "a bit field");
                    }
                    if c.type_text().ends_with('&') {
                        self.error(c, "a reference kept in a class");
                    }
                    self.records.get_mut(&name).expect("declared above").fields.push(field);
                }
                "CXXMethodDecl" | "CXXConstructorDecl" => {
                    if c.flag("virtual") {
                        self.error(c, "a virtual method");
                    } else {
                        self.function(c, &inside, Some(name.clone()));
                    }
                }
                "FunctionTemplateDecl" => {
                    self.error(c, "a template inside a class");
                }
                "CXXDestructorDecl" => self.error(c, "a destructor"),
                "AccessSpecDecl" | "FriendDecl" => {}
                "VarDecl" => self.error(c, "a static member"),
                _ => self.declare(c, &inside, header),
            }
        }
    }

    fn enumeration(&mut self, node: &Value, scope: &str) {
        let c_name = if node.name().is_empty() { format!("@{}", node.id()) } else { format!("{scope}{}", node.name()) };
        self.named.insert(c_name, Named::Enum);
        if !node.name().is_empty() {
            self.named.entry(node.name().to_string()).or_insert(Named::Enum);
        }
        let mut next = 0i64;
        for c in node.children() {
            if c.kind() != "EnumConstantDecl" {
                continue;
            }
            if let Some(v) = c.children().first() {
                match v.get("value").str().parse() {
                    Ok(v) => next = v,
                    Err(_) => self.error(c, "an enum value written as an expression"),
                }
            }
            let base = if node.get("scopedEnumTag").str().is_empty() { c.name().to_string() } else { format!("{}_{}", node.name(), c.name()) };
            let name = self.global_name(&Self::value_name(&base));
            self.constants.push(format!("{name} := $ {next}"));
            self.globals.insert(c.id().to_string(), Var { text: name, ty: INT });
            next = next.wrapping_add(1);
        }
    }

    fn alias(&mut self, node: &Value, scope: &str) {
        let name = format!("{scope}{}", node.name());
        let target = node.type_text().to_string();
        // The typedef of an unnamed struct or enum gives it its name.
        let unnamed = node.children().first().and_then(|c| {
            let owned = c.get("ownedTagDecl").id().to_string();
            let decl = c.get("decl").id().to_string();
            [owned, decl].into_iter().find(|i| self.named.contains_key(&format!("@{i}")))
        });
        if let Some(id) = unnamed {
            let found = self.named[&format!("@{id}")].clone();
            self.named.insert(name, found.clone());
            self.named.entry(node.name().to_string()).or_insert(found);
        } else if target != node.name() && target.trim_start_matches("struct ").trim_start_matches("enum ") != node.name() {
            self.named.insert(name, Named::Alias(target.clone()));
            self.named.entry(node.name().to_string()).or_insert(Named::Alias(target));
        }
    }

    fn function(&mut self, node: &Value, scope: &str, record: Option<String>) {
        let constructor = node.kind() == "CXXConstructorDecl";
        let previous = self.funcs.get(node.get("previousDecl").str()).copied();
        let has_body = node.children().iter().any(|c| matches!(c.kind(), "CompoundStmt" | "CXXTryStmt"));
        if node.get("explicitlyDefaulted").str() == "default" || node.get("explicitlyDeleted").flag("") {
            return;
        }
        let at = match previous {
            Some(i) => i,
            None => {
                let base = match &record {
                    Some(r) if constructor => format!("{r}_new"),
                    Some(r) => format!("{r}_{}", node.name()),
                    None if node.name() == "main" && scope.is_empty() => "main__".to_string(),
                    None => format!("{}{}", scope.replace("::", "_"), node.name().replace("operator", "op_").replace('+', "add").replace('-', "sub").replace("==", "eq").replace('<', "lt").replace('>', "gt").replace('*', "mul").replace('/', "div")),
                };
                let name = self.global_name(&base);
                self.fns.push(Func {
                    state: false,
                    name,
                    node: None,
                    record: record.clone(),
                    params: vec![],
                    constructor,
                    head: String::new(),
                    body: String::new(),
                    effect: false,
                    calls: vec![],
                    c_name: node.name().to_string(),
                });
                self.fns.len() - 1
            }
        };
        self.funcs.insert(node.id().to_string(), at);
        if constructor && previous.is_none() {
            if let Some(r) = record.as_ref().and_then(|r| self.records.get_mut(r)) {
                r.ctors.push((node.get("type").get("qualType").str().to_string(), at));
            }
        }
        let params: Vec<Value> = node.children().into_iter().filter(|c| c.kind() == "ParmVarDecl").cloned().collect();
        // Defaults are written on the first declaration; the definition names what the body uses.
        if has_body {
            let mut params = params;
            for (i, p) in params.iter_mut().enumerate() {
                if p.children().is_empty() {
                    if let (Some(old), Value::Object(o)) = (self.fns[at].params.get(i), p) {
                        o.retain(|e| e.0 != "inner");
                        o.push(("inner".into(), old.get("inner").clone()));
                    }
                }
            }
            self.fns[at].params = params;
            self.fns[at].node = Some(node.clone());
        } else if self.fns[at].node.is_none() {
            self.fns[at].params = params;
        }
    }

    fn global(&mut self, node: &Value) {
        let ty = self.ty(node);
        let constant = node.flag("constexpr") || node.get("type").get("qualType").str().starts_with("const ");
        if !constant {
            self.changing_global(node, ty);
            return;
        }
        let Some(init) = node.children().first().copied() else {
            self.error(node, "a constant with no value");
            return;
        };
        let at = place_of(node);
        let mut f = F::new(self, at, Ty::Void, None);
        let value = f.value(init);
        let extra = !f.lines.is_empty() || !f.calls.is_empty();
        if extra {
            self.error(node, "a global constant that has to be computed");
        }
        let name = self.global_name(&Self::value_name(node.name()));
        let written = self.bt(&ty, &place_of(node));
        self.constants.push(format!("{name}: {written} := $ {value}"));
        self.globals.insert(node.id().to_string(), Var { text: name, ty });
    }

    /// A global that changes is a field of one record, handed to whatever reaches it.
    fn changing_global(&mut self, node: &Value, ty: Ty) {
        if node.get("storageClass").str() == "extern" {
            self.error(node, "a global from another file");
            return;
        }
        let at = place_of(node);
        let mut f = F::new(self, at, Ty::Void, None);
        let value = match node.children().first().copied() {
            Some(init) => f.value(init),
            None => f.zero(&ty),
        };
        if !f.lines.is_empty() || !f.calls.is_empty() {
            self.error(node, "a global that has to be computed before main");
        }
        let name = self.global_name(&Self::value_name(node.name()));
        self.state_ids.insert(node.id().to_string());
        self.globals.insert(node.id().to_string(), Var { text: format!("g__.{name}"), ty: ty.clone() });
        self.state.push((name, ty, bare(&value).to_string()));
    }
}

pub fn place_of(node: &Value) -> (String, u32) {
    (node.get("@file").str().to_string(), node.get("@line").num() as u32)
}

/// One loop being translated: what `continue` has to do first.
pub struct Loop {
    before_continue: Vec<String>,
}

impl Loop {
    /// A loop whose `continue` has nothing to do first.
    pub fn plain() -> Loop {
        Loop { before_continue: vec![] }
    }
}

/// The function being translated.
pub struct F<'a> {
    /// Files not read yet, and how many loops were around each `fopen`.
    pub opened: HashMap<String, usize>,
    pub state: bool,
    pub g: &'a mut Emitter,
    pub lines: Vec<String>,
    pub vars: HashMap<String, Var>,
    /// `for (auto &kv : map)`: what `.first` and `.second` mean.
    pub pairs: HashMap<String, (Var, Var)>,
    /// Variables of single values that are assigned after they are declared.
    pub mutated: HashSet<String>,
    pub used: HashSet<String>,
    pub loops: Vec<Loop>,
    pub at: (String, u32),
    pub ret: Ty,
    pub this: Option<String>,
    pub effect: bool,
    pub calls: Vec<usize>,
}

impl<'a> F<'a> {
    pub fn new(g: &'a mut Emitter, at: (String, u32), ret: Ty, this: Option<String>) -> Self {
        let used = g.used.clone();
        F { g, opened: HashMap::new(), state: false, lines: vec![], vars: HashMap::new(), pairs: HashMap::new(), mutated: HashSet::new(), used, loops: vec![], at, ret, this, effect: false, calls: vec![] }
    }

    pub fn line(&mut self, text: impl Into<String>) {
        self.lines.push(text.into());
    }

    pub fn error(&mut self, what: impl Into<String>) -> String {
        let at = self.at.clone();
        self.g.error_at(&at, what);
        "0".into()
    }

    pub fn fresh(&mut self, base: &str) -> String {
        Emitter::unique(&mut self.used, &Emitter::value_name(base))
    }

    pub fn at_node(&mut self, node: &Value) {
        let line = node.get("@line").num() as u32;
        if line != 0 {
            self.at = place_of(node);
        }
    }

    pub fn ty(&self, node: &Value) -> Ty {
        // `s.c_str()` is a `const value_type *` to Clang, and the string itself here.
        let call = peel(node);
        if call.kind() == "CXXMemberCallExpr" && call.child(0).name() == "c_str" {
            return Ty::Str;
        }
        self.g.ty(node)
    }

    pub fn bt(&mut self, t: &Ty) -> String {
        let at = self.at.clone();
        self.g.bt(t, &at)
    }

    pub fn copy_of(&mut self, t: &Ty, v: &str) -> String {
        let at = self.at.clone();
        self.g.copy_of(t, v, &at)
    }

    /// The statements `what` writes, apart from the ones so far.
    pub fn apart<T>(&mut self, what: impl FnOnce(&mut Self) -> T) -> (Vec<String>, T) {
        let before = std::mem::take(&mut self.lines);
        let out = what(self);
        (std::mem::replace(&mut self.lines, before), out)
    }

    fn block(&mut self, node: &Value) -> Vec<String> {
        self.apart(|f| f.stmt(node)).0
    }

    pub fn stmt(&mut self, node: &Value) {
        self.at_node(node);
        match node.kind() {
            "" => {}
            "CompoundStmt" => {
                for c in node.children() {
                    self.stmt(c);
                }
            }
            "DeclStmt" => {
                for c in node.children() {
                    self.declaration(c);
                }
            }
            "ReturnStmt" => match node.children().first().copied() {
                Some(value) => {
                    self.keeps_pointer(value, true);
                    let v = self.value(value);
                    if self.ret == Ty::Void {
                        // `return f();` in a void function.
                        self.line("return");
                    } else {
                        self.line(format!("return {v}"));
                    }
                }
                None => self.line("return"),
            },
            "IfStmt" => self.if_stmt(node),
            "WhileStmt" => {
                if self.getline_loop(node) {
                    return;
                }
                if node.flag("hasVar") {
                    self.error("a variable declared in a while condition");
                    return;
                }
                self.loop_stmt(Some(node.child(0)), None, node.child(1));
            }
            "ForStmt" => {
                let parts = node.get("inner").list();
                if parts.len() != 5 {
                    self.error("a for loop of an unexpected shape");
                    return;
                }
                if !parts[1].kind().is_empty() {
                    self.error("a variable declared in a for condition");
                }
                if self.walk_string(parts) {
                    return;
                }
                self.stmt(&parts[0]);
                let cond = Some(&parts[2]).filter(|c| !c.kind().is_empty());
                let step = Some(&parts[3]).filter(|c| !c.kind().is_empty());
                self.loop_stmt(cond, step, &parts[4]);
            }
            "DoStmt" => {
                let (mut check, cond) = self.apart(|f| f.condition(node.child(1)));
                check.push(format!("if not ({cond}) {{\nbreak\n}}"));
                self.loops.push(Loop { before_continue: check.clone() });
                let mut body = self.block(node.child(0));
                self.loops.pop();
                body.extend(check);
                self.line(format!("while true {{\n{}\n}}", body.join("\n")));
            }
            "CXXForRangeStmt" => self.for_range(node),
            "SwitchStmt" => self.switch(node),
            "BreakStmt" => self.line("break"),
            "ContinueStmt" => {
                let first = self.loops.last().map(|l| l.before_continue.clone()).unwrap_or_default();
                self.lines.extend(first);
                self.line("continue");
            }
            "NullStmt" => {}
            "GotoStmt" | "LabelStmt" | "IndirectGotoStmt" => {
                self.error("goto and labels");
            }
            "CXXTryStmt" => {
                self.error("exceptions");
            }
            "GCCAsmStmt" | "MSAsmStmt" => {
                self.error("inline assembly");
            }
            "CaseStmt" | "DefaultStmt" => {
                self.error("a case label inside another statement");
            }
            "AttributedStmt" => {
                for c in node.children() {
                    self.stmt(c);
                }
            }
            _ => self.discard(node),
        }
    }

    fn if_stmt(&mut self, node: &Value) {
        let mut parts = node.children().into_iter();
        if node.flag("hasInit") {
            let init = parts.next().unwrap_or(&Value::Null);
            self.stmt(init);
        }
        if node.flag("hasVar") {
            self.error("a variable declared in an if condition");
            return;
        }
        let cond = parts.next().unwrap_or(&Value::Null);
        let cond = self.condition(cond);
        let then = self.block(parts.next().unwrap_or(&Value::Null));
        let mut text = format!("if {} {{\n{}\n}}", bare(&cond), then.join("\n"));
        if let Some(other) = parts.next() {
            let other_lines = self.block(other);
            if other.kind() == "IfStmt" && other_lines.len() == 1 {
                text.push_str(&format!(" else {}", other_lines[0]));
            } else {
                text.push_str(&format!(" else {{\n{}\n}}", other_lines.join("\n")));
            }
        }
        self.line(text);
    }

    /// `while` and `for`.
    fn loop_stmt(&mut self, cond: Option<&Value>, step: Option<&Value>, body: &Value) {
        let (mut before, cond) = self.apart(|f| cond.map(|c| f.condition(c)));
        let step = match step {
            Some(s) => self.apart(|f| f.discard(s)).0,
            None => vec![],
        };
        self.loops.push(Loop { before_continue: step.clone() });
        let mut inner = self.block(body);
        self.loops.pop();
        if !inner.last().is_some_and(|l| l == "break" || l == "continue" || l.starts_with("return")) {
            inner.extend(step);
        }
        let head = match cond {
            Some(c) if before.is_empty() => bare(&c).to_string(),
            Some(c) => {
                // The condition has effects, so they happen inside, before each test.
                before.push(format!("if not ({c}) {{\nbreak\n}}"));
                before.extend(inner);
                inner = before;
                "true".into()
            }
            None => "true".into(),
        };
        self.line(format!("while {head} {{\n{}\n}}", inner.join("\n")));
    }

    fn for_range(&mut self, node: &Value) {
        let parts = node.get("inner").list();
        if parts.len() != 8 {
            self.error("a range for loop of an unexpected shape");
            return;
        }
        self.stmt(&parts[0]);
        let range = parts[1].child(0).child(0);
        let container = self.ty(range);
        let list = self.value(range);
        let var = parts[6].child(0);
        self.at_node(var);
        let written = var.get("type").get("qualType").str();
        let by_reference = written.ends_with('&');
        let constant = written.starts_with("const ");
        let mut body = Vec::new();
        let head = match &container {
            Ty::Map(key, value) => {
                let k = self.fresh("key");
                let at = format!("{list}[{k}]");
                let names = self.fresh("keys");
                self.line(format!("{names} := keys({list})"));
                self.line(format!("sort({names})"));
                let second = if by_reference {
                    Var { text: at.clone(), ty: (**value).clone() }
                } else {
                    let copied = self.copy_of(value, &at);
                    let v = self.fresh("value");
                    body.push(format!("{v} := {copied}"));
                    Var { text: v, ty: (**value).clone() }
                };
                let first = Var { text: k.clone(), ty: (**key).clone() };
                if var.kind() == "DecompositionDecl" {
                    // `auto &[name, count]`
                    let bound: Vec<&Value> = var.children().into_iter().filter(|c| c.kind() == "BindingDecl").collect();
                    for (binding, to) in bound.iter().zip([first, second]) {
                        self.vars.insert(binding.id().to_string(), to);
                    }
                } else {
                    self.pairs.insert(var.id().to_string(), (first, second));
                }
                format!("for {k} in {names}")
            }
            Ty::List(element) | Ty::Array(element, _) => {
                if var.kind() == "DecompositionDecl" {
                    self.error("names bound to the parts of each element");
                    return;
                }
                let name = self.fresh(var.name());
                if by_reference && !constant && !element.aggregate() {
                    let i = self.fresh("i");
                    self.vars.insert(var.id().to_string(), Var { text: format!("{list}[{i}]"), ty: (**element).clone() });
                    format!("for {i} in 0..len({list})")
                } else if by_reference || !element.aggregate() {
                    self.vars.insert(var.id().to_string(), Var { text: name.clone(), ty: (**element).clone() });
                    format!("for {name} in {list}")
                } else {
                    let each = self.fresh("item");
                    let copied = self.copy_of(element, &each);
                    body.push(format!("{name} := {copied}"));
                    self.vars.insert(var.id().to_string(), Var { text: name, ty: (**element).clone() });
                    format!("for {each} in {list}")
                }
            }
            Ty::Str => {
                let i = self.fresh("i");
                let name = self.fresh(var.name());
                if by_reference && !constant {
                    self.error("changing a string's characters through a range for loop");
                }
                body.push(format!("{name} := {list}[{i}]"));
                self.vars.insert(var.id().to_string(), Var { text: name, ty: types::Ty::Int(8, true) });
                format!("for {i} in 0..len({list})")
            }
            _ => {
                self.error("a range for loop over something that is not a vector, array, map or string");
                return;
            }
        };
        self.loops.push(Loop { before_continue: vec![] });
        body.extend(self.block(&parts[7]));
        self.loops.pop();
        self.line(format!("{head} {{\n{}\n}}", body.join("\n")));
    }

    /// A `switch` whose cases do not fall into one another becomes an `if` chain.
    fn switch(&mut self, node: &Value) {
        let parts = node.children();
        let (Some(cond), Some(body)) = (parts.first(), parts.get(1)) else { return };
        if parts.len() != 2 || body.kind() != "CompoundStmt" {
            self.error("a switch of an unexpected shape");
            return;
        }
        let cond = self.value(cond);
        let on = self.fresh("choice");
        self.line(format!("{on} := {cond}"));
        // Each group: its labels (none for `default`) and its statements.
        let mut groups: Vec<(Vec<String>, bool, Vec<&Value>)> = Vec::new();
        let mut closed = true;
        for statement in body.children() {
            let mut s = statement;
            if matches!(s.kind(), "CaseStmt" | "DefaultStmt") {
                if !closed && groups.last().is_some_and(|g| !g.2.is_empty()) {
                    self.at_node(s);
                    self.error("a switch case that falls into the next");
                }
                if closed || groups.is_empty() || !groups.last().is_some_and(|g| g.2.is_empty()) {
                    groups.push((vec![], false, vec![]));
                }
                closed = false;
                // Labels nest: `case 1: case 2: stmt`.
                while matches!(s.kind(), "CaseStmt" | "DefaultStmt") {
                    let group = groups.last_mut().expect("pushed above");
                    let inner = s.children();
                    if s.kind() == "DefaultStmt" {
                        group.1 = true;
                        s = inner.first().copied().unwrap_or(&Value::Null);
                    } else {
                        if inner.len() != 2 {
                            self.error("a case range");
                            return;
                        }
                        let label = self.value(inner[0]);
                        groups.last_mut().expect("pushed above").0.push(format!("{on} == {label}"));
                        s = inner[1];
                    }
                }
            }
            if closed {
                // Nothing after `break` or `return` runs without a label.
                continue;
            }
            match s.kind() {
                "BreakStmt" => closed = true,
                "" => {}
                kind => {
                    closed = matches!(kind, "ReturnStmt" | "ContinueStmt");
                    if let Some(g) = groups.last_mut() {
                        g.2.push(s);
                    }
                }
            }
            // `case 1: { ...; break; }`
            if s.kind() == "CompoundStmt" && s.children().last().is_some_and(|l| matches!(l.kind(), "BreakStmt" | "ReturnStmt" | "ContinueStmt")) {
                closed = true;
            }
        }
        let mut arms = Vec::new();
        let mut otherwise = None;
        for (labels, is_default, statements) in groups {
            let lines = self
                .apart(|f| {
                    for (i, s) in statements.iter().enumerate() {
                        let mut s = (*s).clone();
                        if s.kind() == "CompoundStmt" && i + 1 == statements.len() {
                            drop_last_break(&mut s);
                        }
                        if breaks_out(&s) {
                            f.at_node(&s);
                            f.error("break in the middle of a switch case");
                        }
                        f.stmt(&s);
                    }
                })
                .0
                .join("\n");
            if is_default {
                otherwise = Some(lines);
            } else {
                arms.push(format!("if {} {{\n{lines}\n}}", labels.join(" or ")));
            }
        }
        match (arms.is_empty(), otherwise) {
            (true, Some(lines)) => self.line(lines),
            (true, None) => {}
            (false, Some(lines)) => self.line(format!("{} else {{\n{lines}\n}}", arms.join(" else "))),
            (false, None) => self.line(arms.join(" else ")),
        }
    }

    pub fn declaration(&mut self, node: &Value) {
        self.at_node(node);
        match node.kind() {
            "VarDecl" => self.variable(node),
            "RecordDecl" | "CXXRecordDecl" | "EnumDecl" | "TypedefDecl" | "TypeAliasDecl" => {
                self.error("a type declared inside a function");
            }
            "UsingDirectiveDecl" | "UsingDecl" | "StaticAssertDecl" => {}
            "DecompositionDecl" => {
                self.error("names bound to the parts of a value");
            }
            other => {
                let what = format!("a {other} inside a function");
                self.error(what);
            }
        }
    }

    fn variable(&mut self, node: &Value) {
        if self.g.uses.files.contains(node.id()) {
            let path = self.open_for_reading(node.children().first().copied());
            let name = self.fresh(node.name());
            self.line(format!("{name} := {}", bare(&path)));
            self.vars.insert(node.id().to_string(), Var { text: name, ty: Ty::Str });
            self.opened.insert(node.id().to_string(), self.loops.len());
            return;
        }
        // A `getline` buffer starts as `NULL`.
        if self.g.uses.texts.get(node.id()) == Some(&Ty::Str) && node.children().first().is_some_and(|i| i.get("castKind").str() == "NullToPointer") {
            let name = self.fresh(node.name());
            self.line(format!("{name} := \"\""));
            self.vars.insert(node.id().to_string(), Var { text: name, ty: Ty::Str });
            return;
        }
        if !node.get("storageClass").str().is_empty() {
            self.error("a static or extern variable inside a function");
            return;
        }
        let written = node.get("type").get("qualType").str().to_string();
        let init = node.children().first().copied();
        let name = self.fresh(node.name());
        if let Some(init) = init.filter(|_| written.contains('*')) {
            self.keeps_pointer(init, false);
        }
        if let Some(lambda) = init.and_then(find_lambda) {
            let text = self.closure(lambda);
            self.line(format!("{name} := {text}"));
            self.vars.insert(node.id().to_string(), Var { text: name, ty: Ty::Void });
            return;
        }
        let ty = self.ty(node);
        if written.ends_with('&') {
            if ty.aggregate() {
                // Another name for the same object.
                let target = match init {
                    Some(i) => self.value(i),
                    None => self.error("a reference with nothing to refer to"),
                };
                self.line(format!("{name} := {target}"));
                self.vars.insert(node.id().to_string(), Var { text: name, ty });
                return;
            }
            if init.is_some_and(|i| i.get("valueCategory").str() == "lvalue") {
                self.error("a reference to a single number or string");
            }
        }
        let value = match init {
            // `char w[8] = {0}` and `char names[3][8] = {"a"}`, which are strings here.
            Some(list) if list.kind() == "InitListExpr" && self.g.uses.texts.contains_key(node.id()) => match &ty {
                Ty::Array(_, count) => {
                    let mut rows: Vec<String> = crate::c::elements(list).into_iter().map(|e| self.value(e)).collect();
                    rows.resize(*count, "\"\"".into());
                    format!("[{}]", rows.iter().map(|r| bare(r)).collect::<Vec<_>>().join(", "))
                }
                _ => "\"\"".into(),
            },
            Some(i) => self.value(i),
            None => self.zero(&ty),
        };
        let kind = self.bt(&ty);
        let value = match (&ty, value.as_str()) {
            (Ty::List(_), v) if v.starts_with("empty_") => "[]".to_string(),
            (Ty::Map(..), v) if v.starts_with("empty_") => "{}".to_string(),
            _ => value,
        };
        self.line(format!("{name}: {kind} := {}", bare(&value)));
        self.vars.insert(node.id().to_string(), Var { text: name, ty });
    }

    /// The value a variable of this type has before anything is put in it.
    pub fn zero(&mut self, t: &Ty) -> String {
        match t {
            Ty::Bool => "false".into(),
            Ty::Int(..) => "0".into(),
            Ty::Float => "0.0".into(),
            Ty::Str => "\"\"".into(),
            Ty::List(_) | Ty::Map(..) => {
                let at = self.at.clone();
                self.g.empty(t, &at)
            }
            Ty::Array(e, n) => {
                let element = self.zero(e);
                let i = self.fresh("i");
                format!("each {i} in 0..{n} -> {element}")
            }
            Ty::Record(r) => {
                let fields = self.g.records.get(r).map(|r| r.fields.clone()).unwrap_or_default();
                let mut parts = Vec::new();
                for field in &fields {
                    let v = match &field.default {
                        Some(d) => {
                            let (extra, v) = self.apart(|f| f.value(d));
                            if !extra.is_empty() {
                                self.error("a member initializer with side effects");
                            }
                            v
                        }
                        None => self.zero(&field.ty),
                    };
                    parts.push(format!("{}: {v}", field.name));
                }
                if parts.is_empty() {
                    parts.push("unused__: 0".into());
                }
                format!("{r} {{ {} }}", parts.join(", "))
            }
            Ty::Pointer(_) => self.error("a pointer that points nowhere yet"),
            _ => {
                let kind = self.bt(t);
                self.error(format!("a value of type {kind} that was never set"))
            }
        }
    }
}

/// The text without the parentheses around all of it.
pub fn bare(v: &str) -> &str {
    let Some(inner) = v.strip_prefix('(').and_then(|v| v.strip_suffix(')')) else { return v };
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    for c in inner.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                if depth == 0 {
                    return v;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    inner
}

fn find_lambda(node: &Value) -> Option<&Value> {
    match node.kind() {
        "LambdaExpr" => Some(node),
        // Constructing anything but a copy of the closure is not the closure: `std::thread t([] {})`.
        "CXXConstructExpr" if !node.type_text().contains("(lambda") => None,
        "ExprWithCleanups" | "CXXConstructExpr" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "ImplicitCastExpr" => node.children().first().and_then(|c| find_lambda(c)),
        _ => None,
    }
}

fn drop_last_break(node: &mut Value) {
    if let Value::Object(o) = node {
        for (key, value) in o {
            if let (true, Value::List(list)) = (key == "inner", value) {
                if list.last().is_some_and(|l| l.kind() == "BreakStmt") {
                    list.pop();
                }
            }
        }
    }
}

/// Whether a `break` in here would leave the switch itself.
fn breaks_out(node: &Value) -> bool {
    match node.kind() {
        "BreakStmt" => true,
        "ForStmt" | "WhileStmt" | "DoStmt" | "SwitchStmt" | "CXXForRangeStmt" | "LambdaExpr" => false,
        _ => node.children().iter().any(|c| breaks_out(c)),
    }
}

// ---- the whole program ----

impl Emitter {
    fn translate_function(&mut self, i: usize) {
        let Some(node) = self.fns[i].node.clone() else { return };
        let (record, constructor, params) = (self.fns[i].record.clone(), self.fns[i].constructor, self.fns[i].params.clone());
        let at = place_of(&node);
        let signature = node.get("type").get("qualType").str().to_string();
        let ret = self.resolve(signature.split_once('(').map_or("void", |s| s.0));
        let ret = if constructor { record.clone().map_or(Ty::Void, Ty::Record) } else { ret };
        let is_static = node.get("storageClass").str() == "static";
        let this = record.clone().filter(|_| constructor || !is_static);
        let main = self.fns[i].name == "main__" && record.is_none();
        let body = node.children().into_iter().find(|c| c.kind() == "CompoundStmt").cloned().unwrap_or(Value::Null);
        let mut mutated = HashSet::new();
        written(&body, &mut mutated);
        let mut f = F::new(self, at, ret.clone(), this.as_ref().map(|_| "self__".to_string()));
        f.mutated = mutated;
        let mut head = Vec::new();
        if let (Some(r), false) = (&this, constructor) {
            head.push(format!("self__: {r}"));
        }
        if main && !params.is_empty() {
            f.error("main with arguments");
        }
        for p in &params {
            f.at_node(p);
            let written_type = p.get("type").get("qualType").str();
            let mut ty = f.ty(p);
            if let Ty::Pointer(e) = &ty {
                // A pointer that is subscripted is an array; one that is not is a single record.
                let indexed = subscripts(&body, p.id());
                ty = match (&**e, indexed) {
                    (_, true) => Ty::List(e.clone()),
                    (Ty::Record(r), false) => Ty::Record(r.clone()),
                    _ => Ty::List(e.clone()),
                };
            }
            if written_type.ends_with('&') && !written_type.starts_with("const ") && !ty.aggregate() {
                f.error("a parameter that is a reference to a number or string, and so changes the caller's");
            }
            let name = f.fresh(if p.name().is_empty() { "unused" } else { p.name() });
            let kind = f.bt(&ty);
            head.push(format!("{name}: {kind}"));
            f.vars.insert(p.id().to_string(), Var { text: name, ty });
        }
        if constructor {
            let zero = f.zero(&ret);
            f.line(format!("self__ := {zero}"));
            for init in node.children().into_iter().filter(|c| c.kind() == "CXXCtorInitializer") {
                let field = init.get("anyInit");
                if field.kind() != "FieldDecl" {
                    f.error("a constructor that delegates or initializes a base");
                    continue;
                }
                let fields = record.as_ref().and_then(|r| f.g.records.get(r)).map(|r| r.fields.clone()).unwrap_or_default();
                let Some(found) = fields.iter().find(|x| x.c_name == field.name()) else { continue };
                let child = init.child(0);
                let v = if child.kind() == "CXXDefaultInitExpr" { continue } else { f.value(child) };
                let target = found.name.clone();
                f.line(format!("self__.{target} = {}", bare(&v)));
            }
        }
        f.stmt(&body);
        let returns = f.lines.last().is_some_and(|l| l.starts_with("return"));
        if constructor {
            f.line("self__");
        } else if ret != Ty::Void && !returns {
            if main {
                f.line("0");
            } else {
                let zero = f.zero(&ret);
                f.line("assert(false, \"a function that returns a value ended without one\")");
                f.line(zero);
            }
        }
        let suffix = if ret == Ty::Void { String::new() } else { format!(" -> {}", f.bt(&ret)) };
        let body = f.lines.join("\n");
        let (effect, state, calls) = (f.effect, f.state, f.calls);
        let func = &mut self.fns[i];
        func.head = format!("({}){suffix}", head.join(", "));
        func.body = body;
        func.effect = effect;
        func.state = state;
        func.calls = calls;
    }
}

/// Variables assigned, incremented or grown anywhere in `node`.
fn written(node: &Value, out: &mut HashSet<String>) {
    let target = match node.kind() {
        "BinaryOperator" if node.op() == "=" => Some(node.child(0)),
        "CompoundAssignOperator" => Some(node.child(0)),
        "UnaryOperator" if matches!(node.op(), "++" | "--") => Some(node.child(0)),
        "CXXOperatorCallExpr" => {
            let name = peel(node.child(0)).get("referencedDecl").name();
            matches!(name, "operator=" | "operator+=").then(|| node.child(1))
        }
        "CXXMemberCallExpr" => {
            let member = node.child(0);
            matches!(member.name(), "push_back" | "pop_back" | "append" | "clear" | "insert" | "erase" | "resize").then(|| member.child(0))
        }
        _ => None,
    };
    if let Some(t) = target {
        let t = peel(t);
        if t.kind() == "DeclRefExpr" {
            out.insert(t.get("referencedDecl").id().to_string());
        }
    }
    for c in node.children() {
        written(c, out);
    }
}

/// Whether the variable `id` is ever indexed.
fn subscripts(node: &Value, id: &str) -> bool {
    (node.kind() == "ArraySubscriptExpr" && peel(node.child(0)).get("referencedDecl").id() == id) || node.children().iter().any(|c| subscripts(c, id))
}

/// Past the parentheses and the casts that change nothing about what is named.
pub fn peel(node: &Value) -> &Value {
    match node.kind() {
        "ParenExpr" | "ExprWithCleanups" | "MaterializeTemporaryExpr" | "CXXBindTemporaryExpr" | "ConstantExpr" => peel(node.child(0)),
        "ImplicitCastExpr" if matches!(node.get("castKind").str(), "NoOp" | "FunctionToPointerDecay" | "BuiltinFnToFnPtr" | "ArrayToPointerDecay" | "LValueToRValue") => peel(node.child(0)),
        // A library may keep a method in a base class: MSVC's `map` has `size` in `_Tree`. A
        // program's own classes cannot inherit, so nothing else casts to a base.
        "ImplicitCastExpr" if matches!(node.get("castKind").str(), "UncheckedDerivedToBase" | "DerivedToBase") => peel(node.child(0)),
        _ => node,
    }
}

/// The whole translation unit as BackTape, or what stands in the way.
pub fn translate(declarations: &[Value], folder: &std::path::Path, header: bool) -> Result<String, Vec<(String, u32, String)>> {
    let mut g = Emitter {
        uses: crate::c::Uses::read(declarations),
        state: vec![],
        state_ids: HashSet::new(),
        records: BTreeMap::new(),
        record_order: vec![],
        named: HashMap::new(),
        funcs: HashMap::new(),
        fns: vec![],
        globals: HashMap::new(),
        constants: vec![],
        used: HashSet::from(["self__".to_string()]),
        generated: BTreeMap::new(),
        helpers: BTreeSet::new(),
        errors: vec![],
    };
    for d in declarations {
        g.declare(d, "", header);
    }
    for i in 0..g.fns.len() {
        g.translate_function(i);
        if header && g.fns[i].node.is_none() {
            let what = format!("{}, declared with no body (translate the matching .c or .cpp file)", g.fns[i].c_name);
            let at = declarations.iter().find(|d| d.name() == g.fns[i].c_name).map(place_of).unwrap_or_default();
            g.error_at(&at, what);
        }
    }
    let mut records = String::new();
    for name in g.record_order.clone() {
        let fields = g.records[&name].fields.clone();
        let mut parts = Vec::new();
        for f in &fields {
            let kind = g.bt(&f.ty, &(String::new(), 0));
            parts.push(format!("{}: {kind}", f.name));
        }
        if parts.is_empty() {
            parts.push("unused__: int".into());
        }
        records.push_str(&format!("type {name} {{ {} }}\n", parts.join(", ")));
    }
    if !g.errors.is_empty() {
        let mut errors = g.errors;
        errors.sort();
        errors.dedup();
        // Names inside the folder say enough, and keep home folders out of what is printed.
        for e in &mut errors {
            if let Ok(inside) = std::path::Path::new(&e.0).canonicalize().unwrap_or_default().strip_prefix(folder) {
                e.0 = folder.join(inside).display().to_string();
            }
        }
        return Err(errors);
    }

    // Whatever calls something that does input or output does so too.
    loop {
        let mut more = false;
        for i in 0..g.fns.len() {
            if !g.fns[i].effect && g.fns[i].calls.iter().any(|c| g.fns[*c].effect) {
                g.fns[i].effect = true;
                more = true;
            }
            if !g.fns[i].state && g.fns[i].calls.iter().any(|c| g.fns[*c].state) {
                g.fns[i].state = true;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    let names: Vec<String> = g.fns.iter().map(|f| if f.effect { format!("{}!", f.name) } else { f.name.clone() }).collect();

    // Not "Translated from": that header means arithmetic wraps, and here it stops.
    let mut out = format!("// From C or C++, by bt-feature-cpp {}.\n\n", env!("CARGO_PKG_VERSION"));
    let mut section = |text: &str| {
        if !text.is_empty() {
            out.push_str(text.trim_end());
            out.push_str("\n\n");
        }
    };
    // `main` makes the globals, and whatever reaches them is given them first.
    let fields: Vec<(String, String)> = g.state.clone().into_iter().map(|(name, ty, value)| (format!("{name}: {}", g.bt(&ty, &(String::new(), 0))), format!("{name}: {value}"))).collect();
    if !fields.is_empty() {
        records.push_str(&format!("type Globals__ {{ {} }}\n", fields.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join(", ")));
        for f in g.fns.iter_mut().filter(|f| f.state && f.node.is_some()) {
            if f.name == "main__" {
                f.body = format!("g__ := Globals__ {{ {} }}\n{}", fields.iter().map(|f| f.1.as_str()).collect::<Vec<_>>().join(", "), f.body);
            } else {
                let rest = &f.head[1..];
                let comma = if rest.starts_with(')') { "" } else { ", " };
                f.head = format!("(g__: Globals__{comma}{rest}");
            }
        }
    }
    section(&g.constants.join("\n"));
    section(&records);
    section(&crate::library::helpers(&g.helpers));
    for text in g.generated.values() {
        section(&indent(text));
    }
    let mut main = None;
    for (i, f) in g.fns.iter().enumerate() {
        let Some(node) = &f.node else { continue };
        let file = node.get("@file").str();
        let file = std::path::Path::new(file).file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        section(&format!("// from {file}:{}\n{}", node.get("@line").num(), indent(&format!("fn {}{} {{\n{}\n}}", names[i], f.head, f.body))));
        if f.name == "main__" {
            main = Some((i, f.head.ends_with("-> int")));
        }
    }
    if let Some((i, has_value)) = main {
        if has_value {
            section(&format!("status := {}()\nif status != 0 {{\n    exit!(status)\n}}", names[i]));
        } else {
            section(&format!("{}()", names[i]));
        }
    }
    for (i, name) in names.iter().enumerate() {
        out = out.replace(&format!("{MARK}{i}{MARK}"), name);
        let mark = format!("{STATE}{i}{STATE}");
        let given = g.fns[i].state;
        out = out.replace(&format!("{mark})"), if given { "g__)" } else { ")" });
        out = out.replace(&mark, if given { "g__, " } else { "" });
    }
    Ok(out)
}

/// Indents by the braces, which are never inside the strings that matter here.
pub fn indent(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (mut open, mut close, mut quoted, mut escaped) = (0usize, 0usize, false, false);
        for c in line.chars() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = !quoted,
                '{' | '[' if !quoted => open += 1,
                '}' | ']' if !quoted => close += 1,
                _ => {}
            }
        }
        let here = if line.starts_with('}') || line.starts_with(']') { depth.saturating_sub(1) } else { depth };
        out.push_str(&"    ".repeat(here));
        out.push_str(line);
        out.push('\n');
        depth = (depth + open).saturating_sub(close);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_on_a_base_class_names_the_object_itself() {
        let cast = crate::json::parse(r#"{"kind":"ImplicitCastExpr","castKind":"UncheckedDerivedToBase","inner":[{"kind":"DeclRefExpr"}]}"#).unwrap();
        assert_eq!(peel(&cast).kind(), "DeclRefExpr");
    }
}

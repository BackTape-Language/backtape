//! Syntax tree. The checker fills in `Expr::ty`.

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Unknown,
    Unit,
    Int,
    Float,
    Bool,
    Str,
    List(Box<Ty>),
    /// Key and value.
    Map(Box<Ty>, Box<Ty>),
    Rec(usize),
    /// A closure: what it takes and what it gives.
    Fn(Vec<Ty>, Box<Ty>),
    /// An open file. It lives only inside its `with` block and is a number to the runtime.
    File,
    /// `return`, `break` and `exit!` never produce a value.
    Never,
}

impl Ty {
    pub fn is_heap(&self) -> bool {
        matches!(self, Ty::Str | Ty::List(_) | Ty::Map(..) | Ty::Rec(_) | Ty::Fn(..))
    }
}

#[derive(Debug, Clone)]
pub enum TyExpr {
    Name(String, u32),
    List(Box<TyExpr>),
    Map(Box<TyExpr>, Box<TyExpr>),
    /// `Pair<int, str>`: a generic type and what its parameters stand for.
    Apply(String, Vec<TyExpr>, u32),
    /// `fn(int, str) -> bool`
    Fn(Vec<TyExpr>, Option<Box<TyExpr>>, u32),
    /// `T?`: a value that may be missing.
    Opt(Box<TyExpr>),
    /// `(int, str)`
    Tuple(Vec<TyExpr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    /// Only in `x **= n`; `x ** n` is a call of `pow`.
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone)]
pub enum Iter {
    Range(Box<Expr>, Box<Expr>),
    List(Box<Expr>),
}

#[derive(Debug, Clone)]
pub enum StrPart {
    Lit(String),
    Expr(Box<Expr>),
}

/// Goes before the name in a call that the compiler writes itself, as `push` for `xs += ys`. It always means the
/// built-in function, also in a program that has its own with that name. No program can write this one.
pub const BUILT_IN: &str = "built-in ";

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Vec<StrPart>),
    Var(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    /// Calls the closure a value holds.
    Invoke(Box<Expr>, Vec<Expr>),
    /// `x.name(...)`, with the receiver first; `full` is the function it means if `name` is not a
    /// field holding a closure. The checker turns this into `Call` or `Invoke`.
    Method { name: String, full: String, args: Vec<Expr> },
    /// `fn(...) { ... }`. The checker fills in `captures`: the outer variables the body uses.
    /// A parameter without a type gets it from where the closure is used.
    Lambda { params: Vec<(String, Option<TyExpr>)>, ret: Option<TyExpr>, body: Vec<Stmt>, captures: Vec<(String, Ty)> },
    Index(Box<Expr>, Box<Expr>),
    Field(Box<Expr>, String),
    List(Vec<Expr>),
    /// `{key: value, ...}`
    Map(Vec<(Expr, Expr)>),
    Record(String, Vec<(String, Expr)>),
    /// `[< ... >]`
    Rewind(Vec<Stmt>),
    If(Box<Expr>, Vec<Stmt>, Option<Vec<Stmt>>),
    Each {
        var: String,
        source: Iter,
        filter: Option<Box<Expr>>,
        body: Box<Expr>,
        gpu: bool,
    },
    Match(Box<Expr>, Vec<(Vec<i64>, Vec<Stmt>)>, Vec<Stmt>),
    /// `match` over the variants of an enum, or over `none` and a value.
    Cases(Box<Expr>, Vec<Case>, Option<Vec<Stmt>>),
    /// `(a, b)`
    Tuple(Vec<Expr>),
    /// `a ?? b`: `b` when `a` is missing.
    Else(Box<Expr>, Box<Expr>),
    /// Built by the checker: the variant of an enum (or of `T?`) with this number.
    Variant(usize, Vec<Expr>),
    /// Built by the checker: something that can fail, where a missing value is wanted instead.
    Try(Box<Expr>),
    /// `$ expr`
    Comptime(Box<Expr>),
}

#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    /// Names for what the variant holds.
    pub binds: Vec<String>,
    pub body: Vec<Stmt>,
    /// The variant's number, filled in by the checker.
    pub tag: usize,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: u32,
    pub col: u32,
    pub ty: Ty,
}

impl Expr {
    pub fn new(kind: ExprKind, line: u32, col: u32) -> Self {
        Expr { kind, line, col, ty: Ty::Unknown }
    }
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { name: String, ann: Option<TyExpr>, value: Expr, line: u32, col: u32 },
    Assign { target: Expr, op: Option<BinOp>, value: Expr, line: u32 },
    Expr(Expr),
    While { cond: Expr, body: Vec<Stmt> },
    /// `for var in iter`, or `for place, var in iter`, where `place` is the position or a map's key.
    For { place: Option<String>, var: String, iter: Iter, body: Vec<Stmt> },
    Break(u32),
    Continue(u32),
    Return(Option<Expr>, u32),
    /// `a, b := value` (`declare`) or `a, b = value`.
    Unpack { targets: Vec<Expr>, declare: bool, value: Expr, line: u32 },
    /// `with f := open! path else { ... } { body }`: the file is closed when the body ends.
    With { var: String, opener: Expr, fail: Option<Vec<Stmt>>, body: Vec<Stmt>, line: u32 },
}

#[derive(Debug, Clone)]
pub struct Func {
    pub name: String,
    pub params: Vec<(String, TyExpr)>,
    pub ret: Option<TyExpr>,
    pub body: Vec<Stmt>,
    pub line: u32,
    /// Runtime code: lives in the prelude, may do anything.
    pub prelude: bool,
    /// `export fn`: what a Python module offers.
    pub exported: bool,
    /// The imported module it comes from; empty for the main file and the runtime.
    pub module: String,
    /// `fn f<T, U>`: the checker makes one copy for each set of types it is used with.
    pub generics: Vec<String>,
    /// The source of a runtime function that nothing has asked for yet: `body` is empty until then.
    pub unread: Option<&'static str>,
}

impl Func {
    /// Code of the runtime's own, where a name such as `abs` or `sqrt` means the built-in one
    /// even when the program has a function of that name. `__lib_b0` and `__py_b0` are the
    /// generated glue whose whole job is to call the program's functions.
    pub fn runtime(&self) -> bool {
        let glue = ["__lib_b", "__py_b"].iter().any(|g| self.name.strip_prefix(g).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())));
        self.prelude && !glue
    }
}

#[derive(Debug, Clone)]
pub struct Extern {
    pub name: String,
    /// Library and symbol, e.g. ("libSystem", "_write"). Library "vm" is the interpreter.
    pub lib: String,
    pub symbol: String,
    pub params: usize,
    /// Bit `i`: parameter `i` is a `float`.
    pub float_params: u32,
    pub returns: bool,
    pub float_ret: bool,
}

#[derive(Debug, Clone)]
pub struct Record {
    pub name: String,
    pub fields: Vec<(String, TyExpr)>,
    /// `enum`: each variant and what it holds. Empty for a `type`.
    pub variants: Vec<(String, Vec<TyExpr>)>,
    pub line: u32,
    /// `type Pair<A, B>`: the checker makes one record for each set of types it is used with.
    pub generics: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Program {
    pub records: Vec<Record>,
    pub funcs: Vec<Func>,
    pub externs: Vec<Extern>,
    pub main: Vec<Stmt>,
    /// Modules' `name := $ value` lines, named `module.name`; the checker puts them first in `main`.
    pub module_consts: Vec<Stmt>,
    /// Where each imported module starts in the source: first line and path.
    pub sections: Vec<(u32, String)>,
    /// From each of these lines on, faults name the second: what an inline block was translated from.
    pub inlined: Vec<(u32, u32)>,
    /// A translation of machine code: its `+`, `-` and `*` wrap around, as the machine's do.
    pub wrapping: bool,
}

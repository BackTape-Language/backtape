//! What the parser makes of Rust. Every expression has an id so the type checker can note what it
//! found there, and a line for the messages a translated program stops with.

// The tree and the types keep more than the translator reads so far.
#![allow(dead_code)]

use crate::lexer::Token;

pub type Id = u32;

#[derive(Clone, Debug)]
pub struct Path {
    pub segs: Vec<Seg>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub name: String,
    /// Generic arguments, written `Vec<i32>` or turbofish `collect::<Vec<_>>`.
    pub args: Vec<Type>,
}

impl Path {
    pub fn one(name: &str, line: u32) -> Path {
        Path { segs: vec![Seg { name: name.into(), args: vec![] }], line }
    }
    pub fn text(&self) -> String {
        self.segs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::")
    }
    pub fn last(&self) -> &str {
        &self.segs.last().unwrap().name
    }
}

#[derive(Clone, Debug)]
pub enum Type {
    Path(Path),
    Ref(Box<Type>, bool),
    Tuple(Vec<Type>),
    Array(Box<Type>, Box<Expr>),
    Slice(Box<Type>),
    Fn(Vec<Type>, Box<Type>),
    /// `impl Fn(A) -> B` in argument position is a closure type; other `impl` is refused.
    ImplFn(Vec<Type>, Box<Type>),
    Never,
    Infer,
}

#[derive(Clone, Debug)]
pub struct Generics {
    /// Type parameters with the trait bounds written for them (inline and in `where`).
    pub params: Vec<(String, Vec<Path>)>,
}

impl Generics {
    pub fn none() -> Generics {
        Generics { params: vec![] }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub line: u32,
    pub public: bool,
    pub attrs: Vec<Attr>,
    pub kind: ItemKind,
}

#[derive(Clone, Debug)]
pub struct Attr {
    /// `derive`, `cfg`, `test`, ... and the words inside its parentheses.
    pub name: String,
    pub args: Vec<String>,
    pub tokens: Vec<Token>,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Impl(ImplDecl),
    Trait(TraitDecl),
    Const { name: String, ty: Type, value: Expr },
    Mod { name: String, items: Vec<Item> },
    Use(Vec<UseEntry>),
    TypeAlias { name: String, generics: Generics, ty: Type },
    MacroRules { name: String, rules: Vec<(Vec<Token>, Vec<Token>)> },
}

#[derive(Clone, Debug)]
pub struct UseEntry {
    /// The path imported, and the name it is known by here (`*` for a glob).
    pub path: Vec<String>,
    pub alias: String,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub generics: Generics,
    pub receiver: Option<Receiver>,
    pub params: Vec<(Pat, Type)>,
    pub ret: Option<Type>,
    pub body: Option<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Receiver {
    Value,
    Ref,
    RefMut,
}

#[derive(Clone, Debug)]
pub struct StructDecl {
    pub name: String,
    pub generics: Generics,
    pub fields: Fields,
}

#[derive(Clone, Debug)]
pub enum Fields {
    Unit,
    Tuple(Vec<Type>),
    Named(Vec<(String, Type)>),
}

#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub generics: Generics,
    pub variants: Vec<(String, Fields, Option<Expr>)>,
}

#[derive(Clone, Debug)]
pub struct ImplDecl {
    pub generics: Generics,
    pub trait_path: Option<Path>,
    pub target: Type,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct TraitDecl {
    pub name: String,
    pub generics: Generics,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// The value of the block, when it ends without a semicolon.
    pub tail: Option<Box<Expr>>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let { pat: Pat, ty: Option<Type>, init: Option<Expr>, other: Option<Block>, line: u32 },
    Expr(Expr),
    Item(Item),
}

#[derive(Clone, Debug)]
pub struct Pat {
    pub kind: PatKind,
    pub line: u32,
    pub id: Id,
}

#[derive(Clone, Debug)]
pub enum PatKind {
    Wild,
    Bind { name: String, by_ref: bool, mutable: bool, sub: Option<Box<Pat>> },
    Lit(Box<Expr>),
    Range(Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Tuple(Vec<Pat>),
    TupleStruct(Path, Vec<Pat>),
    Struct(Path, Vec<(String, Pat)>, bool),
    Path(Path),
    Ref(Box<Pat>),
    Or(Vec<Pat>),
    Slice(Vec<Pat>),
    /// `..` inside a tuple or slice pattern.
    Rest,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: u32,
    pub id: Id,
}

#[derive(Clone, Debug)]
pub enum Lit {
    Int(String, String),
    Float(String, String),
    Str(String),
    Char(char),
    Byte(u8),
    Bool(bool),
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Lit(Lit),
    Path(Path),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    /// `a += b`; the operator is the arithmetic one (`+`).
    AssignOp(&'static str, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Method { recv: Box<Expr>, name: String, turbofish: Vec<Type>, args: Vec<Expr> },
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    Repeat(Box<Expr>, Box<Expr>),
    Struct { path: Path, fields: Vec<(String, Expr)>, base: Option<Box<Expr>> },
    Range(Option<Box<Expr>>, Option<Box<Expr>>, bool),
    Block(Block, Option<String>),
    If(Box<Expr>, Block, Option<Box<Expr>>),
    /// `let PAT = EXPR` as a condition of `if` or `while`.
    Let(Pat, Box<Expr>),
    While(Box<Expr>, Block, Option<String>),
    Loop(Block, Option<String>),
    For(Pat, Box<Expr>, Block, Option<String>),
    Match(Box<Expr>, Vec<Arm>),
    Closure { params: Vec<(Pat, Option<Type>)>, ret: Option<Type>, body: Box<Expr> },
    Ref(Box<Expr>, bool),
    Deref(Box<Expr>),
    Cast(Box<Expr>, Type),
    Try(Box<Expr>),
    Return(Option<Box<Expr>>),
    Break(Option<String>, Option<Box<Expr>>),
    Continue(Option<String>),
    /// A macro the translator knows, with its arguments parsed as expressions.
    Macro(String, Vec<Expr>),
}

pub struct File {
    pub items: Vec<Item>,
}

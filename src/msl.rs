//! `gpu each` bodies as shader source: Metal for running, WGSL for `bt shader`.
//! Only whole-number arithmetic that cannot fail is translated; anything else stays on the CPU,
//! and `Err` says why. A loop that goes to the GPU wraps on overflow, on the CPU too, so that both
//! give the same numbers.

use crate::ast::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Lang {
    Metal,
    Wgsl,
    /// Postfix words for `kernel.rs`: the same checks, the form a Vulkan helper reads.
    Ops,
}

struct Gen<'a> {
    var: &'a str,
    captured: &'a [(String, Ty)],
    lang: Lang,
    /// The first thing that kept the loop off the GPU.
    why: std::cell::RefCell<String>,
}

fn show(t: &Ty) -> &'static str {
    match t {
        Ty::Int => "int",
        Ty::Float => "float",
        Ty::Bool => "bool",
        Ty::Str => "str",
        Ty::List(_) => "a list",
        Ty::Map(..) => "a map",
        _ => "this type",
    }
}

const POWER: &str = "it uses ** or pow: the GPU only has min, max and abs";

impl Gen<'_> {
    fn no<T>(&self, reason: impl Into<String>) -> Option<T> {
        let mut why = self.why.borrow_mut();
        if why.is_empty() {
            *why = reason.into();
        }
        None
    }

    fn run(&self, body: &Expr) -> Result<String, String> {
        self.expr(body).ok_or_else(|| self.why.take())
    }

    fn expr(&self, e: &Expr) -> Option<String> {
        Some(match &e.kind {
            ExprKind::Int(v) => match self.lang {
                Lang::Metal if *v == i64::MIN => "(-9223372036854775807L - 1L)".into(),
                Lang::Metal => format!("{v}L"),
                Lang::Ops => format!("int:{v}"),
                Lang::Wgsl => match i32::try_from(*v) {
                    Ok(v) => format!("{v}i"),
                    Err(_) => return self.no(format!("the number {v} does not fit in the 32 bits a WGSL shader has")),
                },
            },
            ExprKind::Var(n) if n == self.var => "item".into(),
            ExprKind::Var(n) => {
                let Some(i) = self.captured.iter().position(|(c, t)| c == n && *t == Ty::Int) else {
                    let ty = self.captured.iter().find(|c| c.0 == *n).map_or("this", |c| show(&c.1));
                    return self.no(format!("'{n}' is {ty}: only int values can be passed to the GPU"));
                };
                if self.lang == Lang::Ops { format!("cap:{i}") } else { format!("captured[{i}]") }
            }
            ExprKind::Unary(op, x) => {
                let x = self.expr(x)?;
                match (op, self.lang == Lang::Ops) {
                    (UnOp::Neg, false) => format!("(-{x})"),
                    (UnOp::BitNot, false) => format!("(~{x})"),
                    (UnOp::Not, false) => format!("(!{x})"),
                    (UnOp::Neg, true) => format!("{x} neg"),
                    (UnOp::BitNot, true) => format!("{x} bitnot"),
                    (UnOp::Not, true) => format!("{x} not"),
                }
            }
            ExprKind::Binary(op, a, b) => {
                use BinOp::*;
                if a.ty != Ty::Int && a.ty != Ty::Bool {
                    return self.no(format!("it works on {} values: the GPU only does whole numbers, and floats here are 64 bits wide where the GPU has 32", show(&a.ty)));
                }
                // Division by a value that might be zero or -1 cannot report an error from a shader.
                if matches!(op, Div | Rem) && !matches!(b.kind, ExprKind::Int(c) if c != 0 && c != -1) {
                    return self.no("a division by anything but a constant (other than 0 and -1) could fail, and a shader cannot report that");
                }
                if matches!(op, Shl | Shr) && !matches!(b.kind, ExprKind::Int(0..=31)) {
                    return self.no("a shift needs a constant from 0 to 31");
                }
                if *op == Pow {
                    return self.no(POWER);
                }
                let (x, mut y) = (self.expr(a)?, self.expr(b)?);
                if matches!(op, Shl | Shr) && self.lang == Lang::Wgsl {
                    y = format!("u32({y})");
                }
                let sym = match op {
                    Add => "+",
                    Sub => "-",
                    Mul => "*",
                    Div => "/",
                    Rem => "%",
                    And => "&&",
                    Or => "||",
                    BitAnd => "&",
                    BitOr => "|",
                    BitXor => "^",
                    Shl => "<<",
                    Shr => ">>",
                    Eq => "==",
                    Ne => "!=",
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    Ge => ">=",
                    Pow => unreachable!("refused above"),
                };
                if self.lang == Lang::Ops {
                    let word = match op {
                        Add => "add",
                        Sub => "sub",
                        Mul => "mul",
                        Div => "div",
                        Rem => "rem",
                        And => "and",
                        Or => "or",
                        BitAnd => "bitand",
                        BitOr => "bitor",
                        BitXor => "bitxor",
                        Shl => "shl",
                        Shr => "shr",
                        Eq => "eq",
                        Ne => "ne",
                        Lt => "lt",
                        Le => "le",
                        Gt => "gt",
                        Ge => "ge",
                        Pow => unreachable!("refused above"),
                    };
                    return Some(format!("{x} {y} {word}"));
                }
                format!("({x} {sym} {y})")
            }
            ExprKind::If(cond, then, Some(other)) => {
                let one = |b: &[Stmt]| match b {
                    [Stmt::Expr(e)] if e.ty == Ty::Int => self.expr(e),
                    _ => self.no("an 'if' on the GPU needs one int value in each branch"),
                };
                let (c, a, b) = (self.expr(cond)?, one(then)?, one(other)?);
                match self.lang {
                    Lang::Metal => format!("({c} ? {a} : {b})"),
                    Lang::Wgsl => format!("select({b}, {a}, {c})"),
                    Lang::Ops => format!("{c} {a} {b} select"),
                }
            }
            ExprKind::Call(name, args) if matches!(name.as_str(), "min" | "max" | "abs") => {
                let parts: Option<Vec<String>> = args.iter().map(|a| (a.ty == Ty::Int).then(|| self.expr(a))?).collect();
                let Some(parts) = parts else {
                    return self.no(format!("'{name}' is only done on the GPU for int values"));
                };
                if parts.len() != if name == "abs" { 1 } else { 2 } {
                    return self.no(format!("'{name}' is given the wrong number of values"));
                }
                if self.lang == Lang::Ops { format!("{} {name}", parts.join(" ")) } else { format!("{name}({})", parts.join(", ")) }
            }
            ExprKind::Call(name, _) if name.strip_prefix(BUILT_IN).unwrap_or(name) == "pow" => return self.no(POWER),
            ExprKind::Call(name, _) => return self.no(format!("it calls '{name}': the GPU only has min, max and abs")),
            ExprKind::Float(_) => return self.no("it uses a float: floats here are 64 bits wide and the GPU has 32, so the answers would differ"),
            ExprKind::Match(_, arms, _) if arms.is_empty() => return self.no("its body is a block of statements: the GPU does one expression"),
            _ => return self.no("this kind of expression is not translated to the GPU"),
        })
    }
}

/// The reason a loop has to run on the CPU, when the type of what it reads or makes is the cause.
fn types(elem: Option<&Ty>, body: &Expr) -> Result<(), String> {
    if let Some(elem) = elem
        && *elem != Ty::Int
    {
        return Err(format!(
            "it reads {} values: only int lists go to the GPU, because floats here are 64 bits wide and the GPU has 32, so the answers would differ",
            show(elem)
        ));
    }
    if body.ty != Ty::Int {
        return Err(format!("it makes {} values: only int results come back from the GPU", show(&body.ty)));
    }
    Ok(())
}

/// A Metal kernel named `bt`, or the reason this body has to run on the CPU.
pub fn kernel(body: &Expr, var: &str, elem: &Ty, from_list: bool, captured: &[(String, Ty)]) -> Result<String, String> {
    types(Some(elem), body)?;
    let expr = Gen { var, captured, lang: Lang::Metal, why: Default::default() }.run(body)?;
    let item = if from_list { "input[id]" } else { "input[0] + long(id)" };
    Ok(format!(
        "#include <metal_stdlib>\nusing namespace metal;\nkernel void bt(device long* output [[buffer(0)]], device const long* input [[buffer(1)]], device const long* captured [[buffer(2)]], uint id [[thread_position_in_grid]]) {{\n    long item = {item};\n    output[id] = {expr};\n}}\n"
    ))
}

/// A WGSL compute shader. WGSL has no 64-bit integers, so values are 32-bit.
pub fn wgsl(body: &Expr, var: &str, elem: Option<&Ty>, captured: &[(String, Ty)]) -> Result<String, String> {
    types(elem, body)?;
    let expr = Gen { var, captured, lang: Lang::Wgsl, why: Default::default() }.run(body)?;
    Ok(format!(
        "@group(0) @binding(0) var<storage, read_write> output: array<i32>;\n@group(0) @binding(1) var<storage, read> input: array<i32>;\n@group(0) @binding(2) var<storage, read> captured: array<i32>;\n\n@compute @workgroup_size(64)\nfn bt(@builtin(global_invocation_id) id: vec3<u32>) {{\n    if (id.x >= arrayLength(&output)) {{ return; }}\n    let item = input[id.x];\n    output[id.x] = {expr};\n}}\n"
    ))
}

/// The kernel for a Vulkan helper, or the reason this body has to run on the CPU. A `gpu each` over a range
/// has no list to read: its first item is the start.
pub fn kernel_ops(body: &Expr, var: &str, elem: Option<&Ty>, from_list: bool, captured: &[(String, Ty)]) -> Result<crate::kernel::Kernel, String> {
    types(elem, body)?;
    let text = Gen { var, captured, lang: Lang::Ops, why: Default::default() }.run(body)?;
    crate::kernel::Kernel::from_text(&text, captured.len(), from_list)
}

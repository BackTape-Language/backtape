//! `gpu each` bodies as shader source: Metal for running, WGSL for `bt shader`.
//! Only whole-number arithmetic that cannot fail is translated; anything else stays on the CPU.

use crate::ast::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Lang {
    Metal,
    Wgsl,
}

struct Gen<'a> {
    var: &'a str,
    captured: &'a [(String, Ty)],
    lang: Lang,
}

impl Gen<'_> {
    fn expr(&self, e: &Expr) -> Option<String> {
        Some(match &e.kind {
            ExprKind::Int(v) => match self.lang {
                Lang::Metal if *v == i64::MIN => "(-9223372036854775807L - 1L)".into(),
                Lang::Metal => format!("{v}L"),
                Lang::Wgsl => format!("{}i", i32::try_from(*v).ok()?),
            },
            ExprKind::Var(n) if n == self.var => "item".into(),
            ExprKind::Var(n) => {
                let i = self.captured.iter().position(|(c, t)| c == n && *t == Ty::Int)?;
                format!("captured[{i}]")
            }
            ExprKind::Unary(op, x) => {
                let x = self.expr(x)?;
                match op {
                    UnOp::Neg => format!("(-{x})"),
                    UnOp::BitNot => format!("(~{x})"),
                    UnOp::Not => format!("(!{x})"),
                }
            }
            ExprKind::Binary(op, a, b) => {
                use BinOp::*;
                if a.ty != Ty::Int && a.ty != Ty::Bool {
                    return None;
                }
                // Division by a value that might be zero or -1 cannot report an error from a shader.
                if matches!(op, Div | Rem) && !matches!(b.kind, ExprKind::Int(c) if c != 0 && c != -1) {
                    return None;
                }
                if matches!(op, Shl | Shr) && !matches!(b.kind, ExprKind::Int(0..=31)) {
                    return None;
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
                };
                format!("({x} {sym} {y})")
            }
            ExprKind::If(cond, then, Some(other)) => {
                let one = |b: &[Stmt]| match b {
                    [Stmt::Expr(e)] if e.ty == Ty::Int => self.expr(e),
                    _ => None,
                };
                let (c, a, b) = (self.expr(cond)?, one(then)?, one(other)?);
                match self.lang {
                    Lang::Metal => format!("({c} ? {a} : {b})"),
                    Lang::Wgsl => format!("select({b}, {a}, {c})"),
                }
            }
            ExprKind::Call(name, args) if matches!(name.as_str(), "min" | "max" | "abs") => {
                let parts: Option<Vec<String>> = args.iter().map(|a| (a.ty == Ty::Int).then(|| self.expr(a))?).collect();
                let parts = parts?;
                if parts.len() != if name == "abs" { 1 } else { 2 } {
                    return None;
                }
                format!("{name}({})", parts.join(", "))
            }
            _ => return None,
        })
    }
}

/// A Metal kernel named `bt`, or `None` when this body has to run on the CPU.
pub fn kernel(body: &Expr, var: &str, elem: &Ty, from_list: bool, captured: &[(String, Ty)]) -> Option<String> {
    if *elem != Ty::Int || body.ty != Ty::Int {
        return None;
    }
    let expr = Gen { var, captured, lang: Lang::Metal }.expr(body)?;
    let item = if from_list { "input[id]" } else { "input[0] + long(id)" };
    Some(format!(
        "#include <metal_stdlib>\nusing namespace metal;\nkernel void bt(device long* output [[buffer(0)]], device const long* input [[buffer(1)]], device const long* captured [[buffer(2)]], uint id [[thread_position_in_grid]]) {{\n    long item = {item};\n    output[id] = {expr};\n}}\n"
    ))
}

/// A WGSL compute shader. WGSL has no 64-bit integers, so values are 32-bit.
pub fn wgsl(body: &Expr, var: &str, captured: &[(String, Ty)]) -> Option<String> {
    if body.ty != Ty::Int {
        return None;
    }
    let expr = Gen { var, captured, lang: Lang::Wgsl }.expr(body)?;
    Some(format!(
        "@group(0) @binding(0) var<storage, read_write> output: array<i32>;\n@group(0) @binding(1) var<storage, read> input: array<i32>;\n@group(0) @binding(2) var<storage, read> captured: array<i32>;\n\n@compute @workgroup_size(64)\nfn bt(@builtin(global_invocation_id) id: vec3<u32>) {{\n    if (id.x >= arrayLength(&output)) {{ return; }}\n    let item = input[id.x];\n    output[id.x] = {expr};\n}}\n"
    ))
}

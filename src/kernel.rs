//! The kernel a `gpu each` body becomes for a Vulkan helper: a postfix list of operations on a stack of
//! values, written as bytes. The compiler makes it (`msl::kernel_ops`, from the same checked expression that
//! gives the Metal and WGSL text, so the three cannot disagree about what is allowed); `spirv.rs` reads it.
//!
//! Bytes, little-endian: `BTK1`, the number of captured ints (u16), whether the item comes from a list
//! (u8), the number of operations (u32), then each operation as a u16 code, followed by a u16 for
//! `Captured` or an i64 for `Const`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bin {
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
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

const BINS: [(Bin, &str); 18] = [
    (Bin::Add, "add"),
    (Bin::Sub, "sub"),
    (Bin::Mul, "mul"),
    (Bin::Div, "div"),
    (Bin::Rem, "rem"),
    (Bin::And, "and"),
    (Bin::Or, "or"),
    (Bin::BitAnd, "bitand"),
    (Bin::BitOr, "bitor"),
    (Bin::BitXor, "bitxor"),
    (Bin::Shl, "shl"),
    (Bin::Shr, "shr"),
    (Bin::Eq, "eq"),
    (Bin::Ne, "ne"),
    (Bin::Lt, "lt"),
    (Bin::Le, "le"),
    (Bin::Gt, "gt"),
    (Bin::Ge, "ge"),
];

/// The first code of the binary operations; the rest follow in the order of `BINS`.
const FIRST_BIN: u16 = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Item,
    Captured(u16),
    Const(i64),
    Neg,
    BitNot,
    Not,
    /// Pops the value for false, then for true, then the condition.
    Select,
    Min,
    Max,
    Abs,
    Bin(Bin),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    pub captured: u16,
    pub from_list: bool,
    pub ops: Vec<Op>,
}

impl Kernel {
    /// From the postfix text `msl.rs` writes: words such as `item`, `cap:2`, `int:-5`, `add`, `select`.
    pub fn from_text(text: &str, captured: usize, from_list: bool) -> Result<Kernel, String> {
        let captured = u16::try_from(captured).map_err(|_| "a loop that reads more than 65535 values stays on the CPU".to_string())?;
        let mut ops = Vec::new();
        for word in text.split_whitespace() {
            ops.push(match word {
                "item" => Op::Item,
                "neg" => Op::Neg,
                "bitnot" => Op::BitNot,
                "not" => Op::Not,
                "select" => Op::Select,
                "min" => Op::Min,
                "max" => Op::Max,
                "abs" => Op::Abs,
                _ => {
                    if let Some(i) = word.strip_prefix("cap:") {
                        Op::Captured(i.parse().map_err(|_| format!("bad kernel word '{word}'"))?)
                    } else if let Some(v) = word.strip_prefix("int:") {
                        Op::Const(v.parse().map_err(|_| format!("bad kernel word '{word}'"))?)
                    } else if let Some((b, _)) = BINS.iter().find(|b| b.1 == word) {
                        Op::Bin(*b)
                    } else {
                        return Err(format!("bad kernel word '{word}'"));
                    }
                }
            });
        }
        Ok(Kernel { captured, from_list, ops })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = b"BTK1".to_vec();
        out.extend_from_slice(&self.captured.to_le_bytes());
        out.push(self.from_list as u8);
        out.extend_from_slice(&(self.ops.len() as u32).to_le_bytes());
        for op in &self.ops {
            let code: u16 = match op {
                Op::Item => 0,
                Op::Captured(_) => 1,
                Op::Const(_) => 2,
                Op::Neg => 3,
                Op::BitNot => 4,
                Op::Not => 5,
                Op::Select => 6,
                Op::Min => 7,
                Op::Max => 8,
                Op::Abs => 9,
                Op::Bin(b) => FIRST_BIN + BINS.iter().position(|x| x.0 == *b).unwrap_or(0) as u16,
            };
            out.extend_from_slice(&code.to_le_bytes());
            match op {
                Op::Captured(i) => out.extend_from_slice(&i.to_le_bytes()),
                Op::Const(v) => out.extend_from_slice(&v.to_le_bytes()),
                _ => {}
            }
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Kernel, String> {
        let bad = || "the kernel is damaged".to_string();
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let part = bytes.get(at..at + n).ok_or_else(bad)?;
            at += n;
            Ok(part)
        };
        if take(4)? != b"BTK1" {
            return Err("this is not a BackTape kernel".into());
        }
        let captured = u16::from_le_bytes(take(2)?.try_into().map_err(|_| bad())?);
        let from_list = take(1)?[0] != 0;
        let count = u32::from_le_bytes(take(4)?.try_into().map_err(|_| bad())?) as usize;
        let mut ops = Vec::new();
        for _ in 0..count {
            let code = u16::from_le_bytes(take(2)?.try_into().map_err(|_| bad())?);
            ops.push(match code {
                0 => Op::Item,
                1 => Op::Captured(u16::from_le_bytes(take(2)?.try_into().map_err(|_| bad())?)),
                2 => Op::Const(i64::from_le_bytes(take(8)?.try_into().map_err(|_| bad())?)),
                3 => Op::Neg,
                4 => Op::BitNot,
                5 => Op::Not,
                6 => Op::Select,
                7 => Op::Min,
                8 => Op::Max,
                9 => Op::Abs,
                c if c >= FIRST_BIN && ((c - FIRST_BIN) as usize) < BINS.len() => Op::Bin(BINS[(c - FIRST_BIN) as usize].0),
                _ => return Err(bad()),
            });
        }
        if at != bytes.len() {
            return Err(bad());
        }
        Ok(Kernel { captured, from_list, ops })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_survives_its_bytes() {
        assert!(Kernel::from_text("item frob", 0, false).unwrap_err().contains("bad kernel word"));
        let k = Kernel::from_text("item cap:1 int:-9223372036854775808 add item int:3 gt item item select abs", 2, true).unwrap();
        assert_eq!(Kernel::decode(&k.encode()).unwrap(), k);
        assert!(Kernel::decode(&k.encode()[..10]).is_err());
        assert!(Kernel::decode(b"nope").is_err());
    }
}

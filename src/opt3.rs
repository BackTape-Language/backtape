//! `-O3`: passes that cost more compile time and only pay off in a program that runs a lot. None of
//! them may change a result, a stop message, or the line a stop message names.

use crate::ir::*;

pub fn run(m: &mut Module) {
    for f in &mut m.funcs {
        strength(f);
    }
}

/// Multiplication by a constant and division by a power of two, as shifts and adds. Every rewrite
/// gives the same value for every input, including the smallest and the largest int.
pub fn strength(f: &mut Func) {
    let mut next = f.nvregs;
    for block in &mut f.blocks {
        let mut out = Vec::with_capacity(block.insts.len());
        for inst in std::mem::take(&mut block.insts) {
            let reduced = match inst {
                Inst::Bin(k, d, a, Op::C(c)) => reduce(&mut next, &mut out, k, d, a, c),
                _ => false,
            };
            if !reduced {
                out.push(inst);
            }
        }
        block.insts = out;
    }
    f.nvregs = next;
}

/// Pushes the cheaper form of `d = a <k> c` and says so, or leaves `out` alone.
fn reduce(next: &mut u32, out: &mut Vec<Inst>, k: BinK, d: V, a: Op, c: i64) -> bool {
    use BinK::*;
    let mut fresh = || {
        *next += 1;
        *next - 1
    };
    let log = |n: i64| n.trailing_zeros() as i64;
    let power = |n: i64| n > 1 && (n as u64).is_power_of_two();
    match k {
        Mul if c == 0 => out.push(Inst::Mov(d, Op::C(0))),
        // 2^k + 1 and 2^k - 1: one shift and one add or subtract. Wrapping, like the multiply.
        Mul if c > 2 && power(c - 1) => {
            let t = fresh();
            out.push(Inst::Bin(Shl, t, a, Op::C(log(c - 1))));
            out.push(Inst::Bin(Add, d, Op::V(t), a));
        }
        Mul if c > 2 && (c as u64 + 1).is_power_of_two() => {
            let t = fresh();
            out.push(Inst::Bin(Shl, t, a, Op::C(log(c + 1))));
            out.push(Inst::Bin(Sub, d, Op::V(t), a));
        }
        SDiv if c == 1 => out.push(Inst::Mov(d, a)),
        SRem if c == 1 => out.push(Inst::Mov(d, Op::C(0))),
        // A negative number rounds towards zero, so it gets 2^k - 1 added before the shift.
        SDiv | SRem if power(c) => {
            let n = log(c);
            let (sign, bias, sum) = (fresh(), fresh(), fresh());
            out.push(Inst::Bin(Sar, sign, a, Op::C(63)));
            out.push(Inst::Bin(Shr, bias, Op::V(sign), Op::C(64 - n)));
            out.push(Inst::Bin(Add, sum, a, Op::V(bias)));
            if k == SDiv {
                out.push(Inst::Bin(Sar, d, Op::V(sum), Op::C(n)));
            } else {
                let kept = fresh();
                out.push(Inst::Bin(And, kept, Op::V(sum), Op::C(-c)));
                out.push(Inst::Bin(Sub, d, a, Op::V(kept)));
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn value(env: &HashMap<V, i64>, op: Op) -> i64 {
        match op {
            Op::C(c) => c,
            Op::V(v) => env[&v],
        }
    }

    fn run_insts(insts: &[Inst], x: i64) -> i64 {
        let mut env = HashMap::from([(0, x)]);
        for i in insts {
            match i {
                Inst::Mov(d, a) => drop(env.insert(*d, value(&env, *a))),
                Inst::Bin(k, d, a, b) => {
                    let r = k.eval(value(&env, *a), value(&env, *b)).expect("no fault");
                    env.insert(*d, r);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        env[&99]
    }

    const EDGES: [i64; 17] = [i64::MIN, i64::MIN + 1, -1000, -9, -8, -7, -3, -2, -1, 0, 1, 2, 3, 7, 1000, i64::MAX - 1, i64::MAX];

    fn check(k: BinK, c: i64, expect: impl Fn(i64) -> i64) {
        let mut out = Vec::new();
        let mut next = 1;
        assert!(reduce(&mut next, &mut out, k, 99, Op::V(0), c), "{k:?} by {c} should reduce");
        for x in EDGES.into_iter().chain((-70..70).map(|n| n * 7919)) {
            assert_eq!(run_insts(&out, x), expect(x), "{x} {k:?} {c}");
        }
    }

    #[test]
    fn multiplying_by_a_constant_gives_the_same_product() {
        for c in [0, 3, 5, 7, 9, 15, 17, 31, 1025, (1 << 62) + 1, i64::MAX] {
            check(BinK::Mul, c, |x| x.wrapping_mul(c));
        }
    }

    #[test]
    fn dividing_by_a_power_of_two_rounds_towards_zero_for_negatives_too() {
        for c in [1, 2, 4, 8, 1024, 1 << 40, 1 << 62] {
            check(BinK::SDiv, c, |x| x / c);
            check(BinK::SRem, c, |x| x % c);
        }
    }

    #[test]
    fn what_it_cannot_help_is_left_alone() {
        let mut out = Vec::new();
        for (k, c) in [(BinK::Mul, 6), (BinK::Mul, 1), (BinK::SDiv, 10), (BinK::SDiv, -4), (BinK::SRem, 0), (BinK::Mul, i64::MIN)] {
            assert!(!reduce(&mut 1, &mut out, k, 99, Op::V(0), c), "{k:?} {c}");
        }
        assert!(out.is_empty());
    }
}

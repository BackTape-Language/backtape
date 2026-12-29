//! Hyper-O (`bt build --hypo PARTS`): which of its parts were chosen, and how a built file remembers it.
//! The passes themselves are only in the `bt` that `bt feature add hypo` installs.

use std::fmt;

/// Bit 0 is part 1, bit 1 part 2, and so on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Parts(pub u8);

/// Part 1 first. `learn` and `search` were measured and gained too little for 2.2, so no message offers them.
const NAMES: [&str; 8] = ["deep", "learn", "search", "simd", "threads", "memo", "ahead", "cpu"];

impl Parts {
    pub const NONE: Parts = Parts(0);
    /// What this version has.
    pub const READY: Parts = Parts(Self::DEEP | Self::SIMD | Self::THREADS | Self::MEMO | Self::AHEAD | Self::CPU);
    #[cfg_attr(not(feature = "hypo"), allow(dead_code))]
    pub const DEEP: u8 = 1;
    #[cfg_attr(not(feature = "hypo"), allow(dead_code))]
    pub const SIMD: u8 = 1 << 3;
    #[cfg_attr(not(feature = "hypo"), allow(dead_code))]
    pub const THREADS: u8 = 1 << 4;
    #[cfg_attr(not(feature = "hypo"), allow(dead_code))]
    pub const MEMO: u8 = 1 << 5;
    #[cfg_attr(not(feature = "hypo"), allow(dead_code))]
    pub const AHEAD: u8 = 1 << 6;
    pub const CPU: u8 = 1 << 7;
}

impl fmt::Display for Parts {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let numbers: Vec<String> = (0..8).filter(|b| self.0 >> b & 1 != 0).map(|b| (b + 1).to_string()).collect();
        f.write_str(&numbers.join("+"))
    }
}

pub const NEEDS_CHOICE: &str = "--hypo needs a choice: all, or parts by number or name, such as 1 or 1+4: \
1 deep, 4 simd, 5 threads, 6 memo, 7 ahead, 8 cpu";

/// Why this `bt` cannot do it.
pub fn not_installed() -> &'static str {
    crate::feature::withheld(crate::feature::HYPO).unwrap_or("Hyper-O is an optional feature: run `bt feature add hypo` to install it")
}

/// `1`, `simd`, `2+3`, `1&3` or `all`, in any order.
pub fn parse_any(text: &str) -> Result<Parts, String> {
    if text == "all" {
        return Ok(Parts::READY);
    }
    let mut bits = 0;
    for part in text.split(['+', '&']) {
        let part = part.trim();
        let at = (0..8).find(|n| part == NAMES[*n] || part == (n + 1).to_string()).ok_or(NEEDS_CHOICE)?;
        bits |= 1 << at;
    }
    Ok(Parts(bits))
}

/// Refuses parts that this version does not have.
pub fn ready(parts: Parts) -> Result<Parts, String> {
    let missing = Parts(parts.0 & !Parts::READY.0);
    if missing == Parts::NONE {
        // What `cpu` makes faster are the loops of `simd`.
        return Ok(if parts.0 & Parts::CPU != 0 { Parts(parts.0 | Parts::SIMD) } else { parts });
    }
    let word = if missing.0.count_ones() == 1 { "part" } else { "parts" };
    Err(format!("this version of Hyper-O does not have {word} {missing} yet; it has {}", Parts::READY))
}

const MARK: &[u8; 12] = b"\0\xB7BACKTAPE\x05\0";

/// The bytes to add to a program's constants; none for a normal build. They stay out of the
/// `btb::Marker`, because an older `bt` would take a new kind of level there for damage.
pub fn record(parts: Parts) -> Vec<u8> {
    if parts == Parts::NONE { Vec::new() } else { [&MARK[..], &[parts.0]].concat() }
}

/// In the constants of a program that ran while it was built.
pub const AHEAD: &[u8; 12] = b"\0\xB7BACKTAPE\x06\0";

pub fn ran_ahead(file: &[u8]) -> bool {
    recorded(file).0 & Parts::AHEAD != 0 && file.windows(AHEAD.len()).any(|w| w == AHEAD)
}

/// The parts a file was built with.
pub fn recorded(file: &[u8]) -> Parts {
    if crate::btb::is_btb(file) {
        return crate::btb::decode(file).map_or(Parts::NONE, |b| find(&b.module.data));
    }
    find(file)
}

fn find(data: &[u8]) -> Parts {
    let after = data.windows(MARK.len()).rposition(|w| w == MARK).and_then(|at| data.get(at + MARK.len()));
    match after {
        Some(&bits) => Parts(bits),
        None => Parts::NONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_read_in_any_order() {
        for (text, bits) in [("1", 1), ("2", 2), ("3", 4), ("1+2", 3), ("2+1", 3), ("1&3", 5), ("1 & 3", 5), ("3+2+1", 7), ("1+1", 1), ("simd", 8), ("deep+4", 9), ("cpu+threads", 144)] {
            assert_eq!(parse_any(text).unwrap().0, bits, "{text}");
        }
        for text in ["", "0", "9", "12", "1+", "+", "ALL?", "a.bt"] {
            assert!(parse_any(text).is_err(), "{text}");
        }
    }

    #[test]
    fn all_means_what_this_version_has() {
        assert_eq!(parse_any("all").and_then(ready).unwrap(), Parts::READY);
        assert_eq!(ready(Parts(2)).unwrap_err(), "this version of Hyper-O does not have part 2 yet; it has 1+4+5+6+7+8");
        assert_eq!(ready(Parts(7)).unwrap_err(), "this version of Hyper-O does not have parts 2+3 yet; it has 1+4+5+6+7+8");
        assert_eq!(ready(Parts(Parts::CPU)).unwrap(), Parts(Parts::CPU | Parts::SIMD));
    }

    #[test]
    fn a_record_is_found_again() {
        let mut file = b"code".to_vec();
        file.extend(record(Parts(1)));
        assert_eq!(recorded(&file), Parts(1));
        assert_eq!(recorded(b"code"), Parts::NONE);
        assert_eq!(record(Parts::NONE), b"");
    }
}

//! Hyper-O (`bt build --hypo PARTS`): which of its parts were chosen, and how a built file remembers it.
//! The passes themselves are only in the `bt` that `bt feature add hypo` installs.

use std::fmt;

/// Bit 0 is part 1 (deeper optimiser), bit 1 part 2 (learn from a run), bit 2 part 3 (search).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Parts(pub u8);

impl Parts {
    pub const NONE: Parts = Parts(0);
    /// What this version has.
    pub const READY: Parts = Parts(1);
}

impl fmt::Display for Parts {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let names: Vec<&str> = [(1, "1"), (2, "2"), (4, "3")].iter().filter(|p| self.0 & p.0 != 0).map(|p| p.1).collect();
        f.write_str(&names.join("+"))
    }
}

pub const NEEDS_CHOICE: &str = "--hypo needs a choice: 1, 2, 3, several such as 1+2, or all";

pub const NOT_INSTALLED: &str = "Hyper-O is an optional feature: run `bt feature add hypo` to install it";

/// `1`, `2+3`, `1&3` or `all`, in any order.
pub fn parse_any(text: &str) -> Result<Parts, String> {
    if text == "all" {
        return Ok(Parts::READY);
    }
    let mut bits = 0;
    for part in text.split(['+', '&']) {
        bits |= match part.trim() {
            "1" => 1,
            "2" => 2,
            "3" => 4,
            _ => return Err(NEEDS_CHOICE.into()),
        };
    }
    Ok(Parts(bits))
}

/// Refuses parts that this version does not have.
pub fn ready(parts: Parts) -> Result<Parts, String> {
    let missing = Parts(parts.0 & !Parts::READY.0);
    if missing == Parts::NONE {
        return Ok(parts);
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
        Some(&bits @ 1..=7) => Parts(bits),
        _ => Parts::NONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_read_in_any_order() {
        for (text, bits) in [("1", 1), ("2", 2), ("3", 4), ("1+2", 3), ("2+1", 3), ("1&3", 5), ("1 & 3", 5), ("3+2+1", 7), ("1+1", 1)] {
            assert_eq!(parse_any(text).unwrap().0, bits, "{text}");
        }
        for text in ["", "0", "4", "12", "1+", "+", "ALL?", "a.bt"] {
            assert!(parse_any(text).is_err(), "{text}");
        }
    }

    #[test]
    fn all_means_what_this_version_has() {
        assert_eq!(parse_any("all").and_then(ready).unwrap(), Parts::READY);
        assert_eq!(ready(Parts(2)).unwrap_err(), "this version of Hyper-O does not have part 2 yet; it has 1");
        assert_eq!(ready(Parts(7)).unwrap_err(), "this version of Hyper-O does not have parts 2+3 yet; it has 1");
    }

    #[test]
    fn a_record_is_found_again_and_damage_is_not_a_choice() {
        let mut file = b"code".to_vec();
        file.extend(record(Parts(1)));
        assert_eq!(recorded(&file), Parts(1));
        *file.last_mut().unwrap() = 0xFF;
        assert_eq!(recorded(&file), Parts::NONE);
        assert_eq!(record(Parts::NONE), b"");
    }
}

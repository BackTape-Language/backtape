mod __std {
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum IntErrorKind {
        Empty,
        InvalidDigit,
        PosOverflow,
        NegOverflow,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct ParseIntError {
        kind: IntErrorKind,
    }

    impl std::fmt::Display for ParseIntError {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            match self.kind {
                IntErrorKind::Empty => write!(f, "cannot parse integer from empty string"),
                IntErrorKind::InvalidDigit => write!(f, "invalid digit found in string"),
                IntErrorKind::PosOverflow => write!(f, "number too large to fit in target type"),
                IntErrorKind::NegOverflow => write!(f, "number too small to fit in target type"),
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum FloatErrorKind {
        Empty,
        Invalid,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct ParseFloatError {
        kind: FloatErrorKind,
    }

    impl std::fmt::Display for ParseFloatError {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            match self.kind {
                FloatErrorKind::Empty => write!(f, "cannot parse float from empty string"),
                FloatErrorKind::Invalid => write!(f, "invalid float literal"),
            }
        }
    }
}

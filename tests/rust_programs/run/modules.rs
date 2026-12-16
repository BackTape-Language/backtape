mod geometry {
    pub const SCALE: i64 = 3;

    pub mod area {
        use super::SCALE;

        pub fn square(s: i64) -> i64 {
            s * s * SCALE
        }
    }

    pub use area::square;
}

use geometry::{area, square, SCALE};

const LIMITS: [i32; 3] = [1, 2, 3];
static NAME: &str = "n";

fn main() {
    println!("{} {} {}", square(2), area::square(3), SCALE);
    println!("{} {NAME}", LIMITS.iter().sum::<i32>());
}

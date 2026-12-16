fn main() {
    println!("{} {}", i32::MAX.wrapping_add(1), i64::MIN.wrapping_sub(1));
    println!("{} {}", 200u8.wrapping_add(100), 5u32.wrapping_sub(6));
    println!("{:?} {:?}", 200u8.checked_add(100), 100u8.checked_add(100));
    println!("{:?} {:?}", 5u32.checked_sub(6), i64::MAX.checked_mul(2));
    println!("{:?} {:?}", 7i32.checked_div(0), i32::MIN.checked_div(-1));
    println!("{} {}", 200u8.saturating_add(100), (-100i8).saturating_sub(100));
    println!("{} {}", 3u64.saturating_sub(9), i32::MAX.saturating_mul(3));
    println!("{} {}", 2u64.pow(40), (-3i64).pow(3));
    println!("{} {}", (-7i32) / 2, (-7i32) % 2);
    println!("{} {}", (-7i32).rem_euclid(2), (-7i32).div_euclid(2));
    println!("{} {}", 40u32.count_ones(), 1u32.leading_zeros());
    println!("{} {}", 0x12345678u32.rotate_left(8), !5u8);
    println!("{} {}", !0u32, !7i32);
    let big: u64 = 0xffff_ffff_ffff_fff0;
    println!("{} {} {} {}", big, big / 7, big % 7, big > 5);
    println!("{} {}", big >> 4, u64::MAX);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in "abc".bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    println!("{h} {:016x}", h);
    println!("{} {} {}", 300i32 as u8, -1i32 as u16, 70000u32 as i16);
    println!("{} {}", u32::try_from(-1i64).is_err(), i64::from(7u8));
    let mut n: u8 = 250;
    for _ in 0..10 {
        println!("{n}");
        n += 1;
    }
}

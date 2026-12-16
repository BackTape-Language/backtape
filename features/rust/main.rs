//! The `rust` feature: translates Rust into BackTape. Stub until its translator lands.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("bt-feature-rust {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!("bt-feature-rust: translation is not built yet");
            std::process::exit(2);
        }
    }
}

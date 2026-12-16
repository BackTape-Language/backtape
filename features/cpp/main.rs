//! The `cpp` feature: translates C and C++ into BackTape. Stub until its translator lands.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("bt-feature-cpp {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!("bt-feature-cpp: translation is not built yet");
            std::process::exit(2);
        }
    }
}

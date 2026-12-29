//! `bt setup toolchain`: installs the optional features in one go. `bt feature add` stays as the
//! command for one feature; this one asks once, skips what is there, and never waits for a key when
//! nobody is at the keyboard.

use crate::feature::{self, NAMES};
use std::io::{BufRead, IsTerminal, Write};

const USAGE: &str = "usage: bt setup toolchain [--default | --only NAME,NAME | --list | --carry-over]\n       bt setup tryout beta|nightly | list | remove beta|nightly";

/// What a script has to say, since it cannot be asked.
const NOT_A_TERMINAL: &str = "bt setup toolchain asks questions, and nobody is there to answer. Say what you want:
  bt setup toolchain --default          install all of them
  bt setup toolchain --only rust,cpp    install the ones you name
  bt setup toolchain --carry-over       install what the bt you had before had
  bt setup toolchain --list             show what is installed and how big each download is";

/// The features this `bt` can still be given: all but those built in, and Hyper-O in a beta.
fn offered() -> Vec<&'static str> {
    NAMES.iter().copied().filter(|n| !feature::built_in(n) && feature::withheld(n).is_none()).collect()
}

fn megabytes(name: &str) -> String {
    match feature::size(name) {
        Some(bytes) if bytes < 1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        Some(bytes) => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
        None => "size unknown".into(),
    }
}

fn list() -> Result<(), String> {
    for name in NAMES {
        if let Some(why) = feature::withheld(name) {
            println!("{name:<14} {why}");
        } else if offered().contains(&name) {
            match feature::installed(name)? {
                Some(_) => println!("{name:<14} installed"),
                None => println!("{name:<14} not installed, {}", megabytes(name)),
            }
        } else {
            println!("{name:<14} built in");
        }
    }
    Ok(())
}

/// Installs each name that is not there yet, and says what happened to every one.
fn install(names: &[&str]) -> Result<i32, String> {
    let (mut added, mut there, mut failed) = (0, 0, 0);
    for name in names {
        if feature::built_in(name) {
            println!("{name}: built into this bt");
            there += 1;
        } else if feature::installed(name)?.is_some() {
            println!("{name}: already installed");
            there += 1;
        } else {
            println!("{name}: downloading ({})", megabytes(name));
            match feature::add(name) {
                Ok(()) => {
                    println!("{name}: installed and checked against SHA256SUMS");
                    added += 1;
                }
                Err(why) => {
                    eprintln!("{name}: {why}");
                    failed += 1;
                }
            }
        }
    }
    match (added, failed) {
        (0, 0) => println!("nothing to do: everything asked for is already in place"),
        (_, 0) => println!("done: {added} installed, {there} already there"),
        _ => eprintln!("{failed} failed, {added} installed, {there} already there; run the command again to retry the rest"),
    }
    Ok(i32::from(failed > 0))
}

/// One line of the answer; an input that ends is an answer too, so nothing waits forever.
fn answer(question: &str) -> Result<String, String> {
    print!("{question} ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("cannot read the answer: {e}"))? == 0 {
        return Err("the input ended before there was an answer; nothing was installed".into());
    }
    Ok(line.trim().to_lowercase())
}

fn ask() -> Result<i32, String> {
    let names = offered();
    println!("Install the default toolchain?");
    let all: Vec<String> = names.iter().map(|n| format!("{n} ({})", megabytes(n))).collect();
    println!("  [a] Default: {}", all.join(", "));
    println!("  [b] Custom: choose each one");
    let chosen = loop {
        match answer("Choose a or b [a]:")?.as_str() {
            "" | "a" => break names,
            "b" => {
                let mut picked = Vec::new();
                for name in names {
                    if feature::installed(name)?.is_none() && matches!(answer(&format!("Install {name} ({})? [Y/n]", megabytes(name)))?.as_str(), "" | "y" | "yes") {
                        picked.push(name);
                    }
                }
                break picked;
            }
            _ => println!("Please type a or b."),
        }
    };
    install(&chosen)
}

/// `bt setup tryout beta|nightly | list | remove beta|nightly`
fn tryout(args: &[String]) -> Result<i32, String> {
    use crate::tryout;
    match args {
        [c] if c == "list" => print!("{}", tryout::list()?),
        [c, channel] if c == "remove" => println!("{}", tryout::remove(channel)?),
        [channel] => {
            println!("{channel}: downloading the newest {channel} release");
            let tag = tryout::install(channel)?;
            println!("{channel}: installed {tag}, checked against SHA256SUMS; run programs with bt tryout --{channel} FILE");
        }
        _ => return Err("usage: bt setup tryout beta|nightly | list | remove beta|nightly".into()),
    }
    Ok(0)
}

pub fn cli(args: &[String]) -> Result<i32, String> {
    let [what, flags @ ..] = args else { return Err(USAGE.into()) };
    if what == "tryout" {
        return tryout(flags);
    }
    if what != "toolchain" {
        return Err(USAGE.into());
    }
    match flags {
        [] if std::io::stdin().is_terminal() || std::env::var_os("BT_SETUP_ASK").is_some() => ask(),
        [] => Err(NOT_A_TERMINAL.into()),
        [f] if f == "--default" => install(&offered()),
        [f] if f == "--list" => list().map(|()| 0),
        [f, names] if f == "--only" => {
            let names: Vec<&str> = names.split(',').filter(|n| !n.is_empty()).map(feature::canonical).collect();
            if names.is_empty() {
                return Err(USAGE.into());
            }
            for n in &names {
                feature::check_name(n)?;
                if let Some(why) = feature::withheld(n) {
                    return Err(why.into());
                }
            }
            install(&names)
        }
        [f] if f == "--carry-over" => {
            let mut before = Vec::new();
            for name in offered() {
                if feature::installed(name)?.is_none() && !feature::elsewhere(name).is_empty() {
                    before.push(name);
                }
            }
            if before.is_empty() {
                println!("nothing to carry over: no other version of bt has a feature that this one lacks");
                return Ok(0);
            }
            install(&before)
        }
        _ => Err(USAGE.into()),
    }
}

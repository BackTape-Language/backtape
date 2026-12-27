//! Small commands that make daily use easier: `bt new`, `bt completions` and `bt clean`.

use crate::feature;
use std::path::{Path, PathBuf};

// ---- bt new ----

const MAIN: &str = "// A small BackTape program.
//   bt run main.bt      run it
//   bt test             run the test_ functions of this folder
//   bt fmt main.bt      put it in the standard layout

fn greet(name: str) -> str {
    \"Hello, {name}!\"
}

fn test_greet() {
    assert(greet(\"world\") == \"Hello, world!\", \"greeting the world\")
}

print! greet(\"world\")
";

const MANIFEST: &str = "# The crates this project uses. `bt add NAME` fills it in.
[dependencies]
";

fn readme(name: &str) -> String {
    format!(
        "# {name}

A BackTape project.

```sh
bt run main.bt     # run it
bt test            # run its tests (the test_ functions)
bt check main.bt   # look for mistakes without building
bt fmt main.bt     # standard layout
bt add NAME        # use a crates.io crate; needs `bt setup toolchain`
```
"
    )
}

/// What may name a project folder: it is also a folder name on every system.
fn valid_name(name: &str) -> bool {
    // Windows will not make a file called CON, NUL, COM1 ... even with an extension (`con.demo`).
    let device = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    let reserved = matches!(device.as_str(), "con" | "prn" | "aux" | "nul")
        || (device.chars().count() == 4 && (device.starts_with("com") || device.starts_with("lpt")) && device.ends_with(|c: char| matches!(c, '1'..='9' | '¹' | '²' | '³')));
    !name.is_empty() && !name.starts_with(['-', '.']) && !name.ends_with('.') && !reserved && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn new(args: &[String]) -> Result<i32, String> {
    let [name] = args else { return Err("usage: bt new NAME   (makes the folder NAME with a starter project)".into()) };
    if !valid_name(name) {
        return Err(format!("'{name}' cannot name a project: use letters, digits, '_', '-' and '.', and do not start with '-' or '.'"));
    }
    let dir = Path::new(name);
    // `symlink_metadata`: a link, even a broken one, is something that is already there.
    if dir.symlink_metadata().is_ok() {
        return Err(format!("{name} already exists; bt new does not write into an existing folder"));
    }
    std::fs::create_dir(dir).map_err(|e| format!("cannot create {name}: {e}"))?;
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).map_err(|e| format!("cannot write {name}/{file}: {e}"));
    write("main.bt", MAIN)?;
    write("bt.toml", MANIFEST)?;
    write("README.md", &readme(name))?;
    println!("made {name}/ with main.bt, bt.toml and README.md\n  cd {name} && bt run main.bt");
    Ok(0)
}

// ---- bt completions ----

/// Every command, with the flags that follow it. A test keeps this in step with `bt --help`.
const COMMANDS: &[(&str, &[&str])] = &[
    ("run", &["-O0", "-O1", "-O2", "-O3", "--interpret", "--allow-edited"]),
    ("build", &["-o", "--target", "--btb", "--polyglot", "--strip", "--python", "--lib", "--mirror", "--hypo", "-O0", "-O1", "-O2", "-O3", "--allow-edited"]),
    ("check", &["-O0", "-O1", "-O2", "-O3", "--allow-edited"]),
    ("ezwrap", &["-o"]),
    ("fmt", &["--check"]),
    ("test", &["--filter", "--list"]),
    ("lsp", &[]),
    ("decompile", &["-o"]),
    ("inspect", &[]),
    ("verify", &[]),
    ("same", &[]),
    ("shader", &[]),
    ("add", &["--features", "--no-default-features", "--path"]),
    ("remove", &[]),
    ("update", &[]),
    ("translate", &["-o", "-I", "-D", "--exe"]),
    ("feature", &["add", "remove", "list", "path"]),
    ("setup", &["toolchain", "tryout"]),
    ("new", &[]),
    ("completions", &["zsh", "bash", "fish"]),
    ("clean", &[]),
    ("tryout", &["--beta", "--nightly"]),
    ("help", &[]),
    ("version", &[]),
];

fn completions(args: &[String]) -> Result<i32, String> {
    let usage = "usage: bt completions zsh|bash|fish";
    let [shell] = args else { return Err(usage.into()) };
    let names: Vec<&str> = COMMANDS.iter().map(|c| c.0).collect();
    let mut out = String::new();
    match shell.as_str() {
        "bash" => {
            out.push_str("_bt() {\n    local cur=\"${COMP_WORDS[COMP_CWORD]}\" cmd=\"${COMP_WORDS[1]}\"\n");
            out.push_str(&format!("    if [ \"$COMP_CWORD\" -eq 1 ]; then\n        COMPREPLY=($(compgen -W \"{}\" -- \"$cur\"))\n        return\n    fi\n    case \"$cmd\" in\n", names.join(" ")));
            for (name, flags) in COMMANDS.iter().filter(|c| !c.1.is_empty()) {
                out.push_str(&format!("        {name}) COMPREPLY=($(compgen -W \"{}\" -- \"$cur\") $(compgen -f -- \"$cur\")) ;;\n", flags.join(" ")));
            }
            out.push_str("        *) COMPREPLY=($(compgen -f -- \"$cur\")) ;;\n    esac\n}\ncomplete -o filenames -F _bt bt\n");
        }
        "zsh" => {
            out.push_str("#compdef bt\n_bt() {\n    local -a commands\n    commands=(");
            out.push_str(&names.join(" "));
            out.push_str(")\n    if (( CURRENT == 2 )); then\n        compadd -a commands\n        return\n    fi\n    case $words[2] in\n");
            for (name, flags) in COMMANDS.iter().filter(|c| !c.1.is_empty()) {
                out.push_str(&format!("        {name}) compadd -- {}; _files ;;\n", flags.join(" ")));
            }
            out.push_str("        *) _files ;;\n    esac\n}\n_bt \"$@\"\n");
        }
        "fish" => {
            out.push_str("complete -c bt -f -n '__fish_use_subcommand' -a '");
            out.push_str(&names.join(" "));
            out.push_str("'\n");
            for (name, flags) in COMMANDS.iter().filter(|c| !c.1.is_empty()) {
                for flag in *flags {
                    let option = match flag.strip_prefix("--") {
                        Some(long) => format!("-l {long}"),
                        // fish takes one letter after -s; an option such as -O0 is an old-style one.
                        None if flag.len() == 2 => format!("-s {}", &flag[1..]),
                        None if flag.starts_with('-') => format!("-o {}", &flag[1..]),
                        None => format!("-a {flag}"),
                    };
                    out.push_str(&format!("complete -c bt -n '__fish_seen_subcommand_from {name}' {option}\n"));
                }
            }
            out.push_str("complete -c bt -F -n 'not __fish_use_subcommand'\n");
        }
        _ => return Err(usage.into()),
    }
    print!("{out}");
    Ok(0)
}

// ---- bt clean ----

/// How many bytes are in a folder; links are counted as links, never followed.
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() => total += dir_size(&entry.path()),
            Ok(_) => total += entry.metadata().map_or(0, |m| m.len()),
            Err(_) => {}
        }
    }
    total
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} bytes"),
        1000..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    }
}

/// Removes the inline-translation cache under `home` and the old temp folders in `temp`; says what went.
fn clean_in(home: Option<PathBuf>, temp: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    let mut freed = 0;
    if let Some(cache) = home.map(|h| h.join("cache/inline")).filter(|c| c.is_dir()) {
        let bytes = dir_size(&cache);
        std::fs::remove_dir_all(&cache).map_err(|e| format!("cannot remove {}: {e}", cache.display()))?;
        parts.push(format!("the inline-translation cache ({})", size(bytes)));
        freed += bytes;
    }
    let (folders, bytes) = crate::sweep(temp, crate::now_nanos());
    if folders > 0 {
        parts.push(format!("{folders} old temporary folder{} ({})", if folders == 1 { "" } else { "s" }, size(bytes)));
        freed += bytes;
    }
    Ok(if parts.is_empty() { "nothing to clean".into() } else { format!("removed {}; freed {}", parts.join(" and "), size(freed)) })
}

fn clean(args: &[String]) -> Result<i32, String> {
    if !args.is_empty() {
        return Err("usage: bt clean   (removes the inline-translation cache and old temporary folders)".into());
    }
    println!("{}", clean_in(feature::home().ok(), &std::env::temp_dir())?);
    Ok(0)
}

pub fn cli(command: &str, args: &[String]) -> Result<i32, String> {
    match command {
        "new" => new(args),
        "completions" => completions(args),
        _ => clean(args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_in_the_help_is_in_the_completions() {
        // A command starts a help line as `  bt NAME`; `bt remove NAME, bt update [NAME]` has a second one.
        for line in crate::HELP.lines().filter(|l| l.starts_with("  bt ")) {
            // Only the part before the gap that leads to the description.
            let usage = line.trim_start().split("   ").next().unwrap_or("");
            for part in usage.split(", ").map(|p| p.trim_start_matches("bt ")) {
                let name = part.split_whitespace().next().unwrap_or("");
                if !name.starts_with('-') {
                    assert!(COMMANDS.iter().any(|c| c.0 == name), "bt {name} is in the help but not in COMMANDS");
                }
            }
        }
    }

    #[test]
    fn project_names_are_checked() {
        assert!(valid_name("my-app_2") && valid_name("a.b"));
        assert!(!valid_name("") && !valid_name("-x") && !valid_name(".hidden") && !valid_name("a/b") && !valid_name("a b"));
        assert!(!valid_name("CON") && !valid_name("con.demo") && !valid_name("Com1") && !valid_name("nul") && !valid_name("app.") && !valid_name("COM¹") && !valid_name("lpt².demo"));
        assert!(valid_name("console") && valid_name("com10") && valid_name("com0") && valid_name("a.con"));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!((size(12), size(1500), size(2_500_000)), ("12 bytes".into(), "2 KB".into(), "2.5 MB".into()));
    }
}

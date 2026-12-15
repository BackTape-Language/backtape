//! The editor grammars must know every word the compiler knows.

fn read(path: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The quoted words of the list that starts after `start` in `source`.
fn listed(source: &str, start: &str) -> Vec<String> {
    let from = source.find(start).unwrap_or_else(|| panic!("no '{start}'")) + start.len();
    let list = &source[from..from + source[from..].find("];").unwrap()];
    list.split('"').skip(1).step_by(2).map(String::from).collect()
}

#[test]
fn highlighting_knows_every_word() {
    let mut words = listed(&read("src/parse.rs"), "const KEYWORDS: &[&str] = &[");
    words.extend(listed(&read("src/check.rs"), "let known = ["));
    words.extend(["enum", "import", "int", "float", "bool", "str", "none", "Some", "None"].map(String::from));
    assert!(words.len() > 60, "{words:?}");
    for path in ["editors/vscode/syntaxes/backtape.tmLanguage.json", "editors/vim/syntax/backtape.vim"] {
        let grammar = read(path);
        // A word stands between separators, not inside another word.
        let known: std::collections::HashSet<&str> =
            grammar.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).collect();
        let missing: Vec<&String> = words.iter().filter(|w| !known.contains(w.trim_end_matches('!'))).collect();
        assert!(missing.is_empty(), "{path} misses {missing:?}");
    }
}

/// Asks Vim what it colours each declared name as.
#[cfg(unix)]
#[test]
fn vim_tells_a_type_name_from_a_function_name() {
    // Small builds of Vim (Debian's vim-tiny) have no syntax colouring to ask.
    match std::process::Command::new("vim").arg("--version").output() {
        Ok(out) if String::from_utf8_lossy(&out.stdout).contains("+syntax") => {}
        _ => return,
    }
    let dir = std::env::temp_dir().join(format!("bt-vim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.bt"), "type node { x: int }\nenum Shape { Empty }\nfn area!() { }\n").unwrap();
    let syntax = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("editors/vim/syntax/backtape.vim");
    // Vim exits with a failure if the syntax file has an error. The name starts after "type ", "enum " and "fn ".
    let script = format!(
        "redir! > dbg\nsilent echo v:version has('syntax') has('eval')\nsyntax on\nsilent echo exists('syntax_on') &runtimepath\nsource {}\nsilent syn list btDeclare\nredir END\ncall writefile(map([[1, 6], [2, 6], [3, 4]], {{_, at -> synIDattr(synIDtrans(synID(at[0], at[1], 1)), 'name')}}), 'out')\nqa!\n",
        syntax.display()
    );
    std::fs::write(dir.join("ask.vim"), script).unwrap();
    let run = std::process::Command::new("vim")
        .args(["-N", "-u", "NONE", "-i", "NONE", "-es", "-V1", "p.bt", "-c", "source ask.vim"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let said = format!(
        "{}\n{}\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr),
        std::fs::read_to_string(dir.join("dbg")).unwrap_or_default()
    );
    assert!(run.status.success(), "{said}");
    assert_eq!(std::fs::read_to_string(dir.join("out")).unwrap(), "Type\nType\nIdentifier\n", "{said}");
    std::fs::remove_dir_all(&dir).unwrap();
}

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

//! `import "github.com/user/repo/path@ref"`. Git itself is pointed at folders on this machine
//! (`url.insteadOf`), so nothing here touches the network and `bt` needs no switch for tests.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BT: &str = env!("CARGO_BIN_EXE_bt");

/// A pretend GitHub, a cache and a program folder, all of this test's own.
struct Hub {
    root: PathBuf,
}

impl Hub {
    fn new(name: &str) -> Hub {
        let root = std::env::temp_dir().join(format!("bt-hub-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("hub/me/lib")).unwrap();
        std::fs::create_dir_all(root.join("app")).unwrap();
        let hub = Hub { root };
        hub.git(&["init", "-q", "-b", "main"]);
        hub
    }

    fn lib(&self) -> PathBuf {
        self.root.join("hub/me/lib")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .current_dir(self.lib())
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn put(&self, name: &str, text: &str) {
        let path = self.lib().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn release(&self, tag: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", tag]);
        self.git(&["tag", "-f", tag]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn main(&self, text: &str) {
        std::fs::write(self.root.join("app/main.bt"), text).unwrap();
    }

    fn app(&self, name: &str) -> PathBuf {
        self.root.join("app").join(name)
    }

    fn bt(&self, args: &[&str]) -> Output {
        let hub = self.root.join("hub").display().to_string().replace('\\', "/");
        Command::new(BT)
            .args(args)
            .current_dir(self.root.join("app"))
            .env("BT_CACHE", self.root.join("cache"))
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", format!("url.file:///{}/.insteadOf", hub.trim_start_matches('/')))
            .env("GIT_CONFIG_VALUE_0", "https://github.com/")
            .env("GIT_CONFIG_KEY_1", "protocol.file.allow")
            .env("GIT_CONFIG_VALUE_1", "always")
            .output()
            .unwrap()
    }

    fn prints(&self, expected: &str) {
        let out = self.bt(&["run", "--interpret", "main.bt"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }

    fn stops(&self, main: &str, message: &str) -> String {
        self.main(main);
        let out = self.bt(&["run", "--interpret", "main.bt"]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains(message), "{main}: expected '{message}', got {err}");
        err
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn delete(dir: &Path) {
    // Git marks its objects read-only, which Windows will not delete.
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            delete(&path);
        } else {
            let mut p = std::fs::metadata(&path).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            let _ = std::fs::set_permissions(&path, p);
            std::fs::remove_file(&path).unwrap();
        }
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn fetched_once_then_pinned() {
    let hub = Hub::new("pin");
    hub.put("maths/shapes.bt", "import \"units\"\nimport \"../top\"\nfn twice(x: int) -> int { units.two() * x + top.zero() }\n");
    hub.put("maths/units.bt", "fn two() -> int { 2 }\n");
    hub.put("top.bt", "fn zero() -> int { 0 }\n");
    let first = hub.release("v1");
    hub.main("import \"github.com/me/lib/maths/shapes@v1\"\nprint! shapes.twice(4)\n");
    hub.prints("8\n");
    let lock = std::fs::read_to_string(hub.app("bt.lock")).unwrap();
    assert!(lock.contains(&format!("github.com/me/lib@v1 {first}")), "{lock}");

    // The tag moves; the program does not, until the line is taken out of bt.lock.
    hub.put("maths/units.bt", "fn two() -> int { 3 }\n");
    hub.release("v1");
    hub.prints("8\n");
    // A fresh cache still gets the recorded commit, not what the tag says now.
    delete(&hub.root.join("cache"));
    hub.prints("8\n");
    std::fs::remove_file(hub.app("bt.lock")).unwrap();
    hub.prints("12\n");

    // A branch and a commit name work too.
    hub.main("import \"github.com/me/lib/maths/shapes@main\"\nprint! shapes.twice(4)\n");
    hub.prints("12\n");
    hub.main(&format!("import \"github.com/me/lib/maths/shapes@{first}\"\nprint! shapes.twice(4)\n"));
    hub.prints("8\n");

    // Once fetched, the repository is not needed.
    hub.main("import \"github.com/me/lib/maths/shapes@v1\"\nprint! shapes.twice(5)\n");
    delete(&hub.root.join("hub"));
    hub.prints("15\n");
}

/// What is built carries the fetched files, so it can be read back and built with nothing to fetch.
#[test]
fn a_built_program_carries_what_was_fetched() {
    let hub = Hub::new("carry");
    hub.put("greet.bt", "fn hello(who: str) -> str { \"hello \" + who }\n");
    hub.release("v1");
    hub.main("import \"github.com/me/lib/greet@v1\"\nprint! greet.hello(\"you\")\n");
    let built = hub.bt(&["build", "main.bt", "-o", "p.btb"]);
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let back = hub.bt(&["decompile", "p.btb", "-o", "back.bt"]);
    assert!(back.status.success(), "{}", String::from_utf8_lossy(&back.stderr));
    delete(&hub.root.join("hub"));
    delete(&hub.root.join("cache"));
    std::fs::remove_file(hub.app("bt.lock")).unwrap();
    let out = hub.bt(&["run", "--interpret", "back.bt"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hello you\n");
    assert!(!hub.root.join("cache").exists(), "nothing was fetched");
}

#[test]
fn mistakes_are_explained() {
    let hub = Hub::new("mistakes");
    hub.put("ok.bt", "fn one() -> int { 1 }\n");
    hub.release("v1");
    hub.stops("import \"github.com/me/lib/ok\"\n", "needs a version");
    hub.stops("import \"github.com/me/lib@v1\"\n", "name a file in the repository");
    hub.stops("import \"github.com/me/lib/ok@-x\"\n", "bad version");
    hub.stops("import \"github.com/me/lib/ok@a:b\"\n", "bad version");
    hub.stops("import \"github.com/me/../ok@v1\"\n", "bad address");
    hub.stops("import \"github.com/me/lib/../../ok@v1\"\n", "bad address");
    hub.stops("import \"github.com/me/lib/ok@v9\"\n", "cannot fetch github.com/me/lib@v9");
    hub.stops("import \"github.com/me/lib/nothing@v1\"\n", "cannot find the module");
    hub.stops("import \"ok@v1\"\n", "only an address has a version");
}

/// Code that someone else wrote must not read this machine's files while it is compiled.
#[test]
fn fetched_code_stays_in_its_repository() {
    let hub = Hub::new("fence");
    let secret = hub.root.join("secret.bt");
    std::fs::write(&secret, "fn token() -> str { \"SECRET\" }\n").unwrap();
    let path = secret.display().to_string().replace('\\', "/");

    hub.put("data.txt", "kept");
    hub.put("reads.bt", "fn text() -> str { $ read!(\"data.txt\") }\n");
    hub.put("steals.bt", &format!("fn text() -> str {{ $ read!(\"{path}\") }}\n"));
    hub.put("up.bt", "import \"../../../../secret\"\nfn f() -> int { 1 }\n");
    hub.put("away.bt", &format!("import \"{path}\"\nfn f() -> int {{ 1 }}\n"));
    hub.put("marker.bt", "fn f() -> int { 1 }\n//bt:module local\nfn g() -> str { $ read!(\"data.txt\") }\n");
    hub.put("syscall.bt", "x := $ syscall!(0, 0, 0, 0)\n");
    hub.put("outside.bt", "extern \"libc\" \"getpid\" fn pid() -> int\nx := $ pid()\n");
    hub.put("sneaks.bt", "x := $ __read_file(addr(\"data.txt\"))\n");
    hub.put("maybe.bt", "x := $ read!(\"data.txt\") ?? \"\"\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, hub.lib().join("link.bt")).unwrap();
    hub.release("v1");

    let import = |name: &str| format!("import \"github.com/me/lib/{name}@v1\"\n");
    hub.stops(&import("reads"), "a fetched module cannot use '$ read!'");
    hub.stops(&import("steals"), "a fetched module cannot use '$ read!'");
    hub.stops(&import("up"), "outside its repository");
    hub.stops(&import("away"), "an import path starts from");
    hub.stops(&import("marker"), "bt:module");
    hub.stops(&import("syscall"), "syscall!");
    hub.stops(&import("outside"), "only available in compiled programs");
    hub.stops(&import("sneaks"), "belong to the runtime");
    hub.stops(&import("maybe"), "a fetched module cannot use '$ read!'");
    // The same by the program's own code: nothing but '!' functions may touch files.
    hub.stops("fn f() -> int { __read_file(addr(\"x\")) }\n", "belong to the runtime");
    hub.stops("g := __read_file\n", "belong to the runtime");
    #[cfg(unix)]
    {
        let err = hub.stops(&format!("{}print! link.token()\n", import("link")), "link.bt");
        assert!(!err.contains("SECRET"), "{err}");
    }
    // The program's own files may still read what they like.
    hub.main("x := $ read!(\"../secret.bt\")\nprint! len(x) > 0\n");
    hub.prints("true\n");
}

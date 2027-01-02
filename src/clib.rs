//! `bt build --lib`: what a C caller sees. The wrappers are BackTape source generated here, next
//! to the fixed runtime in `clib.bt`.

use crate::Error;
use crate::ast::{Program, Ty};
use crate::check::Checked;
use std::collections::HashSet;
use std::fmt::Write as _;

/// Words no exported function may have as its name.
const C_WORDS: &[&str] = &[
    "auto", "bool", "break", "case", "catch", "char", "class", "const", "continue", "default", "delete", "do", "double",
    "else", "enum", "extern", "false", "float", "for", "goto", "if", "inline", "int", "long", "namespace", "new",
    "operator", "private", "protected", "public", "register", "restrict", "return", "short", "signed", "sizeof",
    "static", "struct", "switch", "template", "this", "throw", "true", "try", "typedef", "union", "unsigned",
    "virtual", "void", "volatile", "while",
    "_Alignas", "_Alignof", "_Atomic", "_Bool", "_Complex", "_Generic", "_Imaginary", "_Noreturn", "_Static_assert",
    "_Thread_local",
    // Not a word of the language, but the headers use it: a parameter of that name would hide the type.
    "int64_t",
];

/// More words, of C++ or of newer C only. A function may have them, as older C can call it, but the
/// header does not use them for parameters.
const NEWER_WORDS: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "bitand", "bitor", "char16_t", "char32_t", "char8_t", "co_await",
    "co_return", "co_yield", "compl", "concept", "const_cast", "consteval", "constexpr", "constinit", "decltype",
    "dynamic_cast", "explicit", "export", "friend", "mutable", "noexcept", "not", "not_eq", "nullptr", "or", "or_eq",
    "reinterpret_cast", "requires", "static_assert", "static_cast", "thread_local", "typeid", "typename", "typeof",
    "typeof_unqual", "using", "wchar_t", "xor", "xor_eq",
];

/// Functions that `<stdlib.h>`, `<stdio.h>`, `<string.h>` and `<math.h>` declare.
const C_LIBRARY: &str = "abort abs aligned_alloc atexit atof atoi atol atoll bsearch calloc div exit free getenv labs ldiv
    llabs lldiv malloc mblen mbstowcs mbtowc qsort rand random realloc srand strtod strtof strtol strtold strtoll strtoul
    strtoull system wcstombs wctomb quick_exit at_quick_exit clearerr fclose feof ferror fflush fgetc fgetpos fgets fopen
    fprintf fputc fputs fread freopen fscanf fseek fsetpos ftell fwrite getc getchar getdelim getline gets perror popen
    pclose printf putc putchar puts remove rename rewind scanf setbuf setvbuf snprintf sprintf sscanf tmpfile tmpnam
    ungetc vfprintf vprintf vsnprintf vsprintf memchr memcmp memcpy memmove memset strcat strchr strcmp strcoll strcpy
    strcspn strdup strerror strlen strncat strncmp strncpy strndup strnlen strpbrk strrchr strspn strstr strtok strxfrm
    acos acosh asin asinh atan atan2 atanh cbrt ceil copysign cos cosh erf erfc exp exp2 expm1 fabs fdim floor fma fmax
    fmin fmod frexp hypot ilogb ldexp lgamma llrint llround log log10 log1p log2 logb lrint lround modf nan nearbyint
    nextafter pow remainder remquo rint round scalbn sin sinh sqrt tan tanh tgamma trunc";

/// The most C values one function takes.
const MOST: usize = 32;

pub struct Export {
    /// The BackTape function.
    name: String,
    /// What C calls it.
    pub symbol: String,
    params: Vec<(String, Ty)>,
    /// What it gives, without the `?` of a result that may be none.
    ret: Ty,
    /// The result may be none.
    optional: bool,
    /// Bit `i` set: list parameter `i` may be written.
    writes: u32,
}

impl Export {
    fn signature(&self) -> String {
        let params: String = self.params.iter().map(|p| letter(&p.1)).collect();
        let params = if params.is_empty() { "-".into() } else { params };
        format!("{}{} {params} {}", if self.optional { "?" } else { "" }, letter(&self.ret), self.writes)
    }

    /// `T?` of a number or a bool: C gets whether there is one, and the value through a pointer.
    fn through(&self) -> bool {
        self.optional && matches!(self.ret, Ty::Int | Ty::Float | Ty::Bool)
    }

    /// The last C value is a pointer to where part of the result goes.
    fn has_out(&self) -> bool {
        self.through() || matches!(self.ret, Ty::List(_))
    }

    /// Which C values are floats, by position, and whether the result is one.
    pub fn floats(&self) -> (u32, bool) {
        let mut mask = 0;
        let mut at = 0;
        for (_, t) in &self.params {
            if *t == Ty::Float {
                mask |= 1 << at;
            }
            at += words(t);
        }
        (mask, self.ret == Ty::Float && !self.optional)
    }
}

/// Marks the table every library carries: what decompiling needs to know of its functions.
pub const TABLE_MARK: &[u8] = b"\0\xB7BTLIB\x01\0";

/// The library's name, then a line for each function it offers: its name, where its code starts,
/// what it gives, what it takes and which arrays it writes. The last two are `error` and `free`.
pub fn table(exports: &[(String, usize)], signatures: &[String], starts: &[usize], name: &str) -> Vec<u8> {
    let mut out = TABLE_MARK.to_vec();
    let mut text = format!("{name}\n");
    for ((symbol, func), signature) in exports.iter().zip(signatures) {
        let _ = writeln!(text, "{symbol} {} {signature}", starts[*func]);
    }
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

/// The BackTape type behind a letter of the table.
pub fn bt_type(letter: char) -> &'static str {
    match letter {
        'f' => "float",
        'b' => "bool",
        's' => "str",
        'I' => "[int]",
        'F' => "[float]",
        _ => "int",
    }
}

fn letter(t: &Ty) -> char {
    match t {
        Ty::Unit => 'v',
        Ty::Float => 'f',
        Ty::Bool => 'b',
        Ty::Str => 's',
        Ty::List(item) if **item == Ty::Float => 'F',
        Ty::List(_) => 'I',
        _ => 'i',
    }
}

/// How many C values a parameter is: an array is a pointer and a length.
fn words(t: &Ty) -> usize {
    if matches!(t, Ty::List(_)) { 2 } else { 1 }
}

fn takes(t: &Ty) -> bool {
    match t {
        Ty::Int | Ty::Float | Ty::Bool | Ty::Str => true,
        Ty::List(item) => matches!(**item, Ty::Int | Ty::Float),
        _ => false,
    }
}

fn identifier(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit()) && !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A library's name is part of two C names and of its file, so a word of C is fine: `double_error`.
pub fn check_name(name: &str) -> Result<(), String> {
    if identifier(name) {
        return Ok(());
    }
    Err(format!("'{name}' cannot name a library: use letters, digits and '_', or give another name with -o"))
}

pub fn exports(name: &str, prog: &Program, checked: &Checked, alloc: bool) -> Result<Vec<Export>, Error> {
    let mut out: Vec<Export> = Vec::new();
    let mut taken: HashSet<String> = [format!("{name}_error"), format!("{name}_free")].into();
    if alloc {
        taken.insert(format!("{name}_alloc"));
    }
    let runtime = crate::compile::runtime_externs();
    for f in prog.funcs.iter().filter(|f| f.exported && !f.prelude) {
        let symbol = f.name.trim_end_matches('!').to_string();
        let fail = |msg: String| Err(Error::new(f.line, 1, msg));
        if C_WORDS.contains(&symbol.as_str()) {
            return fail(format!("'{symbol}' is a word in C, so C cannot call it"));
        }
        if !identifier(&symbol) {
            return fail(format!("'{symbol}' is not a name C can use"));
        }
        // A Linux process has one list of names, so the library's own calls would land here.
        if runtime.contains_key(&symbol) || runtime.contains_key(&format!("_{symbol}")) {
            return fail(format!("'{symbol}' is a name the C library already uses, so call it something else"));
        }
        // A caller that includes the usual headers would not compile.
        if C_LIBRARY.split_whitespace().any(|n| n == symbol) {
            return fail(format!("'{symbol}' is a name the C library already uses, so call it something else"));
        }
        if !taken.insert(symbol.clone()) {
            return fail(format!("'{symbol}' is taken: the library defines it itself, or two functions share it"));
        }
        let sig = &checked.sigs[&f.name];
        let shown = |t: &Ty| crate::check::type_name(t, &checked.records);
        if let Some(t) = sig.params.iter().find(|t| !takes(t)) {
            return fail(format!("'{}' cannot take {} from C yet", f.name, shown(t)));
        }
        let inner = crate::python::inner(&sig.ret, checked);
        let ret = inner.unwrap_or(&sig.ret);
        if sig.ret != Ty::Unit && !takes(ret) {
            return fail(format!("'{}' cannot give {} to C yet", f.name, shown(&sig.ret)));
        }
        // Apple packs the values that do not fit in registers, a bool into one byte.
        let mut whole = 0;
        for t in &sig.params {
            if *t == Ty::Bool && whole >= 8 {
                return fail(format!("'{}': put bool values among the first eight", f.name));
            }
            if *t != Ty::Float {
                whole += words(t);
            }
        }
        let export = Export {
            name: f.name.clone(),
            symbol,
            params: f.params.iter().map(|p| p.0.clone()).zip(sig.params.iter().cloned()).collect(),
            ret: ret.clone(),
            optional: inner.is_some(),
            // One with more than `MOST` is refused below.
            writes: crate::python::written_params(prog, &f.name).iter().filter(|i| **i < MOST).fold(0, |bits, i| bits | 1 << i),
        };
        if sig.params.iter().map(words).sum::<usize>() + usize::from(export.has_out()) > MOST {
            return fail(format!("'{}' takes too many values for C", f.name));
        }
        out.push(export);
    }
    if out.is_empty() {
        return Err(Error::new(1, 1, "no 'export fn' to put in the library".into()));
    }
    Ok(out)
}

/// The functions C calls, in the order of `exports`; for WebAssembly `alloc`; then `error` and
/// `free`.
pub fn signatures(exports: &[Export], alloc: bool) -> Vec<String> {
    let own = alloc.then(|| "s i 0".to_string()).into_iter().chain(["s - 0".to_string(), "v s 0".to_string()]);
    exports.iter().map(Export::signature).chain(own).collect()
}

pub fn glue(exports: &[Export], stack: i64) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "fn __lib_stack_size() -> int {{ {stack} }}");
    for (i, e) in exports.iter().enumerate() {
        let lists = matches!(e.ret, Ty::List(_));
        let n = e.params.iter().map(|p| words(&p.1)).sum::<usize>() + usize::from(e.has_out());
        let taken: Vec<String> = (0..n).map(|k| format!("p{k}: int")).collect();
        let _ = writeln!(s, "fn __lib_w{i}({}) -> int {{", taken.join(", "));
        if lists {
            let _ = writeln!(s, "    if p{} != 0 {{ poke64(p{}, 0) }}", n - 1, n - 1);
        }
        s.push_str("    __lib_lock()\n    if not __lib_ready() {\n        __lib_unlock()\n        return 0\n    }\n");
        for k in 0..n {
            let _ = writeln!(s, "    __lib_set({}, p{k})", 100 + k);
        }
        let _ = writeln!(s, "    __lib_forget()\n    __lib_set(7, 0)\n    __lib_run(__funcptr(\"__lib_b{i}\"))");
        s.push_str("    r := __lib_get(7)\n    __lib_unlock()\n    r\n}\n");

        // The values become BackTape's, the program's function runs, the result goes out.
        let _ = writeln!(s, "fn __lib_b{i}(unused: int) -> int {{\n    __enter()");
        let mut at = 100;
        for (k, (_, t)) in e.params.iter().enumerate() {
            let word = format!("__lib_get({at})");
            let value = match t {
                Ty::Float => format!("frombits({word})"),
                Ty::Bool => format!("({word} & 255) != 0"),
                Ty::Str => format!("__cast_str(__lib_str({word}))"),
                Ty::List(item) => {
                    let kind = if **item == Ty::Int { "ints" } else { "floats" };
                    format!("__cast_{kind}(__lib_over({word}, __lib_get({})))", at + 1)
                }
                _ => word,
            };
            let _ = writeln!(s, "    a{k} := {value}");
            at += words(t);
        }
        let args: Vec<String> = (0..e.params.len()).map(|k| format!("a{k}")).collect();
        let call = format!("{}({})", e.name, args.join(", "));
        let _ = match &e.ret {
            // An optional is a record: its tag, then the value if there is one.
            t if e.optional => {
                let value = "peek64(addr(r) + 16)";
                let give = match t {
                    Ty::Str => format!("__lib_set(7, __lib_give_str({value}))"),
                    Ty::List(_) => format!("__lib_set(7, __lib_give_list({value}, __lib_get({at})))"),
                    _ => {
                        let poke = if *t == Ty::Bool { "poke8" } else { "poke64" };
                        format!("if __lib_get({at}) != 0 {{ {poke}(__lib_get({at}), {value}) }}\n        __lib_set(7, 1)")
                    }
                };
                writeln!(s, "    r := {call}\n    if peek64(addr(r) + 8) != 0 {{\n        {give}\n    }}")
            }
            Ty::Unit => writeln!(s, "    {call}"),
            Ty::Float => writeln!(s, "    __lib_set(7, bits({call}))"),
            Ty::Bool => writeln!(s, "    r := {call}\n    __lib_set(7, if r {{ 1 }} else {{ 0 }})"),
            Ty::Str => writeln!(s, "    r := {call}\n    __lib_set(7, __lib_give_str(addr(r)))"),
            Ty::List(item) => {
                let give = if **item == Ty::Bool { "__lib_give_bools" } else { "__lib_give_list" };
                writeln!(s, "    r := {call}\n    __lib_set(7, {give}(addr(r), __lib_get({at})))")
            }
            _ => writeln!(s, "    __lib_set(7, {call})"),
        };
        s.push_str("    __leave()\n    0\n}\n");
    }
    let n = exports.len();
    let _ = writeln!(s, "fn __lib_w{n}() -> int {{ __lib_last_error() }}");
    let _ = writeln!(s, "fn __lib_w{}(p: int) {{ __lib_release(p) }}", n + 1);
    s
}

fn c_type(t: &Ty) -> &'static str {
    match t {
        Ty::Unit => "void",
        Ty::Float => "double",
        Ty::Bool => "bool",
        Ty::Str => "char *",
        Ty::List(item) if **item == Ty::Float => "double *",
        Ty::List(_) => "int64_t *",
        _ => "int64_t",
    }
}

/// `int64_t x`, or `char *x` without a space after the star.
fn declare(kind: &str, name: &str) -> String {
    if kind.ends_with('*') { format!("{kind}{name}") } else { format!("{kind} {name}") }
}

/// The names a header declares, one a line, for a `.def` file.
pub fn names(header: &str) -> String {
    let declared = header.lines().filter(|l| l.ends_with(");"));
    declared.filter_map(|l| l.split('(').next()?.rsplit([' ', '*']).next()).map(|n| format!("{n}\n")).collect()
}

/// `alloc`: a WebAssembly library, whose caller cannot make memory the library reads by itself.
pub fn header(name: &str, exports: &[Export], alloc: bool) -> String {
    let guard = format!("BT_{}_H", name.to_uppercase());
    let mut s = format!(
        "/* {name}: a BackTape library. Calls run one at a time.\n\
         \x20* A call that fails returns 0 or NULL, and {name}_error() then tells the thread that made it why,\n\
         \x20* until that thread calls again. An array is written in place unless it is const.\n\
         \x20* A returned str or array is yours: free it with {name}_free.\n\
         \x20* Where there may be no value, a str or an array is NULL, and a number or a bool goes to *out:\n\
         \x20* true if there is one, false (and *out as it was) if not. {name}_error() is NULL for both. */\n\
         #ifndef {guard}\n#define {guard}\n\n#include <stdbool.h>\n#include <stdint.h>\n\n\
         #ifdef __cplusplus\nextern \"C\" {{\n#endif\n\n\
         const char *{name}_error(void);\nvoid {name}_free(void *result);\n\n"
    );
    if alloc {
        let _ = writeln!(s, "/* Memory for a str or an array to pass in; free it with {name}_free. */");
        let _ = writeln!(s, "void *{name}_alloc(int64_t bytes);\n");
    }
    for e in exports {
        let mut values = Vec::new();
        let plain = |p: &String| identifier(p) && !C_WORDS.contains(&p.as_str()) && !NEWER_WORDS.contains(&p.as_str());
        let mut names: HashSet<String> = e.params.iter().map(|p| p.0.clone()).filter(plain).collect();
        // A name of the header's own, which no parameter has.
        let mut own = |mut name: String| {
            while !names.insert(name.clone()) {
                name.push('_');
            }
            name
        };
        for (i, (p, t)) in e.params.iter().enumerate() {
            let p = if plain(p) { p.clone() } else { own(format!("p{i}")) };
            match t {
                Ty::Str => values.push(format!("const char *{p}")),
                Ty::List(_) => {
                    let kind = c_type(t);
                    let fixed = if e.writes >> i & 1 == 0 { "const " } else { "" };
                    values.push(format!("{fixed}{}", declare(kind, &p)));
                    values.push(format!("int64_t {}", own(format!("{p}_len"))));
                }
                _ => values.push(declare(c_type(t), &p)),
            }
        }
        if matches!(e.ret, Ty::List(_)) {
            values.push(format!("int64_t *{}", own("out_len".into())));
        } else if e.through() {
            values.push(format!("{} *{}", c_type(&e.ret), own("out".into())));
        }
        let values = if values.is_empty() { "void".into() } else { values.join(", ") };
        let _ = writeln!(s, "{}({values});", declare(if e.through() { "bool" } else { c_type(&e.ret) }, &e.symbol));
    }
    s.push_str("\n#ifdef __cplusplus\n}\n#endif\n#endif\n");
    s
}

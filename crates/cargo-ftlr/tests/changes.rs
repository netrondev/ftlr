//! Changes a small workspace step by step, as somebody does who works on it, and compares what its program
//! prints with rustc's after each step. Most of these builds go on from the image of an earlier one.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"app\", \"shapes\", \"words\", \"macros\"]\nresolver = \"2\"\n"),
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nshapes = { path = \"../shapes\" }\nwords = { path = \"../words\" }\nmacros = { path = \"../macros\" }\n",
    ),
    ("shapes/Cargo.toml", "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ("words/Cargo.toml", "[package]\nname = \"words\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nshapes = { path = \"../shapes\" }\n"),
    ("macros/Cargo.toml", "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\nproc-macro = true\n"),
    (
        "macros/src/lib.rs",
        r#"use proc_macro::TokenStream;
#[proc_macro_derive(Name)]
pub fn name(item: TokenStream) -> TokenStream {
    let mut words = item.into_iter().skip_while(|t| !matches!(t.to_string().as_str(), "struct" | "enum")).skip(1);
    let name = words.next().unwrap();
    format!("impl {name} {{ pub fn name() -> &'static str {{ \"the {name}\" }} }}").parse().unwrap()
}
"#,
    ),
    (
        "shapes/src/lib.rs",
        r#"use std::sync::atomic::{AtomicUsize, Ordering};
pub static MADE: AtomicUsize = AtomicUsize::new(0);
pub const SIDES: usize = 4;
pub trait Area {
    fn area(&self) -> f64;
    fn twice(&self) -> f64 { self.area() * 2.0 }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Rect { pub w: f64, pub h: f64 }
impl Rect {
    pub fn new(w: f64, h: f64) -> Rect { MADE.fetch_add(1, Ordering::Relaxed); Rect { w, h } }
}
impl Area for Rect { fn area(&self) -> f64 { self.w * self.h } }
impl<T: Area> Area for Vec<T> { fn area(&self) -> f64 { self.iter().map(Area::area).sum() } }
pub fn largest<T: Area + Clone>(all: &[T]) -> Option<T> {
    all.iter().max_by(|a, b| a.area().total_cmp(&b.area())).cloned()
}
pub enum Kind { Flat, Round(u8) }
pub fn kind(k: &Kind) -> String { match k { Kind::Flat => "flat".into(), Kind::Round(n) => format!("round {n}") } }
#[macro_export]
macro_rules! rect { ($w:expr, $h:expr) => { $crate::Rect::new($w as f64, $h as f64) }; }
#[cfg(test)]
mod tests {
    #[test] fn sides() { assert_eq!(super::SIDES, 4); }
    #[test] fn area() { use super::Area; assert_eq!(super::Rect::new(2.0, 3.0).area(), 6.0); }
}
"#,
    ),
    (
        "words/build.rs",
        "fn main() {\n    println!(\"cargo:rerun-if-changed=numbers.txt\");\n    let text = std::fs::read_to_string(\"numbers.txt\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{out}/numbers.rs\"), format!(\"pub const NUMBERS: &[u32] = &[{}];\\n\", text.trim())).unwrap();\n}\n",
    ),
    ("words/numbers.txt", "1, 2, 3\n"),
    ("words/src/text.txt", "one two three\n"),
    ("words/assets/more.txt", "assets of words\n"),
    ("app/assets/more.txt", "assets of app\n"),
    (
        "words/src/lib.rs",
        r#"include!(concat!(env!("OUT_DIR"), "/numbers.rs"));
pub mod count;
pub const MORE: &str = include_str!("../assets/more.txt");
pub fn variable() -> Option<&'static str> { option_env!("CHANGES_VALUE") }
pub const TEXT: &str = include_str!("text.txt");
thread_local! { pub static SEEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) }; }
pub fn see(w: &str) { SEEN.with(|s| s.borrow_mut().push(w.to_uppercase())); }
pub fn describe(r: &shapes::Rect) -> String { use shapes::Area; format!("{r:?} has {} and {} sides", r.area(), shapes::SIDES) }
"#,
    ),
    ("words/src/count.rs", "pub fn count(s: &str) -> usize { s.split_whitespace().count() }\n"),
    (
        "app/src/main.rs",
        r#"use macros::Name;
use shapes::{rect, Area, Kind};
#[derive(Name, Debug, Default)]
struct Local { a: u8 }
struct Loud(&'static str);
impl Drop for Loud { fn drop(&mut self) { println!("dropped {}", self.0); } }
fn main() {
    let _loud = Loud("one");
    let all = vec![rect!(2, 3), rect!(1, 9)];
    println!("{} {} {:?}", all.area(), all.twice(), shapes::largest(&all));
    println!("{}", words::describe(&all[0]));
    println!("{} words, numbers {:?}", words::count::count(words::TEXT), words::NUMBERS);
    words::TEXT.split_whitespace().for_each(words::see);
    words::SEEN.with(|s| println!("{:?}", s.borrow()));
    println!("{} {}", shapes::kind(&Kind::Flat), shapes::kind(&Kind::Round(3)));
    println!("{} {:?} {}", Local::name(), Local::default(), std::mem::size_of::<Local>());
    println!("made {}", shapes::MADE.load(std::sync::atomic::Ordering::Relaxed));
    println!("{}{}{:?}", words::MORE, include_str!("../assets/more.txt"), words::variable());
    // more
}
"#,
    ),
];

/// What a step does: in this file, one text takes the place of another.
type Change = (&'static str, &'static str, &'static str);
/// The name of a step, its changes, and whether it goes on from an earlier build.
const STEPS: &[(&str, &[Change], bool)] = &[
    ("the first build", &[], false),
    ("a changed program", &[("app/src/main.rs", "// more", "println!(\"more\");\n    // more")], true),
    ("changed again", &[("app/src/main.rs", "println!(\"more\");", "println!(\"even more {}\", rect!(1, 1).twice());")], true),
    (
        "new impls for types of others",
        &[
            (
                "app/src/main.rs",
                "struct Loud(",
                "impl From<Local> for String { fn from(l: Local) -> String { format!(\"local {}\", l.a) } }\nimpl Area for Local { fn area(&self) -> f64 { self.a.into() } }\nstruct Loud(",
            ),
            (
                "app/src/main.rs",
                "// more",
                "let s: String = Local { a: 7 }.into();\n    println!(\"{s} {}\", vec![Local { a: 1 }, Local { a: 2 }].area());\n    // more",
            ),
        ],
        true,
    ),
    (
        "another layout",
        &[
            ("app/src/main.rs", "{ a: u8 }\nimpl", "{ a: u8, b: u64, c: Option<Box<u8>> }\nimpl"),
            ("app/src/main.rs", "Local { a: 7 }", "Local { a: 7, ..Default::default() }"),
            ("app/src/main.rs", "vec![Local { a: 1 }, Local { a: 2 }]", "vec![Local { a: 1, ..Default::default() }]"),
        ],
        true,
    ),
    (
        "an impl less, and another drop",
        &[
            ("app/src/main.rs", "impl Area for Local { fn area(&self) -> f64 { self.a.into() } }\n", ""),
            ("app/src/main.rs", " {}\", vec![Local { a: 1, ..Default::default() }].area());", "\");"),
            ("app/src/main.rs", "let _loud = Loud(\"one\");", "let _loud = (Loud(\"two\"), Loud(\"three\"));"),
        ],
        true,
    ),
    ("a changed library", &[("shapes/src/lib.rs", "self.w * self.h }", "self.w * self.h + 0.5 }")], true),
    (
        "a constant, a static and a generic function",
        &[
            ("shapes/src/lib.rs", "SIDES: usize = 4", "SIDES: usize = 5"),
            ("shapes/src/lib.rs", "AtomicUsize::new(0)", "AtomicUsize::new(100)"),
            ("shapes/src/lib.rs", ".max_by(", ".min_by("),
        ],
        true,
    ),
    (
        "a field and a variant",
        &[
            ("shapes/src/lib.rs", "{ pub w: f64, pub h: f64 }", "{ pub name: String, pub w: f64, pub h: f64 }"),
            ("shapes/src/lib.rs", "Rect { w, h }", "Rect { name: format!(\"{w}x{h}\"), w, h }"),
            ("shapes/src/lib.rs", "Kind { Flat,", "Kind { Pointed(u64), Flat,"),
            ("shapes/src/lib.rs", "Kind::Flat => \"flat\".into(),", "Kind::Flat => \"very flat\".into(), Kind::Pointed(n) => format!(\"{n} points\"),"),
        ],
        true,
    ),
    (
        "a method of a trait",
        &[
            ("shapes/src/lib.rs", "self.area() * 2.0 }", "self.area() * 2.0 }\n    fn thrice(&self) -> f64 { self.area() * 3.0 }"),
            ("app/src/main.rs", "// more", "println!(\"{}\", all.thrice());\n    // more"),
        ],
        true,
    ),
    ("both a library and the program", &[("shapes/src/lib.rs", "+ 0.5", "+ 0.25"), ("app/src/main.rs", "\"two\"", "\"2\"")], true),
    ("a file in the program", &[("words/src/text.txt", "three", "three four five")], true),
    ("a file next to the source of the program", &[("app/assets/more.txt", "of app", "of the app")], true),
    ("a file next to the source of a library", &[("words/assets/more.txt", "of words", "of the words")], true),
    ("a module", &[("words/src/count.rs", ".count() }", ".count() * 10 }")], true),
    ("what a build script writes", &[("words/numbers.txt", "2, 3", "4, 9, 16")], true),
    ("a macro", &[("macros/src/lib.rs", "the {name}", "a {name}")], true),
    ("the program after the macro", &[("app/src/main.rs", "\"2\"", "\"2nd\"")], true),
    (
        "a function for others",
        &[
            ("app/src/main.rs", "fn main() {", "#[no_mangle]\npub extern \"C\" fn for_others() -> i32 { 5 }\nfn main() {"),
            ("app/src/main.rs", "// more", "println!(\"{}\", for_others());\n    // more"),
        ],
        true,
    ),
    ("the function for others is another one", &[("app/src/main.rs", "-> i32 { 5 }", "-> i32 { 6 }")], true),
];

fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    assert!(out.status.success(), "{c:?}:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

struct Workspace {
    dir: PathBuf,
    target: PathBuf,
    cargo: std::ffi::OsString,
}

impl Workspace {
    fn cargo(&self) -> Command {
        let mut c = Command::new(&self.cargo);
        c.current_dir(&self.dir).env("CARGO_TARGET_DIR", self.target.join("changes-built")).env_remove("CARGO_INCREMENTAL");
        // Cargo turns incremental builds off where these are set.
        c.env_remove("CI").env_remove("TF_BUILD");
        c
    }
    fn ftlr(&self) -> Command {
        let mut c = Command::new(self.target.join("release/cargo-ftlr"));
        c.current_dir(&self.dir).env("CARGO_TARGET_DIR", self.target.join("changes-built")).env_remove("CARGO_INCREMENTAL");
        c.env_remove("CI").env_remove("TF_BUILD");
        c.env("FTLR_HOME", self.target.join("ftlr-home")).env("CARGO", &self.cargo).env("FTLR_WAIT", "1");
        // The other tests leave some, too.
        c.env("FTLR_KEPT", "100");
        c
    }
    /// What earlier builds left for the next one.
    fn kept(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = vec![self.target.join("changes-built/ftlr/debug")];
        let mut files = vec![];
        while let Some(d) = all.pop() {
            for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("image-")) {
                    files.push(p);
                } else if p.is_dir() {
                    all.push(p);
                }
            }
        }
        files
    }
    fn change(&self, (file, from, to): Change) {
        let path = self.dir.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(from).count(), 1, "`{from}` in {file}");
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }
    fn output(&self, of: &str) -> String {
        String::from_utf8(run(&mut Command::new(self.target.join("changes-built").join(of).join("app"))).stdout).unwrap()
    }
}

/// The lines that tell how each test ended, sorted as they run at the same time.
fn results(o: &Output) -> Vec<String> {
    let mut all: Vec<String> =
        String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.starts_with("test ") && !l.starts_with("test result")).map(Into::into).collect();
    all.sort();
    all
}

#[test]
fn builds_after_changes_are_right() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap().to_path_buf();
    run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(&target));
    let w = Workspace { dir: target.join("changes"), target, cargo };
    for d in ["changes", "changes-built"] {
        let _ = std::fs::remove_dir_all(w.target.join(d));
    }
    for (file, text) in FILES {
        let path = w.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    for (name, changes, goes_on) in STEPS {
        changes.iter().for_each(|&c| w.change(c));
        run(w.cargo().arg("build"));
        let said = String::from_utf8(run(w.ftlr().arg("build")).stderr).unwrap();
        assert_eq!(w.output("debug"), w.output("ftlr/debug"), "after the step `{name}`");
        let went_on = said.contains("ftlr: went on from");
        assert_eq!(went_on, *goes_on, "whether `{name}` goes on from an earlier build, of which there is {:?}:\n{said}", w.kept());
    }

    for value in ["one", "two"] {
        run(w.cargo().arg("build").env("CHANGES_VALUE", value));
        run(w.ftlr().arg("build").env("CHANGES_VALUE", value));
        assert!(w.output("debug").contains(&format!("Some({value:?})")));
        assert_eq!(w.output("debug"), w.output("ftlr/debug"), "with the variable {value}");
    }

    // A mistake is told, and does no harm to the next build.
    w.change(("app/src/main.rs", "// more", "let x: u8 = \"no number\";\n    // more"));
    let failed = w.ftlr().arg("build").output().unwrap();
    assert!(!failed.status.success() && String::from_utf8_lossy(&failed.stderr).contains("error"), "{failed:?}");
    w.change(("app/src/main.rs", "let x: u8 = \"no number\";\n", "let x: u8 = 3;\n    println!(\"{x}\");\n"));
    run(w.cargo().arg("build"));
    run(w.ftlr().arg("build"));
    assert_eq!(w.output("debug"), w.output("ftlr/debug"), "after a mistake");

    // A build goes on from the first one.
    std::fs::remove_dir_all(w.target.join("changes-built/ftlr/debug/incremental")).unwrap();
    for (from, to) in [("i32 { 6 }", "i32 { 7 }"), ("i32 { 7 }", "i32 { 8 }"), ("i32 { 8 }", "i32 { 9 }")] {
        w.change(("app/src/main.rs", from, to));
        run(w.cargo().arg("build"));
        let said = String::from_utf8(run(w.ftlr().arg("build")).stderr).unwrap();
        assert_eq!(said.contains("ftlr: went on from"), to != "i32 { 7 }", "{said}");
        assert_eq!(w.output("debug"), w.output("ftlr/debug"), "with {to}");
    }

    // The programs that run tests are built like others.
    let tests = |c: &mut Command| c.args(["test", "-p", "shapes", "--lib", "--no-fail-fast"]).output().unwrap();
    for (from, to) in [("6.0)", "6.0)"), ("6.0)", "6.25)"), ("6.25)", "7.25)")] {
        w.change(("shapes/src/lib.rs", from, to));
        let (a, b) = (tests(&mut w.cargo()), tests(&mut w.ftlr()));
        assert_eq!(results(&a).len(), 2, "{a:?}");
        assert_eq!((results(&a), a.status.code()), (results(&b), b.status.code()), "tests with {to}: {b:?}");
    }
}

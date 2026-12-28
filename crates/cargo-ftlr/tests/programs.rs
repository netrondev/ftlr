//! Builds the package in `tests/programs` with rustc and with ftlr, and compares what each of its
//! programs prints and how it ends.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}
fn target() -> PathBuf {
    // `target/debug/cargo-ftlr`
    Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap().to_path_buf()
}
fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    assert!(out.status.success(), "{c:?}:\n{}", String::from_utf8_lossy(&out.stderr));
    out
}

#[test]
fn programs_do_the_same_as_with_rustc() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // An ftlr without optimization would take minutes.
    run(Command::new(&cargo).current_dir(root()).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target()));
    let to = target().join("programs");
    let build = |c: &mut Command| _ = run(c.current_dir(root().join("tests/programs")).args(["build", "--target-dir"]).arg(&to));
    build(&mut Command::new(&cargo));
    build(Command::new(target().join("release/cargo-ftlr")).env("FTLR_HOME", target().join("ftlr-home")).env("CARGO", &cargo));

    let mut names: Vec<String> = std::fs::read_dir(root().join("tests/programs/src/bin"))
        .unwrap()
        .map(|e| e.unwrap().path().file_stem().unwrap().to_str().unwrap().to_string())
        .collect();
    names.sort();
    assert!(names.len() > 90, "only {} programs", names.len());
    let wrong = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for part in names.chunks(names.len().div_ceil(8)) {
            let (to, wrong) = (&to, &wrong);
            s.spawn(move || {
                for n in part {
                    let of = |dir: &str| Command::new(to.join(dir).join(n)).output().unwrap();
                    let (a, b) = (of("debug"), of("ftlr/debug"));
                    if a.stdout != b.stdout || a.status != b.status {
                        let text = |o: &Output| format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                        wrong.lock().unwrap().push(format!("{n} with rustc: {}\n{n} with ftlr: {}", text(&a), text(&b)));
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} of {} programs differ:\n\n{}", wrong.len(), names.len(), wrong.join("\n\n"));
}

//! Builds the library for C in `tests/foreign` with rustc and with ftlr, and compares what a program in C
//! prints that is linked with it, statically and not, or loads it while it runs.

use std::path::Path;
use std::process::{Command, Output};

fn run(c: &mut Command) -> Output {
    let out = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    assert!(out.status.success(), "{c:?}:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

#[test]
fn c_can_use_a_library() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    run(Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target));
    let (from, to) = (root.join("tests/foreign"), target.join("foreign"));
    let build = |c: &mut Command| _ = run(c.current_dir(&from).args(["build", "--target-dir"]).arg(&to));
    build(&mut Command::new(&cargo));
    build(Command::new(target.join("release/cargo-ftlr")).env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo));

    let text = |how: &str, dir: &str| {
        let (dir, main) = (to.join(dir), from.join("main.c"));
        let program = dir.join(how);
        let mut c = Command::new("cc");
        c.arg(&main).arg("-o").arg(&program);
        match how {
            "linked" => c.arg(dir.join("libforeign.so")).arg(format!("-Wl,-rpath,{}", dir.display())),
            "static" => c.arg(dir.join("libforeign.a")).args(["-lgcc_s", "-lm", "-lpthread", "-ldl"]),
            _ => c.args(["-DLOAD", "-ldl"]),
        };
        run(&mut c);
        String::from_utf8(run(Command::new(&program).arg(dir.join("libforeign.so"))).stdout).unwrap()
    };
    for how in ["linked", "static", "loaded"] {
        let (a, b) = (text(how, "debug"), text(how, "ftlr/debug"));
        assert!(a.contains("wrong: 1"), "{a}");
        assert_eq!(a, b, "{how}");
    }
}

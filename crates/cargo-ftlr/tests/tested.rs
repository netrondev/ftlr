//! Runs the tests of the package in `tests/tested` with cargo and with `cargo ftlr`, and compares how
//! each of them ends. Some fail, as they should.

use std::path::Path;
use std::process::Command;

#[test]
fn tests_end_the_same_as_with_rustc() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let target = Path::new(env!("CARGO_BIN_EXE_cargo-ftlr")).ancestors().nth(2).unwrap();
    let built = Command::new(&cargo).current_dir(root).args(["build", "--release", "-p", "cargo-ftlr", "--target-dir"]).arg(target).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    let ends = |c: &mut Command| {
        let out =
            c.current_dir(root.join("tests/tested")).args(["test", "--tests", "--no-fail-fast", "--target-dir"]).arg(target.join("tested")).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        // `test tests::panics - should panic ... ok`
        let mut ends: Vec<String> =
            text.lines().filter(|l| l.starts_with("test ") && l.contains(" ... ") || l.starts_with("error: test ")).map(String::from).collect();
        ends.sort();
        assert!(!out.status.success() && ends.len() > 15, "{text}{}", String::from_utf8_lossy(&out.stderr));
        ends
    };
    let with_rustc = ends(&mut Command::new(&cargo));
    let with_ftlr = ends(Command::new(target.join("release/cargo-ftlr")).env("FTLR_HOME", target.join("ftlr-home")).env("CARGO", &cargo));
    assert_eq!(with_rustc, with_ftlr);
}

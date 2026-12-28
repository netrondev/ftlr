//! Compiles each program in `programs/` with this backend and with LLVM, and compares what they print.

use std::path::Path;
use std::process::Command;

fn check(name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let backend = root.join(format!("../../target/{profile}/librustc_codegen_ftl.so"));
    let src = root.join(format!("tests/programs/{name}.rs"));
    let build = |out: String, backend: Option<&Path>, flags: &[&str]| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(out);
        let mut c = Command::new(std::env::var("RUSTC").unwrap_or("rustc".into()));
        c.env_remove("LD_LIBRARY_PATH").env("FTL_VERIFY", "1").arg(&src).arg("-o").arg(&out);
        c.args(["--edition=2024", "-Cpanic=abort", "-Awarnings"]).args(flags);
        if let Some(b) = backend {
            c.arg(format!("-Zcodegen-backend={}", b.display()));
        }
        let r = c.output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        let r = Command::new(&out).output().unwrap();
        (r.status, String::from_utf8(r.stdout).unwrap(), String::from_utf8_lossy(&r.stderr).into_owned())
    };
    let want = build(format!("{name}.llvm"), None, &[]);
    assert!(want.0.success(), "{want:?}");
    for (k, flags) in [&["-Cdebug-assertions=on"][..], &["-O"]].iter().enumerate() {
        let got = build(format!("{name}.ftl{k}"), Some(&backend), flags);
        for (n, (g, w)) in got.1.lines().zip(want.1.lines()).enumerate() {
            assert_eq!(g, w, "{name} {flags:?}, line {}", n + 1);
        }
        assert_eq!((got.0, got.1.len()), (want.0, want.1.len()), "{name} {flags:?}: {}", got.2);
    }
}

macro_rules! programs {
    ($($n:ident)*) => { $(#[test] fn $n() { check(stringify!($n)); })* };
}
programs!(floats ints lang rng simd threads vectors);

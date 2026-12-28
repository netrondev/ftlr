//! `cargo ftlr build`, `run`, `test`, ..: cargo with ftlr as its compiler.
//!
//! The same program is what cargo then calls in place of rustc (see `unit`).

mod home;
mod kept;
mod unit;

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, exit};

const HELP: &str = "\
Builds Rust packages with ftlr, a fast compiler for development builds.

Usage: cargo ftlr COMMAND [OPTIONS of that cargo command]

Commands:
  build, run, test, bench, check    like those of cargo, compiled by ftlr
  setup [--library DIR]             gets the standard library ready (done when first needed)
  clean                             removes what was built here

What it builds goes to `target/ftlr`, apart from what rustc builds.
Documentation tests are not run.

Environment:
  FTLR_HOME      where the standard library is kept (default ~/.cache/ftlr)
  FTLR_JOBS      how many programs are compiled at the same time
  FTLR_KEPT      how many programs are kept ready for quick builds after a change, with 1 to
                 4 GB for each in `target/ftlr` (default 4; 0 turns this off)
  FTL_MEMORY     the most GB that one compilation may take";

/// Ends with an error message.
pub fn fail(what: &str) -> ! {
    eprintln!("error: {what}");
    exit(1)
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Cargo gives a wrapper the path of rustc first.
    if std::env::var_os("FTLR_OUTER").is_some() && args.first().is_some_and(|a| PathBuf::from(a).file_stem().is_some_and(|s| s == "rustc")) {
        return unit::compile(&args[0], &args[1..]);
    }
    let mut args: Vec<String> = args.into_iter().map(|a| a.into_string().unwrap_or_else(|_| fail("an argument is not Unicode"))).collect();
    if args.first().is_some_and(|a| a == "ftlr") {
        args.remove(0);
    }
    let Some(command) = args.first().cloned() else {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    };
    match command.as_str() {
        "-h" | "--help" | "help" => println!("{HELP}"),
        "-V" | "--version" => println!("ftlr {}", env!("CARGO_PKG_VERSION")),
        "setup" => {
            let library = args.iter().position(|a| a == "--library").and_then(|k| args.get(k + 1)).map(PathBuf::from);
            home::setup(library);
        }
        "__keep" => kept::keep(&args[1..]),
        _ => cargo(&command, args),
    }
    ExitCode::SUCCESS
}

/// Runs cargo with this program as the wrapper of rustc.
fn cargo(command: &str, mut args: Vec<String>) -> ! {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let own = args.iter().take_while(|a| *a != "--").position(|a| a == "--target-dir" || a.starts_with("--target-dir="));
    let mut target = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    if let Some(k) = own {
        // Not next to what rustc builds, which cargo could not tell from this.
        let given = args.remove(k);
        let dir = given.strip_prefix("--target-dir=").map(str::to_string);
        target = Some(PathBuf::from(dir.unwrap_or_else(|| if k < args.len() { args.remove(k) } else { fail("`--target-dir` needs a directory") })));
    } else if target.is_none() {
        let mut ask = Command::new(&cargo);
        ask.args(["metadata", "--no-deps", "--format-version=1"]);
        for (k, a) in args.iter().enumerate() {
            if a == "--manifest-path" {
                ask.args(args[k..].iter().take(2));
            } else if a.starts_with("--manifest-path=") {
                ask.arg(a);
            }
        }
        let out = ask.output().unwrap_or_else(|e| no_cargo(e));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        target = text.split_once("\"target_directory\":\"").and_then(|t| Some(PathBuf::from(t.1.split_once('"')?.0.replace("\\\\", "\\"))));
    }
    let given =
        |args: &[String], names: &[&str]| args.iter().take_while(|a| *a != "--").any(|a| names.iter().any(|n| a == n || a.starts_with(&format!("{n}="))));
    if matches!(command, "test" | "t") && given(&args, &["--doc"]) {
        fail("ftlr does not run the tests in documentation: use `cargo test --doc`");
    }
    if matches!(command, "clippy" | "fmt" | "miri") {
        fail(&format!("this does not need ftlr: use `cargo {command}`"));
    }
    if matches!(command, "test" | "t")
        && !given(&args, &["--lib", "--bin", "--bins", "--test", "--tests", "--example", "--examples", "--bench", "--benches", "--all-targets"])
    {
        // All but the tests in documentation, which only rustdoc can compile.
        args.insert(1, "--tests".into());
    }
    // Then only what the programs use of a library is looked at.
    let programs = matches!(command, "run" | "r" | "test" | "t" | "bench")
        || given(&args, &["--bin", "--bins", "--example", "--examples", "--test", "--tests", "--bench", "--benches"])
            && !given(&args, &["--lib", "--all-targets"]);
    let mut c = Command::new(cargo);
    c.args(&args);
    if let Some(t) = target {
        let t = t.join("ftlr");
        // Cargo keeps what the compiler says about itself, and asks again only if this program changed.
        let (kept, changed) = (t.join(".rustc_info.json"), |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        if changed(&kept) < changed(&home::ftlr()) {
            let _ = std::fs::remove_file(&kept);
        }
        c.env("CARGO_TARGET_DIR", t);
    }
    if command != "clean" {
        home::setup_once();
        // What cargo adds to this is what a crate may ask for with `env!`.
        let names: Vec<String> = std::env::vars_os().filter_map(|v| v.0.into_string().ok()).collect();
        c.env("FTLR_OUTER", names.join(",")).env("FTLR_WANTED", if programs { "programs" } else { "all" });
        c.env("RUSTC_WRAPPER", std::env::current_exe().unwrap());
    }
    no_cargo(c.exec())
}

fn no_cargo(e: std::io::Error) -> ! {
    match e.kind() {
        std::io::ErrorKind::NotFound => fail("cargo is not installed, or not in PATH: https://rustup.rs has it"),
        _ => fail(&format!("cargo does not start: {e}")),
    }
}

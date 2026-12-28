//! `librustc_driver` links to the toolchain's own libLLVM, which is outside the default search path.
fn main() {
    let rustc = std::env::var("RUSTC").unwrap();
    // Cargo's LD_LIBRARY_PATH leads rustc to the copy of its library that has no libLLVM beside it.
    let mut cmd = std::process::Command::new(rustc);
    let out = cmd.args(["--print", "sysroot"]).env_remove("LD_LIBRARY_PATH").output().unwrap();
    assert!(out.status.success(), "rustc --print sysroot: {}", String::from_utf8_lossy(&out.stderr));
    println!("cargo::rustc-link-search=native={}/lib", String::from_utf8(out.stdout).unwrap().trim());
    println!("cargo::rerun-if-changed=build.rs");
}

//! The library image has pointers to code and constants, so `ftlr` always goes to one address.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-arg-bin=ftlr=-no-pie");
}

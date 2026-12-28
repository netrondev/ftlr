//! `Path` and what it is made of.

use std::path::PathBuf;
fn main() {
    let out = std::ffi::OsString::from("/tmp/x");
    let n = String::from("ring_core");
    let p = PathBuf::from(out).join(format!("lib{}.a", n));
    println!(
        "{p:?} {:?} {:?}",
        p.file_name(),
        p.components().collect::<Vec<_>>()
    );
    println!("{:?}", p.file_name().and_then(|f| f.to_str()));
    let q = PathBuf::from("/tmp/x").join("libring.a");
    println!("{q:?} {:?}", q.file_name());
}

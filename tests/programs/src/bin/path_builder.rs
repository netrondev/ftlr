//! A builder over paths.

use std::path::{Path, PathBuf};
struct C {
    v: Vec<PathBuf>,
    on: bool,
}
impl C {
    fn meta(&mut self, b: bool) -> &mut C {
        self.on = b;
        self
    }
    fn compile(&self, o: &str) {
        println!("{o} {}", self.v.len());
    }
    fn file<P: AsRef<Path>>(&mut self, p: P) -> &mut C {
        self.v.push(p.as_ref().to_path_buf());
        self
    }
}
fn build<'a>(
    root: &Path,
    out: &Path,
    lib_name: &str,
    srcs: impl Iterator<Item = &'a PathBuf>,
    objs: &[PathBuf],
) {
    let mut c = C {
        v: vec![],
        on: true,
    };
    srcs.for_each(|s| {
        c.file(root.join(s));
    });
    objs.iter().for_each(|o| {
        c.file(o);
    });
    let lib_path = PathBuf::from(out).join(format!("lib{}.a", lib_name));
    let _ = c.meta(false);
    c.compile(
        lib_path
            .file_name()
            .and_then(|f| f.to_str())
            .expect("No filename"),
    );
    println!("cargo:rustc-link-lib=static={}", lib_name);
}
fn main() {
    let a = vec![PathBuf::from("a.c")];
    let o: Vec<PathBuf> = vec![];
    let name = "ring_core_0_17_14_";
    let t = vec![PathBuf::from("t.c")];
    let libs = [
        (name, &a[..], &a[..], &o[..]),
        (&(String::from(name) + "_test"), &t[..], &[], &[]),
    ];
    let (r, out) = (Path::new("/r"), PathBuf::from("/o"));
    libs.iter().for_each(|&(n, s, asm, obj)| {
        let s = s.iter().chain(asm);
        build(r, &out, n, s, obj)
    });
}

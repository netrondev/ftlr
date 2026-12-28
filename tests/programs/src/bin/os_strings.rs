//! `OsStr` in pointers and tuples, and `into`.

use std::ffi::{OsStr, OsString};
use std::sync::Arc;
fn a(v: &mut Vec<OsString>, s: &OsStr) {
    v.push(s.into());
}
fn c(v: &mut Vec<OsString>, l: &[Arc<OsStr>]) {
    v.extend(l.iter().map(|x| (&**x).into()));
}
fn d(v: &mut Vec<(OsString, OsString)>, l: &[(Arc<OsStr>, Arc<OsStr>)]) {
    for (a, b) in l.iter() {
        v.push((a.as_ref().into(), b.as_ref().into()));
    }
}
fn e(n: i32) -> i32 {
    let mut s = 0;
    match n {
        1 => s += 1,
        _ => {
            s += 2;
            _ = s;
        }
    }
    _ = n;
    s
}
fn main() {
    let mut v = vec![];
    let l: Vec<Arc<OsStr>> = vec![OsStr::new("x").into()];
    a(&mut v, OsStr::new("a"));
    c(&mut v, &l);
    println!("{v:?}");
    let mut w = vec![];
    d(&mut w, &[(l[0].clone(), l[0].clone())]);
    println!("{w:?} {}", e(3));
}

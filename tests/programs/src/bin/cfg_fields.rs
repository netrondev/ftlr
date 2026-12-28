//! Fields of variants that a `cfg` leaves out.

use std::collections::HashMap;
// Fields that a cfg leaves out, and an index that is a reference to a reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum E {
    A(#[cfg(any())] String),
    B {
        #[cfg(any())]
        x: String,
    },
    C(#[cfg(any())] String, u8),
}
fn f<K: std::hash::Hash + Eq + Clone, V: Copy>(m: &HashMap<K, V>, ks: &[K]) -> Vec<V> {
    let mut o = vec![];
    'a: for k in ks.iter() {
        if o.len() > 5 {
            continue 'a;
        }
        let v = m[&k];
        o.push(v);
    }
    o
}
fn main() {
    println!(
        "{:?} {:?} {:?} {}",
        E::A(),
        E::B {},
        E::C(3),
        E::A() == E::A().clone()
    );
}

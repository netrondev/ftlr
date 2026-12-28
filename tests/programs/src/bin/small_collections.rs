//! Vectors, maps and how they are shown.

use std::collections::BTreeMap;
fn main() {
    let v = vec![1, 2];
    println!("{} {:?}", v.len(), v);
    let mut w = Vec::new();
    w.push(5);
    w.push(6);
    println!("{} {:?}", w.len(), w);
    let c: Vec<i32> = (0..4).map(|i| i * 3).collect();
    println!("{} {:?}", c.len(), c);
    let mut m = BTreeMap::new();
    m.insert(2, 'b');
    m.insert(1, 'a');
    println!("{} {:?}", m.len(), m);
    let n: BTreeMap<i32, char> = [(3, 'x'), (1, 'y')].into_iter().collect();
    println!("{} {:?}", n.len(), n);
    let s: &dyn std::any::Any = &"text";
    println!(
        "{:?} {}",
        s.downcast_ref::<&'static str>(),
        s.is::<String>()
    );
}

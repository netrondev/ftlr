//! Iterators that are cloned while they borrow.

use std::collections::HashMap;
struct B {
    shapes: HashMap<String, u32>,
    n: u32,
    out: Vec<String>,
}
impl B {
    fn emit(&mut self, ids: &[&str]) -> u32 {
        let written = ids.iter().filter_map(|d| {
            let s = self.shapes.get(*d)?;
            Some((d, *s))
        });
        let mut whole = written.clone().filter(|(d, _)| !d.is_empty());
        let only = whole.next().filter(|_| whole.next().is_none());
        let mut written = written;
        let r = written.find(|(d, _)| d.len() > 1);
        let x = only.or(r).map_or(0, |(_, s)| s);
        self.out.push(x.to_string());
        self.n += x;
        self.n
    }
    fn two(&mut self) -> u32 {
        let f = |k: u32| self.n + k;
        let g = f.clone();
        let h = f;
        g(1) + h(2)
    }
}
fn main() {
    let mut b = B {
        shapes: [("a".to_string(), 3), ("bb".to_string(), 4)].into(),
        n: 1,
        out: vec![],
    };
    println!("{} {} {:?}", b.emit(&["a", "bb"]), b.two(), b.out);
}

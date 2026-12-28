//! Functions with lifetimes given to iterators.

use std::collections::{BTreeMap, BTreeSet};
struct U {
    id: Option<String>,
    n: u32,
}
fn ids<'r>(v: impl IntoIterator<Item = &'r U>) -> impl Iterator<Item = &'r str> {
    v.into_iter()
        .filter(|u| u.n > 1)
        .map(|u| u.id.as_deref().unwrap_or("-"))
}
fn all<'r>(m: &'r BTreeMap<&'r str, Vec<U>>) -> BTreeSet<&'r str> {
    m.values().flat_map(ids).collect::<BTreeSet<_>>()
}
#[derive(Clone, Copy)]
struct Cd(u32, bool);
impl From<Cd> for (u32, bool) {
    fn from(c: Cd) -> Self {
        (c.0, c.1)
    }
}
struct Node<N> {
    n: u32,
    near: N,
}
fn build<N: Iterator<Item = u32>>(i: impl IntoIterator<Item = Node<N>>) -> Vec<(u32, usize)> {
    let v: Vec<_> = i.into_iter().collect();
    v.into_iter().map(|x| (x.n, x.near.count())).collect()
}
fn nodes(m: &BTreeMap<u32, Vec<Cd>>) -> Vec<(u32, usize)> {
    build(m.keys().copied().map(|n| {
        Node {
            n,
            near: m[&n]
                .iter()
                .copied()
                .map(Into::into)
                .filter_map(move |(k, d): (u32, bool)| d.then_some(k)),
        }
    }))
}
fn nodes2(m: &BTreeMap<u32, Vec<Cd>>) -> Vec<(u32, usize)> {
    build(m.keys().copied().map(|n| {
        Node {
            n,
            near: m[&n]
                .iter()
                .copied()
                .map(<(u32, bool)>::from)
                .filter_map(move |(k, d)| d.then_some(k)),
        }
    }))
}
fn main() {
    let mut m = BTreeMap::new();
    m.insert(
        "a",
        vec![
            U {
                id: Some("x".into()),
                n: 3,
            },
            U { id: None, n: 1 },
        ],
    );
    m.insert("b", vec![U { id: None, n: 7 }]);
    println!("{:?}", all(&m));
    let g = BTreeMap::from([
        (1, vec![Cd(2, true), Cd(3, false)]),
        (2, vec![Cd(4, true), Cd(5, true)]),
    ]);
    println!("{:?} {:?}", nodes(&g), nodes2(&g));
}

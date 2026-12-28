//! Visitors that give iterators over parts of a tree.

struct T {
    g: Vec<D>,
    i: Vec<I>,
}
struct D {
    e: Vec<E>,
}
struct I {
    e: Vec<E>,
}
#[derive(Debug)]
struct E(u32, Vec<E>);
trait Vis<U: 'static> {
    fn visit(&self) -> impl Iterator<Item = &U>;
    fn visit_mut(&mut self) -> impl Iterator<Item = &mut U>;
}
trait Dy {
    fn kids<'a>(&'a self) -> Box<dyn Iterator<Item = &'a E> + 'a>;
}
impl Dy for E {
    fn kids<'a>(&'a self) -> Box<dyn Iterator<Item = &'a E> + 'a> {
        Box::new(
            std::iter::once(self)
                .flat_map(|e| e.1.iter())
                .flat_map(|e| std::iter::once(e).chain(e.kids())),
        )
    }
}
impl Vis<E> for T {
    fn visit(&self) -> impl Iterator<Item = &E> {
        std::iter::empty()
            .chain(
                std::iter::once(&self.g)
                    .flat_map(|x| x.iter())
                    .flat_map(|x| x.e.iter()),
            )
            .chain(std::iter::once(&self.i).flat_map(|x| {
                x.iter().flat_map(|x| {
                    let b: Box<dyn Iterator<Item = &E>> =
                        Box::new(x.e.iter().flat_map(|e| e.kids()));
                    b
                })
            }))
    }
    fn visit_mut(&mut self) -> impl Iterator<Item = &mut E> {
        std::iter::empty().chain(
            std::iter::once(&mut self.g)
                .flat_map(|x| x.iter_mut())
                .flat_map(|x| x.e.iter_mut()),
        )
    }
}
fn main() {
    let mut t = T {
        g: vec![D {
            e: vec![E(1, vec![]), E(2, vec![E(5, vec![])])],
        }],
        i: vec![I {
            e: vec![E(3, vec![E(4, vec![E(6, vec![])])])],
        }],
    };
    for e in t.visit_mut() {
        e.0 += 1
    }
    println!("{:?}", t.visit().skip(1).map(|e| e.0).collect::<Vec<_>>());
}

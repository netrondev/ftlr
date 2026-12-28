//! Iterators over trees in boxes.

struct Un {
    operand: Ex,
}
enum Ex {
    Un(Box<Un>),
    Lit(i32),
    Par(Box<Un>),
}
impl Un {
    fn v<'a>(&'a self) -> impl Iterator<Item = &'a Ex> + 'a {
        std::iter::once(self).map(|x| &x.operand).flat_map(|x| {
            std::iter::once(x).flat_map(|x| -> Box<dyn Iterator<Item = _>> {
                match x {
                    Ex::Un(x) => Box::new(std::iter::once(x).map(|x| &x.operand)),
                    Ex::Par(x) => Box::new(std::iter::once(x).map(|x| &x.operand)),
                    _ => Box::new(std::iter::empty()),
                }
            })
        })
    }
}
trait V {
    fn all<'a>(&'a self) -> Box<dyn Iterator<Item = &'a Ex> + 'a>;
}
impl V for Un {
    fn all<'a>(&'a self) -> Box<dyn Iterator<Item = &'a Ex> + 'a> {
        Box::new(self.v())
    }
}
fn main() {
    let u = Un {
        operand: Ex::Un(Box::new(Un {
            operand: Ex::Lit(4),
        })),
    };
    for e in u.all() {
        if let Ex::Lit(n) = e {
            println!("{n}");
        }
    }
    println!("{}", u.v().count());
    let _ = Ex::Par;
}

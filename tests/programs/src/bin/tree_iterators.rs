//! Iterators over trees, as the visitors of `wgsl-parse` make them.

struct Un {
    operand: Ex,
}
enum Ex {
    Un(Box<Un>),
    Lit(i32),
    Call(Vec<Ex>),
}
fn exs(e: &Ex) -> impl Iterator<Item = &Ex> {
    match e {
        Ex::Un(u) => Box::new(core::iter::once(&**u).map(|u| &u.operand).flat_map(|x| {
            core::iter::once(x).flat_map(|y| Box::new(exs(y)) as Box<dyn Iterator<Item = &Ex>>)
        })) as Box<dyn Iterator<Item = &Ex>>,
        Ex::Lit(_) => Box::new(core::iter::once(e)),
        Ex::Call(v) => Box::new(v.iter().flat_map(|x| exs(x)).chain(core::iter::empty())),
    }
}
fn main() {
    let t = Ex::Un(Box::new(Un {
        operand: Ex::Call(vec![
            Ex::Lit(1),
            Ex::Un(Box::new(Un {
                operand: Ex::Lit(5),
            })),
            Ex::Lit(9),
        ]),
    }));
    let v: Vec<i32> = exs(&t)
        .map(|e| if let Ex::Lit(n) = e { *n } else { 0 })
        .collect();
    println!(
        "{v:?} {:?} {}",
        exs(&t).nth(1).is_some(),
        std::env::consts::ARCH
    );
}

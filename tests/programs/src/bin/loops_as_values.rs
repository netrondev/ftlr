//! Computations that go on where they stopped.

use std::ops::ControlFlow;
trait Cont: Sized {
    type Output;
    type Buf;
    fn resume(self, v: Option<Self::Buf>) -> Res<Self>;
}
enum Res<L: Cont> {
    Load { load: i32, cont: L },
    Output(L::Output),
}
struct Simple<T, F>(F, std::marker::PhantomData<T>);
impl<T, F: FnOnce(i32) -> T> Cont for Simple<T, F> {
    type Output = T;
    type Buf = i32;
    fn resume(self, v: Option<i32>) -> Res<Self> {
        Res::Output((self.0)(v.unwrap_or(1)))
    }
}
struct Looping<T, L, F>
where
    L: Cont,
    F: FnMut(L::Output) -> ControlFlow<T, Res<L>>,
{
    c: L,
    m: F,
    t: std::marker::PhantomData<T>,
}
impl<T, L, F> Looping<T, L, F>
where
    L: Cont,
    F: FnMut(L::Output) -> ControlFlow<T, Res<L>>,
{
    fn new_lookup(mut r: Res<L>, mut m: F) -> Res<Self> {
        loop {
            match r {
                Res::Output(l) => match m(l) {
                    ControlFlow::Break(t) => return Res::Output(t),
                    ControlFlow::Continue(r2) => {
                        r = r2;
                    }
                },
                Res::Load { load, cont } => {
                    return Res::Load {
                        load,
                        cont: Looping {
                            c: cont,
                            m,
                            t: std::marker::PhantomData,
                        },
                    };
                }
            }
        }
    }
}
impl<T, L, F> Cont for Looping<T, L, F>
where
    L: Cont,
    F: FnMut(L::Output) -> ControlFlow<T, Res<L>>,
{
    type Output = T;
    type Buf = L::Buf;
    fn resume(self, v: Option<Self::Buf>) -> Res<Self> {
        let r = self.c.resume(v);
        Looping::new_lookup(r, self.m)
    }
}
fn main() {
    let s = Simple(|x: i32| x + 1, std::marker::PhantomData);
    let l = Looping {
        c: s,
        m: |x: i32| {
            if x > 5 {
                ControlFlow::Break(x * 2)
            } else {
                ControlFlow::Continue(Res::Output(x + 3))
            }
        },
        t: std::marker::PhantomData,
    };
    match l.resume(Some(1)) {
        Res::Output(x) => println!("{x}"),
        Res::Load { load, .. } => println!("load {load}"),
    }
}

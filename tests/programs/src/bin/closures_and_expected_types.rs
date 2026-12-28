//! The type of a closure's parameters comes from what the whole call has to give.
use std::io::{self, BufRead, Read};
trait Arb: Sized {
    type Parameters: Default;
    type S: Str<Value = Self>;
    fn arbitrary_with(a: Self::Parameters) -> Self::S;
}
trait Str {
    type Value;
    fn get(&self) -> Self::Value;
}
struct SMap<S, F>(S, F);
impl<S: Str, O, F: Fn(S::Value) -> O> Str for SMap<S, F> {
    type Value = O;
    fn get(&self) -> O {
        (self.1)(self.0.get())
    }
}
struct Fixed<T>(fn() -> T);
impl<T> Str for Fixed<T> {
    type Value = T;
    fn get(&self) -> T {
        (self.0)()
    }
}
type SMapped<I, O> = SMap<<I as Arb>::S, fn(I) -> O>;
fn static_map<S: Str, O>(s: S, f: fn(S::Value) -> O) -> SMap<S, fn(S::Value) -> O> {
    SMap(s, f)
}
fn arbitrary_with<S, A>(args: A::Parameters) -> S
where
    S: Str<Value = A>,
    A: Arb<S = S>,
{
    A::arbitrary_with(args)
}
impl Arb for &'static [u8] {
    type Parameters = u8;
    type S = Fixed<Self>;
    fn arbitrary_with(_: u8) -> Self::S {
        Fixed(|| b"ab\ncd")
    }
}
struct Pair<A, B>(A, B);
impl<A: Str, B: Str> Str for Pair<A, B> {
    type Value = (A::Value, B::Value);
    fn get(&self) -> Self::Value {
        (self.0.get(), self.1.get())
    }
}
impl<A: Arb, B: Arb> Arb for (A, B) {
    type Parameters = (A::Parameters, B::Parameters);
    type S = Pair<A::S, B::S>;
    fn arbitrary_with(a: Self::Parameters) -> Self::S {
        Pair(A::arbitrary_with(a.0), B::arbitrary_with(a.1))
    }
}
impl<A: Read + Arb, B: Read + Arb> Arb for io::Chain<A, B> {
    type Parameters = (A::Parameters, B::Parameters);
    type S = SMapped<(A, B), Self>;
    fn arbitrary_with(args: Self::Parameters) -> Self::S {
        static_map(arbitrary_with(args), |(a, b)| a.chain(b))
    }
}
impl<B: BufRead + Arb> Arb for io::Lines<B> {
    type Parameters = B::Parameters;
    type S = SMapped<B, Self>;
    fn arbitrary_with(args: Self::Parameters) -> Self::S {
        static_map(arbitrary_with(args), |b| b.lines())
    }
}
fn main() {
    let mut s = String::new();
    io::Chain::<&[u8], &[u8]>::arbitrary_with((1, 2))
        .get()
        .read_to_string(&mut s)
        .unwrap();
    println!("{s:?}");
    println!(
        "{:?}",
        io::Lines::<&[u8]>::arbitrary_with(1)
            .get()
            .map(|l| l.unwrap())
            .collect::<Vec<_>>()
    );
}

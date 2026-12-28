//! Maps that are indexed with references to references.

use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::ops::Deref;
struct G<K: Debug + Hash + Eq + Ord + PartialOrd, V> {
    m: HashMap<K, V>,
    l: Vec<K>,
}
fn f<K: Debug + Hash + PartialEq + Eq + Ord + PartialOrd, V: Copy>(g: &G<K, V>) -> Vec<V> {
    let mut o = vec![];
    let l: Vec<(u8, &Vec<K>)> = vec![(1, &g.l)];
    for (_, ks) in l {
        for k in ks.iter() {
            let v = g.m[&k];
            o.push(v);
        }
    }
    o
}
pub struct Dg<T: ?Sized>(Box<dyn Deref<Target = T>>);
impl<T: ?Sized> Deref for Dg<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
trait Ac<T> {
    type G: Deref<Target = T>;
    fn load(&self) -> Self::G;
}
trait Dy<T> {
    fn load(&self) -> Dg<T>;
}
impl<T, A: Ac<T> + ?Sized, P: Deref<Target = A>> Ac<T> for P {
    type G = A::G;
    fn load(&self) -> Self::G {
        self.deref().load()
    }
}
impl<T> Ac<T> for dyn Dy<T> + '_ {
    type G = Dg<T>;
    fn load(&self) -> Self::G {
        self.load()
    }
}
struct Conv<D>(D);
impl<T, D> Ac<T> for Conv<D>
where
    D: Deref,
    D::Target: Dy<T>,
{
    type G = Dg<T>;
    fn load(&self) -> Self::G {
        self.0.load()
    }
}
struct S(i32);
impl Dy<i32> for S {
    fn load(&self) -> Dg<i32> {
        Dg(Box::new(Box::new(self.0)))
    }
}
mod t {
    #[derive(Debug, Clone, Copy)]
    pub struct Fx(i32);
    impl Fx {
        pub const fn from_bits(x: i32) -> Self {
            Self(x)
        }
        pub fn to_bits(self) -> i32 {
            self.0
        }
    }
}
#[derive(Debug)]
struct Fx(i32);
fn adj(c: Fx) -> Option<Fx> {
    use t::Fx;
    Some(Fx(Fx::from_bits(c.0).to_bits() + 1))
}
#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(transparent)]
struct Raw<const N: usize>([u8; N]);
macro_rules! raw { ($($u:ty),*) => { $( impl Raw<{ size_of::<$u>() }> { const fn al(x: $u) -> Self { Self(x.to_le_bytes()) } const fn arr<const N: usize>(a: [$u; N]) -> [Self; N] { let mut r = [Self([0; { size_of::<$u>() }]); N]; let mut i = 0; while i < N { r[i] = Self::al(a[i]); i += 1; } r } } )* } }
raw!(u16, u32, u64);
fn main() {
    let g = G {
        m: HashMap::from([(1, 'a'), (2, 'b')]),
        l: vec![2, 1],
    };
    println!("{:?}", f(&g));
    println!(
        "{} {}",
        *Dg::<i32>(Box::new(Box::new(5))),
        *Conv(Box::new(S(8))).load()
    );
    println!("{:?}", adj(Fx(3)));
    println!("{:?} {:?}", Raw::<4>::arr([1u32, 2]), Raw::<2>::al(7));
}

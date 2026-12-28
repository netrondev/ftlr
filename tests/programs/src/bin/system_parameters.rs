//! Generic associated types with two lifetimes, as `bevy` uses them.

use std::marker::PhantomData;
use std::ops::Deref;
unsafe trait SP: Sized {
    type State;
    type Item<'w, 's>: SP<State = Self::State>;
    fn get<'w, 's>(s: &'s Self::State) -> Self::Item<'w, 's>;
}
unsafe trait RO: SP {}
type SPI<'w, 's, P> = <P as SP>::Item<'w, 's>;
struct Res<'w, T: 'static>(&'w T);
impl<'w, T> Deref for Res<'w, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}
unsafe impl<'a, T: Default + 'static> SP for Res<'a, T> {
    type State = T;
    type Item<'w, 's> = Res<'w, T>;
    fn get<'w, 's>(_: &'s T) -> Res<'w, T> {
        Res(Box::leak(Box::default()))
    }
}
unsafe impl<'a, T: Default + 'static> RO for Res<'a, T> {}
struct Extract<'w, 's, P>
where
    P: RO + 'static,
{
    item: SPI<'w, 's, P>,
}
struct ES<P: SP + 'static> {
    s: P::State,
    _p: PhantomData<P>,
}
unsafe impl<P> RO for Extract<'_, '_, P> where P: RO {}
unsafe impl<P> SP for Extract<'_, '_, P>
where
    P: RO,
{
    type State = ES<P>;
    type Item<'w, 's> = Extract<'w, 's, P>;
    fn get<'w, 's>(s: &'s ES<P>) -> Extract<'w, 's, P> {
        Extract { item: P::get(&s.s) }
    }
}
impl<'w, 's, P> Deref for Extract<'w, 's, P>
where
    P: RO,
{
    type Target = SPI<'w, 's, P>;
    fn deref(&self) -> &Self::Target {
        &self.item
    }
}
impl<'a, 'w, 's, P> IntoIterator for &'a Extract<'w, 's, P>
where
    P: RO,
    &'a SPI<'w, 's, P>: IntoIterator,
{
    type Item = <&'a SPI<'w, 's, P> as IntoIterator>::Item;
    type IntoIter = <&'a SPI<'w, 's, P> as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&self.item).into_iter()
    }
}
impl<'a, 'w, T: Default> IntoIterator for &'a Res<'w, Vec<T>> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
trait Mat: Default + 'static {
    const N: usize;
}
#[derive(Default)]
struct Set<M: Mat> {
    changed: Vec<u32>,
    m: PhantomData<M>,
}
#[derive(Default)]
struct M1;
impl Mat for M1 {
    const N: usize = 7;
}
fn sys<M: Mat>(e: Extract<Res<Set<M>>>) -> usize {
    let mut n = M::N;
    for x in e.changed.iter() {
        n += *x as usize;
    }
    n
}
fn sys2(e: Extract<Res<Vec<u32>>>) -> usize {
    let mut n = 1;
    for x in &e {
        n += *x as usize;
    }
    n
}
fn main() {
    let s = ES::<Res<Set<M1>>> {
        s: Set::default(),
        _p: PhantomData,
    };
    println!("{}", sys(<Extract<Res<Set<M1>>> as SP>::get(&s)));
    let s = ES::<Res<Vec<u32>>> {
        s: vec![],
        _p: PhantomData,
    };
    println!("{}", sys2(<Extract<Res<Vec<u32>>> as SP>::get(&s)));
}

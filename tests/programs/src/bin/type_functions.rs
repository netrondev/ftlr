//! Functions from types to types.

use std::marker::PhantomData;
pub struct Ne<L: ?Sized, R: ?Sized>(PhantomData<fn() -> (PhantomData<L>, PhantomData<R>)>);
impl<L: ?Sized, R: ?Sized> Ne<L, R> {
    pub const unsafe fn new_unchecked() -> Self {
        Ne(PhantomData)
    }
}
pub trait TyFn<T: ?Sized> {
    type Output: ?Sized;
}
pub trait Inj<T: ?Sized>: TyFn<T, Output = <Self as Inj<T>>::Ret> {
    type Ret: ?Sized;
}
pub trait HasFn: Sized {
    type Fn;
}
pub type Alias<F> = <F as HasFn>::Fn;
pub type CallInj<F, T> = <F as Inj<T>>::Ret;
struct G<T>(PhantomData<T>);
struct M;
impl HasFn for M {
    type Fn = V;
}
struct V;
impl<T> TyFn<T> for V {
    type Output = Vec<T>;
}
impl<T> Inj<T> for V {
    type Ret = Vec<T>;
}
impl<F> HasFn for G<F> {
    type Fn = G<F>;
}
macro_rules! help {
    ($_:tt $ty:ident $tyfn:ident $call:ident) => {
        macro_rules! proj {
            ($c:expr, $L:ty, $R:ty, $F:ty) => {{
                unsafe {
                    __P::<$F, $L, $R> {
                        te: $c,
                        p: $ty::new_unchecked(),
                    }
                    .p
                }
            }};
        }
        struct __P<F, L: ?Sized, R: ?Sized>
        where
            F: HasFn,
            Alias<F>: $tyfn<L> + $tyfn<R>,
        {
            #[allow(dead_code)]
            te: $ty<L, R>,
            p: $ty<$call<Alias<F>, L>, $call<Alias<F>, R>>,
        }
    };
}
struct La;
struct Ra;
impl<L: ?Sized, R: ?Sized> Ne<L, R> {
    pub const fn project<F>(self) -> Ne<CallInj<Alias<F>, L>, CallInj<Alias<F>, R>>
    where
        F: HasFn,
        Alias<F>: Inj<L> + Inj<R>,
    {
        help! {$ Ne Inj CallInj}
        proj!(self, L, R, F)
    }
}
impl Ne<La, Ra> {
    pub const fn with<F>(_f: F) -> Ne<CallInj<Alias<F>, La>, CallInj<Alias<F>, Ra>>
    where
        F: HasFn,
        Alias<F>: Inj<La> + Inj<Ra>,
    {
        core::mem::forget(_f);
        const N: Ne<La, Ra> = unsafe { Ne::new_unchecked() };
        N.project::<F>()
    }
}
fn main() {
    let x = Ne::<La, Ra>::with(M);
    println!("{}", std::any::type_name_of_val(&x).len() > 1);
}

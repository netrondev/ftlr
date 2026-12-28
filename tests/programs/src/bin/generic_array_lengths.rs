//! The same, with the length found through constants.

use std::{marker::PhantomData, mem::MaybeUninit};
pub struct Const<const N: usize>;
pub struct U3;
pub struct U4;
pub trait ToUInt {
    type Output;
}
impl ToUInt for Const<3> {
    type Output = U3;
}
impl ToUInt for Const<4> {
    type Output = U4;
}
pub trait Unsigned {
    const USIZE: usize;
}
impl Unsigned for U3 {
    const USIZE: usize = 3;
}
impl Unsigned for U4 {
    const USIZE: usize = 4;
}
pub trait ArrayLength: Unsigned + 'static {
    type ArrayType<T>;
}
impl ArrayLength for U3 {
    type ArrayType<T> = [T; 3];
}
impl ArrayLength for U4 {
    type ArrayType<T> = [T; 4];
}
pub trait IntoArrayLength {
    type ArrayLength: ArrayLength;
}
impl<const N: usize> IntoArrayLength for Const<N>
where
    Const<N>: ToUInt,
    <Const<N> as ToUInt>::Output: ArrayLength,
{
    type ArrayLength = <Const<N> as ToUInt>::Output;
}
impl<N> IntoArrayLength for N
where
    N: ArrayLength,
{
    type ArrayLength = Self;
}
pub type ConstArrayLength<const N: usize> = <Const<N> as IntoArrayLength>::ArrayLength;
#[repr(transparent)]
pub struct GA<T, N: ArrayLength> {
    data: N::ArrayType<T>,
}
impl<T, N: ArrayLength> GA<T, N> {
    pub fn from_array<const U: usize>(v: [T; U]) -> Self
    where
        Const<U>: IntoArrayLength<ArrayLength = N>,
    {
        assert_eq!(U, N::USIZE);
        let v = std::mem::ManuallyDrop::new(v);
        unsafe { std::ptr::read(&*v as *const [T; U] as *const Self) }
    }
    pub fn into_array<const U: usize>(self) -> [T; U]
    where
        Const<U>: IntoArrayLength<ArrayLength = N>,
    {
        let v = std::mem::ManuallyDrop::new(self);
        unsafe { std::ptr::read(&*v as *const Self as *const [T; U]) }
    }
}
impl<T, const N: usize> From<[T; N]> for GA<T, ConstArrayLength<N>>
where
    Const<N>: IntoArrayLength,
{
    fn from(v: [T; N]) -> Self {
        GA::from_array(v)
    }
}
impl<T, const N: usize> From<GA<T, ConstArrayLength<N>>> for [T; N]
where
    Const<N>: IntoArrayLength,
{
    fn from(v: GA<T, ConstArrayLength<N>>) -> Self {
        v.into_array()
    }
}
fn main() {
    let a = GA::from_array([1, 2, 3, 4]);
    let b: [i8; 4] = a.into();
    println!("{b:?}");
    let c: GA<u16, _> = [5u16, 6, 7].into();
    let d: [u16; 3] = c.into();
    println!("{d:?}");
    let _: PhantomData<MaybeUninit<u8>> = PhantomData;
}

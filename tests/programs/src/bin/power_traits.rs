//! Operators through several layers of traits.

use std::ops::*;
#[derive(Clone, Copy, PartialEq, Debug)]
struct O<T>(T);
trait Pow<R> {
    type Output;
    fn pow(self, r: R) -> Self::Output;
}
impl Pow<i32> for f64 {
    type Output = f64;
    fn pow(self, r: i32) -> f64 {
        self.powi(r)
    }
}
impl Pow<f64> for f64 {
    type Output = f64;
    fn pow(self, r: f64) -> f64 {
        self.powf(r)
    }
}
impl Pow<f32> for f64 {
    type Output = f64;
    fn pow(self, r: f32) -> f64 {
        self.powf(r as f64)
    }
}
impl<T, R> Pow<R> for O<T>
where
    T: Pow<R>,
{
    type Output = O<T::Output>;
    fn pow(self, r: R) -> O<T::Output> {
        O(self.0.pow(r))
    }
}
impl<'a, T: Copy, R> Pow<R> for &'a O<T>
where
    T: Pow<R>,
{
    type Output = O<T::Output>;
    fn pow(self, r: R) -> O<T::Output> {
        O(self.0.pow(r))
    }
}
fn main() {
    assert_eq!(O(3.0).pow(2.0), O(9.0f64));
    assert_eq!((&O(3.0)).pow(2), O(9.0f64));
    println!("{:?}", O(2.0f64).add1());
}
trait A1 {
    fn add1(self) -> Self;
}
impl<T: Add<f64, Output = T>> A1 for O<T> {
    fn add1(self) -> Self {
        O(self.0 + 1.0)
    }
}

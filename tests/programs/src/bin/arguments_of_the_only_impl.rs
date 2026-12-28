//! An argument becomes what the only impl that fits takes.

use std::fmt::Debug;
trait T<R> { fn f(&self, r: R) -> u8; }
struct S;
impl T<&[u8]> for S { fn f(&self, r: &[u8]) -> u8 { r[0] } }
trait Union<Rhs = Self> { type Output: Debug; fn union(self, r: Rhs) -> Self::Output; fn with(&mut self, r: Rhs); }
#[derive(Debug, Clone, PartialEq)]
struct Set(Vec<u32>);
impl Union<&Set> for Set { type Output = Set; fn union(mut self, r: &Set) -> Set { self.0.extend(&r.0); self } fn with(&mut self, r: &Set) { self.0.extend(&r.0) } }
struct Only;
impl PartialEq<str> for Only { fn eq(&self, o: &str) -> bool { o == "only" } }
trait Many<R> { fn g(&self, r: R) -> &'static str; }
impl Many<&[u8]> for S { fn g(&self, _: &[u8]) -> &'static str { "slice" } }
impl Many<&[u8; 2]> for S { fn g(&self, _: &[u8; 2]) -> &'static str { "array" } }
trait Dy<R: ?Sized> { fn h(&self, r: &R) -> String; }
impl Dy<dyn Debug> for S { fn h(&self, r: &dyn Debug) -> String { format!("{r:?}") } }
fn main() {
    println!("{}", T::f(&S, &[7, 8]));
    println!("{}", S.f(&[7, 8]));
    let mut a = Set(vec![1]);
    let mut b = Set(vec![2, 3]);
    let c = &mut b;
    println!("{:?}", Union::union(a.clone(), c));
    let c = &mut b;
    Union::with(&mut a, c);
    a.with(&mut b);
    println!("{a:?} {}", Only == *"only");
    println!("{} {}", S.g(&[1, 2]), S.g(&[1u8, 2][..]));
    println!("{} {}", S.h(&5), Dy::h(&S, &"x"));
    println!("{}", <S as T<&[u8]>>::f(&S, &vec![9]));
}

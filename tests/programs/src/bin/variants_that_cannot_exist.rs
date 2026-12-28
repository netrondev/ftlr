//! Variants that cannot exist: nothing is ever one of them.
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
enum Void {}
#[derive(Debug)]
enum Three { A(Infallible2), B(u8), C }
#[derive(Debug)]
struct Infallible2(#[allow(dead_code)] Infallible, #[allow(dead_code)] u32);
fn exec() -> Result<Infallible, String> { Err("no such program".into()) }
fn run() -> Result<(), String> { exec()?; Ok(()) }
fn none() -> Option<Infallible> { None }
fn some() -> Option<u8> { none()?; Some(1) }
fn sized() -> Result<(u64, Void), Box<u8>> { Err(Box::new(3)) }
fn both() -> Result<u8, Box<u8>> { let (x, _) = sized()?; Ok(x as u8) }
fn pick(k: u8) -> Three { if k == 0 { Three::C } else { Three::B(k) } }
struct Count(u32);
impl Future for Count {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.0 -= 1;
        cx.waker().wake_by_ref();
        if self.0 == 0 { Poll::Ready(()) } else { Poll::Pending }
    }
}
struct Loud(&'static str);
impl Drop for Loud { fn drop(&mut self) { println!("drop {}", self.0); } }
async fn forever() -> ! { let _l = Loud("inner"); loop { Count(2).await; println!("round"); } }
async fn outer() { let _o = Loud("outer"); let never = forever().await; #[allow(unreachable_code)] { println!("not here"); never } }
fn main() {
    println!("{:?} {:?} {:?}", run(), some(), both());
    for k in 0..3 {
        println!("{:?} {} {}", pick(k), matches!(pick(k), Three::A(..)), matches!(pick(k), Three::B(_)));
        if let Three::A(x) = pick(k) { println!("not here {x:?}"); }
    }
    println!("{}", if let Ok(_) = exec() { 1 } else { 2 });
    println!("{} {}", exec().is_ok(), none().is_some());
    let mut f = Box::pin(outer());
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..4 { println!("{}", f.as_mut().poll(&mut cx).is_pending()); }
}

//! Futures that box others of their kind, directly and through each other.
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
fn block<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut c = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(x) = f.as_mut().poll(&mut c) {
            return x;
        }
    }
}
async fn later() {
    let mut done = false;
    std::future::poll_fn(move |_| {
        if done {
            Poll::Ready(())
        } else {
            done = true;
            Poll::Pending
        }
    })
    .await
}
struct D(&'static str, u32);
impl Drop for D {
    fn drop(&mut self) {
        if self.1 < 2 {
            println!("drop {} {}", self.0, self.1);
        }
    }
}
async fn fib(n: u64) -> u64 {
    if n < 2 {
        later().await;
        n
    } else {
        let a = Box::pin(fib(n - 1)).await;
        a + Box::pin(fib(n - 2)).await
    }
}
async fn a(n: u32) -> u32 {
    let d = D("a", n);
    let x = [n; 9];
    later().await;
    if n == 0 {
        return 1;
    }
    let r = Box::pin(b(n - 1)).await;
    r + x[8] + d.1
}
async fn b(n: u32) -> u32 {
    let d = D("b", n);
    let r = c(n).await + Box::pin(b2(n / 2)).await;
    later().await;
    r + d.1
}
async fn b2(n: u32) -> u32 {
    if n == 0 {
        3
    } else {
        let k = [n as u64; 20];
        let r = Box::pin(async move { b2(n / 2).await + a(n / 3).await }).await;
        r + k[19] as u32
    }
}
async fn c(n: u32) -> u32 {
    let s = format!("{n}");
    let w = Some(a(n / 2));
    let w: Pin<Box<dyn Future<Output = u32>>> = Box::pin(async move {
        match w {
            Some(f) => f.await,
            None => 0,
        }
    });
    w.await + s.len() as u32
}
struct Tree(u32, Vec<Tree>);
impl Tree {
    async fn sum(&self) -> u32 {
        let mut n = self.0;
        for t in &self.1 {
            later().await;
            n += Box::pin(t.sum()).await + Box::pin(t.depth()).await;
        }
        n
    }
    fn depth<'a>(&'a self) -> Pin<Box<dyn Future<Output = u32> + 'a>> {
        Box::pin(async move {
            let mut m = 0;
            for t in &self.1 {
                m = m.max(t.depth().await);
            }
            later().await;
            m + 1
        })
    }
}
macro_rules! chain { ($($n:ident $m:ident)+) => { $(async fn $n(k: u32) -> u32 { if k == 0 { later().await; 1 } else { let r = Box::pin($m(k - 1)).await; r + Box::pin($n(k - 1)).await } })+ }; }
chain! { x0 x1 x1 x2 x2 x3 x3 x4 x4 x5 x5 x6 x6 x7 x7 x8 x8 x9 x9 x0 }
fn main() {
    println!("{}", block(fib(12)));
    println!("{}", block(a(3)));
    println!("{} {}", block(b(5)), size_of_val(&fib(1)) > 8);
    let t = Tree(1, vec![Tree(2, vec![Tree(3, vec![])]), Tree(4, vec![])]);
    println!("{} {}", block(t.sum()), block(t.depth()));
    println!("{} {}", block(x0(9)), block(x5(4)));
    let mut f = Box::pin(a(3));
    let _ = f.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    drop(f);
    println!("end");
}

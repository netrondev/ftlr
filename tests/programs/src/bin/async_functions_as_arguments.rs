//! Parameters with `AsyncFn` bounds, which take async functions, async closures and functions that give futures.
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
mod y {
    pub async fn yield_now() {
        let mut done = false;
        std::future::poll_fn(move |c| {
            if done {
                std::task::Poll::Ready(())
            } else {
                done = true;
                c.waker().wake_by_ref();
                std::task::Poll::Pending
            }
        })
        .await
    }
}
use y::yield_now;
struct G(u32);
impl G {
    async fn gc(&mut self, r: impl Iterator<Item = u32>, f: impl AsyncFn()) -> Result<u32, String> {
        for x in r {
            f().await;
            self.0 += x;
        }
        if self.0 > 100 {
            Err("big".into())
        } else {
            Ok(self.0)
        }
    }
    async fn go(&mut self, n: u32) -> Result<(), String> {
        let v = vec![n, 2];
        let x = self
            .gc(
                unsafe { std::hint::black_box(v.iter().copied()) },
                yield_now,
            )
            .await?;
        println!("{x}");
        Ok(())
    }
    fn boxed<'a>(
        &'a mut self,
        n: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> where {
        Box::pin(async move { self.go(n).await })
    }
}
async fn add(a: u32, b: &u32) -> u32 {
    yield_now().await;
    a + b
}
async fn call(f: impl AsyncFn(u32, &u32) -> u32) -> u32 {
    f(1, &2).await + f(3, &4).await
}
async fn once(f: impl AsyncFnOnce(String) -> usize) -> usize {
    f("abc".into()).await
}
async fn len(s: String) -> usize {
    s.len()
}
fn ptr(x: u32) -> Pin<Box<dyn Future<Output = u32>>> {
    Box::pin(async move { x * 2 })
}
async fn one(f: impl AsyncFn(u32) -> u32) -> u32 {
    f(21).await
}
fn main() {
    let mut g = G(0);
    println!("{:?} {:?}", block(g.go(5)), block(g.go(100)));
    println!(
        "{} {} {}",
        block(call(add)),
        block(once(len)),
        block(call(async |a, b| a * *b))
    );
    println!("{} {}", block(one(ptr)), block(one(ptr as fn(u32) -> _)));
}

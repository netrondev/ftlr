//! Futures and streams from methods of traits.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
trait St {
    type Item;
    fn next(&mut self) -> Option<Self::Item>;
}
struct V<T>(Vec<T>);
impl<T> St for V<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.0.pop()
    }
}
trait M {
    type E: std::fmt::Debug;
    fn open(
        &self,
        n: u32,
    ) -> impl Future<Output = Result<impl St<Item = String> + 'static, Self::E>> + Send;
    fn both(&self) -> impl Iterator<Item = Option<impl St<Item = u8>>>;
}
struct L;
impl M for L {
    type E = u8;
    async fn open(&self, n: u32) -> Result<impl St<Item = String> + 'static, u8> {
        if n > 3 {
            return Err(1);
        }
        Ok(V(vec![n.to_string(), "x".into()]))
    }
    fn both(&self) -> impl Iterator<Item = Option<impl St<Item = u8>>> {
        [1u8, 2].into_iter().map(|k| Some(V(vec![k, 9])))
    }
}
fn all<S: St>(mut s: S) -> Vec<S::Item> {
    let mut v = vec![];
    while let Some(x) = s.next() {
        v.push(x)
    }
    v
}
async fn go<T: M>(m: &T) -> usize {
    let s = m.open(2).await.unwrap();
    let n = all(s).iter().map(|s| s.len()).sum::<usize>();
    println!("{:?}", m.open(7).await.err());
    for x in m.both() {
        println!("{:?}", x.map(all));
    }
    n
}
fn main() {
    let mut f = pin!(go(&L));
    if let Poll::Ready(n) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        println!("{n}");
    }
}

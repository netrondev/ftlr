//! `dyn Trait + Send` as `dyn Trait` while what it gives is not known yet.
use std::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, Waker},
};
type Local<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
trait Ext: Future {
    fn boxed<'a>(self) -> Boxed<'a, Self::Output>
    where
        Self: Sized + Send + 'a,
    {
        Box::pin(self)
    }
}
impl<F: Future + ?Sized> Ext for F {}
struct Ready<T>(Option<T>);
impl<T> Unpin for Ready<T> {}
impl<T> Future for Ready<T> {
    type Output = T;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<T> {
        Poll::Ready(self.0.take().unwrap())
    }
}
fn err<T, E>(e: E) -> Ready<Result<T, E>> {
    Ready(Some(Err(e)))
}
fn ok<T, E>(e: T) -> Ready<Result<T, E>> {
    Ready(Some(Ok(e)))
}
trait Service<R> {
    type Response;
    type Error;
    type Future: Future<Output = Result<Self::Response, Self::Error>>;
    fn call(&mut self, r: R) -> Self::Future;
}
#[derive(Debug, Clone, PartialEq)]
struct Exited(());
#[derive(Debug, Clone)]
struct Error {
    code: u32,
    data: Option<String>,
}
#[derive(Debug)]
struct Response(Result<u32, Error>);
impl Response {
    fn error(&self) -> Option<&Error> {
        self.0.as_ref().err()
    }
}
struct Router<S, E> {
    s: S,
    n: u32,
    p: PhantomData<E>,
}
impl<S, E: Send + 'static> Service<u32> for Router<S, E> {
    type Response = Option<Response>;
    type Error = E;
    type Future = Local<'static, Result<Self::Response, Self::Error>>;
    fn call(&mut self, r: u32) -> Self::Future {
        let _ = &self.s;
        self.n += r;
        if r == 7 {
            ok(None).boxed()
        } else {
            ok(Some(r).map(|r| {
                Response(if r > 5 {
                    Err(Error {
                        code: 3,
                        data: Some("$/x".into()),
                    })
                } else {
                    Ok(r)
                })
            }))
            .boxed()
        }
    }
}
struct Lsp<S> {
    inner: Router<S, Exited>,
    done: bool,
}
impl<S: 'static> Service<u32> for Lsp<S> {
    type Response = Option<Response>;
    type Error = Exited;
    type Future = Local<'static, Result<Self::Response, Self::Error>>;
    fn call(&mut self, req: u32) -> Self::Future {
        if self.done {
            return err(Exited(())).boxed();
        }
        let fut = self.inner.call(req);
        Box::pin(async move {
            let response = fut.await?;
            match response.as_ref().and_then(|res| res.error()) {
                Some(Error {
                    code: 3,
                    data: Some(m),
                    ..
                }) if m.starts_with("$/") => Ok(None),
                _ => Ok(response),
            }
        })
    }
}
fn block<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(x) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return x;
        }
    }
}
fn main() {
    let mut l = Lsp {
        inner: Router {
            s: "s",
            n: 0,
            p: PhantomData,
        },
        done: false,
    };
    for r in [1, 6, 7] {
        println!("{:?}", block(l.call(r)));
    }
    l.done = true;
    println!("{:?} {}", block(l.call(1)), l.inner.n);
}

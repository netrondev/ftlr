//! What a future has is dropped once if it panics after an `.await`, also where nothing but a panic follows.
use std::{
    cell::RefCell,
    future::Future,
    panic,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};
type Log = Rc<RefCell<Vec<String>>>;
struct Wait(u32, &'static str, Log);
impl Future for Wait {
    type Output = u32;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context) -> Poll<u32> {
        if self.0 == 0 {
            Poll::Ready(7)
        } else {
            self.0 -= 1;
            Poll::Pending
        }
    }
}
impl Drop for Wait {
    fn drop(&mut self) {
        self.2
            .borrow_mut()
            .push(format!("drop {} at {}", self.1, self.0));
    }
}
struct Bad(Log);
impl Future for Bad {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _: &mut Context) -> Poll<()> {
        panic::resume_unwind(Box::new("in poll"))
    }
}
impl Drop for Bad {
    fn drop(&mut self) {
        self.0.borrow_mut().push("drop bad".into());
    }
}
fn run<F: Future>(f: F, log: &Log)
where
    F::Output: std::fmt::Debug,
{
    let mut f = Box::pin(f);
    let mut n = 0;
    let r = loop {
        n += 1;
        match panic::catch_unwind(panic::AssertUnwindSafe(|| {
            Pin::as_mut(&mut f).poll(&mut Context::from_waker(Waker::noop()))
        })) {
            Ok(Poll::Ready(r)) => break format!("{r:?}"),
            Ok(Poll::Pending) => {}
            Err(e) => break format!("panic {:?}", e.downcast_ref::<&str>()),
        }
    };
    println!("{r} after {n}: {:?}", log.take());
    drop(f);
    println!("   then {:?}", log.take());
}
fn no() -> ! {
    panic::resume_unwind(Box::new("no"))
}
fn main() {
    let log: Log = Default::default();
    let l = &log;
    let w = |n, s| Wait(n, s, l.clone());
    run(
        async {
            w(1, "a").await;
            no()
        },
        l,
    );
    run(
        async {
            let x = w(1, "b");
            x.await;
            no()
        },
        l,
    );
    run(
        async {
            let k = w(1, "c").await;
            let y = w(0, "d");
            if k == 7 {
                no()
            }
            drop(y);
            1
        },
        l,
    );
    run(
        async {
            let y = w(0, "e");
            w(2, "f").await;
            if y.0 == 0 {
                no()
            }
            y.await
        },
        l,
    );
    run(
        async {
            w(1, "g").await;
            Bad(l.clone()).await;
            w(1, "h").await
        },
        l,
    );
    run(
        async {
            for i in 0..3 {
                w(i, "i").await;
                if i == 1 {
                    no()
                }
            }
        },
        l,
    );
    run(
        async {
            let v = vec![w(0, "j"), w(1, "k")];
            for x in v {
                x.await;
                no()
            }
        },
        l,
    );
    run(
        async {
            let mut o = Some(w(1, "m"));
            let q = o.take().unwrap().await;
            if q > 0 {
                no()
            }
            o.is_none()
        },
        l,
    );
}

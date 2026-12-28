//! Futures without a runtime.

mod case_1 {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};
    async fn add(a: u32, b: u32) -> u32 {
        a + b
    }
    pub fn main() {
        let mut f = pin!(add(2, 3));
        let mut cx = Context::from_waker(Waker::noop());
        println!("{:?}", f.as_mut().poll(&mut cx));
    }
}

mod case_2 {
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::task::{Context, Poll, Waker};
    struct Yield(u32);
    impl Future for Yield {
        type Output = u32;
        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<u32> {
            if self.0 == 0 {
                Poll::Ready(7)
            } else {
                self.0 -= 1;
                Poll::Pending
            }
        }
    }
    struct D(&'static str);
    impl Drop for D {
        fn drop(&mut self) {
            println!("drop {}", self.0);
        }
    }
    fn run<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        let mut n = 0;
        loop {
            if let Poll::Ready(x) = f.as_mut().poll(&mut cx) {
                println!("polls {n}");
                return x;
            }
            n += 1;
        }
    }
    async fn add(a: u32, b: u32) -> u32 {
        a + b
    }
    async fn two(x: &str, d: D) -> String {
        let _e = D("e");
        let mut s = String::from(x);
        for i in 0..3 {
            let k = Yield(i).await;
            s.push_str(&format!("{i}{k}"));
            println!("at {i}");
        }
        let n = add(1, Yield(2).await).await;
        s += &n.to_string();
        drop(d);
        s
    }
    async fn err(n: i32) -> Result<i32, String> {
        if n > 2 {
            return Err(format!("big {n}"));
        }
        Yield(1).await;
        Ok(n)
    }
    async fn q() -> Result<i32, String> {
        let _d = D("q");
        let a = err(1).await?;
        let b = err(2).await?;
        let c = err(3).await?;
        Ok(a + b + c)
    }
    fn rec(n: u32) -> Pin<Box<dyn Future<Output = u32>>> {
        Box::pin(async move {
            if n == 0 {
                0
            } else {
                Yield(1).await;
                n + rec(n - 1).await
            }
        })
    }
    async fn arec(n: u32) -> u32 {
        if n == 0 {
            0
        } else {
            Yield(1).await;
            n + Box::pin(arec(n - 1)).await
        }
    }
    struct P {
        a: String,
        b: u32,
        c: Vec<u32>,
    }
    trait T {
        async fn go(&self, x: u32) -> u32;
        async fn def(&self) -> u32 {
            self.go(5).await * 2
        }
    }
    impl T for D {
        async fn go(&self, x: u32) -> u32 {
            Yield(1).await + x + self.0.len() as u32
        }
    }
    async fn genr<X: T>(x: &X) -> u32 {
        x.go(1).await + x.def().await
    }
    pub fn main() {
        println!("{}", run(add(2, 3)));
        println!("{}", run(two("hi", D("arg"))));
        println!("{:?}", run(q()));
        println!("{}", run(rec(5)));
        println!("{}", run(arec(6)));
        let s = String::from("cap");
        let v = vec![1, 2, 3];
        let r = run(async {
            let p = P {
                a: s.clone(),
                b: Yield(3).await,
                c: v.iter().map(|x| x * 2).collect(),
            };
            Yield(1).await;
            p
        });
        println!("{} {} {:?} {s}", r.a, r.b, r.c);
        println!("{}", run(genr(&D("gen"))));
        {
            let mut f = Box::pin(two("x", D("never")));
            println!("made");
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..2 {
                println!("{}", f.as_mut().poll(&mut cx).is_pending());
            }
            println!("dropping");
        }
        {
            let _f = two("x", D("unpolled"));
            println!("made");
        }
        let r = std::panic::catch_unwind(|| {
            run(async {
                let _a = D("in panic");
                Yield(2).await;
                let _b = D("b");
                if v.len() == 3 {
                    panic!("boom");
                }
            })
        });
        println!("{}", r.is_err());
        let mut f = Box::pin(add(1, 1));
        let mut cx = Context::from_waker(Waker::noop());
        println!("{:?}", f.as_mut().poll(&mut cx));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.as_mut().poll(&mut cx)));
        println!("{}", r.is_err());
        let x = run(async {
            let mut t = 0u64;
            let mut i = 0;
            while i < 5 {
                t += Yield(i % 2).await as u64 * i as u64;
                i += 1;
            }
            let y = 'a: {
                if t > 3 {
                    break 'a Yield(1).await;
                }
                0
            };
            t + y as u64
        });
        println!("{x}");
    }
}

mod case_3 {
    use std::future::Future;
    use std::pin::*;
    use std::task::*;
    struct Set<T> {
        v: Vec<Pin<Box<dyn Future<Output = T>>>>,
    }
    impl<T, F> FromIterator<F> for Set<T>
    where
        F: Future<Output = T> + 'static,
        T: 'static,
    {
        fn from_iter<I: IntoIterator<Item = F>>(iter: I) -> Self {
            let mut s = Set { v: vec![] };
            iter.into_iter().for_each(|t| {
                s.v.push(Box::pin(t));
            });
            s
        }
    }
    impl<T, F> Extend<F> for Set<T>
    where
        F: Future<Output = T> + 'static,
        T: 'static,
    {
        fn extend<I>(&mut self, iter: I)
        where
            I: IntoIterator<Item = F>,
        {
            iter.into_iter().for_each(|t| {
                self.v.push(Box::pin(t));
            })
        }
    }
    async fn run() {
        let mut set: Set<_> = (0..5).map(|i| async move { i }).collect();
        set.extend((5..10).map(|i| async move { i }));
        let mut seen = [false; 10];
        while let Some(f) = set.v.pop() {
            let i = f.await;
            seen[i] = true;
        }
        println!("{seen:?}");
    }
    pub fn main() {
        let mut f = pin!(run());
        let _ = f.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    }
}

mod case_4 {
    use std::future::Future;
    use std::pin::*;
    use std::task::*;
    fn run<F: Future + ?Sized>(mut f: Pin<Box<F>>) -> F::Output {
        match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(x) => x,
            _ => panic!(),
        }
    }
    pub fn main() {
        let mk = |i: usize| async move { i };
        println!("{}", std::mem::size_of_val(&mk(3)));
        let a = Box::pin(mk(1));
        let b = Box::pin(mk(2));
        println!("{} {}", run(a), run(b));
        let v: Vec<_> = (0..3usize).map(|i| async move { i }).collect();
        println!("{}", v.len());
        for f in v {
            println!("{}", run(Box::pin(f)));
        }
        let v: Vec<Pin<Box<dyn Future<Output = usize>>>> = vec![Box::pin(mk(5)), Box::pin(mk(6))];
        for f in v {
            println!("{}", run(f));
        }
        let mut v: Vec<Pin<Box<dyn Future<Output = usize>>>> = vec![];
        (0..3usize).map(|i| async move { i }).for_each(|t| {
            v.push(Box::pin(t));
        });
        for f in v {
            println!("{}", run(f));
        }
        let mut v: Vec<Pin<Box<dyn Future<Output = usize>>>> = vec![];
        (0..3usize)
            .map(|i| async move { i })
            .for_each(|t| v.push(Box::pin(t)));
        for f in v {
            println!("{}", run(f));
        }
        let mut v: Vec<Pin<Box<dyn Future<Output = usize>>>> = vec![];
        for t in (0..3usize).map(|i| async move { i }) {
            v.push(Box::pin(t));
        }
        for f in v {
            println!("{}", run(f));
        }
    }
}

mod case_5 {
    use std::future::Future;
    use std::pin::*;
    use std::task::*;
    fn run<F: Future + ?Sized>(mut f: Pin<Box<F>>) -> F::Output {
        match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(x) => x,
            _ => panic!(),
        }
    }
    pub fn main() {
        let mut it = (0..3usize).map(|i| async move { i });
        let a = it.next().unwrap();
        let b = it.next().unwrap();
        println!("{}", run(Box::pin(a)));
        println!("{}", run(Box::pin(b)));
        let mut v = vec![];
        let mut it = (0..3usize).map(|i| async move { i });
        v.push(it.next().unwrap());
        v.push(it.next().unwrap());
        for f in v {
            println!("{}", run(Box::pin(f)));
        }
        let mut v = Vec::with_capacity(3);
        for i in 0..3usize {
            v.push(async move { i });
        }
        for f in v {
            println!("{}", run(Box::pin(f)));
        }
    }
}

mod case_6 {
    use std::future::Future;
    use std::pin::*;
    use std::task::*;
    fn run<F: Future + ?Sized>(mut f: Pin<Box<F>>) -> F::Output {
        match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(x) => x,
            _ => panic!(),
        }
    }
    pub fn main() {
        let mut v = Vec::with_capacity(3);
        for i in 0..3usize {
            v.push(async move { i });
        }
        for f in v {
            let b = Box::pin(f);
            println!("{}", run(b));
        }
    }
}

mod case_7 {
    use std::future::Future;
    use std::pin::*;
    use std::task::*;
    fn block<F: Future>(f: F) -> F::Output {
        let mut f = pin!(f);
        loop {
            if let Poll::Ready(x) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return x;
            }
        }
    }
    fn t() {
        let body = async {
            let mut seen = [false; 3];
            let mut n = 0;
            while let Some(r) = next(n).await {
                let i = r;
                seen[i] = true;
                n += 1;
            }
            for s in &seen {
                assert!(s);
            }
            for was_seen in &seen {
                assert!(was_seen);
            }
        };
        #[allow(clippy::x)]
        {
            return block(body);
        }
    }
    async fn next(n: usize) -> Option<usize> {
        if n < 3 { Some(n) } else { None }
    }
    pub fn main() {
        t();
    }
}

mod case_8 {
    use std::ops::RangeInclusive;
    use std::task::*;
    use std::time::Duration;
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe fn c(p: *const ()) -> RawWaker {
        RawWaker::new(p, &RawWakerVTable::new(c, w, w, d))
    }
    unsafe fn w(_: *const ()) {
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    unsafe fn d(_: *const ()) {}
    fn waker() -> Waker {
        unsafe { Waker::from_raw(c(std::ptr::null())) }
    }
    #[inline(never)]
    fn smash(n: usize) -> usize {
        let a = [n; 200];
        a.iter().sum()
    }
    struct P {
        a: u32,
        b: (u8, i64),
    }
    const K: P = P { a: 7, b: (8, 9) };
    fn dur() -> &'static Duration {
        &Duration::ZERO
    }
    fn rng() -> &'static RangeInclusive<u32> {
        &(1..=5)
    }
    fn size() -> &'static usize {
        &std::mem::size_of::<u64>()
    }
    fn max() -> &'static u32 {
        &u32::max_value()
    }
    fn null() -> &'static *const u8 {
        &std::ptr::null()
    }
    fn field() -> &'static i64 {
        &K.b.1
    }
    fn field2() -> &'static u32 {
        &K.a
    }
    fn cast() -> &'static u8 {
        &(200 as u8)
    }
    fn div() -> &'static i32 {
        &(7 / 2)
    }
    fn rem() -> &'static i32 {
        &(7 % 4)
    }
    fn idx() -> &'static i32 {
        &[1, 2, 3][1]
    }
    fn paren() -> &'static (i32, Option<u8>) {
        &((1), Some(2))
    }
    pub fn main() {
        let k = waker();
        let (a, b, e, f, g) = (dur(), rng(), size(), max(), null());
        let (h, i, j, l, m, o, p) = (field(), field2(), cast(), div(), rem(), idx(), paren());
        println!("{}", smash(3));
        k.wake_by_ref();
        let k2 = k.clone();
        println!("{}", smash(4));
        k2.wake();
        drop(k);
        println!("{a:?} {b:?} {e} {f} {g:?} {h} {i} {j} {l} {m} {o} {p:?} {N:?}");
    }
}

fn main() {
    case_1::main();
    case_2::main();
    case_3::main();
    case_4::main();
    case_5::main();
    case_6::main();
    case_7::main();
    case_8::main();
}

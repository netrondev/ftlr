//! Futures from closures behind traits, as `tower` and `hyper` have them.

mod case_1 {
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::task::{Context, Poll, Waker};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    fn service_fn<T>(f: T) -> SFn<T> {
        SFn { f }
    }
    struct Uri(&'static str);
    struct Io<T>(T);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct Https<T> {
        http: T,
        c: u32,
    }
    impl<H, C> From<(H, C)> for Https<H>
    where
        C: Into<u32>,
    {
        fn from((http, c): (H, C)) -> Self {
            Https { http, c: c.into() }
        }
    }
    type Bx = Box<dyn std::error::Error + Send + Sync>;
    trait Conn {
        fn n(&self) -> usize;
    }
    impl Conn for Io<String> {
        fn n(&self) -> usize {
            self.0.len()
        }
    }
    enum May<T> {
        P(T),
        T(T),
    }
    impl<T> Service<Uri> for Https<T>
    where
        T: Service<Uri>,
        T::Response: Conn + Send + Unpin + 'static,
        T::Future: Send + 'static,
        T::Error: Into<Bx>,
    {
        type Response = May<T::Response>;
        type Error = Bx;
        type Future = Pin<Box<dyn Future<Output = Result<May<T::Response>, Bx>> + Send>>;
        fn call(&mut self, u: Uri) -> Self::Future {
            let c = self.c;
            let s = u.0.len() > 3;
            let f = self.http.call(u);
            Box::pin(async move {
                let io = f.await.map_err(Into::into)?;
                if c > 1 && s {
                    Ok(May::T(io))
                } else {
                    Ok(May::P(io))
                }
            })
        }
    }
    fn run<T>(f: impl Future<Output = T>) -> T {
        let mut f = pin!(f);
        loop {
            if let Poll::Ready(t) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return t;
            }
        }
    }
    pub fn main() {
        let svc = service_fn(move |_| async move { Ok::<_, std::io::Error>(Io(String::new())) });
        let mut http = Https { http: svc, c: 7 };
        let io = run(http.call(Uri("http")));
        println!("{}", io.is_ok());
    }
}

mod case_2 {
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::task::{Context, Poll, Waker};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    fn service_fn<T>(f: T) -> SFn<T> {
        SFn { f }
    }
    struct Uri(&'static str);
    struct Io<T>(T);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct Https<T> {
        http: T,
        c: u32,
    }
    impl<H, C> From<(H, C)> for Https<H>
    where
        C: Into<u32>,
    {
        fn from((http, c): (H, C)) -> Self {
            Https { http, c: c.into() }
        }
    }
    type Bx = Box<dyn std::error::Error + Send + Sync>;
    trait Conn {
        fn n(&self) -> usize;
    }
    impl Conn for Io<String> {
        fn n(&self) -> usize {
            self.0.len()
        }
    }
    enum May<T> {
        P(T),
        T(T),
    }
    impl<T> Service<Uri> for Https<T>
    where
        T: Service<Uri>,
        T::Response: Conn + Send + Unpin + 'static,
        T::Future: Send + 'static,
        T::Error: Into<Bx>,
    {
        type Response = May<T::Response>;
        type Error = Bx;
        type Future = Pin<Box<dyn Future<Output = Result<May<T::Response>, Bx>> + Send>>;
        fn call(&mut self, u: Uri) -> Self::Future {
            let c = self.c;
            let s = u.0.len() > 3;
            let f = self.http.call(u);
            Box::pin(async move {
                let io = f.await.map_err(Into::into)?;
                if c > 1 && s {
                    Ok(May::T(io))
                } else {
                    Ok(May::P(io))
                }
            })
        }
    }
    fn run<T>(f: impl Future<Output = T>) -> T {
        let mut f = pin!(f);
        loop {
            if let Poll::Ready(t) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return t;
            }
        }
    }
    pub fn main() {
        let svc =
            service_fn(move |_| std::future::ready(Ok::<_, std::io::Error>(Io(String::new()))));
        let mut http = Https { http: svc, c: 7 };
        let io = run(http.call(Uri("http")));
        println!("{}", io.is_ok());
    }
}

mod case_3 {
    use std::future::Future;
    use std::pin::{Pin, pin};
    use std::task::{Context, Poll, Waker};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    fn service_fn<T>(f: T) -> SFn<T> {
        SFn { f }
    }
    struct Uri(&'static str);
    struct Io<T>(T);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct Https<T> {
        http: T,
        c: u32,
    }
    impl<H, C> From<(H, C)> for Https<H>
    where
        C: Into<u32>,
    {
        fn from((http, c): (H, C)) -> Self {
            Https { http, c: c.into() }
        }
    }
    type Bx = Box<dyn std::error::Error + Send + Sync>;
    trait Conn {
        fn n(&self) -> usize;
    }
    impl Conn for Io<String> {
        fn n(&self) -> usize {
            self.0.len()
        }
    }
    enum May<T> {
        P(T),
        T(T),
    }
    impl<T> Service<Uri> for Https<T>
    where
        T: Service<Uri>,
        T::Response: Conn + Send + Unpin + 'static,
        T::Future: Send + 'static,
        T::Error: Into<Bx>,
    {
        type Response = May<T::Response>;
        type Error = Bx;
        type Future = Pin<Box<dyn Future<Output = Result<May<T::Response>, Bx>> + Send>>;
        fn call(&mut self, u: Uri) -> Self::Future {
            let c = self.c;
            let s = u.0.len() > 3;
            let f = self.http.call(u);
            Box::pin(async move {
                let io = f.await.map_err(Into::into)?;
                if c > 1 && s {
                    Ok(May::T(io))
                } else {
                    Ok(May::P(io))
                }
            })
        }
    }
    async fn connect(p: String) -> Result<String, std::io::Error> {
        Ok(p)
    }
    async fn go(dst: Uri, path: String, plain: bool) -> Result<usize, Bx> {
        let svc = {
            let path = path.clone();
            service_fn(move |_| {
                let fut = connect(path.clone());
                async move {
                    let io = fut.await?;
                    Ok::<_, std::io::Error>(Io(io))
                }
            })
        };
        if plain {
            let mut svc = svc;
            let io = svc.call(dst).await?;
            Ok(io.n())
        } else {
            let mut http = Https::from((svc, 7u8));
            let io = http.call(dst).await?;
            if let May::T(s) = io { Ok(s.n()) } else { Ok(0) }
        }
    }
    async fn go2(dst: Uri, path: String) -> Result<usize, Bx> {
        let svc = service_fn(move |_| {
            let fut = connect(path.clone());
            async move {
                let io = fut.await?;
                Ok::<_, std::io::Error>(Io(io))
            }
        });
        let mut http = Https::from((svc, 7u8));
        let io = http.call(dst).await?;
        if let May::T(s) = io { Ok(s.n()) } else { Ok(0) }
    }
    fn run<T>(f: impl Future<Output = T>) -> T {
        let mut f = pin!(f);
        loop {
            if let Poll::Ready(t) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                return t;
            }
        }
    }
    pub fn main() {
        println!(
            "{:?} {:?}",
            run(go(Uri("http"), "/run/x".into(), false)).ok(),
            run(go(Uri("h"), "/run".into(), true)).ok()
        );
        println!("{:?}", run(go2(Uri("http"), "/run/x".into())).ok());
    }
}

mod case_4 {
    trait Service<R> {
        type Out;
        fn call(&mut self, r: R) -> Self::Out;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, Q> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
    {
        type Out = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct Https<T> {
        http: T,
    }
    impl<H> From<(H, u8)> for Https<H> {
        fn from(h: (H, u8)) -> Self {
            Https { http: h.0 }
        }
    }
    impl<T> Service<Uri> for Https<T>
    where
        T: Service<Uri>,
    {
        type Out = (T::Out, usize);
        fn call(&mut self, u: Uri) -> Self::Out {
            let n = u.0.len();
            (self.http.call(u), n)
        }
    }
    pub fn main() {
        let mut n = 1;
        let svc = SFn {
            f: move |_| {
                n += 1;
                n
            },
        };
        let mut h = Https::from((svc, 1));
        println!("{:?}", h.call(Uri("abc")).1);
        let svc = SFn {
            f: move |_| {
                n += 2;
                n
            },
        };
        let mut h = Https { http: svc };
        println!("{:?}", h.call(Uri("abc")));
    }
}

mod case_5 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    impl<T> H<T> {
        fn go(&mut self, u: Uri) -> u32
        where
            T: Service<Uri>,
        {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_6 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    impl<T> H<T>
    where
        T: Service<Uri>,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_7 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    impl<T> H<T>
    where
        T: Service<Uri>,
        T::Response: Copy,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_8 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    trait G {
        fn go(&mut self, u: Uri) -> u32;
    }
    impl<T> G for H<T>
    where
        T: Service<Uri>,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_9 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    trait G {
        fn go(&mut self, u: Uri) -> u32;
    }
    impl<T> G for H<T>
    where
        T: Service<Uri>,
        T::Response: Copy,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_10 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    trait G {
        type O;
        fn go(&mut self, u: Uri) -> u32;
    }
    impl<T> G for H<T>
    where
        T: Service<Uri>,
    {
        type O = T::Response;
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_11 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    trait G<U> {
        fn go(&mut self, u: U) -> u32;
    }
    impl<T> G<Uri> for H<T>
    where
        T: Service<Uri>,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
    }
}

mod case_12 {
    use std::future::{Future, ready};
    trait Service<R> {
        type Response;
        type Error;
        type Future: Future<Output = Result<Self::Response, Self::Error>>;
        fn call(&mut self, r: R) -> Self::Future;
    }
    struct SFn<T> {
        f: T,
    }
    struct Uri(&'static str);
    impl<T, F, R, Q, E> Service<Q> for SFn<T>
    where
        T: FnMut(Q) -> F,
        F: Future<Output = Result<R, E>>,
    {
        type Response = R;
        type Error = E;
        type Future = F;
        fn call(&mut self, q: Q) -> F {
            (self.f)(q)
        }
    }
    struct H<T> {
        http: T,
    }
    trait G<U> {
        fn go(&mut self, u: U) -> u32;
    }
    impl<T> G<Uri> for H<T>
    where
        T: Service<Uri>,
        T::Error: Into<u32>,
    {
        fn go(&mut self, u: Uri) -> u32 {
            self.http.call(u);
            1
        }
    }
    pub fn main() {
        let svc = SFn {
            f: move |_| ready(Ok::<_, u8>(5u16)),
        };
        let mut h = H { http: svc };
        println!("{}", h.go(Uri("http")));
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
    case_9::main();
    case_10::main();
    case_11::main();
    case_12::main();
}

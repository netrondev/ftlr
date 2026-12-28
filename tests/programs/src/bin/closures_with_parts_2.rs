//! The same for enums, unions, boxes, references and closures in closures.

struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) {
        println!("  drop {}", self.0)
    }
}
struct S {
    a: D,
    b: D,
    c: (D, D),
}
#[allow(dead_code)]
enum One {
    A(D, D),
}
union U {
    a: u32,
    #[allow(dead_code)]
    b: f32,
}
#[repr(packed)]
struct K {
    a: u8,
    b: u32,
}
fn main() {
    {
        let s = S {
            a: D("a"),
            b: D("b"),
            c: (D("c"), D("d")),
        };
        let x = D("x");
        let _c = move || {
            let _ = &s.c.1;
            let _ = &x;
            let _ = &s.b;
            let _ = &s.a;
        };
        println!("order");
    }
    {
        let s = S {
            a: D("a"),
            b: D("b"),
            c: (D("c"), D("d")),
        };
        let c = || {
            let S { c: (_, d), a, .. } = s;
            println!("{} {}", d.0, a.0)
        };
        c();
        println!("{} {}", s.b.0, s.c.0.0);
    }
    {
        let s = S {
            a: D("a"),
            b: D("b"),
            c: (D("c"), D("d")),
        };
        let c = || {
            let i = || {
                let (_, d) = s.c;
                println!("{}", d.0)
            };
            println!("{}", size_of_val(&i));
            i()
        };
        println!("{}", size_of_val(&c));
        c();
        println!("{} {} {}", s.a.0, s.b.0, s.c.0.0);
    }
    {
        let e = One::A(D("a"), D("b"));
        let c = || {
            let One::A(x, _) = e;
            println!("{}", x.0)
        };
        println!("s {}", size_of_val(&c));
        c();
        println!("after");
    }
    {
        let u = U { a: 3 };
        let c = || unsafe {
            let U { a } = u;
            println!("{a}")
        };
        c();
        let k = K { a: 1, b: 2 };
        let c = || {
            let K { a, b } = k;
            println!("{a} {b}")
        };
        c();
    }
    {
        let r = &(D("a"), 5);
        let c = || {
            let (a, n) = r;
            println!("{} {n}", a.0)
        };
        println!("{}", size_of_val(&c));
        c();
    }
    {
        let r = &(D("a"), 5);
        let c = || {
            let &(_, _) = r;
            let &_ = r;
            println!("none")
        };
        println!("{}", size_of_val(&c));
        c();
    }
    {
        let b = Box::new((D("a"), D("b")));
        let c = || {
            let (x, _) = *b;
            println!("{}", x.0)
        };
        println!("{}", size_of_val(&c));
        c();
        println!("boxed");
    }
    {
        let t = (Some(D("a")), D("b"));
        let c = || match t {
            (Some(ref x), _) if x.0 == "z" => 1,
            (Some(_), _) => 2,
            (None, _) => 3,
        };
        println!("{} {}", size_of_val(&c), c());
        println!("{}", t.1.0);
    }
    {
        let mut t = ([1, 2, 3], D("b"), vec![1, 2]);
        let mut c = || {
            let ([a, .., b], _, v) = &mut t;
            std::mem::swap(a, b);
            v.push(3);
        };
        println!("{}", size_of_val(&c));
        c();
        println!("{:?} {:?}", t.0, t.2);
    }
    {
        let t = (vec![1, 2], D("b"));
        let c = move || {
            if let (v, _) = t
                && v.len() == 2
            {
                println!("two")
            }
        };
        println!("{}", size_of_val(&c));
        c();
        println!("{}", t.1.0);
    }
    {
        let t = (vec![1, 2], D("b"));
        let c = move || {
            while let (_, D("q")) = t {}
            let (.., d) = &t;
            println!("{}", d.0)
        };
        println!("{}", size_of_val(&c));
        c();
    }
}

//! Closures have only those parts of a value that their patterns use; the others stay outside.

struct D(&'static str);
impl Drop for D {
    fn drop(&mut self) {
        println!("  drop {}", self.0)
    }
}
enum E {
    A(D, D),
    #[allow(dead_code)]
    B,
}
struct P {
    a: D,
    b: (D, D),
    n: i32,
}
fn main() {
    {
        let t = (D("a"), D("b"));
        let c = || {
            let (_a, _) = t;
            println!("in");
        };
        c();
        println!("1 {}", t.1.0);
    }
    {
        let t = (D("a"), D("b"));
        {
            let c = || match t {
                (_a, _) => println!("in"),
            };
            c();
        }
        println!("2 {}", t.1.0);
    }
    {
        let p = P {
            a: D("a"),
            b: (D("b"), D("c")),
            n: 3,
        };
        let c = || {
            let P { b: (_x, _), n, .. } = p;
            println!("in {n}");
        };
        println!("{}", size_of_val(&c));
        c();
        println!("3 {} {}", p.a.0, p.b.1.0);
    }
    {
        let mut p = P {
            a: D("a"),
            b: (D("b"), D("c")),
            n: 3,
        };
        {
            let r = &mut p.a;
            let c = || {
                let P {
                    b: (ref x, _), n, ..
                } = p;
                println!("in {n} {}", x.0);
            };
            c();
            r.0 = "z";
            println!("{}", size_of_val(&c));
        }
        println!("4 {} {}", p.a.0, p.n);
    }
    {
        let e = E::A(D("a"), D("b"));
        let c = || {
            if let E::A(_x, _) = e {
                println!("in")
            }
        };
        println!("{}", size_of_val(&c));
        c();
        println!("5");
    }
    {
        let e = [D("a"), D("b")];
        let c = || {
            let [_x, _] = e;
            println!("in")
        };
        println!("{}", size_of_val(&c));
        c();
        println!("6");
    }
    {
        let mut t = (1, 2);
        {
            let mut c = || {
                let (x, _) = &mut t;
                *x += 1;
            };
            println!("{}", size_of_val(&c));
            c();
        }
        println!("7 {t:?}");
    }
    {
        let mut t = (1, 2);
        {
            let y = &mut t.1;
            let mut c = || {
                let (ref mut x, _) = t;
                *x += 1;
            };
            c();
            *y += 1;
        }
        println!("8 {t:?}");
    }
    {
        let t = (D("a"), D("b"));
        let c = move || {
            let (_a, _) = &t;
            println!("in");
        };
        c();
        println!("9 {}", size_of_val(&c));
    }
    {
        let t = (D("a"), D("b"));
        let c = move || {
            let (_a, _) = t;
            println!("in");
        };
        println!("10 {}", size_of_val(&c));
        c();
        println!("{}", t.1.0);
    }
    {
        let t = (D("a"), 5);
        let c = || match t {
            (_, 5) => println!("five"),
            _ => {}
        };
        println!("11 {}", size_of_val(&c));
        c();
    }
    {
        let t = (D("a"), Some(5));
        let c = move || {
            if let (_, Some(n)) = t {
                println!("{n}")
            }
        };
        println!("12 {}", size_of_val(&c));
        c();
        println!("{}", t.0.0);
    }
}

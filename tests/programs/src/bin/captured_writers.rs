//! Closures over a struct with a `&mut` field.

mod case_1 {
    struct W {
        log: Vec<u32>,
    }
    impl W {
        fn ty(&mut self, x: u32) -> u32 {
            self.log.push(x);
            x + 1
        }
    }
    struct Ctx<'w> {
        writer: &'w mut W,
        cached: Vec<u32>,
    }
    impl Ctx<'_> {
        fn ty(&mut self, x: u32) -> u32 {
            self.cached.push(x);
            self.writer.ty(x)
        }
    }
    pub fn main() {
        let mut w = W { log: vec![] };
        {
            let mut c = Ctx {
                writer: &mut w,
                cached: vec![1, 2, 3],
            };
            let mut f = || c.ty(1);
            f();
            println!("{:?}", c.cached);
        }
        println!("{:?}", w.log);
    }
}

mod case_2 {
    struct W {
        log: Vec<u32>,
    }
    impl W {
        fn ty(&mut self, x: u32) -> u32 {
            self.log.push(x);
            x + 1
        }
    }
    struct Ctx<'w> {
        writer: &'w mut W,
        cached: Vec<u32>,
    }
    impl Ctx<'_> {
        fn ty(&mut self, x: u32) -> u32 {
            self.cached.push(x);
            self.writer.ty(x)
        }
    }
    pub fn main() {
        let mut w = W { log: vec![] };
        {
            let mut c = Ctx {
                writer: &mut w,
                cached: vec![1, 2, 3],
            };
            let mut f = || c.writer.ty(1);
            f();
            println!("{:?}", c.cached);
        }
        println!("{:?}", w.log);
    }
}

mod case_3 {
    struct W {
        log: Vec<u32>,
    }
    impl W {
        fn ty(&mut self, x: u32) -> u32 {
            self.log.push(x);
            x + 1
        }
    }
    struct Ctx<'w> {
        writer: &'w mut W,
        cached: Vec<u32>,
    }
    impl Ctx<'_> {
        fn ty(&mut self, x: u32) -> u32 {
            self.cached.push(x);
            self.writer.ty(x)
        }
    }
    pub fn main() {
        let mut w = W { log: vec![] };
        {
            let mut c = Ctx {
                writer: &mut w,
                cached: vec![1, 2, 3],
            };
            let mut f = || {
                let t = c.ty(1);
                c.writer.ty(t)
            };
            f();
            println!("{:?}", c.cached);
        }
        println!("{:?}", w.log);
    }
}

mod case_4 {
    struct W {
        log: Vec<u32>,
    }
    impl W {
        fn ty(&mut self, x: u32) -> u32 {
            self.log.push(x);
            x + 1
        }
    }
    struct Ctx<'w> {
        writer: &'w mut W,
        cached: Vec<u32>,
    }
    impl Ctx<'_> {
        fn ty(&mut self, x: u32) -> u32 {
            self.cached.push(x);
            self.writer.ty(x)
        }
    }
    pub fn main() {
        let mut w = W { log: vec![] };
        {
            let mut c = Ctx {
                writer: &mut w,
                cached: vec![1, 2, 3],
            };
            let mut f = || {
                let t = c.writer.ty(1);
                c.ty(t)
            };
            f();
            println!("{:?}", c.cached);
        }
        println!("{:?}", w.log);
    }
}

mod case_5 {
    struct W {
        log: Vec<u32>,
    }
    impl W {
        fn ty(&mut self, x: u32) -> u32 {
            self.log.push(x);
            x + 1
        }
    }
    struct Ctx<'w> {
        writer: &'w mut W,
        cached: Vec<u32>,
    }
    impl Ctx<'_> {
        fn ty(&mut self, x: u32) -> u32 {
            self.cached.push(x);
            self.writer.ty(x)
        }
    }
    pub fn main() {
        let mut w = W { log: vec![] };
        {
            let mut c = Ctx {
                writer: &mut w,
                cached: vec![1, 2, 3],
            };
            let mut f = || {
                let t = c.cached.len() as u32;
                c.ty(t)
            };
            f();
            println!("{:?}", c.cached);
        }
        println!("{:?}", w.log);
    }
}

fn main() {
    case_1::main();
    case_2::main();
    case_3::main();
    case_4::main();
    case_5::main();
}

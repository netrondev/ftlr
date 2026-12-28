//! Functions with `impl Iterator` as argument or result.

mod case_1 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    fn ids<'r>(v: impl IntoIterator<Item = &'r U>) -> impl Iterator<Item = u32> {
        v.into_iter().map(|u| u.n)
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        println!("{:?}", m.iter().flat_map(ids).collect::<Vec<_>>());
    }
}

mod case_2 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    fn ids<'r, I: IntoIterator<Item = &'r U>>(
        v: I,
    ) -> std::iter::Map<I::IntoIter, fn(&'r U) -> u32> {
        v.into_iter().map(|u| u.n)
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        println!("{:?}", m.iter().flat_map(ids).collect::<Vec<_>>());
    }
}

mod case_3 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    fn ids<'r>(v: impl IntoIterator<Item = &'r U>) -> impl Iterator<Item = u32> {
        v.into_iter().map(|u| u.n)
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        println!("{:?}", m.iter().flat_map(|x| ids(x)).collect::<Vec<_>>());
    }
}

mod case_4 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        let _ = &m;
        let v = vec![Cd(1, true), Cd(2, false)];
        println!(
            "{:?}",
            v.iter()
                .copied()
                .map(Into::into)
                .filter_map(|(k, d): (u32, bool)| d.then_some(k))
                .collect::<Vec<_>>()
        );
    }
}

mod case_5 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        println!(
            "{:?}",
            m.iter()
                .flat_map(|x| -> Box<dyn Iterator<Item = _>> {
                    if x.len() > 1 {
                        Box::new(x.iter())
                    } else {
                        Box::new(std::iter::empty())
                    }
                })
                .map(|u| u.n)
                .collect::<Vec<_>>()
        );
    }
}

mod case_6 {
    struct U {
        n: u32,
    }
    #[derive(Clone, Copy)]
    struct Cd(u32, bool);
    impl From<Cd> for (u32, bool) {
        fn from(c: Cd) -> Self {
            (c.0, c.1)
        }
    }
    fn ids<'r>(v: &'r Vec<U>) -> impl Iterator<Item = u32> + 'r {
        v.iter().map(|u| u.n)
    }
    pub fn main() {
        let m = vec![vec![U { n: 3 }, U { n: 1 }], vec![U { n: 7 }]];
        println!("{:?}", m.iter().flat_map(ids).collect::<Vec<_>>());
    }
}

mod case_7 {
    fn ids(v: impl IntoIterator<Item = u32>) -> impl Iterator<Item = u32> {
        v.into_iter().map(|u| u + 1)
    }
    pub fn main() {
        let mut a = [1u32, 2].iter().flat_map(|x| ids([*x]));
        println!("{:?}", a.next());
    }
}

mod case_8 {
    fn ids(v: impl Iterator<Item = u32>) -> impl Iterator<Item = u32> {
        v.map(|u| u + 1)
    }
    pub fn main() {
        let mut a = [1u32, 2].iter().flat_map(|x| ids([*x].into_iter()));
        println!("{:?}", a.next());
    }
}

mod case_9 {
    fn ids(v: impl IntoIterator<Item = u32>) -> impl Iterator<Item = u32> {
        v.into_iter().filter(|u| *u > 0)
    }
    pub fn main() {
        let mut a = [1u32, 2].iter().flat_map(|x| ids([*x]));
        println!("{:?}", a.next());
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
}

//! What is expected of an argument, a field or an index tells its type, also through the names of traits.
#![allow(dead_code)]

/// Closures for `fn(Context<D>, <D as Data>::Value)`, where the result says what `D` is.
mod native_functions {
    use std::marker::PhantomData;
    trait DataT {
        type V<'a>: ValT;
        type Data<'a>;
    }
    trait ValT: Clone + std::fmt::Display {}
    #[derive(Clone)]
    struct Val(i64);
    impl ValT for Val {}
    impl std::fmt::Display for Val {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "v{}", self.0)
        }
    }
    struct Ctx<'a, D: DataT + ?Sized> {
        vars: Vec<D::V<'a>>,
        d: PhantomData<D::Data<'a>>,
    }
    impl<'a, D: DataT + ?Sized> Ctx<'a, D> {
        fn pop_var(&mut self) -> D::V<'a> {
            self.vars.pop().unwrap()
        }
    }
    type Cv<'a, D, T = <D as DataT>::V<'a>> = (Ctx<'a, D>, T);
    type BoxIter<'a, T> = Box<dyn Iterator<Item = T> + 'a>;
    type ValX<'a, T, V = T> = Result<T, Exn<'a, V>>;
    struct Exn<'a, V>(PhantomData<&'a V>);
    type ValXs<'a, T, V = T> = BoxIter<'a, ValX<'a, T, V>>;
    type RunPtr<D> = for<'a> fn(Cv<'a, D>) -> ValXs<'a, <D as DataT>::V<'a>>;
    struct Native<D: DataT + ?Sized> {
        run: RunPtr<D>,
    }
    impl<D: DataT + ?Sized> Native<D> {
        const fn new(run: RunPtr<D>) -> Self {
            Native { run }
        }
    }
    struct K;
    impl DataT for K {
        type V<'a> = Val;
        type Data<'a> = &'a ();
    }
    type Fun = (&'static str, Box<[u8]>, Native<K>);
    fn v(n: u8) -> Box<[u8]> {
        vec![0; n as usize].into()
    }
    fn funs() -> [Fun; 2] {
        [
            (
                "clear",
                v(0),
                Native::new(|(_, val)| Box::new(std::iter::once(Ok(val)))),
            ),
            (
                "store",
                v(1),
                Native::new(|(mut ctx, val)| {
                    let key = ctx.pop_var().to_string();
                    println!("{key}");
                    Box::new(std::iter::once(Ok(val.clone())))
                }),
            ),
        ]
    }
    // jaq's parser
    #[derive(Debug, Clone, PartialEq)]
    enum Tok<S> {
        Word,
        Var,
        Block(Vec<Token<S>>),
    }
    #[derive(Debug, Clone, PartialEq)]
    struct Token<S>(S, Tok<S>);
    type Res<'s, 't, T> = Result<T, (Expect, Option<&'t Token<&'s str>>)>;
    #[derive(Debug)]
    enum Expect {
        Arg,
        Close,
    }
    struct Parser<'s, 't> {
        i: std::slice::Iter<'t, Token<&'s str>>,
        e: Vec<(Expect, Option<&'t Token<&'s str>>)>,
    }
    impl<'s, 't> Parser<'s, 't> {
        fn with<T: Default>(
            &mut self,
            tokens: &'t [Token<&'s str>],
            f: impl FnOnce(&mut Self) -> Res<'s, 't, T>,
        ) -> T {
            let i = core::mem::replace(&mut self.i, tokens.iter());
            let y = f(self).unwrap_or_else(|e| {
                self.e.push(e);
                T::default()
            });
            self.i = i;
            y
        }
        fn maybe<T>(&mut self, f: impl Fn(&mut Self) -> Option<T>) -> Option<T> {
            let i = self.i.clone();
            f(self).or_else(|| {
                self.i = i;
                None
            })
        }
        fn many1<T>(&mut self, f: impl Fn(&mut Self) -> Res<'s, 't, T>) -> Res<'s, 't, Vec<T>> {
            let mut v = vec![f(self)?];
            while self.i.len() > 0 {
                v.push(f(self)?)
            }
            if v.is_empty() {
                return Err((Expect::Close, None));
            }
            Ok(v)
        }
        fn args<T>(&mut self, f: fn(&mut Self) -> Res<'s, 't, T>) -> Vec<T> {
            self.maybe(|p| match p.i.next() {
                Some(Token(full, Tok::Block(tokens))) if full.starts_with('(') => {
                    Some(p.with(tokens, |p| p.many1(f)))
                }
                _ => None,
            })
            .unwrap_or_default()
        }
        fn names(&mut self) -> Vec<&'s str> {
            self.args(|p| match p.i.next() {
                Some(Token(w, Tok::Word | Tok::Var)) if !w.contains("::") => Ok(*w),
                next => Err((Expect::Arg, next)),
            })
        }
    }
    pub fn main() {
        for (n, a, f) in funs() {
            let c = Ctx::<K> {
                vars: vec![Val(7)],
                d: PhantomData,
            };
            println!(
                "{n} {} {}",
                a.len(),
                (f.run)((c, Val(3)))
                    .map(|x| x.ok().unwrap().to_string())
                    .collect::<String>()
            );
        }
        let t = vec![
            Token(
                "(",
                Tok::Block(vec![Token("a", Tok::Word), Token("$b", Tok::Var)]),
            ),
            Token("(", Tok::Block(vec![Token("x::y", Tok::Word)])),
        ];
        let mut p = Parser {
            i: t.iter(),
            e: vec![],
        };
        println!("{:?} {:?} {:?}", p.names(), p.names(), p.e);
    }
}
/// The bounds of a trait on its own names, for an `impl Trait` that hides who has them.
mod walkers {
    use std::path::{Path, PathBuf};
    trait Entry {
        fn path(&self) -> &Path;
    }
    struct Tree(PathBuf);
    impl Entry for Tree {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    struct Glob(Tree);
    impl Entry for Glob {
        fn path(&self) -> &Path {
            self.0.path()
        }
    }
    impl From<Glob> for Tree {
        fn from(g: Glob) -> Tree {
            g.0
        }
    }
    enum Sep<F, R> {
        Filtrate(F),
        Residue(R),
    }
    impl<F, R> Sep<F, R> {
        fn filtrate(self) -> Option<F> {
            if let Sep::Filtrate(f) = self {
                Some(f)
            } else {
                None
            }
        }
    }
    trait Feed {
        type Filtrate;
        type Residue;
    }
    type FileFiltrate<T> = Result<T, String>;
    type FileFeed<T, R> = (FileFiltrate<T>, R);
    impl<F, R> Feed for (F, R) {
        type Filtrate = F;
        type Residue = R;
    }
    trait SepIter {
        type Feed: Feed;
        fn feed(
            &mut self,
        ) -> Option<Sep<<Self::Feed as Feed>::Filtrate, <Self::Feed as Feed>::Residue>>;
    }
    trait Cancel {
        fn skip_tree(&mut self);
    }
    trait Hier: Cancel + SepIter {}
    impl<I: Cancel + SepIter> Hier for I {}
    trait FileIterator:
        Hier<Feed = FileFeed<Self::Entry, Self::Residue>>
        + Iterator<Item = FileFiltrate<Self::Entry>>
    {
        type Entry: Entry;
        type Residue: Entry + From<Self::Entry>;
        fn count_all(mut self) -> usize
        where
            Self: Sized,
        {
            let mut n = 0;
            while let Some(s) = self.feed() {
                n += s.filtrate().is_some() as usize
            }
            n
        }
    }
    struct Walker {
        left: Vec<&'static str>,
        skipped: bool,
    }
    impl Iterator for Walker {
        type Item = FileFiltrate<Glob>;
        fn next(&mut self) -> Option<Self::Item> {
            loop {
                if let Some(f) = self.feed()?.filtrate() {
                    return Some(f);
                }
            }
        }
    }
    impl Cancel for Walker {
        fn skip_tree(&mut self) {
            self.skipped = true;
        }
    }
    impl SepIter for Walker {
        type Feed = FileFeed<Glob, Tree>;
        fn feed(&mut self) -> Option<Sep<FileFiltrate<Glob>, Tree>> {
            let p = self.left.pop()?;
            Some(match p.strip_prefix('!') {
                Some(p) => Sep::Residue(Tree(p.into())),
                None if p.is_empty() => Sep::Filtrate(Err("empty".into())),
                None => Sep::Filtrate(Ok(Glob(Tree(p.into())))),
            })
        }
    }
    impl FileIterator for Walker {
        type Entry = Glob;
        type Residue = Tree;
    }
    fn walk(l: &[&'static str]) -> impl 'static + FileIterator<Entry = Glob> {
        Walker {
            left: l.iter().rev().copied().collect(),
            skipped: false,
        }
    }
    pub fn main() {
        for e in walk(&["a/b", "!c", "", "d"]) {
            match e {
                Ok(g) => println!("{}", g.path().display()),
                Err(e) => println!("{e}"),
            }
        }
        let mut w = walk(&["x", "!y"]);
        w.skip_tree();
        println!("{}", w.count_all());
    }
}
/// An index that is only a pointer to the right thing.
mod graphs {
    use std::borrow::{Borrow, Cow};
    use std::collections::HashMap;
    use std::ops::{Deref, Index, IndexMut};
    #[derive(PartialEq, Eq, Hash)]
    #[repr(transparent)]
    struct Oid([u8]);
    impl Oid {
        fn new(b: &[u8]) -> &Oid {
            unsafe { &*(b as *const [u8] as *const Oid) }
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct ObjectId([u8; 2]);
    impl Deref for ObjectId {
        type Target = Oid;
        fn deref(&self) -> &Oid {
            Oid::new(&self.0)
        }
    }
    impl Borrow<Oid> for ObjectId {
        fn borrow(&self) -> &Oid {
            self
        }
    }
    struct Graph<'a, T> {
        m: HashMap<ObjectId, T>,
        n: &'a str,
    }
    impl<'a, T> Index<&'a Oid> for Graph<'_, T> {
        type Output = T;
        fn index(&self, i: &'a Oid) -> &T {
            self.m.iter().find(|x| x.0.0 == i.0).unwrap().1
        }
    }
    impl<'a, T> IndexMut<&'a Oid> for Graph<'_, T> {
        fn index_mut(&mut self, i: &'a Oid) -> &mut T {
            self.m.iter_mut().find(|x| x.0.0 == i.0).unwrap().1
        }
    }
    fn f(graph: &mut Graph<'_, u32>, ids: &[ObjectId], best: u32) -> bool {
        let commit = ids[0];
        let flags = graph[&commit];
        if flags == 9 {
            return false;
        }
        graph[&commit] |= 8;
        ids.iter().all(|id| (graph[id] & best) == best)
    }
    struct By(Vec<u8>);
    impl Index<&str> for By {
        type Output = u8;
        fn index(&self, s: &str) -> &u8 {
            &self.0[s.len()]
        }
    }
    #[derive(Debug)]
    struct Token<S>(S, Tok);
    #[derive(Debug)]
    enum Tok {
        Word,
        Var,
    }
    type Res<'s, 't, T> = core::result::Result<T, (Expect<&'s str>, Option<&'t Token<&'s str>>)>;
    #[derive(Debug)]
    #[allow(dead_code)]
    enum Expect<S> {
        Arg,
        Just(S),
    }
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Def<S = &'static str, F = Option<S>> {
        name: S,
        args: Vec<S>,
        body: F,
    }
    struct Parser<'s, 't> {
        i: core::slice::Iter<'t, Token<&'s str>>,
    }
    impl<'s, 't> Parser<'s, 't> {
        fn args<T>(&mut self, f: fn(&mut Self) -> Res<'s, 't, T>) -> Vec<T> {
            let mut v = vec![];
            while let Ok(x) = f(self) {
                v.push(x)
            }
            v
        }
        fn def(&mut self) -> Res<'s, 't, Def<&'s str, Option<&'s str>>> {
            let name = match self.i.next() {
                Some(Token(w, Tok::Word)) if !w.contains("::") => w,
                next => return Err((Expect::Just("name"), next)),
            };
            let args = self.args(|p| match p.i.next() {
                Some(Token(w, Tok::Word | Tok::Var)) if !w.contains("::") => Ok(*w),
                next => Err((Expect::Arg, next)),
            });
            let body = name.strip_prefix("a");
            Ok(Def { name, args, body })
        }
    }
    pub fn main() {
        let ids = [ObjectId([1, 2]), ObjectId([3, 4])];
        let mut g = Graph {
            m: ids.iter().map(|i| (*i, 1 + i.0[0] as u32)).collect(),
            n: "n",
        };
        println!("{} {} {:?}", f(&mut g, &ids, 4), g[&ids[0]], g.n);
        let s = String::from("ab");
        println!(
            "{} {}",
            By(vec![1, 2, 3])[&s],
            By(vec![1, 2, 3])[&Cow::Borrowed("x")]
        );
        let t = [
            Token("abc", Tok::Word),
            Token("x", Tok::Var),
            Token("y", Tok::Word),
            Token("z::", Tok::Word),
        ];
        println!("{:?}", Parser { i: t.iter() }.def());
    }
}
mod mutable_keys {
    use std::collections::{BTreeMap, HashMap};
    pub fn main() {
        let mut h = HashMap::from([(1u8, "a"), (2, "b")]);
        let mut k = 2u8;
        let r = &mut k;
        println!("{}", h[r]);
        *r = 1;
        println!("{}", h[r]);
        let mut s = vec![1u8, 2];
        for x in s.iter_mut() {
            print!("{} ", h[x]);
            *x += 1;
        }
        println!("{s:?}");
        h.clear();
        let b = BTreeMap::from([(String::from("q"), 5)]);
        let mut t = String::from("q");
        let u = &mut t;
        println!("{} {}", b[u], b["q"]);
    }
}
/// `where for<'a> Self: Mul<&'a Self>`
mod own_operators {
    use std::ops::*;
    trait Ar
    where
        Self: Sized,
        for<'a> Self: Mul<&'a Self, Output = Self>,
    {
    }
    impl Ar for i32 {}
    fn f<T: Ar + Clone>(a: T, b: T) -> T {
        a * &b
    }
    trait Br
    where
        Self: Sized + Mul<Output = Self>,
        Self: Add<Output = Self>,
    {
    }
    impl Br for i32 {}
    fn g<T: Br + Clone>(a: T, b: T) -> T {
        a.clone() * b + a
    }
    trait Cr
    where
        Self: Sized + Mul<Output = Self>,
        for<'a> Self: Mul<&'a Self, Output = Self>,
    {
    }
    impl Cr for i32 {}
    fn h<T: Cr + Clone>(a: T, b: T) -> T {
        a.clone() * b * &a
    }
    pub fn main() {
        println!("{} {} {}", f(3, 4), g(3, 4), h(3, 4));
    }
}
mod operators_of_colors {
    use std::ops::*;
    trait Ar
    where
        Self: Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Sized,
        for<'a> Self: Add<&'a Self, Output = Self>
            + Sub<&'a Self, Output = Self>
            + Mul<&'a Self, Output = Self>,
    {
    }
    impl<T> Ar for T
    where
        T: Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Sized,
        for<'a> Self: Add<&'a Self, Output = Self>
            + Sub<&'a Self, Output = Self>
            + Mul<&'a Self, Output = Self>,
    {
    }
    fn f<T: Ar + Clone>(a: T, b: T) -> T {
        let c = a.clone() * &b + b.clone() * &a - a.clone();
        let [x, y] = [a, b];
        let z = x.clone() * &y + y.clone() * &x;
        c * z + x * y
    }
    trait One
    where
        Self: Sized,
    {
        fn one() -> Self;
    }
    trait Two: One
    where
        Self: PartialOrd,
    {
        fn two(self) -> bool {
            self > Self::one()
        }
    }
    impl One for i32 {
        fn one() -> i32 {
            1
        }
    }
    impl Two for i32 {}
    fn g<T: Two>(a: T) -> bool {
        a >= T::one() && a.two()
    }
    pub fn main() {
        println!("{} {}", f(3, 4), f(1.5f32, 2.0));
        println!("{}", g(5));
    }
}
mod names_in_texts {

    use std::fmt;
    struct K;
    impl fmt::Display for K {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.pad("key")
        }
    }
    impl K {
        fn p() {
            println!("{Self}");
            println!("{Self:>5}");
        }
    }
    pub fn main() {
        K::p();
        let (r#as, r#type) = (1, 2);
        println!("{as} {type:>3} {fn}", r#fn = "named");
    }
}
mod traits_in_bounds {

    use std::fmt;
    fn g<
        'a,
        I: ExactSizeIterator<
            Item = (
                &'a (impl fmt::Debug + 'a + ?Sized),
                Option<&'a (impl fmt::Debug + 'a + ?Sized)>,
            ),
        >,
    >(
        p: &str,
        env: impl IntoIterator<Item = (&'a str, Option<&'a str>), IntoIter = I>,
    ) {
        let e = env.into_iter();
        println!("{p} {}", e.len());
        println!(
            "{}",
            e.filter_map(|(k, v)| v.map(|v| (k, v)))
                .map(|(k, v)| format!("{k:?}={v:?}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    pub fn main() {
        g("env", vec![("A", Some("b")), ("C", None)]);
        g("none", std::iter::empty());
    }
}
/// Arguments of a `Box<dyn Fn(..)>` become what it takes.
mod boxed_functions {
    use std::sync::Arc;
    type H = Box<dyn Fn(i32, *const u8, *const i8) -> bool + Send + Sync>;
    struct S {
        h: Option<H>,
        a: Arc<dyn Fn(&dyn std::fmt::Debug, &[u8]) -> usize>,
        r: std::cell::RefCell<Box<dyn FnMut(Box<dyn Fn() -> i32>)>>,
    }
    fn go(f: &dyn Fn(*const u8), p: *mut u8) {
        f(p);
    }
    fn genr<F: Fn(&dyn std::fmt::Debug, &[i32])>(f: F) {
        f(&5, &[1, 2]);
        f(&"a", &vec![1]);
    }
    pub fn main() {
        let s = S {
            h: Some(Box::new(|n, a, b| n == 1 && a as usize == b as usize)),
            a: Arc::new(|d, b| format!("{d:?}").len() + b.len()),
            r: std::cell::RefCell::new(Box::new(|f| println!("{}", f()))),
        };
        let mut x = 5u8;
        let (p, q): (*mut u8, *mut i8) = (&mut x, (&mut x) as *mut u8 as *mut i8);
        let c = |n: i32| match &s.h {
            Some(h) => h(n, p, q),
            None => false,
        };
        println!("{} {}", c(1), c(2));
        if let Some(h) = s.h.as_ref() {
            println!("{}", h(1, p, q));
        }
        println!("{} {}", (s.a)(&"xy", &[1, 2, 3]), (s.a)(&5, &vec![1]));
        (s.r.borrow_mut())(Box::new(|| 7));
        (*s.r.borrow_mut())(Box::new(move || x as i32));
        go(&|p| println!("{}", unsafe { *p }), p);
        genr(|d, b| println!("{d:?} {}", b.len()));
    }
}
/// `parse().map_err(|e| Box::new(e))`, where only later it is known what was parsed.
mod errors_in_boxes {
    use std::error::Error;
    #[derive(Debug)]
    enum P {
        Invalid(String),
        Value {
            key: String,
            error: Box<dyn Error + Send + Sync>,
        },
    }
    #[derive(Default, Debug)]
    struct O {
        a: bool,
        b: usize,
        c: String,
        d: Option<f32>,
    }
    macro_rules! up { ($($n:ident)+) => { impl O {
    fn update<S: AsRef<str>, I: Iterator<Item = (S, S)>>(&mut self, values: I) -> Result<(), P> {
        for (key, val) in values {
            $(if key.as_ref() == stringify!($n) { self.$n = val.as_ref().parse().map_err(|error| P::Value { key: key.as_ref().into(), error: Box::new(error) })?; continue; })+
            return Err(P::Invalid(key.as_ref().into()));
        }
        Ok(())
    } } }; }
    up! { a b c }
    fn boxed(s: &str) -> Result<u8, Box<dyn Error>> {
        let x = s.parse().map_err(|e| -> Box<dyn Error> { Box::new(e) })?;
        Ok(x)
    }
    fn rc(s: &str) -> Result<u8, std::rc::Rc<dyn Error>> {
        let x = s
            .parse()
            .map_err(|e| std::rc::Rc::new(e) as std::rc::Rc<dyn Error>)?;
        Ok(x)
    }
    pub fn main() {
        let mut o = O::default();
        println!(
            "{:?} {o:?}",
            o.update([("a", "true"), ("b", "12"), ("c", "hi")].into_iter())
        );
        println!("{:?}", o.update([("a", "tru")].into_iter()));
        println!("{:?}", o.update([("b", "x")].into_iter()));
        println!("{:?}", o.update([("z", "x")].into_iter()));
        println!(
            "{:?} {:?} {:?} {:?}",
            boxed("5"),
            boxed("u"),
            rc("6"),
            rc("")
        );
        o.d = Some(1.0);
        println!("{:?}", o.d);
    }
}
/// A `T` is no `dyn Trait` unless it is `?Sized`.
mod sizes_of_parameters {
    use std::{any::Any, fmt::Debug, rc::Rc};
    struct B<T>(Option<Rc<dyn Fn(&T, &mut u32)>>);
    impl<T: 'static> B<T> {
        fn on<F: Fn(&T, &mut u32) + 'static>(mut self, f: F) -> Self {
            self.0 = Some(Rc::new(f));
            self
        }
        fn finish(self, t: T) -> u32 {
            let mut n = 0;
            if let Some(f) = self.0 {
                f(&t, &mut n)
            }
            n
        }
    }
    fn show<T: ?Sized + Debug>(t: &T) -> String {
        format!("{t:?}")
    }
    fn pick<T: ?Sized>(a: Box<T>, _: Box<T>) -> Box<T> {
        a
    }
    pub fn main() {
        let h: Rc<dyn Fn(&dyn Any, &mut u32)> = Rc::new(|a, n| {
            *n = if a.is::<u8>() {
                1
            } else if a.is::<String>() {
                2
            } else {
                3
            }
        });
        let g = h.clone();
        let mut b = B(None);
        if true {
            b = b.on(move |io: &_, n: _| (g)(io as &dyn Any, n));
        }
        println!("{}", b.finish(5u8));
        let mut b = B(None);
        b = b.on(move |io: &_, n: _| (h)(io as &dyn Any, n));
        println!("{}", b.finish(String::new()));
        println!(
            "{} {} {}",
            show("a"),
            show(&[1, 2][..]),
            show::<dyn Debug>(&5)
        );
        let d: Box<dyn Debug> = pick::<dyn Debug>(Box::new(1u8), Box::new("x"));
        println!("{d:?}");
        let s: Box<[u8]> = pick(Box::new([1, 2]), Box::new([3]));
        println!("{s:?}");
        let r: Rc<str> = Rc::from("rc");
        println!("{r}");
        let e: Box<dyn std::error::Error> = From::from("err");
        println!("{e}");
        let v: Vec<Box<dyn Fn(u32) -> u32>> = vec![Box::new(|x| x + 1), Box::new(|x| x * 2)];
        println!("{:?}", v.iter().map(|f| f(5)).collect::<Vec<_>>());
        let o: Option<&dyn Debug> = Some(&5);
        println!("{o:?}");
        let m: std::sync::Arc<std::sync::Mutex<dyn Debug>> =
            std::sync::Arc::new(std::sync::Mutex::new(7));
        println!("{:?}", m.lock().unwrap());
    }
}
/// `break x` where `x` never has a value does not tell the type of the loop.
mod breaks_that_never_come {
    macro_rules! search {
        ($v:ident, $b:ident, $c:expr, $e:expr) => {{
            let mut i = 0;
            'outer: loop {
                let $b = if i < 100 {
                    'inner: loop {
                        if i < $v.len() {
                            break 'inner $v[i];
                        }
                        #[allow(unused_variables, unreachable_code)]
                        {
                            let r = $e;
                            break 'outer r;
                        }
                    }
                } else {
                    continue 'outer;
                };
                if $c {
                    i += 1;
                    continue;
                }
                break $b;
            }
        }};
    }
    fn a(v: &[u8]) -> u32 {
        search! { v, b, b != 7, { println!("eof"); return 9; } };
        1
    }
    fn b(v: &[u8]) -> u32 {
        let x = search! { v, b, b != 7, { return 9 } };
        x as u32 + 100
    }
    fn c(v: &[u8]) -> u32 {
        let x = search! { v, b, b != 7, 200 };
        x as u32
    }
    fn d(k: bool) -> u8 {
        let x = loop {
            if k {
                let y = {
                    return 1;
                };
                #[allow(unreachable_code)]
                {
                    break y;
                }
            }
            break 5;
        };
        x
    }
    fn e(k: bool) -> String {
        let r = 'a: {
            if k {
                let z = { return "early".into() };
                #[allow(unreachable_code)]
                {
                    break 'a z;
                }
            }
            "late"
        };
        r.to_string()
    }
    pub fn main() {
        println!(
            "{} {} {} {} {} {}",
            a(&[1, 7]),
            a(&[1]),
            b(&[7]),
            b(&[]),
            c(&[1, 7]),
            c(&[2])
        );
        println!("{} {} {} {}", d(true), d(false), e(true), e(false));
    }
}

fn main() {
    native_functions::main();
    walkers::main();
    graphs::main();
    mutable_keys::main();
    own_operators::main();
    operators_of_colors::main();
    names_in_texts::main();
    traits_in_bounds::main();
    boxed_functions::main();
    errors_in_boxes::main();
    sizes_of_parameters::main();
    breaks_that_never_come::main();
}

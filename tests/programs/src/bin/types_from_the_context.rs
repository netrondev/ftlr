//! Types that follow from what is around: lengths, elements, casts and other arguments.

mod lengths_from_lists {
    const ATTRS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
    struct Small<A>(Vec<u8>, std::marker::PhantomData<A>);
    impl<T, const N: usize> FromIterator<T> for Small<[T; N]> {
        fn from_iter<I: IntoIterator<Item = T>>(i: I) -> Self {
            let n = i.into_iter().count();
            Small(vec![n as u8, N as u8], std::marker::PhantomData)
        }
    }
    impl<T, const N: usize> Small<[T; N]> {
        fn first(&self) -> usize {
            N + size_of::<T>()
        }
    }
    mod m {
        pub const A: &[u8] = &[1, 2, 3];
    }
    pub fn main() {
        let x: Small<[_; ATTRS.len()]> = [1u16, 2].into_iter().collect();
        println!("{:?} {}", x.0, x.first());
        let y: Small<[_; crate::lengths_from_lists::m::A.len() + 1]> = "ab".chars().collect();
        println!("{:?} {}", y.0, y.first());
        let z: [_; m::A.len()] = std::array::from_fn(|i| i as u8);
        println!("{z:?}");
    }
}
mod one_impl_for_all_sizes {
    use std::ops::{Deref, Index};
    use std::slice::SliceIndex;
    unsafe trait Array {
        type Item;
        fn size() -> usize;
    }
    unsafe impl<T, const N: usize> Array for [T; N] {
        type Item = T;
        fn size() -> usize {
            N
        }
    }
    struct Small<A: Array>(Vec<A::Item>);
    impl<A: Array> FromIterator<A::Item> for Small<A> {
        fn from_iter<I: IntoIterator<Item = A::Item>>(i: I) -> Self {
            Small(i.into_iter().collect())
        }
    }
    impl<A: Array> Deref for Small<A> {
        type Target = [A::Item];
        fn deref(&self) -> &[A::Item] {
            &self.0
        }
    }
    impl<A: Array, I: SliceIndex<[A::Item]>> Index<I> for Small<A> {
        type Output = I::Output;
        fn index(&self, i: I) -> &I::Output {
            &(**self)[i]
        }
    }
    mod pipeline {
        pub(crate) const ATTRS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
    }
    struct State(u8);
    impl State {
        fn is_set(&self) -> bool {
            self.0 == 1
        }
    }
    struct Assign<'a> {
        state: State,
        name: &'a str,
    }
    struct Match<'a> {
        assignment: Assign<'a>,
    }
    struct Outcome(Vec<u8>);
    impl Outcome {
        fn iter_selected(&self) -> impl Iterator<Item = Match<'_>> {
            self.0.iter().map(|x| Match {
                assignment: Assign {
                    state: State(*x),
                    name: "n",
                },
            })
        }
    }
    fn name<'a>(m: &Match<'a>) -> &'a str {
        m.assignment.name
    }
    pub fn main() {
        let attrs = Outcome(vec![0, 1, 2]);
        let attrs: Small<[_; crate::one_impl_for_all_sizes::pipeline::ATTRS.len()]> =
            attrs.iter_selected().collect();
        let set = attrs[1].assignment.state.is_set();
        println!("{set} {} {}", name(&attrs[2]), attrs.len());
    }
}
mod an_impl_for_each_size {
    use std::ops::{Deref, Index};
    use std::slice::SliceIndex;
    unsafe trait Array {
        type Item;
        fn size() -> usize;
    }
    macro_rules! sizes { ($($n:expr),*) => { $(unsafe impl<T> Array for [T; $n] { type Item = T; fn size() -> usize { $n } })* } }
    sizes!(0, 1, 2, 3, 4, 5, 6, 7, 8);
    struct Small<A: Array>(Vec<A::Item>);
    impl<A: Array> FromIterator<A::Item> for Small<A> {
        fn from_iter<I: IntoIterator<Item = A::Item>>(i: I) -> Self {
            Small(i.into_iter().collect())
        }
    }
    impl<A: Array> Deref for Small<A> {
        type Target = [A::Item];
        fn deref(&self) -> &[A::Item] {
            &self.0
        }
    }
    impl<A: Array, I: SliceIndex<[A::Item]>> Index<I> for Small<A> {
        type Output = I::Output;
        fn index(&self, i: I) -> &I::Output {
            &(**self)[i]
        }
    }
    mod pipeline {
        pub(crate) const ATTRS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
    }
    struct State(u8);
    impl State {
        fn is_set(&self) -> bool {
            self.0 == 1
        }
    }
    struct Assign<'a> {
        state: State,
        name: &'a str,
    }
    struct Match<'a> {
        assignment: Assign<'a>,
    }
    struct Outcome(Vec<u8>);
    impl Outcome {
        fn iter_selected(&self) -> impl Iterator<Item = Match<'_>> {
            self.0.iter().map(|x| Match {
                assignment: Assign {
                    state: State(*x),
                    name: "n",
                },
            })
        }
    }
    fn name<'a>(m: &Match<'a>) -> &'a str {
        m.assignment.name
    }
    pub fn main() {
        let attrs = Outcome(vec![0, 1, 2]);
        let attrs: Small<[_; crate::an_impl_for_each_size::pipeline::ATTRS.len()]> =
            attrs.iter_selected().collect();
        let set = attrs[1].assignment.state.is_set();
        println!("{set} {} {}", name(&attrs[2]), attrs.len());
    }
}
mod lists_of_tuples {
    struct Attr<'a>(&'a [u8], &'a [u8]);
    impl<'a> From<(&'a str, &'a str)> for Attr<'a> {
        fn from(x: (&'a str, &'a str)) -> Self {
            Attr(x.0.as_bytes(), x.1.as_bytes())
        }
    }
    fn with<'a, I>(i: I) -> usize
    where
        I: IntoIterator,
        I::Item: Into<Attr<'a>>,
    {
        i.into_iter()
            .map(|x| {
                let a: Attr = x.into();
                a.0.len() + a.1.len()
            })
            .sum()
    }
    struct Item<'a, I> {
        extra: I,
        text: &'a str,
    }
    fn write<'a, I>(i: Item<'a, I>) -> usize
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        i.extra
            .into_iter()
            .map(|x| x.0.len() + x.1.len())
            .sum::<usize>()
            + i.text.len()
    }
    pub fn main() {
        let (s, t) = (String::from("abc"), format!("{}", 5));
        println!("{}", with(vec![("id", "frames"), ("x", &s), ("y", &t)]));
        println!("{}", with([("id", "frames"), ("x", &s), ("y", &t)]));
        println!(
            "{}",
            write(Item {
                extra: vec![("id", "title"), ("fill", &s)],
                text: "a"
            })
        );
        println!(
            "{}",
            write(Item {
                extra: [("id", "title"), ("fill", &s)],
                text: "a"
            })
        );
        let v = vec![("id", "frames"), ("x", &s), ("y", &t)];
        println!("{v:?}");
        let v = [("id", "frames"), ("x", &s), ("y", &t)];
        println!("{v:?}");
        let b: Vec<(&str, Box<dyn Fn() -> i32>)> =
            vec![("a", Box::new(|| 1)), ("b", Box::new(|| 2))];
        println!("{}", b.iter().map(|x| x.1()).sum::<i32>());
    }
}
mod casts_that_coerce {
    use std::{fmt::Debug, rc::Rc};
    fn neg(s: &str) -> Result<i64, Box<dyn std::error::Error>> {
        let x: i64 = -s.parse()?;
        let y: f32 = -(s.parse()?);
        println!("{y}");
        let b: bool = !s.is_empty();
        println!("{b}");
        Ok(x)
    }
    struct M<'a> {
        b: &'a mut Vec<u8>,
    }
    impl<'a> M<'a> {
        fn get(&'a self) -> &'a [u8] {
            self.b as &'a [u8]
        }
        fn all(&mut self) -> &mut [u8] {
            self.b as &mut [u8]
        }
    }
    pub fn main() {
        println!("{:?}", neg("12").unwrap());
        let mut v = vec![1u8, 2];
        let mut m = M { b: &mut v };
        m.all()[0] = 7;
        println!("{:?}", m.get());
        let s = String::from("abc");
        println!(
            "{} {}",
            &s as &str,
            (&s as &dyn Debug as &dyn Debug as *const dyn Debug).is_null()
        );
        let b = Box::new([1, 2, 3]);
        println!("{:?} {:?}", &*b as &[i32], &*b as &[i32]);
        let r = Rc::new(5);
        println!("{}", &*r as &i32);
        let t: (u32, Vec<u8>) = (1, (&v as &[u8]).to_vec());
        println!("{t:?}");
    }
}
mod what_earlier_arguments_tell {
    use std::sync::Arc;
    #[derive(Clone)]
    struct Pred<K, V>(Arc<dyn Fn(&K, &V) -> bool>);
    struct Inv<K, V>(std::marker::PhantomData<(K, V)>);
    impl<K, V> Inv<K, V> {
        fn go<I: Iterator<Item = Pred<K, V>>>(mut i: I, k: &K, v: &V) -> bool {
            i.any(|p| (p.0)(k, v))
        }
        fn apply(&self, p: &[Pred<K, V>], k: &Arc<K>, v: &Box<V>) -> bool
        where
            K: Clone,
            V: Clone,
        {
            Inv::<_, _>::go(p.iter().cloned(), k, v)
        }
    }
    pub fn main() {
        let i = Inv(std::marker::PhantomData);
        println!(
            "{}",
            i.apply(
                &[Pred(Arc::new(|k: &i32, v: &String| *k == 3 && v == "a"))],
                &Arc::new(3),
                &Box::new("a".to_string())
            )
        );
    }
}
fn main() {
    lengths_from_lists::main();
    one_impl_for_all_sizes::main();
    an_impl_for_each_size::main();
    lists_of_tuples::main();
    casts_that_coerce::main();
    what_earlier_arguments_tell::main();
}

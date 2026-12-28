//! Constants in types that are computed with text, arrays and loops, and choose which impl is meant.
const fn h(s: &str) -> i128 {
    let s = s.as_bytes();
    let mut b = [0u8; 16];
    let mut i = 0;
    while i < s.len() {
        b[i] = s[i];
        i += 1;
    }
    i128::from_ne_bytes(b)
}
const fn fnv(s: &str) -> u64 {
    let b = s.as_bytes();
    let (mut h, mut i) = (0xcbf29ce484222325u64, 0);
    while i < b.len() {
        h ^= b[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}
struct Of<const H: u64>;
trait Field<K> {
    type Type: ?Sized;
    fn get(&self) -> &Self::Type;
}
struct Rec<T, U: ?Sized> {
    a: T,
    b: Box<U>,
}
impl<T, U: ?Sized> Field<Of<{ fnv("a") }>> for Rec<T, U> {
    type Type = T;
    fn get(&self) -> &T {
        &self.a
    }
}
impl<T, U: ?Sized> Field<Of<{ fnv("b") }>> for Rec<T, U> {
    type Type = U;
    fn get(&self) -> &U {
        &self.b
    }
}
macro_rules! get {
    ($r:expr, $f:ident) => {
        Field::<Of<{ fnv(stringify!($f)) }>>::get(&$r)
    };
}
trait Has<F, const I: i128> {
    type Type;
    fn of(&self) -> &Self::Type;
}
struct Pair<A, B>(A, B);
enum F0 {}
enum F1 {}
impl<A, B> Has<F0, { h("first") }> for Pair<A, B> {
    type Type = A;
    fn of(&self) -> &A {
        &self.0
    }
}
impl<A, B> Has<F1, { h("second") }> for Pair<A, B> {
    type Type = B;
    fn of(&self) -> &B {
        &self.1
    }
}
struct Read<T>(T);
impl<F, T: Has<F, I>, const I: i128> Has<F, I> for Read<T> {
    type Type = T::Type;
    fn of(&self) -> &T::Type {
        self.0.of()
    }
}
fn field<F, const I: i128, T: Has<F, I>>(t: &T) -> &T::Type {
    t.of()
}
impl<A: Copy, B: Clone> Pair<A, B> {
    fn both(self) -> (B, A) {
        let r = Read(self);
        let b = field::<_, { h("second") }, _>(&r).clone();
        (b, *field::<_, { h("first") }, _>(&r))
    }
}
struct Sized2<T>([T; { h("x") as usize / 40 }]);
fn main() {
    let r: Rec<u8, [i32]> = Rec {
        a: 7,
        b: vec![1, 2, 3].into(),
    };
    println!("{} {:?} {}", get!(r, a), get!(r, b), get!(r, b).len());
    println!("{:?}", Pair(1.5, "two".to_string()).both());
    println!(
        "{} {}",
        std::mem::size_of::<Sized2<u16>>(),
        Sized2([1u8; 3]).0.len()
    );
    println!(
        "{:?}",
        field::<_, { h("first") }, _>(&Read(Read(Pair('c', 1u8))))
    );
}

//! Tables that constant functions read from bytes.

const fn head(b: &[u8]) -> H {
    H {
        n: b[0] as usize,
        d: b[1] as usize,
    }
}
struct H {
    n: usize,
    d: usize,
}
const fn arr<const N: usize, const D: usize>(b: &'static [u8]) -> Result<[&'static [u8]; N], u8> {
    let mut r: [&[u8]; N] = [&[]; N];
    let mut i = 0;
    let mut p = 2;
    while i < N {
        let (_, t) = b.split_at(p);
        let (a, _) = t.split_at(D);
        r[i] = a;
        p += D;
        i += 1;
    }
    Ok(r)
}
macro_rules! blob {
    ($n:ident, $b:expr) => {
        static $n: &[&[u8]] = {
            const HEADER: H = head($b);
            const ITEMS: [&[u8]; { HEADER.n }] = {
                match arr::<{ HEADER.n }, { HEADER.d }>($b) {
                    Ok(v) => v,
                    Err(_) => panic!("bad"),
                }
            };
            &ITEMS
        };
    };
}
blob!(T, &[2, 3, 1, 2, 3, 4, 5, 6]);
fn main() {
    println!("{T:?}");
}

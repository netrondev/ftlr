//! What vector instructions give for known operands: for constants of the program, and to find
//! out which operands of others are constant.

use crate::VecOp;

pub type Bytes = [u8; 16];

fn lanes<const N: usize>(a: Bytes, mut f: impl FnMut(usize, [u8; N]) -> [u8; N]) -> Bytes {
    let mut out = [0; 16];
    for (k, (to, from)) in out.as_chunks_mut::<N>().0.iter_mut().zip(a.as_chunks::<N>().0).enumerate() {
        *to = f(k, *from);
    }
    out
}

macro_rules! each {
    ($t:ty, $a:expr, $b:expr, |$x:ident, $y:ident| $e:expr) => {{
        const N: usize = size_of::<$t>();
        let b: Bytes = $b;
        lanes::<N>($a, |k, x| {
            let ($x, $y) = (<$t>::from_le_bytes(x), <$t>::from_le_bytes(b[k * N..][..N].try_into().unwrap()));
            <$t>::to_le_bytes($e)
        })
    }};
}
macro_rules! sized {
    ($n:expr, $a:expr, $b:expr, [$($t:ty),*], |$x:ident, $y:ident| $e:expr) => {{
        let mut k = $n;
        let mut out = None;
        $(
            if k == 0 {
                #[allow(unused)]
                type T = $t;
                out = Some(each!($t, $a, $b, |$x, $y| $e));
            }
            k = k.wrapping_sub(1);
        )*
        let _ = k;
        out
    }};
}

/// Lanes picked by pairs of bits from four.
fn pick(a: [u8; 4], b: [u8; 4], k: u8) -> [u8; 4] {
    [a[k as usize & 3], a[k as usize >> 2 & 3], b[k as usize >> 4 & 3], b[k as usize >> 6]]
}
fn words(a: &Bytes, at: [u8; 4]) -> [u8; 16] {
    let mut out = [0; 16];
    at.iter().enumerate().for_each(|(k, &i)| out[4 * k..][..4].copy_from_slice(&a[4 * i as usize..][..4]));
    out
}
fn shift(k: u8, kind: u8, a: Bytes, by: u64) -> Option<Bytes> {
    let zero = [0; 16];
    let bits = 8u64 << k;
    Some(match kind {
        2 | 6 if by >= bits => zero,
        2 => sized!(k, a, zero, [u8, u16, u32, u64], |x, _y| x >> by)?,
        6 => sized!(k, a, zero, [u8, u16, u32, u64], |x, _y| x << by)?,
        4 => sized!(k, a, zero, [i8, i16, i32, i64], |x, _y| x >> by.min(bits - 1))?,
        _ => return None,
    })
}
fn unpack(k: u8, high: bool, a: Bytes, b: Bytes) -> Bytes {
    let n = 1usize << k;
    let from = if high { 8 } else { 0 };
    let mut out = [0; 16];
    for i in 0..8 / n {
        out[2 * i * n..][..n].copy_from_slice(&a[from + i * n..][..n]);
        out[(2 * i + 1) * n..][..n].copy_from_slice(&b[from + i * n..][..n]);
    }
    out
}

/// The result of an instruction for operands of 16 bytes; what is in a general register, or goes
/// into one, is in the low bytes. `None` for instructions that are not known here.
pub fn evaluate(code: VecOp, a: Bytes, second: Option<Bytes>) -> Option<Bytes> {
    let VecOp { prefix, map, op, imm, ext } = code;
    let b = second.unwrap_or_default();
    let low = |x: u32| {
        let mut out = [0; 16];
        out[..4].copy_from_slice(&x.to_le_bytes());
        out
    };
    if map != 1 {
        return None;
    }
    if let (Some(ext), Some(by)) = (ext, imm) {
        return match (op, ext) {
            (0x73, 3) => Some(std::array::from_fn(|i| a.get(i + by as usize).copied().unwrap_or(0))),
            (0x73, 7) => Some(std::array::from_fn(|i| i.checked_sub(by as usize).map_or(0, |i| a[i]))),
            (0x71..=0x73, _) => shift(op - 0x70, ext, a, by as u64),
            _ => None,
        };
    }
    if matches!((prefix, op), (0 | 0x66, 0x51 | 0x58 | 0x59 | 0x5c | 0x5e)) {
        macro_rules! float {
            ($t:ty) => {
                each!($t, a, b, |x, y| match op {
                    0x51 => x.sqrt(),
                    0x58 => x + y,
                    0x59 => x * y,
                    0x5c => x - y,
                    _ => x / y,
                })
            };
        }
        return Some(if prefix == 0 { float!(f32) } else { float!(f64) });
    }
    Some(match (prefix, op) {
        (0x66, 0x6e) => a,
        (0x66, 0xd7) => low((0..16).map(|i| (a[i] as u32 >> 7) << i).sum()),
        (0, 0x50) => low((0..4).map(|i| (a[4 * i + 3] as u32 >> 7) << i).sum()),
        (0x66, 0x50) => low((0..2).map(|i| (a[8 * i + 7] as u32 >> 7) << i).sum()),
        (0x66, 0xdb) => each!(u64, a, b, |x, y| x & y),
        (0x66, 0xdf) => each!(u64, a, b, |x, y| !x & y),
        (0x66, 0xeb) => each!(u64, a, b, |x, y| x | y),
        (0x66, 0xef) => each!(u64, a, b, |x, y| x ^ y),
        (0x66, 0xfc..=0xfe) => sized!(op - 0xfc, a, b, [u8, u16, u32], |x, y| x.wrapping_add(y))?,
        (0x66, 0xd4) => each!(u64, a, b, |x, y| x.wrapping_add(y)),
        (0x66, 0xf8..=0xfb) => sized!(op - 0xf8, a, b, [u8, u16, u32, u64], |x, y| x.wrapping_sub(y))?,
        (0x66, 0xd5) => each!(u16, a, b, |x, y| x.wrapping_mul(y)),
        (0x66, 0xf4) => each!(u64, a, b, |x, y| (x as u32 as u64) * (y as u32 as u64)),
        (0x66, 0xdc | 0xdd) => sized!(op - 0xdc, a, b, [u8, u16], |x, y| x.saturating_add(y))?,
        (0x66, 0xec | 0xed) => sized!(op - 0xec, a, b, [i8, i16], |x, y| x.saturating_add(y))?,
        (0x66, 0xd8 | 0xd9) => sized!(op - 0xd8, a, b, [u8, u16], |x, y| x.saturating_sub(y))?,
        (0x66, 0xe8 | 0xe9) => sized!(op - 0xe8, a, b, [i8, i16], |x, y| x.saturating_sub(y))?,
        (0x66, 0xda) => each!(u8, a, b, |x, y| x.min(y)),
        (0x66, 0xde) => each!(u8, a, b, |x, y| x.max(y)),
        (0x66, 0xea) => each!(i16, a, b, |x, y| x.min(y)),
        (0x66, 0xee) => each!(i16, a, b, |x, y| x.max(y)),
        (0x66, 0x74..=0x76) => sized!(op - 0x74, a, b, [u8, u16, u32], |x, y| if x == y { T::MAX } else { 0 })?,
        (0x66, 0x64..=0x66) => sized!(op - 0x64, a, b, [i8, i16, i32], |x, y| if x > y { -1 } else { 0 })?,
        (0x66, 0xd1..=0xd3) => shift(op - 0xd0, 2, a, u64::from_le_bytes(b[..8].try_into().unwrap()))?,
        (0x66, 0xe1 | 0xe2) => shift(op - 0xe0, 4, a, u64::from_le_bytes(b[..8].try_into().unwrap()))?,
        (0x66, 0xf1..=0xf3) => shift(op - 0xf0, 6, a, u64::from_le_bytes(b[..8].try_into().unwrap()))?,
        (0x66, 0x60..=0x62) => unpack(op - 0x60, false, a, b),
        (0x66, 0x68..=0x6a) => unpack(op - 0x68, true, a, b),
        (0x66, 0x6c | 0x6d) => unpack(3, op == 0x6d, a, b),
        (0x66, 0x70) => words(&a, pick([0, 1, 2, 3], [0, 1, 2, 3], imm?)),
        (0xf2 | 0xf3, 0x70) => {
            let from = if prefix == 0xf2 { 0 } else { 8 };
            let mut out = a;
            for (k, i) in pick([0, 1, 2, 3], [0, 1, 2, 3], imm?).into_iter().enumerate() {
                out[from + 2 * k..][..2].copy_from_slice(&a[from + 2 * i as usize..][..2]);
            }
            out
        }
        (0, 0xc6) => {
            let [i, j, k, l] = pick([0, 1, 2, 3], [0, 1, 2, 3], imm?);
            let (x, y) = (words(&a, [i, j, 0, 0]), words(&b, [0, 0, k, l]));
            std::array::from_fn(|i| if i < 8 { x[i] } else { y[i] })
        }
        (0x66, 0x63) => {
            let small = |x: &Bytes, k: usize| i16::from_le_bytes([x[2 * k], x[2 * k + 1]]).clamp(-128, 127) as i8 as u8;
            std::array::from_fn(|k| if k < 8 { small(&a, k) } else { small(&b, k - 8) })
        }
        (0, 0x5b) => lanes::<4>(a, |_, x| (i32::from_le_bytes(x) as f32).to_le_bytes()),
        (0 | 0x66, 0xc2) => {
            let kind = imm.filter(|&k| k < 8)?;
            macro_rules! compare {
                ($t:ty) => {
                    each!($t, a, b, |x, y| {
                        let yes = match kind & 3 {
                            0 => x == y,
                            1 => x < y,
                            2 => x <= y,
                            _ => x.is_nan() || y.is_nan(),
                        };
                        <$t>::from_bits(if yes == (kind < 4) { !0 } else { 0 })
                    })
                };
            }
            if prefix == 0 { compare!(f32) } else { compare!(f64) }
        }
        _ => return None,
    })
}

//! Arrays of numbers as they are written, in all the places where they can stand.
use std::hint::black_box as b;
#[derive(Clone, Debug, PartialEq)]
struct Has {
    a: [i64; 9],
    x: u8,
    f: [[f32; 3]; 8],
}
const C: [u16; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 65535];
static S: [[i8; 9]; 8] = [[-1, 2, -3, 4, -5, 6, -7, 8, -128]; 8];
fn change(k: usize) -> i32 {
    let mut a = [
        5, -6, 7, -8, 9, -10, 11, -12, 13, -14, 15, -16, 17, -18, 19, -20, 21,
    ];
    a[b(k)] += 1000;
    a[(k + 3) % 17] *= 2;
    a.iter().fold(0i32, |s, x| s.wrapping_mul(7) ^ x)
}
fn again(n: usize) -> Vec<Vec<u64>> {
    (0..n)
        .map(|i| {
            let mut v = vec![70, 73, 77, 80, 82, 87, 90, 94, 98, 106, 110, 113, u64::MAX];
            v[i] = 1;
            v.push(i as u64);
            v
        })
        .collect()
}
fn known() -> u32 {
    let a = [3u32, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3, 2, 3];
    a[2] * 1000 + a[5] * 100 + a[17]
}
fn given(a: [u32; 20]) -> u32 {
    a.iter().rev().enumerate().map(|(i, x)| i as u32 * x).sum()
}
fn main() {
    let h = Has {
        a: [1, -2, 3, i64::MAX, 5, 6, 7, 8, i64::MIN + 1],
        x: b(7),
        f: [
            [1.0, -0.0, 2.5],
            [1e30, 3.0, 4.0],
            [0.1, 0.2, 0.3],
            [5.0, 6.0, 7.0],
            [1.0, 1.0, 1.0],
            [2.0, 2.0, 2.0],
            [3.0, 3.0, 3.0],
            [-4.0, 4.0, 4.5],
        ],
    };
    println!("{h:?} {:?} {}", Has { x: 1, ..h.clone() }, h == h.clone());
    for k in 0..17 {
        println!("{}", change(k));
    }
    println!(
        "{:?} {} {}",
        again(5),
        known(),
        given([
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20
        ])
    );
    println!(
        "{:?} {:?} {}",
        C,
        S,
        b(C).iter().map(|x| *x as u32).sum::<u32>()
    );
    let s = [0.5f64, 1.5, -2.5, 3.5, f64::MAX, 5.5, 6.5, 7.5, 8.5, 1e-300];
    let mut t = b(s);
    t[b(4)] = 0.0;
    println!("{s:?} {t:?} {}", t.iter().sum::<f64>());
    let c = [
        'a',
        'b',
        'c',
        'd',
        'e',
        'f',
        'g',
        'h',
        'i',
        'j',
        'k',
        'l',
        'm',
        'n',
        'o',
        'p',
        'q',
        '\u{1f600}',
    ];
    println!("{}", c.iter().rev().collect::<String>());
    let w = [1i128, 2, 3, -4, 5, 6, 7, i128::MAX, 9];
    println!("{:?}", b(w));
    let z = [true, false, true, true, false, false, true, true, false];
    println!("{:?}", b(z));
    let r: &'static [u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9];
    let m = &mut [9u8; 9];
    m.copy_from_slice(r);
    println!("{m:?}");
    for x in [9, 8, 7, 6, 5, 4, 3, 2, 1i64] {
        print!("{x} ");
    }
    println!();
    let n = std::panic::catch_unwind(|| {
        let a = [1usize, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        a[b(10)]
    });
    println!("{}", n.is_err());
}

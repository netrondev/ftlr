// A longer computation: n-queens, sieve, matrix product, string building, recursion.
fn queens(n: u32, row: u32, c: u32, d: u32, e: u32) -> u64 { if row == n { return 1; } let mut r = 0; let mut free = !(c | d | e) & ((1 << n) - 1); while free != 0 { let b = free & free.wrapping_neg(); free ^= b; r += queens(n, row + 1, c | b, (d | b) << 1, (e | b) >> 1); } r }
fn main() {
    println!("{}", queens(9, 0, 0, 0, 0));
    let n = 200_000; let mut s = vec![true; n]; let mut i = 2; while i * i < n { if s[i] { for j in (i * i..n).step_by(i) { s[j] = false; } } i += 1; }
    println!("{}", s.iter().skip(2).filter(|&&x| x).count());
    let m = 60; let a: Vec<Vec<f64>> = (0..m).map(|i| (0..m).map(|j| (i * j % 7) as f64 + 0.5).collect()).collect();
    let mut p = vec![vec![0.0; m]; m]; for i in 0..m { for j in 0..m { for k in 0..m { p[i][j] += a[i][k] * a[k][j]; } } }
    println!("{:.3} {:.3}", p[3][4], p.iter().flatten().sum::<f64>());
    fn ack(m: u64, n: u64) -> u64 { match (m, n) { (0, n) => n + 1, (m, 0) => ack(m - 1, 1), (m, n) => ack(m - 1, ack(m, n - 1)) } } println!("{}", ack(2, 300));
    let mut out = String::new(); for i in 0..2000 { use std::fmt::Write; write!(out, "{i:03x}-").unwrap(); } println!("{} {}", out.len(), &out[7000..7040]);
}

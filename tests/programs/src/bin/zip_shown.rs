//! `zip`, shown and taken apart.

use std::iter::zip;
fn main() {
    let a = [1u32, 2, 3, 4];
    let b = vec!["a".to_string(), "b".into(), "c".into()];
    println!("{:?}", a.iter().zip(b.iter()));
    println!("{:?}", a.iter().zip(b.iter()).nth(1));
    println!("{:?}", a.iter().zip(&b).rev().nth(1));
    println!(
        "{:?}",
        a.iter()
            .zip(&b)
            .fold(0, |x, (y, z)| x + *y as usize + z.len())
    );
    println!(
        "{:?}",
        a.into_iter()
            .zip(b.clone())
            .fold(0, |x, (y, z)| x + y as usize + z.len())
    );
    println!(
        "{:?}",
        zip(a.iter().zip(0..), b.iter()).fold(0, |x, ((y, k), z)| x + *y as usize + z.len() + k)
    );
    println!(
        "{:?}",
        a.iter()
            .copied()
            .zip([1, 2, 3, 4])
            .map(|(a, b)| a * b)
            .sum::<u32>()
    );
    println!(
        "{:?}",
        a.iter()
            .copied()
            .zip([1, 2, 3, 4])
            .rev()
            .map(|(a, b)| a * b)
            .collect::<Vec<_>>()
    );
    println!(
        "{:?}",
        b.into_iter().zip(a).map(|(a, _)| a).collect::<Vec<_>>()
    );
    let v: Vec<u32> = vec![1, 2, 3];
    println!(
        "{:?}",
        v.into_iter()
            .zip(a.iter())
            .map(|(a, b)| a + b)
            .collect::<Vec<u32>>()
    );
    let mut z = a.iter().filter(|x| **x > 1).zip(5..9);
    println!("{:?} {:?} {:?}", z.size_hint(), z.nth(1), z.next());
    println!("{:?}", z);
    let mut z = a.iter().map(|x| x + 1).zip(a.chunks(2));
    println!("{:?} {:?}", z.next_back(), z.nth(0));
    println!("{}", z.len());
    println!(
        "{:?}",
        a.chunks_exact(2)
            .zip(a.windows(2))
            .map(|(a, b)| a[0] + b[1])
            .collect::<Vec<_>>()
    );
    println!("{:?}", a.iter().enumerate().zip(a.iter().cloned()).last());
    println!("{:?}", a.iter().zip(&a).eq(a.iter().zip(&a)));
}

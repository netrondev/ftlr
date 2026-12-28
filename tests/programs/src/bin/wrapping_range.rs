//! Ranges of bytes, checked with one comparison.

fn in_inclusive_range8(i: u8, start: u8, end: u8) -> bool {
    i.wrapping_sub(start) <= (end - start)
}
#[inline(never)]
fn inner<'a>(
    s: &str,
    d: &'a [u8],
    deny: u128,
    hy: u8,
    ff: bool,
    b1: &mut Vec<char>,
    b2: &mut Vec<&'a [u8]>,
    tail: &'a [u8],
) -> (usize, bool, bool) {
    println!(
        "{s} {deny} {hy} {ff} {} {} {} {}",
        b1.len(),
        b2.len(),
        d.len(),
        tail.len()
    );
    let up = d.len() - tail.len();
    for l in tail.split(|b| *b == b'.') {
        b2.push(l);
        b1.push('c');
    }
    (up, true, true)
}
#[inline(never)]
pub fn process_inner<'a>(
    s: &str,
    domain_name: &'a [u8],
    deny: u128,
    hy: u8,
    ff: bool,
    b1: &mut Vec<char>,
    b2: &mut Vec<&'a [u8]>,
) -> (usize, bool, bool) {
    let mut iter = domain_name.iter();
    let mut most_recent_label_start = iter.clone();
    loop {
        if let Some(&b) = iter.next() {
            if in_inclusive_range8(b, b'a', b'z') {
                continue;
            }
            if b == b'.' {
                most_recent_label_start = iter.clone();
                continue;
            }
            return inner(
                s,
                domain_name,
                deny,
                hy,
                ff,
                b1,
                b2,
                most_recent_label_start.as_slice(),
            );
        } else {
            return (domain_name.len(), false, false);
        }
    }
}
fn main() {
    for s in [
        ".A",
        "..A",
        ".\u{e4}",
        "",
        "abc",
        "abc.def",
        "abc.dEf",
        "A",
        "a.b.c.D",
        "xn--a.b",
        "ab.\u{e4}b.c",
        ".",
    ] {
        println!(
            "{s}: {:?}",
            process_inner("me", s.as_bytes(), 77, 1, true, &mut vec![], &mut vec![])
        );
    }
}

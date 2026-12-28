//! What most programs use of the standard library.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;
#[derive(Debug, Clone, PartialEq, PartialOrd, Default)]
struct P {
    x: i32,
    y: f64,
    name: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Color {
    Red,
    Green,
    Rgb(u8, u8, u8),
}
struct M([[i64; 3]; 3]);
impl fmt::Display for M {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for r in &self.0 {
            writeln!(f, "[{:>4} {:<4} {:^4}]", r[0], r[1], r[2])?;
        }
        Ok(())
    }
}
impl std::ops::Mul for &M {
    type Output = M;
    fn mul(self, o: &M) -> M {
        let mut m = M([[0; 3]; 3]);
        for i in 0..3 {
            for j in 0..3 {
                for k in 0..3 {
                    m.0[i][j] += self.0[i][k] * o.0[k][j];
                }
            }
        }
        m
    }
}
fn parse(s: &str) -> Result<i32, Box<dyn std::error::Error>> {
    let n: i32 = s.trim().parse()?;
    if n < 0 {
        return Err("negative".into());
    }
    Ok(n)
}
fn words(s: &str) -> impl Iterator<Item = &str> + '_ {
    s.split_whitespace().filter(|w| w.len() > 2)
}
fn make(n: i32) -> Box<dyn Fn(i32) -> i32> {
    if n > 0 {
        Box::new(move |x| x + n)
    } else {
        Box::new(|x| x)
    }
}
fn main() {
    println!(
        "Hello, world! {} {:?} {:x} {:#b} {:08.3}",
        42, "a\"b\n", 255, 5, 3.14159
    );
    let p = P {
        x: 1,
        y: 2.5,
        name: "p".to_string(),
    };
    println!("{p:?} {:#?} {}", p.clone(), p == P::default());
    println!(
        "{:?} {:?} {:?} {}",
        Color::Red,
        Color::Green,
        Color::Rgb(1, 2, 3),
        Color::Red < Color::Green
    );
    let m = M([[1, 2, 3], [4, 5, 6], [7, 8, 9]]);
    print!("{}", &m * &m);
    for s in ["12", " 7 ", "x", "-3", "99999999999"] {
        match parse(s) {
            Ok(n) => println!("ok {n}"),
            Err(e) => println!("error {e}"),
        }
    }
    let mut h: HashMap<String, usize> = HashMap::new();
    for w in words("the quick brown fox jumps over the lazy dog and the cat") {
        *h.entry(w.to_owned()).or_insert(0) += 1;
    }
    let mut v: Vec<_> = h.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    println!("{v:?}");
    let b: BTreeMap<i32, char> = (0..20)
        .map(|i| (i * 7 % 20, (b'a' + i as u8) as char))
        .collect();
    println!("{b:?} {:?}", b.range(5..9).collect::<Vec<_>>());
    let s: HashSet<i32> = [1, 2, 3, 2, 1].into_iter().collect();
    let mut d: VecDeque<_> = s.iter().copied().collect();
    d.push_front(0);
    d.rotate_left(1);
    let mut e: Vec<i32> = d.into();
    e.sort_unstable();
    println!("{e:?}");
    println!("{} {}", make(3)(4), make(-1)(4));
    let r = Rc::new(std::cell::RefCell::new(vec![1, 2]));
    let q = Rc::clone(&r);
    q.borrow_mut().push(3);
    println!("{:?} {}", r, Rc::strong_count(&r));
    let text: String = "héllo wörld"
        .chars()
        .rev()
        .map(|c| c.to_ascii_uppercase())
        .collect();
    println!("{text} {} {:?}", text.len(), text.char_indices().nth(4));
    println!(
        "{:?}",
        "a,b,,c"
            .split(',')
            .map(str::to_string)
            .collect::<Vec<String>>()
            .join("-")
    );
    println!("{} {} {}", u128::MAX, i128::MIN / 3, 1u128 << 100);
    println!(
        "{:?} {:?} {}",
        5i32.checked_div(0),
        200u8.checked_add(100),
        (-7i32).rem_euclid(4)
    );
    println!(
        "{} {} {} {}",
        1e10,
        0.1 + 0.2,
        f64::NAN as i32,
        -1.5f32 as u8
    );
    let t = std::thread::spawn(|| (1..=10u64).product::<u64>());
    println!("{}", t.join().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    for i in 0..3 {
        let tx = tx.clone();
        std::thread::spawn(move || tx.send(i * i).unwrap());
    }
    drop(tx);
    let mut got: Vec<i32> = rx.iter().collect();
    got.sort();
    println!("{got:?}");
    let mut big: Vec<u64> = (0..5000).map(|i| i * 2654435761 % 10007).collect();
    big.sort();
    println!("{} {}", big[0], big[4999]);
}

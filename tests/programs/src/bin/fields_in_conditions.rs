//! Fields that are built in place in the second part of a condition, which something may leave early.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    name: String,
    more: Vec<u32>,
}
impl Drop for Part {
    fn drop(&mut self) {
        println!("drop {} {}", self.name, self.more.len());
    }
}
#[derive(Clone, Debug, PartialEq)]
struct Whole {
    a: [u64; 20],
    one: Part,
    two: Part,
    n: u32,
}
fn part(n: u32) -> Part {
    Part {
        name: format!("p{n}"),
        more: vec![n; n as usize],
    }
}
fn part_or(n: u32) -> Result<Part, u32> {
    if n % 3 == 0 { Err(n) } else { Ok(part(n)) }
}
fn test(w: &Whole, on: bool) -> bool {
    on && *w
        == (Whole {
            a: [1; 20],
            one: part(1),
            two: part(2),
            n: 3,
        })
        && w.n < 10
}
fn early(w: &Whole, k: u32) -> Result<bool, u32> {
    if w.n == 3
        && *w
            == (Whole {
                a: [1; 20],
                one: part(1),
                two: part_or(k)?,
                n: 3,
            })
        && w.one != part(5)
    {
        return Ok(true);
    }
    Ok(false)
}
fn many(n: u32) -> Option<Whole> {
    let mut last = None;
    for k in 0..n {
        if k > 1 && Some(k) != last.as_ref().map(|w: &Whole| w.n) {
            last = Some(Whole {
                a: [k as u64; 20],
                one: part(k),
                two: match part_or(k) {
                    Ok(p) => p,
                    Err(4) => return None,
                    Err(_) => continue,
                },
                n: k,
            });
        }
    }
    last
}
fn main() {
    let w = Whole {
        a: [1; 20],
        one: part(1),
        two: part(2),
        n: 3,
    };
    println!("{} {}", test(&w, true), test(&w, false));
    for k in 2..5 {
        println!("{:?}", early(&w, k));
    }
    println!("{:?}", many(6).map(|w| w.n));
    let r = std::panic::catch_unwind(|| {
        let w = Whole {
            a: [1; 20],
            one: part(1),
            two: part_or(3).unwrap(),
            n: 3,
        };
        w.n
    });
    println!("{}", r.is_err());
}

//! Closures that use a value and a part of it behind `&mut`.

struct Writer {
    log: Vec<u32>,
}
impl Writer {
    fn ty(&mut self, x: u32) -> u32 {
        self.log.push(x);
        x + 1
    }
    fn null(&mut self, x: u32) -> u32 {
        self.log.push(x);
        x * 2
    }
}
struct Ctx<'w> {
    writer: &'w mut Writer,
    cached: Vec<u32>,
    name: String,
}
impl Ctx<'_> {
    fn ty(&mut self, x: u32) -> u32 {
        self.cached.push(x);
        self.writer.ty(x)
    }
}
impl Writer {
    fn all(&mut self, given: &[Option<u32>]) -> Vec<Option<u32>> {
        let mut c = Ctx {
            writer: self,
            cached: vec![1, 2, 3],
            name: "a".repeat(20),
        };
        let mut out = vec![];
        for (k, x) in given.iter().enumerate() {
            let word = x.map(|x| c.cached[x as usize]);
            out.push(word.or_else(|| match given.len() {
                77 => None,
                _ => {
                    let t = c.ty(k as u32);
                    Some(c.writer.null(t))
                }
            }));
        }
        println!("{:?} {}", c.cached, c.name);
        out
    }
}
struct Moves {
    a: String,
    b: Vec<String>,
}
fn main() {
    let mut w = Writer { log: vec![] };
    println!("{:?}", w.all(&[Some(1), None, Some(2), None, None]));
    println!("{:?}", w.log);
    let m = Moves {
        a: "x".repeat(30),
        b: vec!["y".repeat(30)],
    };
    let f = || match m.b.len() {
        1 => m.a.clone(),
        _ => String::new(),
    };
    println!("{} {}", f(), f());
    println!("{} {:?}", m.a, m.b);
}

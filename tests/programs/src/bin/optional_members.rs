//! Chains of options and iterators over slices.

use std::collections::HashMap;
#[derive(Debug)]
struct R {
    rec: String,
}
#[derive(Debug)]
struct M {
    target: Option<R>,
}
#[derive(Debug)]
struct C {
    id: u32,
}
enum Ev<T> {
    Read(T),
    Absent,
}
impl<T> Ev<T> {
    fn value(self) -> Option<T> {
        match self {
            Ev::Read(v) => Some(v),
            Ev::Absent => None,
        }
    }
}
struct E<'a>(&'a [M]);
impl<'a> E<'a> {
    fn members(&self) -> Ev<&'a [M]> {
        if self.0.is_empty() {
            Ev::Absent
        } else {
            Ev::Read(self.0)
        }
    }
    fn list(&self, _: &str) -> Ev<&'a [M]> {
        Ev::Read(&self.0[1..])
    }
    fn tool(
        &self,
        roots: &HashMap<&str, &'a C>,
        owner: Option<u32>,
    ) -> Result<&'a C, &'static str> {
        let body = |m: &M| {
            let t = m.target.as_ref()?;
            let body = *roots.get(t.rec.as_str())?;
            (Some(body.id) != owner).then_some(body)
        };
        let a = self.members().value().and_then(|l| match l {
            [_, t] => body(t),
            _ => None,
        });
        let b = self.list("x").value().and_then(|l| match l {
            [t] => body(t),
            _ => None,
        });
        match (a, b) {
            (Some(a), Some(b)) if a.id != b.id => Err("different"),
            (Some(t), _) | (_, Some(t)) => Ok(t),
            (None, None) => Err("none"),
        }
    }
}
fn main() {
    let c = C { id: 4 };
    let r = HashMap::from([("k", &c)]);
    let m = [
        M { target: None },
        M {
            target: Some(R { rec: "k".into() }),
        },
    ];
    println!("{:?} {:?}", E(&m).tool(&r, None), E(&m).tool(&r, Some(4)));
}

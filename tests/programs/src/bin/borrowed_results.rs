//! References to results in maps.

use std::collections::BTreeMap;
type Tools<'l> = BTreeMap<u32, Result<&'l String, &'static str>>;
#[derive(Clone, Copy)]
enum Place<'a> {
    Body { x: &'a str },
    Un,
}
struct S<'l> {
    tools: Option<&'l Tools<'l>>,
    out: Vec<String>,
}
fn mk(s: &str) -> Result<String, String> {
    if s.len() > 9 {
        Err(s.into())
    } else {
        Ok(s.to_string())
    }
}
impl S<'_> {
    fn tool(&mut self, id: u32, place: Place<'_>) -> Result<Option<(String, String)>, String> {
        let reason = match (self.tools.and_then(|t| t.get(&id)), place) {
            (Some(Ok(t)), Place::Body { .. }) => return Ok(Some(((*t).clone(), mk(t)?))),
            (Some(Err(reason)), _) => reason,
            (Some(Ok(_)), Place::Un) => "no body",
            (None, _) => "no record",
        };
        self.out.push(format!("entity {id} ({reason})"));
        Ok(None)
    }
}
fn lub(k: u8, a: &&'static str) -> usize {
    let r = match k {
        0 => a,
        1 => "one",
        _ => "other",
    };
    r.len()
}
fn lub2(k: bool, a: &Box<str>) -> usize {
    let r = if k { a } else { "x" };
    r.len()
}
fn main() {
    let a = "abc".to_string();
    let t: Tools = BTreeMap::from([(1, Ok(&a)), (2, Err("bad"))]);
    let mut s = S {
        tools: Some(&t),
        out: vec![],
    };
    let p = Place::Body { x: "q" };
    if let Place::Body { x } = p {
        print!("{x} ");
    }
    for (i, p) in [(1, p), (1, Place::Un), (2, p), (3, p)] {
        println!("{:?}", s.tool(i, p));
    }
    println!(
        "{:?} {} {}",
        s.out,
        lub(0, &"four") + lub(1, &"x"),
        lub2(true, &"boxed".into())
    );
}

//! Arms that return next to arms with values.

mod case_1 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let t = t.as_ref();
        let r = match t {
            Some(Ok(_)) => return Ok(1),
            Some(Err(r)) => r,
            None => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

mod case_2 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let t = t.as_ref();
        let r = match t {
            Some(Err(r)) => r,
            Some(Ok(_)) => return Ok(1),
            None => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

mod case_3 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let t = t.as_ref();
        let r: &str = match t {
            Some(Ok(_)) => return Ok(1),
            Some(Err(r)) => r,
            None => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

mod case_4 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let r = match (t, 1) {
            (Some(Ok(_)), 1) => return Ok(mk("a")?),
            (Some(Err(r)), _) => r,
            (Some(Ok(_)), _) => "x",
            (None, _) => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

mod case_5 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let t = t.as_ref();
        let r = match (t, 1) {
            (Some(Ok(_)), 1) => return Ok(1),
            (Some(Err(r)), _) => r,
            (Some(Ok(_)), _) => "x",
            (None, _) => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

mod case_6 {
    fn mk(s: &str) -> Result<u32, String> {
        if s.len() > 9 { Err(s.into()) } else { Ok(1) }
    }
    fn f(t: Option<Result<u8, &str>>) -> Result<u32, String> {
        let t = t.as_ref();
        let r = match t {
            Some(Ok(1)) => return Ok(1),
            Some(Ok(2)) => "two",
            Some(Err(r)) => r,
            _ => "none",
        };
        Ok(r.len() as u32)
    }
    pub fn main() {
        println!("{:?} {:?}", f(Some(Ok(1))), f(Some(Err("b"))));
    }
}

fn main() {
    case_1::main();
    case_2::main();
    case_3::main();
    case_4::main();
    case_5::main();
    case_6::main();
}

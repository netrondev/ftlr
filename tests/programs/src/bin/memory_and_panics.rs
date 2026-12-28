//! What is in memory when a panic is caught.
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
thread_local!(static LOG: RefCell<Vec<String>> = RefCell::new(vec![]));
fn log(s: String) {
    LOG.with(|l| l.borrow_mut().push(s))
}
struct D(&'static str, u32);
impl Drop for D {
    fn drop(&mut self) {
        log(format!("drop {}{}", self.0, self.1))
    }
}
#[inline]
fn small(k: u32, at: u32) -> u32 {
    let _d = D("small", k);
    if k == at {
        panic!("at {k}")
    }
    k * 2
}
#[inline]
fn middle(k: u32, at: u32) -> u32 {
    let d = D("middle", k);
    let r = small(k, at) + 1;
    drop(d);
    let _e = D("after", k);
    r + small(k + 100, at)
}
fn outer(n: u32, at: u32) -> u32 {
    let mut s = 0;
    let _o = D("outer", n);
    for k in 0..n {
        let _i = D("round", k);
        s += middle(k, at)
    }
    s
}
struct Two(D, D);
#[inline]
fn build(at: u32, k: u32) -> Two {
    Two(D("a", k), {
        small(k, at);
        D("b", k)
    })
}
fn vecs(n: u32, at: u32) -> usize {
    let v: Vec<Two> = (0..n).map(|k| build(at, k)).collect();
    v.len()
}
#[inline]
fn catches(k: u32, at: u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| middle(k, at))).unwrap_or_else(|e| {
        log(format!("caught {:?}", e.downcast_ref::<String>()));
        1000 + k
    })
}
fn nested(n: u32, at: u32) -> u32 {
    let mut s = 0;
    for i in 0..n {
        let _x = D("nest", i);
        for k in 0..3 {
            s += catches(k + i, at);
            if s % 7 == 3 {
                let _y = D("seven", k);
                s += small(i, 77)
            }
        }
    }
    s
}
fn again(at: u32) -> u32 {
    let _g = D("again", at);
    match catch_unwind(AssertUnwindSafe(|| outer(4, at))) {
        Ok(x) => x,
        Err(e) => {
            log("on".into());
            resume_unwind(e)
        }
    }
}
struct Bomb(u32);
impl Drop for Bomb {
    fn drop(&mut self) {
        log(format!("bomb {}", self.0));
        if self.0 == 3 && !std::thread::panicking() {
            panic!("in drop")
        }
    }
}
fn bombs(n: u32) -> u32 {
    let mut s = 0;
    for k in 0..n {
        let b = Bomb(k);
        let _c = D("beside", k);
        s += b.0
    }
    s
}
fn text(s: &str, stop: char) -> Vec<char> {
    s.chars()
        .map(|c| {
            let _d = D("char", c as u32);
            if c == stop {
                panic!("char {c}")
            }
            c
        })
        .collect()
}
fn main() {
    std::panic::set_hook(Box::new(|i| {
        log(format!(
            "hook {:?}",
            i.payload()
                .downcast_ref::<String>()
                .cloned()
                .or(i.payload().downcast_ref::<&str>().map(|s| s.to_string()))
        ))
    }));
    let mut run = |name: String, f: &dyn Fn() -> String| {
        let r = catch_unwind(AssertUnwindSafe(f));
        println!(
            "{name}: {:?} {}",
            r.is_ok().then(|| r.ok()),
            LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
                .join(", ")
        )
    };
    for at in [0, 1, 2, 3, 100, 101, 103, 500] {
        run(format!("outer {at}"), &|| outer(4, at).to_string());
        run(format!("vecs {at}"), &|| vecs(4, at).to_string());
        run(format!("nested {at}"), &|| nested(4, at).to_string());
        run(format!("again {at}"), &|| again(at).to_string());
    }
    for n in [2, 3, 4, 6] {
        run(format!("bombs {n}"), &|| bombs(n).to_string())
    }
    for c in ['a', 'ß', '漢', '🦀', 'x'] {
        run(format!("text {c}"), &|| format!("{:?}", text("aß漢🦀z", c)))
    }
}

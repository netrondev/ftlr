//! Functions that keep the address of what they get, and those that do not.
use std::cell::{Cell, RefCell};
use std::hint::black_box;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering::*};
static KEPT: AtomicPtr<u64> = AtomicPtr::new(std::ptr::null_mut());
static AS_INT: AtomicUsize = AtomicUsize::new(0);
thread_local!(static CELL: Cell<*mut u64> = Cell::new(std::ptr::null_mut()));
struct Holder {
    p: *mut u64,
    n: u64,
}
#[inline(never)]
fn uses(p: *mut u64) -> u64 {
    unsafe {
        *p += 1;
        *p * 2
    }
}
#[inline(never)]
fn keeps_static(p: *mut u64) {
    KEPT.store(p, SeqCst)
}
#[inline(never)]
fn keeps_int(p: *mut u64) {
    AS_INT.store((p as usize) ^ 0x5555, SeqCst)
}
#[inline(never)]
fn keeps_cell(p: *mut u64) {
    CELL.with(|c| c.set(p))
}
#[inline(never)]
fn gives_back(p: *mut u64, k: usize) -> *mut u64 {
    if k > 3 { p } else { unsafe { p.add(k) } }
}
#[inline(never)]
fn in_struct(h: &mut Holder, p: *mut u64) {
    h.p = p;
    h.n += 1
}
#[inline(never)]
fn struct_back(p: *mut u64) -> Holder {
    Holder { p, n: 5 }
}
#[inline(never)]
fn through(p: *mut u64, f: fn(*mut u64)) {
    f(p)
}
#[inline(never)]
fn nested(p: *mut u64, d: u32) {
    if d == 0 {
        keeps_static(p)
    } else {
        nested(p, d - 1)
    }
}
#[inline(never)]
fn chosen(a: *mut u64, b: *mut u64, k: bool, h: &mut Holder) {
    let x = if k { a } else { b };
    let mut y = x;
    for _ in 0..black_box(3) {
        y = unsafe { y.add(1) }
    }
    h.p = unsafe { y.sub(3) }
}
#[inline(never)]
fn bump(k: u64) {
    unsafe {
        let p = KEPT.load(SeqCst);
        if !p.is_null() {
            *p += k
        }
        let q = AS_INT.load(SeqCst);
        if q != 0 {
            *((q ^ 0x5555) as *mut u64) += k * 10
        }
        CELL.with(|c| {
            if !c.get().is_null() {
                *c.get() += k * 100
            }
        })
    }
}
fn clear() {
    KEPT.store(std::ptr::null_mut(), SeqCst);
    AS_INT.store(0, SeqCst);
    CELL.with(|c| c.set(std::ptr::null_mut()))
}
fn run(kind: u32, rounds: u64) -> (u64, u64, u64) {
    let mut x = [7u64, 8, 9, 10];
    let mut h = Holder {
        p: std::ptr::null_mut(),
        n: 0,
    };
    let mut other = 3u64;
    let mut sum = 0;
    let p = x.as_mut_ptr();
    match kind {
        0 => {
            uses(p);
        }
        1 => keeps_static(p),
        2 => keeps_int(p),
        3 => keeps_cell(p),
        4 => {
            let q = gives_back(p, 0);
            unsafe { *q = 50 }
            h.p = q
        }
        5 => in_struct(&mut h, p),
        6 => h = struct_back(p),
        7 => through(p, keeps_static),
        8 => nested(p, 3),
        9 => chosen(p, &mut other, true, &mut h),
        _ => chosen(&mut other, p, true, &mut h),
    }
    for k in 0..rounds {
        x[0] += k;
        let a = x[0];
        bump(k);
        let b = x[0];
        if !h.p.is_null() {
            unsafe { *h.p += 1000 }
        }
        let c = x[0];
        sum += a + 3 * b + 7 * c;
        if k % 3 == 2 {
            sum += uses(&mut x[0])
        }
        sum ^= x[0];
        other += 1;
        sum += other;
    }
    clear();
    (sum, x[0], other)
}
struct Stack {
    v: Vec<u32>,
    log: *mut Vec<u32>,
    max: usize,
}
impl Stack {
    #[inline(never)]
    fn grow(&mut self, x: u32) {
        self.max += 1;
        self.v.push(x);
        if self.v.len() == 5 {
            self.v[0] = 99
        }
    }
    #[inline(never)]
    fn swap_in(&mut self, o: &mut Vec<u32>) {
        std::mem::swap(&mut self.v, o)
    }
    #[inline(never)]
    fn last_mut(&mut self) -> &mut u32 {
        self.v.last_mut().unwrap()
    }
}
fn stacks(n: u32) -> String {
    let mut s = Stack {
        v: vec![],
        log: std::ptr::null_mut(),
        max: 0,
    };
    let mut o = vec![1, 2, 3];
    let mut t = 0u64;
    s.log = &mut o;
    for i in 0..n {
        s.grow(i);
        t += s.v.len() as u64 * s.max as u64;
        if i % 4 == 1 {
            s.swap_in(&mut o);
            t += s.v.len() as u64
        }
        if i % 5 == 3 {
            *s.last_mut() += 7;
            let r = s.last_mut();
            *r *= 2;
            t += s.v[s.v.len() - 1] as u64
        }
        if i % 6 == 5 {
            unsafe { (*s.log).push(i) }
            t += o.len() as u64
        }
        while s.v.len() > 6 {
            t ^= s.v.pop().unwrap() as u64
        }
    }
    format!("{t} {:?} {:?} {}", s.v, o, s.max)
}
fn fields(n: usize) -> String {
    let mut a = (0u32, [1u16; 6], String::new());
    let mut b = a.clone();
    let mut out = 0u64;
    for i in 0..n {
        a.0 += 1;
        a.1[i % 6] ^= i as u16;
        if i % 2 == 0 {
            a.2.push('x');
            b = a.clone()
        } else {
            std::mem::swap(&mut a, &mut b);
            b.1[(i + 1) % 6] += 3
        }
        out = out * 31 + a.0 as u64 + a.1.iter().map(|&x| x as u64).sum::<u64>() + b.2.len() as u64;
        if out % 7 == 1 {
            a.1 = [i as u16; 6]
        }
    }
    format!("{out} {a:?} {b:?}")
}
fn vecs(n: usize) -> String {
    let mut v: Vec<u64> = Vec::new();
    let mut w: Vec<Vec<u8>> = vec![vec![]; 3];
    let r = RefCell::new(vec![0u8]);
    let mut s = 0u64;
    for i in 0..n {
        let l = v.len();
        v.push(i as u64 * 3);
        s += (v.len() - l) as u64 + v[v.len() / 2];
        w[i % 3].push(i as u8);
        if w[i % 3].len() > 4 {
            let x = std::mem::take(&mut w[i % 3]);
            w[(i + 1) % 3].extend(x)
        }
        r.borrow_mut().push(i as u8);
        if i % 7 == 6 {
            v.truncate(3);
            r.borrow_mut().clear()
        }
        s = s * 7 + r.borrow().len() as u64 + v.capacity() as u64 * 0
    }
    format!("{s} {v:?} {w:?} {:?}", r)
}
#[inline(never)]
fn wipe(k: u64) -> u64 {
    let mut key = [k; 4];
    let p = black_box(&mut key);
    let s = p.iter().sum();
    for x in p.iter_mut() {
        unsafe { std::ptr::write_volatile(x, 0) }
    }
    s
}
#[inline(never)]
fn maybe(n: usize) -> u64 {
    let mut o: Option<u64> = None;
    let mut s = 0;
    for i in 0..n {
        match o.as_mut() {
            Some(x) if *x > 40 => s += o.take().unwrap(),
            Some(x) => *x += i as u64,
            None => {
                s += 1;
                if i % 3 != 1 {
                    o = Some(i as u64)
                }
            }
        }
    }
    s + o.unwrap_or(1000)
}
fn uninit(n: usize) -> String {
    let mut b: [std::mem::MaybeUninit<u32>; 8] = [std::mem::MaybeUninit::uninit(); 8];
    let mut l = 0;
    let mut t = vec![];
    for i in 0..n {
        if l < 8 && i % 5 != 4 {
            b[l].write(i as u32 * 7);
            l += 1
        } else if l > 0 {
            l -= 1;
            t.push(unsafe { b[l].assume_init() })
        }
    }
    format!("{l} {t:?}")
}
fn main() {
    for kind in 0..11 {
        for rounds in [0, 1, 2, 5, 9] {
            println!("{kind} {rounds} {:?}", run(kind, black_box(rounds)))
        }
    }
    for n in [0, 1, 5, 6, 13, 40] {
        println!(
            "{}\n{}\n{}\n{} {} {}",
            stacks(black_box(n)),
            fields(n as usize),
            vecs(n as usize),
            wipe(n as u64),
            maybe(n as usize),
            uninit(n as usize)
        )
    }
}

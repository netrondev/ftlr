//! The order in which the names of patterns are destroyed.

#![allow(irrefutable_let_patterns)]
use std::cell::RefCell;
struct L<'a>(i32, &'a RefCell<Vec<i32>>);
impl Drop for L<'_> {
    fn drop(&mut self) {
        self.1.borrow_mut().push(self.0)
    }
}
enum E<'a> {
    S(L<'a>, i32),
    N(L<'a>),
}
fn two((_x, _): (L, L), (_, _y): (L, L)) {}
fn wild(_: L, _a: L, _: L, _b: L) {}
fn refs(&(ref _a, _): &(L, L), _: L) {}
fn main() {
    let r = &RefCell::new(vec![]);
    let l = |n| L(n, r);
    let show = |n: i32| println!("{n} {:?}", r.take());
    {
        let (x, Ok(y) | Err(y), z);
        z = l(1);
        y = l(2);
        x = l(3);
    }
    show(1);
    {
        let ((true, x, y) | (false, y, x));
        x = l(2);
        y = l(1);
    }
    show(2);
    {
        let (x, Ok(y) | Err(y), z) = (l(3), Ok(l(2)), l(1));
    }
    show(3);
    {
        let ((true, x, y) | (false, y, x)) = (true, l(2), l(1));
    }
    show(4);
    {
        let ((true, x, y) | (false, y, x)) = (false, l(1), l(2));
    }
    show(5);
    match (l(3), Ok(l(2)), l(1)) {
        (x, Ok(y) | Err(y), z) => {}
    }
    show(6);
    match (true, l(2), l(1)) {
        (true, x, y) | (false, y, x) => {}
    }
    show(7);
    match (false, l(1), l(2)) {
        (true, x, y) | (false, y, x) => {}
    }
    show(8);
    if let (x, Ok(y) | Err(y), z) = (l(3), Ok(l(2)), l(1)) {}
    show(9);
    match (l(3), Ok(l(2)), l(1)) {
        (x, Ok(y) | Err(y), z) if r.borrow().is_empty() => {}
        _ => {}
    }
    show(10);
    (|(x, Ok(y) | Err(y), z): (L, Result<L, L>, L)| {})((l(3), Ok(l(2)), l(1)));
    show(11);
    two((l(3), l(4)), (l(2), l(1)));
    show(12);
    wild(l(1), l(2), l(3), l(4));
    show(13);
    (|(_x, _): (L, L), (_, _y): (L, L)| {})((l(3), l(4)), (l(2), l(1)));
    show(14);
    (|_: L, _a: L, _: L, _b: L| {})(l(1), l(2), l(3), l(4));
    show(15);
    refs(&(l(1), l(2)), l(3));
    show(16);
    for k in 0..2 {
        let e = |n| if k == 0 { E::N(l(n)) } else { E::S(l(n), 2) };
        loop {
            let &E::S(_, _q) = &e(1) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(20);
        loop {
            let E::S(_, _q) = &e(1) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(21);
        loop {
            let E::S(_a, _) = e(1) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(22);
        loop {
            let E::S(ref _a, _) = e(1) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(23);
        loop {
            let (E::S(ref _a, _), &7) = (e(1), &std::convert::identity((l(5), 7)).1) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(24);
        loop {
            let [E::S(_, _q)] = &mut [e(1)] else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(25);
        loop {
            let Some(E::S(_, _)) = Some(&e(1)) else {
                l(9);
                break;
            };
            l(8);
            break;
        }
        show(26);
    }
}

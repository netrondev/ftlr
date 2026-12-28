//! What was made of a value whose other parts panic or leave is destroyed.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe as A, catch_unwind as c};
struct L<'a>(i32, &'a RefCell<Vec<i32>>);
impl Drop for L<'_> {
    fn drop(&mut self) {
        self.1.borrow_mut().push(self.0)
    }
}
struct T<'a> {
    x: L<'a>,
    y: L<'a>,
    z: L<'a>,
}
fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let r = &RefCell::new(vec![]);
    let l = |n| L(n, r);
    let show = |n: i32| println!("{n} {:?}", r.take());
    c(A(|| {
        (l(2), l(1), panic!("x"));
    }))
    .err();
    show(1);
    c(A(|| {
        T {
            x: l(2),
            y: l(1),
            z: panic!("x"),
        };
    }))
    .err();
    show(2);
    c(A(|| {
        T {
            y: l(2),
            x: l(1),
            z: panic!("x"),
        };
    }))
    .err();
    show(3);
    c(A(|| {
        [l(2), l(1), panic!("x")];
    }))
    .err();
    show(4);
    c(A(|| {
        vec![l(2), l(1), panic!("x")];
    }))
    .err();
    show(5);
    c(A(|| {
        let _a = (l(2), l(1), {
            if r.borrow().is_empty() {
                panic!("x")
            }
            l(3)
        });
    }))
    .err();
    show(6);
    for k in 0..2 {
        (|| {
            let _x = (l(4), l(5), {
                if k == 0 {
                    return;
                }
                6
            });
        })();
        show(8);
        (|| {
            let _x = T {
                x: l(4),
                y: l(5),
                z: return,
            };
        })();
        show(9);
        loop {
            let _x = (l(6), break);
        }
        show(10);
    }
    c(A(|| {
        fn f(_: L, _: L, _: L) {}
        f(l(2), l(1), panic!("x"));
    }))
    .err();
    show(7);
}

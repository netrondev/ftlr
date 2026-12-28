//! A destructor that panics.

use std::panic::*;
struct D(&'static str, bool);
impl Drop for D {
    fn drop(&mut self) {
        println!("drop {}", self.0);
        if self.1 {
            self.1 = false;
            panic!("in {}", self.0);
        }
    }
}
enum St {
    A(D),
    B(String),
    C,
}
struct Core {
    st: St,
}
impl Core {
    fn set(&mut self, s: St) {
        self.st = s;
    }
}
fn show(s: &St) {
    match s {
        St::A(d) => println!("A {}", d.0),
        St::B(s) => println!("B {s}"),
        St::C => println!("C"),
    }
}
fn main() {
    set_hook(Box::new(|_| {}));
    let mut c = Core {
        st: St::A(D("a", true)),
    };
    println!(
        "{}",
        catch_unwind(AssertUnwindSafe(|| c.set(St::C))).is_err()
    );
    show(&c.st);
    let mut c = Core {
        st: St::A(D("a", true)),
    };
    println!(
        "{}",
        catch_unwind(AssertUnwindSafe(|| c.set(St::B("new".to_string())))).is_err()
    );
    show(&c.st);
    let mut c = Core {
        st: St::A(D("a", true)),
    };
    println!(
        "{}",
        catch_unwind(AssertUnwindSafe(|| c.set(St::A(D("b", false))))).is_err()
    );
    show(&c.st);
    let mut v = vec![D("x", true), D("y", false)];
    println!(
        "{}",
        catch_unwind(AssertUnwindSafe(|| {
            for k in 0..2 {
                v[k] = D("z", false);
            }
        }))
        .is_err()
    );
    for d in &v {
        println!("{}", d.0);
    }
    let mut b = Box::new(D("box", true));
    println!(
        "{}",
        catch_unwind(AssertUnwindSafe(|| *b = D("nb", false))).is_err()
    );
    println!("{}", b.0);
    println!(
        "{}",
        catch_unwind(|| {
            let mut l = D("l", true);
            l = D("m", false);
            println!("{}", l.0);
        })
        .is_err()
    );
}

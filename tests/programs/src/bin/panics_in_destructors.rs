//! What is given back if a destructor panics, and which constants have the same address.
use std::alloc::{GlobalAlloc, Layout, System};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::task::{Wake, Waker};

struct Counts;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Counts {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.align() == 64 {
            LIVE.fetch_add(1, Relaxed);
        }
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.align() == 64 {
            LIVE.fetch_sub(1, Relaxed);
        }
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALLOCATOR: Counts = Counts;

#[repr(align(64))]
struct Loud(#[allow(dead_code)] u8);
impl Drop for Loud {
    fn drop(&mut self) {
        panic!("in a destructor");
    }
}
struct Nothing;
impl Wake for Nothing {
    fn wake(self: Arc<Self>) {}
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let count = |what: &str, f: &dyn Fn()| {
        let r = catch_unwind(AssertUnwindSafe(f));
        println!("{what}: panics {}, {} left", r.is_err(), LIVE.load(Relaxed));
    };
    count("a box", &|| drop(Box::new(Loud(1))));
    count("a box of a trait", &|| {
        drop(Box::new(Loud(1)) as Box<dyn std::any::Any>)
    });
    count("an option", &|| drop(Some(Box::new(Loud(1)))));
    count("a box in a box", &|| drop(Box::new(Box::new(Loud(1)))));
    count("a list", &|| drop(vec![Loud(1)]));
    let waker = Waker::from(Arc::new(Nothing));
    println!("{}", waker.will_wake(&waker.clone()));
}

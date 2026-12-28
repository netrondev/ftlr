//! What panics say, and where they say it was, also through trait objects.

use std::panic::{Location, catch_unwind, set_hook};
trait Tracked {
    #[track_caller]
    fn by_default(&self) -> u32 {
        Location::caller().line()
    }
    #[track_caller]
    fn declared(self: Box<Self>) -> (u32, u32);
    fn only_in_impl(&self) -> (u32, u32);
}
impl Tracked for u8 {
    fn declared(self: Box<Self>) -> (u32, u32) {
        (Location::caller().line(), Location::caller().column())
    }
    #[track_caller]
    fn only_in_impl(&self) -> (u32, u32) {
        (Location::caller().line(), Location::caller().column())
    }
}
fn main() {
    let x: &dyn Tracked = &1u8;
    println!(
        "{} {:?} {:?}",
        x.by_default(),
        x.only_in_impl(),
        (Box::new(2u8) as Box<dyn Tracked>).declared()
    );
    set_hook(Box::new(|i| println!("{i}")));
    let _ = catch_unwind(|| unreachable!("a {}", 3));
    let _ = catch_unwind(|| unreachable!("b"));
    let _ = catch_unwind(|| {
        let x = 4;
        unreachable!("b{x}")
    });
    let _ = catch_unwind(|| unreachable!());
    let _ = catch_unwind(|| todo!());
    let _ = catch_unwind(|| todo!("c {}", 1));
    let _ = catch_unwind(|| unimplemented!("d"));
    let _ = catch_unwind(|| assert!(1 > 2));
    let _ = catch_unwind(|| assert!(1 > 2, "e {}", 5));
    let _ = catch_unwind(|| assert_eq!(1, 2, "f"));
}

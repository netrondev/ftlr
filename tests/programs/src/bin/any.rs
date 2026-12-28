//! `TypeId` and `dyn Any`.

use std::any::{Any, TypeId};
fn main() {
    println!("{}", TypeId::of::<i32>() == TypeId::of::<i32>());
    println!("{}", TypeId::of::<i32>() == TypeId::of::<u32>());
    println!(
        "{}",
        TypeId::of::<&'static str>() == TypeId::of::<&'static str>()
    );
    let x: &dyn Any = &5i32;
    println!(
        "{} {:?}",
        x.type_id() == TypeId::of::<i32>(),
        x.downcast_ref::<i32>()
    );
    let s: &dyn Any = &"text";
    println!(
        "{:?} {}",
        s.downcast_ref::<&'static str>(),
        s.is::<String>()
    );
    let b: Box<dyn Any + Send> = Box::new(String::from("s"));
    println!("{:?}", b.downcast_ref::<String>());
}

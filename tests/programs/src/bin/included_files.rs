//! What comes from another file with `include!` has its places there.

include!("../included/items.in");

fn main() {
    println!("{:?} {}", item(), location());
    println!("{:?}", include!("../included/part.in"));
    println!("{:?}", here!());
    println!(
        "{}",
        include_str!(
            "../included/pa\
                                rt.in"
        )
        .lines()
        .count()
    );
}

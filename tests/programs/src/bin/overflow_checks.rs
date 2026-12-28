//! What panics when a number does not fit.

fn main() {
    let k = std::hint::black_box(9usize);
    let r = std::panic::catch_unwind(move || {
        let x = k as u8 + 250;
        println!("{x}");
    });
    println!("{}", r.is_err());
    let r = std::panic::catch_unwind(move || {
        let _ = k as u8 + 250;
    });
    println!("{}", r.is_err());
}

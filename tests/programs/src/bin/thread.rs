//! A value from another thread.

fn main() {
    let t = std::thread::spawn(|| (1..=10u64).product::<u64>());
    println!("{}", t.join().unwrap());
}

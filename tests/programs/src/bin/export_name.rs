//! A function that is found by its exported name.

#[unsafe(export_name = "strmine")]
extern "C" fn mine() -> u32 {
    7
}
mod m {
    unsafe extern "C" {
        #[link_name = "strmine"]
        pub safe fn other() -> u32;
    }
}
fn main() {
    println!("{}", m::other());
}

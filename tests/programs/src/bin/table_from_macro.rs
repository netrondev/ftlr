//! A struct and its names from one macro.

macro_rules! lang { ($($n:ident)*) => { #[derive(Default, Debug)] #[allow(non_snake_case)] pub struct Lang { $(pub $n: u32),* }
  impl Lang { fn set(&mut self, name: &str, d: u32) { match name { "fn" => self.call = d, "fn_mut" => self.call_mut = d, $(stringify!($n) => self.$n = d,)* _ => {} } } } } }
lang!(sized copy call call_mut fn_once fn_once_output Try None drop CStr);
fn main() {
    let mut l = Lang::default();
    for (k, n) in [
        "sized",
        "copy",
        "fn",
        "fn_mut",
        "fn_once",
        "fn_once_output",
        "Try",
        "None",
        "drop",
        "CStr",
        "nix",
    ]
    .iter()
    .enumerate()
    {
        l.set(n, k as u32 + 1);
    }
    println!("{l:?}");
    let s = String::from("fn_once");
    println!(
        "{}",
        match s.as_str() {
            concat!("fn", "_once") => 1,
            _ => 2,
        }
    );
}

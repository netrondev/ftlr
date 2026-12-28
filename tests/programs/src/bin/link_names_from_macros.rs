//! `link_name` with text from macros.

macro_rules! base {
    () => {
        concat!("str", "")
    };
}
macro_rules! prefix {
    ( ) => {
        concat!(base!(), "")
    };
}
macro_rules! item { { $attr:ident $name:ident { $item:item } } => { #[$attr = concat!(prefix!(), stringify!($name))] $item }; }
macro_rules! ext { { $( $( #[$m:meta] )* $vis:vis fn $name:ident ( $( $p:ident : $t:ty ),* $(,)? ) $( -> $r:ty )?; )+ } => { unsafe extern "C" { $( item! { link_name $name { $( #[$m] )* $vis fn $name ( $( $p : $t ),* ) $( -> $r )?; } } )+ } }; }
ext! { fn len(p: *const u8) -> usize; pub fn cmp(a: *const u8, b: *const u8) -> i32; }
macro_rules! out { ($name:ident $b:block) => { #[unsafe(export_name = concat!(prefix!(), stringify!($name)))] extern "C" fn $name() -> u32 $b } }
out! { mine { 7 } }
// The name goes through a variable for an expression.
macro_rules! named { { $attr:ident { $name:expr } { $( $item:tt )+ } } => { #[$attr = $name] $( $item )+ }; }
macro_rules! through { ($start:expr, $name:ident) => { unsafe extern "C" { named! { link_name { concat!($start, stringify!($name)) } { fn $name(p: *const u8, c: i32) -> *const u8; } } } }; }
through! { "str", chr }
mod m {
    unsafe extern "C" {
        #[link_name = concat!("str", "mine")]
        pub safe fn other() -> u32;
    }
}
fn main() {
    println!(
        "{} {} {} {}",
        unsafe { len(c"four".as_ptr().cast()) },
        unsafe { cmp(c"a".as_ptr().cast(), c"a".as_ptr().cast()) },
        m::other(),
        unsafe { *chr(c"four".as_ptr().cast(), 'u' as i32) }
    );
}

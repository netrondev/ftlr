//! What a program says that gets no memory, or asks for too much.

use std::alloc::{Layout, handle_alloc_error};
use std::process::Command;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("layout") => handle_alloc_error(Layout::from_size_align(42, 8).unwrap()),
        Some("bytes") => handle_alloc_error(Layout::new::<[u8; 3]>()),
        Some("capacity") => drop(vec![0u64; std::hint::black_box(usize::MAX / 4)]),
        Some("large") => drop(vec![1u8; std::hint::black_box(isize::MAX as usize - 5000)]),
        Some(_) => drop(
            Vec::<u8>::new()
                .try_reserve(std::hint::black_box(isize::MAX as usize - 9))
                .map_err(|e| println!("{e}")),
        ),
        None => {
            for how in ["layout", "bytes", "capacity", "large", "try"] {
                let out = Command::new(std::env::current_exe().unwrap())
                    .arg(how)
                    .env("RUST_BACKTRACE", "0")
                    .output()
                    .unwrap();
                let error = String::from_utf8_lossy(&out.stderr);
                // The number of the thread differs, and newer versions add ` (aligned to 8 bytes)`.
                let lines: Vec<String> = error
                    .lines()
                    .filter(|l| !l.starts_with("thread"))
                    .map(|l| match l.split_once(" (aligned to ") {
                        Some((a, b)) => format!("{a}{}", &b[b.find(')').unwrap() + 1..]),
                        None => l.to_string(),
                    })
                    .collect();
                println!(
                    "{how}: {:?} {:?} {}",
                    out.status.code(),
                    lines,
                    String::from_utf8_lossy(&out.stdout)
                );
            }
        }
    }
}

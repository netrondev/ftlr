//! What the unwinder reads when a panic goes through a function: `.eh_frame` says where the
//! registers of the caller are, and `.gcc_except_table` where the panic goes on.

use crate::Code;

/// Numbers that debug information has for the registers.
const DWARF: [u8; 16] = [0, 2, 1, 3, 7, 6, 4, 5, 8, 9, 10, 11, 12, 13, 14, 15];

/// Every function begins with `push rbp; mov rbp, rsp`, and calls come after that: the caller's
/// stack ends at rbp + 16, with the return address and then rbp below.
const RULES: [u8; 7] = [0x0c, 6, 16, 0x80 | 16, 1, 0x80 | 6, 2];
/// Distances to things are 4 signed bytes from the place that has them.
const DISTANCE: u8 = 0x1b;

#[derive(Default)]
pub struct Tables {
    pub frames: Vec<u8>,
    pub pads: Vec<u8>,
    /// Places in `frames` that hold the distance to something.
    pub links: Vec<(u64, Link)>,
}
#[derive(Clone, Copy)]
pub enum Link {
    Personality,
    /// The function whose number the caller of `add` knows.
    Function(u32),
    /// An offset in `pads`.
    Pads(u32),
}

impl Tables {
    pub fn new() -> Tables {
        let mut t = Tables::default();
        t.entry(|t| {
            t.frames.extend([0, 0, 0, 0, 1, b'z', b'R', 0, 1, 0x78, 16, 1, DISTANCE]);
            t.frames.extend(RULES);
        });
        t
    }
    /// The kind of entry for functions with blocks for panics, made when the first of them comes;
    /// the one at 0 is for the others.
    fn second(&mut self) -> u32 {
        let at = self.frames.len() as u32;
        self.entry(|t| {
            t.frames.extend([0, 0, 0, 0, 1, b'z', b'P', b'L', b'R', 0, 1, 0x78, 16, 7, DISTANCE]);
            t.link(Link::Personality);
            t.frames.extend([DISTANCE, DISTANCE]);
            t.frames.extend(RULES);
        });
        at
    }
    fn link(&mut self, l: Link) {
        self.links.push((self.frames.len() as u64, l));
        self.frames.extend([0; 4]);
    }
    fn entry(&mut self, f: impl FnOnce(&mut Self)) {
        let at = self.frames.len();
        self.frames.extend([0; 4]);
        f(self);
        while !self.frames.len().is_multiple_of(8) {
            self.frames.push(0);
        }
        let n = (self.frames.len() - at - 4) as u32;
        self.frames[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    pub fn add(&mut self, function: u32, code: &Code, second: &mut Option<u32>) {
        let has = !code.pads.is_empty();
        let kind = if has { *second.get_or_insert_with(|| self.second()) } else { 0 };
        let pads = has.then(|| self.table(code));
        self.entry(|t| {
            let back = t.frames.len() as u32 - kind;
            t.frames.extend(back.to_le_bytes());
            t.link(Link::Function(function));
            t.frames.extend((code.bytes.len() as u32).to_le_bytes());
            match pads {
                Some(at) => {
                    t.frames.push(4);
                    t.link(Link::Pads(at));
                }
                None => t.frames.push(0),
            }
            for &(r, k) in &code.saved {
                t.frames.push(0x80 | DWARF[r as usize]);
                number(&mut t.frames, k as u32);
            }
        });
    }
    fn table(&mut self, code: &Code) -> u32 {
        let at = self.pads.len() as u32;
        let mut parts = vec![];
        let mut from = 0;
        for &(end, pad, catches) in &code.pads {
            [from, end - from, pad, catches as u32].into_iter().for_each(|n| number(&mut parts, n));
            from = end;
        }
        // No names of types; the parts are written as numbers of variable length.
        self.pads.extend([0xff, 0xff, 1]);
        number(&mut self.pads, parts.len() as u32);
        self.pads.append(&mut parts);
        // The one action there is: end the panic.
        self.pads.extend([1, 0]);
        at
    }
}

fn number(out: &mut Vec<u8>, mut n: u32) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

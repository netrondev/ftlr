//! The BLAKE3 hash of a file, for cargo's `checksum-freshness`: cargo then builds a crate again when what is
//! in its files is different, rather than when they are newer, and expects the compiler to list the hashes.

const START: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
const ORDER: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
const CHUNK: usize = 1024;
const BLOCK: usize = 64;

const CHUNK_START: u32 = 1;
const CHUNK_END: u32 = 2;
const PARENT: u32 = 4;
const ROOT: u32 = 8;

fn mix(s: &mut [u32; 16], [a, b, c, d]: [usize; 4], x: u32, y: u32) {
    s[a] = s[a].wrapping_add(s[b]).wrapping_add(x);
    s[d] = (s[d] ^ s[a]).rotate_right(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_right(12);
    s[a] = s[a].wrapping_add(s[b]).wrapping_add(y);
    s[d] = (s[d] ^ s[a]).rotate_right(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_right(7);
}

fn compress(from: &[u32; 8], block: &[u32; 16], count: u64, len: u32, flags: u32) -> [u32; 8] {
    let mut s = [0; 16];
    s[..8].copy_from_slice(from);
    s[8..12].copy_from_slice(&START[..4]);
    s[12..].copy_from_slice(&[count as u32, (count >> 32) as u32, len, flags]);
    let mut m = *block;
    for round in 0..7 {
        if round > 0 {
            m = ORDER.map(|k| m[k]);
        }
        for k in 0..4 {
            mix(&mut s, [k, k + 4, k + 8, k + 12], m[2 * k], m[2 * k + 1]);
        }
        for k in 0..4 {
            mix(&mut s, [k, (k + 1) % 4 + 4, (k + 2) % 4 + 8, (k + 3) % 4 + 12], m[2 * k + 8], m[2 * k + 9]);
        }
    }
    std::array::from_fn(|k| s[k] ^ s[k + 8])
}

/// The hash of a part that begins with the chunk `first`. Only the whole input has `root`.
fn part(data: &[u8], first: u64, root: u32) -> [u32; 8] {
    if data.len() > CHUNK {
        // On the left is the largest complete tree that leaves something for the right.
        let left = data.len().div_ceil(CHUNK).next_power_of_two() / 2 * CHUNK;
        let (a, b) = data.split_at(left);
        let mut both = [0; 16];
        both[..8].copy_from_slice(&part(a, first, 0));
        both[8..].copy_from_slice(&part(b, first + (left / CHUNK) as u64, 0));
        return compress(&START, &both, 0, BLOCK as u32, PARENT | root);
    }
    let blocks = data.len().div_ceil(BLOCK).max(1);
    let mut value = START;
    for k in 0..blocks {
        let given = &data[k * BLOCK..data.len().min((k + 1) * BLOCK)];
        let mut bytes = [0; BLOCK];
        bytes[..given.len()].copy_from_slice(given);
        let block = std::array::from_fn(|w| u32::from_le_bytes(bytes[4 * w..4 * w + 4].try_into().unwrap()));
        let start = if k == 0 { CHUNK_START } else { 0 };
        let end = if k + 1 == blocks { CHUNK_END | root } else { 0 };
        value = compress(&value, &block, first, given.len() as u32, start | end);
    }
    value
}

pub fn hash(data: &[u8]) -> String {
    part(data, 0, ROOT).iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    /// From `test_vectors.json` of BLAKE3, whose input counts from 0 to 250 again and again.
    #[test]
    fn known_hashes() {
        for (len, hash) in [
            (0, "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"),
            (1, "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213"),
            (1023, "10108970eeda3eb932baac1428c7a2163b0e924c9a9e25b35bba72b28f70bd11"),
            (1024, "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7"),
            (1025, "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444"),
            (2048, "e776b6028c7cd22a4d0ba182a8bf62205d2ef576467e838ed6f2529b85fba24a"),
            (2049, "5f4d72f40d7a5f82b15ca2b2e44b1de3c2ef86c426c95c1af0b6879522563030"),
            (3073, "7124b49501012f81cc7f11ca069ec9226cecb8a2c850cfe644e327d22d3e1cd3"),
            (31744, "62b6960e1a44bcc1eb1a611a8d6235b6b4b78f32e7abc4fb4c6cdcce94895c47"),
        ] {
            let data: Vec<u8> = (0..len).map(|k| (k % 251) as u8).collect();
            assert_eq!(super::hash(&data), hash, "{len} bytes");
        }
    }
}

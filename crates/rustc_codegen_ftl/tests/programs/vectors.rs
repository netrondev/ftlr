//! Vector instructions on many inputs; generated names, checked against LLVM.
use std::arch::x86_64::*;
use std::hint::black_box as bb;
fn bytes16(x: __m128i) -> [u8; 16] { unsafe { std::mem::transmute(x) } }
fn bytes32(x: __m256i) -> [u8; 32] { unsafe { std::mem::transmute(x) } }
/// Prints a hash of the result, so that a difference names its instruction.
fn show(name: &str, b: impl AsRef<[u8]>, h: &mut u64) {
    let mut r = 0xcbf29ce484222325u64;
    for &x in b.as_ref() { r = (r ^ x as u64).wrapping_mul(0x100000001b3); }
    println!("{name} {r:x}");
    *h ^= r;
}
#[target_feature(enable = "sse2")]
fn sse2(a: &[u8; 32], b: &[u8; 32], h: &mut u64) { unsafe {
    let (x, y) = (_mm_loadu_si128(a.as_ptr().cast()), _mm_loadu_si128(b.as_ptr().cast()));
    show("_mm_add_epi8", bytes16(_mm_add_epi8(x, y)), h);
    show("_mm_add_epi16", bytes16(_mm_add_epi16(x, y)), h);
    show("_mm_add_epi32", bytes16(_mm_add_epi32(x, y)), h);
    show("_mm_add_epi64", bytes16(_mm_add_epi64(x, y)), h);
    show("_mm_sub_epi8", bytes16(_mm_sub_epi8(x, y)), h);
    show("_mm_sub_epi16", bytes16(_mm_sub_epi16(x, y)), h);
    show("_mm_sub_epi32", bytes16(_mm_sub_epi32(x, y)), h);
    show("_mm_sub_epi64", bytes16(_mm_sub_epi64(x, y)), h);
    show("_mm_mullo_epi16", bytes16(_mm_mullo_epi16(x, y)), h);
    show("_mm_mulhi_epi16", bytes16(_mm_mulhi_epi16(x, y)), h);
    show("_mm_mulhi_epu16", bytes16(_mm_mulhi_epu16(x, y)), h);
    show("_mm_madd_epi16", bytes16(_mm_madd_epi16(x, y)), h);
    show("_mm_adds_epi8", bytes16(_mm_adds_epi8(x, y)), h);
    show("_mm_adds_epi16", bytes16(_mm_adds_epi16(x, y)), h);
    show("_mm_adds_epu8", bytes16(_mm_adds_epu8(x, y)), h);
    show("_mm_adds_epu16", bytes16(_mm_adds_epu16(x, y)), h);
    show("_mm_subs_epi8", bytes16(_mm_subs_epi8(x, y)), h);
    show("_mm_subs_epi16", bytes16(_mm_subs_epi16(x, y)), h);
    show("_mm_subs_epu8", bytes16(_mm_subs_epu8(x, y)), h);
    show("_mm_subs_epu16", bytes16(_mm_subs_epu16(x, y)), h);
    show("_mm_cmpeq_epi8", bytes16(_mm_cmpeq_epi8(x, y)), h);
    show("_mm_cmpeq_epi16", bytes16(_mm_cmpeq_epi16(x, y)), h);
    show("_mm_cmpeq_epi32", bytes16(_mm_cmpeq_epi32(x, y)), h);
    show("_mm_cmpgt_epi8", bytes16(_mm_cmpgt_epi8(x, y)), h);
    show("_mm_cmpgt_epi16", bytes16(_mm_cmpgt_epi16(x, y)), h);
    show("_mm_cmpgt_epi32", bytes16(_mm_cmpgt_epi32(x, y)), h);
    show("_mm_max_epu8", bytes16(_mm_max_epu8(x, y)), h);
    show("_mm_min_epu8", bytes16(_mm_min_epu8(x, y)), h);
    show("_mm_max_epi16", bytes16(_mm_max_epi16(x, y)), h);
    show("_mm_min_epi16", bytes16(_mm_min_epi16(x, y)), h);
    show("_mm_avg_epu8", bytes16(_mm_avg_epu8(x, y)), h);
    show("_mm_unpacklo_epi8", bytes16(_mm_unpacklo_epi8(x, y)), h);
    show("_mm_unpackhi_epi8", bytes16(_mm_unpackhi_epi8(x, y)), h);
    show("_mm_unpacklo_epi16", bytes16(_mm_unpacklo_epi16(x, y)), h);
    show("_mm_unpackhi_epi16", bytes16(_mm_unpackhi_epi16(x, y)), h);
    show("_mm_unpacklo_epi32", bytes16(_mm_unpacklo_epi32(x, y)), h);
    show("_mm_unpackhi_epi32", bytes16(_mm_unpackhi_epi32(x, y)), h);
    show("_mm_unpacklo_epi64", bytes16(_mm_unpacklo_epi64(x, y)), h);
    show("_mm_unpackhi_epi64", bytes16(_mm_unpackhi_epi64(x, y)), h);
    show("_mm_packs_epi16", bytes16(_mm_packs_epi16(x, y)), h);
    show("_mm_packus_epi16", bytes16(_mm_packus_epi16(x, y)), h);
    show("_mm_packs_epi32", bytes16(_mm_packs_epi32(x, y)), h);
    show("_mm_sad_epu8", bytes16(_mm_sad_epu8(x, y)), h);
    show("_mm_mul_epu32", bytes16(_mm_mul_epu32(x, y)), h);
    show("_mm_and_si128", bytes16(_mm_and_si128(x, y)), h);
    show("_mm_or_si128", bytes16(_mm_or_si128(x, y)), h);
    show("_mm_xor_si128", bytes16(_mm_xor_si128(x, y)), h);
    show("_mm_andnot_si128", bytes16(_mm_andnot_si128(x, y)), h);
    show("_mm_slli_epi16::<1>", bytes16(_mm_slli_epi16::<1>(x)), h);
    show("_mm_srli_epi16::<1>", bytes16(_mm_srli_epi16::<1>(x)), h);
    show("_mm_srai_epi16::<1>", bytes16(_mm_srai_epi16::<1>(x)), h);
    show("_mm_slli_epi16::<7>", bytes16(_mm_slli_epi16::<7>(x)), h);
    show("_mm_srli_epi16::<7>", bytes16(_mm_srli_epi16::<7>(x)), h);
    show("_mm_srai_epi16::<7>", bytes16(_mm_srai_epi16::<7>(x)), h);
    show("_mm_slli_epi16::<15>", bytes16(_mm_slli_epi16::<15>(x)), h);
    show("_mm_srli_epi16::<15>", bytes16(_mm_srli_epi16::<15>(x)), h);
    show("_mm_srai_epi16::<15>", bytes16(_mm_srai_epi16::<15>(x)), h);
    show("_mm_slli_epi32::<1>", bytes16(_mm_slli_epi32::<1>(x)), h);
    show("_mm_srli_epi32::<1>", bytes16(_mm_srli_epi32::<1>(x)), h);
    show("_mm_srai_epi32::<1>", bytes16(_mm_srai_epi32::<1>(x)), h);
    show("_mm_slli_epi32::<9>", bytes16(_mm_slli_epi32::<9>(x)), h);
    show("_mm_srli_epi32::<9>", bytes16(_mm_srli_epi32::<9>(x)), h);
    show("_mm_srai_epi32::<9>", bytes16(_mm_srai_epi32::<9>(x)), h);
    show("_mm_slli_epi32::<31>", bytes16(_mm_slli_epi32::<31>(x)), h);
    show("_mm_srli_epi32::<31>", bytes16(_mm_srli_epi32::<31>(x)), h);
    show("_mm_srai_epi32::<31>", bytes16(_mm_srai_epi32::<31>(x)), h);
    show("_mm_slli_epi64::<1>", bytes16(_mm_slli_epi64::<1>(x)), h);
    show("_mm_srli_epi64::<1>", bytes16(_mm_srli_epi64::<1>(x)), h);
    show("_mm_slli_epi64::<33>", bytes16(_mm_slli_epi64::<33>(x)), h);
    show("_mm_srli_epi64::<33>", bytes16(_mm_srli_epi64::<33>(x)), h);
    show("_mm_slli_epi64::<63>", bytes16(_mm_slli_epi64::<63>(x)), h);
    show("_mm_srli_epi64::<63>", bytes16(_mm_srli_epi64::<63>(x)), h);
    show("_mm_shuffle_epi32::<27>", bytes16(_mm_shuffle_epi32::<27>(x)), h);
    show("_mm_shufflelo_epi16::<27>", bytes16(_mm_shufflelo_epi16::<27>(x)), h);
    show("_mm_shufflehi_epi16::<27>", bytes16(_mm_shufflehi_epi16::<27>(x)), h);
    show("_mm_shuffle_epi32::<78>", bytes16(_mm_shuffle_epi32::<78>(x)), h);
    show("_mm_shufflelo_epi16::<78>", bytes16(_mm_shufflelo_epi16::<78>(x)), h);
    show("_mm_shufflehi_epi16::<78>", bytes16(_mm_shufflehi_epi16::<78>(x)), h);
    show("_mm_shuffle_epi32::<177>", bytes16(_mm_shuffle_epi32::<177>(x)), h);
    show("_mm_shufflelo_epi16::<177>", bytes16(_mm_shufflelo_epi16::<177>(x)), h);
    show("_mm_shufflehi_epi16::<177>", bytes16(_mm_shufflehi_epi16::<177>(x)), h);
    show("_mm_shuffle_epi32::<0>", bytes16(_mm_shuffle_epi32::<0>(x)), h);
    show("_mm_shufflelo_epi16::<0>", bytes16(_mm_shufflelo_epi16::<0>(x)), h);
    show("_mm_shufflehi_epi16::<0>", bytes16(_mm_shufflehi_epi16::<0>(x)), h);
    show("_mm_slli_si128::<1>", bytes16(_mm_slli_si128::<1>(x)), h);
    show("_mm_srli_si128::<1>", bytes16(_mm_srli_si128::<1>(x)), h);
    show("_mm_slli_si128::<5>", bytes16(_mm_slli_si128::<5>(x)), h);
    show("_mm_srli_si128::<5>", bytes16(_mm_srli_si128::<5>(x)), h);
    show("_mm_slli_si128::<15>", bytes16(_mm_slli_si128::<15>(x)), h);
    show("_mm_srli_si128::<15>", bytes16(_mm_srli_si128::<15>(x)), h);
} }
#[target_feature(enable = "ssse3,sse4.1")]
fn sse41(a: &[u8; 32], b: &[u8; 32], h: &mut u64) { unsafe {
    let (x, y) = (_mm_loadu_si128(a.as_ptr().cast()), _mm_loadu_si128(b.as_ptr().cast()));
    show("_mm_shuffle_epi8", bytes16(_mm_shuffle_epi8(x, y)), h);
    show("_mm_maddubs_epi16", bytes16(_mm_maddubs_epi16(x, y)), h);
    show("_mm_alignr_epi8::<1>", bytes16(_mm_alignr_epi8::<1>(x, y)), h);
    show("_mm_alignr_epi8::<8>", bytes16(_mm_alignr_epi8::<8>(x, y)), h);
    show("_mm_alignr_epi8::<15>", bytes16(_mm_alignr_epi8::<15>(x, y)), h);
    show("_mm_hadd_epi16", bytes16(_mm_hadd_epi16(x, y)), h);
    show("_mm_mullo_epi32", bytes16(_mm_mullo_epi32(x, y)), h);
    show("_mm_max_epi8", bytes16(_mm_max_epi8(x, y)), h);
    show("_mm_min_epu16", bytes16(_mm_min_epu16(x, y)), h);
    show("_mm_max_epu32", bytes16(_mm_max_epu32(x, y)), h);
    show("_mm_min_epi32", bytes16(_mm_min_epi32(x, y)), h);
    show("_mm_cmpeq_epi64", bytes16(_mm_cmpeq_epi64(x, y)), h);
    show("_mm_packus_epi32", bytes16(_mm_packus_epi32(x, y)), h);
    show("_mm_abs_epi8", bytes16(_mm_abs_epi8(x)), h);
    show("_mm_cvtepu8_epi16", bytes16(_mm_cvtepu8_epi16(x)), h);
    show("_mm_cvtepi8_epi32", bytes16(_mm_cvtepi8_epi32(x)), h);
} }
#[target_feature(enable = "avx2")]
fn avx2(a: &[u8; 32], b: &[u8; 32], h: &mut u64) { unsafe {
    let (x, y) = (_mm256_loadu_si256(a.as_ptr().cast()), _mm256_loadu_si256(b.as_ptr().cast()));
    show("_mm256_add_epi8", bytes32(_mm256_add_epi8(x, y)), h);
    show("_mm256_add_epi16", bytes32(_mm256_add_epi16(x, y)), h);
    show("_mm256_add_epi32", bytes32(_mm256_add_epi32(x, y)), h);
    show("_mm256_add_epi64", bytes32(_mm256_add_epi64(x, y)), h);
    show("_mm256_sub_epi8", bytes32(_mm256_sub_epi8(x, y)), h);
    show("_mm256_sub_epi16", bytes32(_mm256_sub_epi16(x, y)), h);
    show("_mm256_sub_epi32", bytes32(_mm256_sub_epi32(x, y)), h);
    show("_mm256_sub_epi64", bytes32(_mm256_sub_epi64(x, y)), h);
    show("_mm256_mullo_epi16", bytes32(_mm256_mullo_epi16(x, y)), h);
    show("_mm256_mulhi_epi16", bytes32(_mm256_mulhi_epi16(x, y)), h);
    show("_mm256_mulhi_epu16", bytes32(_mm256_mulhi_epu16(x, y)), h);
    show("_mm256_madd_epi16", bytes32(_mm256_madd_epi16(x, y)), h);
    show("_mm256_adds_epi8", bytes32(_mm256_adds_epi8(x, y)), h);
    show("_mm256_adds_epi16", bytes32(_mm256_adds_epi16(x, y)), h);
    show("_mm256_adds_epu8", bytes32(_mm256_adds_epu8(x, y)), h);
    show("_mm256_adds_epu16", bytes32(_mm256_adds_epu16(x, y)), h);
    show("_mm256_subs_epi8", bytes32(_mm256_subs_epi8(x, y)), h);
    show("_mm256_subs_epi16", bytes32(_mm256_subs_epi16(x, y)), h);
    show("_mm256_subs_epu8", bytes32(_mm256_subs_epu8(x, y)), h);
    show("_mm256_subs_epu16", bytes32(_mm256_subs_epu16(x, y)), h);
    show("_mm256_cmpeq_epi8", bytes32(_mm256_cmpeq_epi8(x, y)), h);
    show("_mm256_cmpeq_epi16", bytes32(_mm256_cmpeq_epi16(x, y)), h);
    show("_mm256_cmpeq_epi32", bytes32(_mm256_cmpeq_epi32(x, y)), h);
    show("_mm256_cmpgt_epi8", bytes32(_mm256_cmpgt_epi8(x, y)), h);
    show("_mm256_cmpgt_epi16", bytes32(_mm256_cmpgt_epi16(x, y)), h);
    show("_mm256_cmpgt_epi32", bytes32(_mm256_cmpgt_epi32(x, y)), h);
    show("_mm256_max_epu8", bytes32(_mm256_max_epu8(x, y)), h);
    show("_mm256_min_epu8", bytes32(_mm256_min_epu8(x, y)), h);
    show("_mm256_max_epi16", bytes32(_mm256_max_epi16(x, y)), h);
    show("_mm256_min_epi16", bytes32(_mm256_min_epi16(x, y)), h);
    show("_mm256_avg_epu8", bytes32(_mm256_avg_epu8(x, y)), h);
    show("_mm256_unpacklo_epi8", bytes32(_mm256_unpacklo_epi8(x, y)), h);
    show("_mm256_unpackhi_epi8", bytes32(_mm256_unpackhi_epi8(x, y)), h);
    show("_mm256_unpacklo_epi16", bytes32(_mm256_unpacklo_epi16(x, y)), h);
    show("_mm256_unpackhi_epi16", bytes32(_mm256_unpackhi_epi16(x, y)), h);
    show("_mm256_unpacklo_epi32", bytes32(_mm256_unpacklo_epi32(x, y)), h);
    show("_mm256_unpackhi_epi32", bytes32(_mm256_unpackhi_epi32(x, y)), h);
    show("_mm256_unpacklo_epi64", bytes32(_mm256_unpacklo_epi64(x, y)), h);
    show("_mm256_unpackhi_epi64", bytes32(_mm256_unpackhi_epi64(x, y)), h);
    show("_mm256_packs_epi16", bytes32(_mm256_packs_epi16(x, y)), h);
    show("_mm256_packus_epi16", bytes32(_mm256_packus_epi16(x, y)), h);
    show("_mm256_packs_epi32", bytes32(_mm256_packs_epi32(x, y)), h);
    show("_mm256_sad_epu8", bytes32(_mm256_sad_epu8(x, y)), h);
    show("_mm256_mul_epu32", bytes32(_mm256_mul_epu32(x, y)), h);
    show("_mm256_and_si256", bytes32(_mm256_and_si256(x, y)), h);
    show("_mm256_or_si256", bytes32(_mm256_or_si256(x, y)), h);
    show("_mm256_xor_si256", bytes32(_mm256_xor_si256(x, y)), h);
    show("_mm256_andnot_si256", bytes32(_mm256_andnot_si256(x, y)), h);
    show("_mm256_shuffle_epi8", bytes32(_mm256_shuffle_epi8(x, y)), h);
    show("_mm256_maddubs_epi16", bytes32(_mm256_maddubs_epi16(x, y)), h);
    show("_mm256_alignr_epi8::<3>", bytes32(_mm256_alignr_epi8::<3>(x, y)), h);
    show("_mm256_alignr_epi8::<13>", bytes32(_mm256_alignr_epi8::<13>(x, y)), h);
    show("_mm256_mullo_epi32", bytes32(_mm256_mullo_epi32(x, y)), h);
    show("_mm256_max_epi8", bytes32(_mm256_max_epi8(x, y)), h);
    show("_mm256_min_epu16", bytes32(_mm256_min_epu16(x, y)), h);
    show("_mm256_max_epu32", bytes32(_mm256_max_epu32(x, y)), h);
    show("_mm256_cmpeq_epi64", bytes32(_mm256_cmpeq_epi64(x, y)), h);
    show("_mm256_packus_epi32", bytes32(_mm256_packus_epi32(x, y)), h);
    show("_mm256_permute2x128_si256::<0x21>", bytes32(_mm256_permute2x128_si256::<0x21>(x, y)), h);
    show("_mm256_permute2x128_si256::<0x30>", bytes32(_mm256_permute2x128_si256::<0x30>(x, y)), h);
    show("_mm256_slli_epi16::<1>", bytes32(_mm256_slli_epi16::<1>(x)), h);
    show("_mm256_srli_epi16::<1>", bytes32(_mm256_srli_epi16::<1>(x)), h);
    show("_mm256_srai_epi16::<1>", bytes32(_mm256_srai_epi16::<1>(x)), h);
    show("_mm256_slli_epi16::<7>", bytes32(_mm256_slli_epi16::<7>(x)), h);
    show("_mm256_srli_epi16::<7>", bytes32(_mm256_srli_epi16::<7>(x)), h);
    show("_mm256_srai_epi16::<7>", bytes32(_mm256_srai_epi16::<7>(x)), h);
    show("_mm256_slli_epi16::<15>", bytes32(_mm256_slli_epi16::<15>(x)), h);
    show("_mm256_srli_epi16::<15>", bytes32(_mm256_srli_epi16::<15>(x)), h);
    show("_mm256_srai_epi16::<15>", bytes32(_mm256_srai_epi16::<15>(x)), h);
    show("_mm256_slli_epi32::<1>", bytes32(_mm256_slli_epi32::<1>(x)), h);
    show("_mm256_srli_epi32::<1>", bytes32(_mm256_srli_epi32::<1>(x)), h);
    show("_mm256_srai_epi32::<1>", bytes32(_mm256_srai_epi32::<1>(x)), h);
    show("_mm256_slli_epi32::<9>", bytes32(_mm256_slli_epi32::<9>(x)), h);
    show("_mm256_srli_epi32::<9>", bytes32(_mm256_srli_epi32::<9>(x)), h);
    show("_mm256_srai_epi32::<9>", bytes32(_mm256_srai_epi32::<9>(x)), h);
    show("_mm256_slli_epi32::<31>", bytes32(_mm256_slli_epi32::<31>(x)), h);
    show("_mm256_srli_epi32::<31>", bytes32(_mm256_srli_epi32::<31>(x)), h);
    show("_mm256_srai_epi32::<31>", bytes32(_mm256_srai_epi32::<31>(x)), h);
    show("_mm256_slli_epi64::<1>", bytes32(_mm256_slli_epi64::<1>(x)), h);
    show("_mm256_srli_epi64::<1>", bytes32(_mm256_srli_epi64::<1>(x)), h);
    show("_mm256_slli_epi64::<33>", bytes32(_mm256_slli_epi64::<33>(x)), h);
    show("_mm256_srli_epi64::<33>", bytes32(_mm256_srli_epi64::<33>(x)), h);
    show("_mm256_slli_epi64::<63>", bytes32(_mm256_slli_epi64::<63>(x)), h);
    show("_mm256_srli_epi64::<63>", bytes32(_mm256_srli_epi64::<63>(x)), h);
    show("_mm256_shuffle_epi32::<27>", bytes32(_mm256_shuffle_epi32::<27>(x)), h);
    show("_mm256_shufflelo_epi16::<27>", bytes32(_mm256_shufflelo_epi16::<27>(x)), h);
    show("_mm256_shufflehi_epi16::<27>", bytes32(_mm256_shufflehi_epi16::<27>(x)), h);
    show("_mm256_shuffle_epi32::<78>", bytes32(_mm256_shuffle_epi32::<78>(x)), h);
    show("_mm256_shufflelo_epi16::<78>", bytes32(_mm256_shufflelo_epi16::<78>(x)), h);
    show("_mm256_shufflehi_epi16::<78>", bytes32(_mm256_shufflehi_epi16::<78>(x)), h);
    show("_mm256_shuffle_epi32::<177>", bytes32(_mm256_shuffle_epi32::<177>(x)), h);
    show("_mm256_shufflelo_epi16::<177>", bytes32(_mm256_shufflelo_epi16::<177>(x)), h);
    show("_mm256_shufflehi_epi16::<177>", bytes32(_mm256_shufflehi_epi16::<177>(x)), h);
    show("_mm256_shuffle_epi32::<0>", bytes32(_mm256_shuffle_epi32::<0>(x)), h);
    show("_mm256_shufflelo_epi16::<0>", bytes32(_mm256_shufflelo_epi16::<0>(x)), h);
    show("_mm256_shufflehi_epi16::<0>", bytes32(_mm256_shufflehi_epi16::<0>(x)), h);
    show("_mm256_slli_si256::<1>", bytes32(_mm256_slli_si256::<1>(x)), h);
    show("_mm256_srli_si256::<1>", bytes32(_mm256_srli_si256::<1>(x)), h);
    show("_mm256_slli_si256::<5>", bytes32(_mm256_slli_si256::<5>(x)), h);
    show("_mm256_srli_si256::<5>", bytes32(_mm256_srli_si256::<5>(x)), h);
    show("_mm256_slli_si256::<15>", bytes32(_mm256_slli_si256::<15>(x)), h);
    show("_mm256_srli_si256::<15>", bytes32(_mm256_srli_si256::<15>(x)), h);
    show("_mm256_abs_epi8", bytes32(_mm256_abs_epi8(x)), h);
    show("_mm256_permute4x64_epi64::<0x1b>", bytes32(_mm256_permute4x64_epi64::<0x1b>(x)), h);
    show("_mm256_permute4x64_epi64::<0xd8>", bytes32(_mm256_permute4x64_epi64::<0xd8>(x)), h);
} }
#[target_feature(enable = "avx2")]
fn mixed(a: &[u8; 32], b: &[u8; 32]) { unsafe {
    let (x, y) = (_mm256_loadu_si256(a.as_ptr().cast()), _mm256_loadu_si256(b.as_ptr().cast()));
    // More live vectors than registers, across a call.
    let v: [__m256i; 20] = std::array::from_fn(|k| _mm256_add_epi8(x, _mm256_set1_epi8(bb(k as i8))));
    let mut s = y;
    for k in 0..20 { s = _mm256_xor_si256(_mm256_add_epi16(s, v[k]), v[(k * 7) % 20]); if k % 5 == 0 { print!("{} ", _mm256_movemask_epi8(s)); } }
    println!("{:?}", bytes32(s));
    let (p, q) = (_mm256_castsi256_ps(x), _mm256_castsi256_pd(y));
    println!("{} {} {}", _mm256_movemask_ps(p), _mm256_movemask_pd(q), _mm256_testz_si256(x, y));
    println!("{:?}", bytes32(_mm256_blendv_epi8(x, y, s)));
} }
fn main() {
    let mut h = 0;
    let mut seed = 12345u32;
    let mut next = || { seed = seed.wrapping_mul(1664525).wrapping_add(1013904223); (seed >> 24) as u8 };
    for round in 0..6 {
        let a: [u8; 32] = std::array::from_fn(|k| match round { 0 => 0, 1 => 0x80, 2 => 0xff, _ => next() ^ k as u8 });
        let mut b: [u8; 32] = std::array::from_fn(|k| if round == 1 { 0x7f } else { next() ^ k as u8 });
        for k in (0..32).step_by(3) { b[k] = a[k]; }
        b[8..16].copy_from_slice(&a[8..16]);
        let (a, b) = (bb(a), bb(b));
        unsafe {
            sse2(&a, &b, &mut h);
            if is_x86_feature_detected!("sse4.1") { sse41(&a, &b, &mut h); }
            if is_x86_feature_detected!("avx2") { avx2(&a, &b, &mut h); mixed(&a, &b); }
        }
    }
    println!("{h:x}");
}

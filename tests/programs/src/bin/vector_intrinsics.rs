//! SSE and AVX2 functions of `core::arch`.

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;
fn b16(v: __m128i) -> [u8; 16] {
    unsafe { std::mem::transmute(v) }
}
fn b32(v: __m256i) -> [u8; 32] {
    unsafe { std::mem::transmute(v) }
}
fn a16(k: u8) -> __m128i {
    let mut b = [0u8; 16];
    for i in 0..16 {
        b[i] = (i as u8).wrapping_mul(37).wrapping_add(k)
    }
    unsafe { std::mem::transmute(b) }
}
fn a32(k: u8) -> __m256i {
    let mut b = [0u8; 32];
    for i in 0..32 {
        b[i] = (i as u8).wrapping_mul(29).wrapping_add(k)
    }
    unsafe { std::mem::transmute(b) }
}
#[target_feature(enable = "avx2,fma,f16c")]
unsafe fn avx() {
    let (a, b) = (a32(3), a32(101));
    let i = _mm256_set_epi32(7, 0, 5, 2, 3, 4, 1, 6);
    for v in [
        _mm256_packs_epi16(a, b),
        _mm256_packs_epi32(a, b),
        _mm256_packus_epi16(a, b),
        _mm256_packus_epi32(a, b),
        _mm256_maddubs_epi16(a, b),
        _mm256_permutevar8x32_epi32(a, i),
        _mm256_shuffle_epi8(a, b),
        _mm256_sllv_epi32(a, i),
        _mm256_srlv_epi64(a, _mm256_set1_epi64x(9)),
        _mm256_srav_epi32(a, i),
        _mm256_mulhrs_epi16(a, b),
        _mm256_sign_epi8(a, b),
        _mm256_sad_epu8(a, b),
        _mm256_mpsadbw_epu8::<5>(a, b),
        _mm256_sll_epi16(a, _mm_set1_epi64x(3)),
        _mm256_avg_epu8(a, b),
    ] {
        println!("{:?}", b32(v));
    }
    let t = [1.5f32, -2.25, 3.0, 4.5, 5.0, -6.75, 7.0, 8.0];
    let f = _mm256_loadu_ps(t.as_ptr());
    let o: [f32; 8] = std::mem::transmute(_mm256_fmadd_ps(f, f, _mm256_set1_ps(0.5)));
    println!("{o:?}");
    let o: [f32; 8] = std::mem::transmute(_mm256_permutevar8x32_ps(f, i));
    println!("{o:?}");
    let o: [f32; 8] = std::mem::transmute(_mm256_round_ps::<
        { _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC },
    >(f));
    println!("{o:?}");
    let o: [f32; 8] = std::mem::transmute(_mm256_i32gather_ps::<4>(t.as_ptr(), i));
    println!("{o:?}");
    println!(
        "{:?} {} {}",
        b16(_mm256_cvtps_ph::<0>(f)),
        _mm256_testz_si256(a, b),
        _mm256_testnzc_si256(a, b)
    );
    let m = _mm256_cmp_ps::<_CMP_LT_OQ>(f, _mm256_set1_ps(4.0));
    println!("{}", _mm256_movemask_ps(m));
}
#[target_feature(enable = "sse4.2,pclmulqdq,aes,sha,bmi1,bmi2,ssse3")]
unsafe fn sse() {
    let (a, b) = (a16(3), a16(200));
    for v in [
        _mm_clmulepi64_si128::<0>(a, b),
        _mm_clmulepi64_si128::<0x11>(a, b),
        _mm_aesenc_si128(a, b),
        _mm_aesdeclast_si128(a, b),
        _mm_aesimc_si128(a),
        _mm_aeskeygenassist_si128::<7>(a),
        _mm_sha256rnds2_epu32(a, b, a),
        _mm_sha256msg1_epu32(a, b),
        _mm_sha256msg2_epu32(a, b),
        _mm_sha1rnds4_epu32::<2>(a, b),
        _mm_sha1nexte_epu32(a, b),
        _mm_cmpestrm::<0x40>(a, 5, b, 9),
        _mm_maddubs_epi16(a, b),
        _mm_packus_epi32(a, b),
        _mm_sign_epi16(a, b),
        _mm_minpos_epu16(a),
        _mm_srl_epi32(a, _mm_set1_epi64x(5)),
    ] {
        println!("{:?}", b16(v));
    }
    println!(
        "{} {} {} {}",
        _mm_crc32_u8(7, 200),
        _mm_crc32_u16(7, 20000),
        _mm_crc32_u32(7, 2000000),
        _mm_crc32_u64(7, 1 << 40)
    );
    println!(
        "{} {} {}",
        _mm_cmpestri::<0>(a, 5, b, 9),
        _mm_cmpistri::<4>(a, b),
        _mm_cmpestrc::<0>(a, 5, a, 9)
    );
    println!(
        "{:x} {:x} {:x} {:x}",
        _pdep_u64(0xabcd, 0xf0f0f0f0f0),
        _pext_u32(0x12345678, 0xff00ff00),
        _bzhi_u64(!0, 13),
        _bextr_u32(0x12345678, 8, 12)
    );
    let (x, y) = (_mm_set_sd(1.5), _mm_set_sd(2.5));
    println!(
        "{} {} {} {}",
        _mm_comilt_sd(x, y),
        _mm_comieq_sd(x, x),
        _mm_comineq_sd(x, _mm_set_sd(f64::NAN)),
        _mm_ucomige_sd(x, y)
    );
    println!(
        "{} {}",
        _mm_cvtsd_si32(y),
        _mm_cvttsd_si64(_mm_set_sd(1e12))
    );
    let mut r = 0;
    let c = _addcarry_u64(1, u64::MAX, 5, &mut r);
    println!("{c} {r}");
    let mut r = 0;
    let c = _subborrow_u32(1, 3, 5, &mut r);
    println!("{c} {r}");
}
fn main() {
    unsafe {
        sse();
        avx();
    }
    let f: fn(i32) -> i32 = |x| x + 1;
    println!("{}", std::ptr::fn_addr_eq(f, f));
    println!("{:?}", [&1 as &dyn std::fmt::Debug, &2.5]);
}

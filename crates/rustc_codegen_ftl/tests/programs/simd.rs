use std::arch::x86_64::*;
use std::hint::black_box as bb;
fn b(x: __m128i) -> [u8; 16] { unsafe { std::mem::transmute(x) } }
#[target_feature(enable = "avx2,ssse3")]
fn avx(a: &[u8; 32], c: &[u8; 32]) {
    unsafe {
        let (x, y) = (_mm256_loadu_si256(a.as_ptr().cast()), _mm256_loadu_si256(c.as_ptr().cast()));
        let mut o = [0u8; 32];
        for r in [_mm256_cmpeq_epi8(x, y), _mm256_shuffle_epi8(x, y), _mm256_and_si256(x, y), _mm256_alignr_epi8::<5>(x, y),
                  _mm256_permute2x128_si256::<0x21>(x, y), _mm256_max_epu8(x, y), _mm256_srli_epi16::<4>(x), _mm256_add_epi32(x, y)] {
            _mm256_storeu_si256(o.as_mut_ptr().cast(), r); println!("{o:?} {}", _mm256_movemask_epi8(r));
        }
        println!("{:?}", b(_mm_shuffle_epi8(_mm256_castsi256_si128(x), _mm256_extracti128_si256::<1>(y))));
    }
}
fn main() {
    let a: [u8; 32] = std::array::from_fn(|i| (i * 37 + 11) as u8); let mut c = a; c[3] = 9; c[20] = 200; c.rotate_left(1); c[7] = a[7];
    let (a, c) = (bb(a), bb(c));
    unsafe {
        let (x, y) = (_mm_loadu_si128(a.as_ptr().cast()), _mm_loadu_si128(c.as_ptr().cast()));
        for r in [_mm_cmpeq_epi8(x, y), _mm_add_epi16(x, y), _mm_sub_epi8(x, y), _mm_mullo_epi16(x, y), _mm_min_epu8(x, y), _mm_cmpgt_epi8(x, y), _mm_unpacklo_epi8(x, y),
                  _mm_slli_epi32::<3>(x), _mm_srai_epi16::<2>(x), _mm_srli_si128::<3>(x), _mm_shuffle_epi32::<0x1b>(x), _mm_adds_epu8(x, y), _mm_subs_epi8(x, y), _mm_andnot_si128(x, y), _mm_set1_epi16(-3), _mm_set_epi32(1, 2, 3, 4)] {
            println!("{:?} {}", b(r), _mm_movemask_epi8(r));
        }
        let f = _mm_set_ps(1.5, -2.0, 3.25, 4.0); let g = _mm_mul_ps(_mm_add_ps(f, f), _mm_set1_ps(bb(0.5))); println!("{g:?} {:?} {:?}", _mm_sqrt_ps(f), _mm_cvtps_pd(f));
        for r in [_mm_cmpeq_ps(f, g), _mm_cmpnle_ps(f, g), _mm_cmpunord_ps(f, _mm_set1_ps(f32::NAN)), _mm_cmpnlt_ps(f, f)] { println!("{:?}", b(_mm_castps_si128(r))); }
        println!("{:?} {:?}", b(_mm_sad_epu8(x, y)), _mm_cmpgt_pd(_mm_set_pd(1.0, 2.0), _mm_set1_pd(1.5)));
        println!("{:?} {}", _mm_cmplt_ps(f, _mm_set1_ps(2.0)), _mm_cvtsi128_si32(x));
    }
    if is_x86_feature_detected!("avx2") { unsafe { avx(&a, &c) } }
    let (l0, l7) = (__cpuid(0), __cpuid_count(7, 0)); println!("{:x?} {:x} {:x}", (l0.eax, l0.ebx, l0.ecx, l0.edx), l7.ebx, l7.ecx);
    #[target_feature(enable = "xsave")] unsafe fn xcr() -> u64 { unsafe { _xgetbv(0) } } if is_x86_feature_detected!("xsave") { println!("{:x}", unsafe { xcr() }); }
    unsafe { let (x, y) = (_mm_loadu_si128(a.as_ptr().cast()), _mm_loadu_si128(c.as_ptr().cast())); println!("{:?} {:?}", b(_mm_mulhi_epu16(x, y)), b(_mm_mulhi_epi16(x, y))); _mm_prefetch::<3>(a.as_ptr().cast()); }
    let mut v = bb(-77i32); unsafe { std::arch::asm!("/*{0:e}*/", inout(reg) v); } println!("{v}");
}

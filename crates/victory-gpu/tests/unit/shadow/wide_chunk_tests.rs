use super::{claim, shares, wide_each_from};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// The long pieces go one at a time, the others by the chunk, each
/// number once.
#[test]
fn numbers_are_claimed_once_each_the_single_ones_first() {
    let next = AtomicUsize::new(0);
    let mut got = Vec::new();
    while let Some(range) = claim(&next, 23, 3, 8) {
        got.push(range);
    }
    assert_eq!(got, [(0, 1), (1, 2), (2, 3), (3, 11), (11, 19), (19, 23)]);
    assert_eq!(shares(23, 3, 8), 6);
    // More single ones named than there are numbers.
    assert_eq!(shares(2, 5, 8), 2);
    assert_eq!(shares(0, 0, 8), 0);
    assert_eq!(shares(7, 0, 8), 1);
    assert!(claim(&AtomicUsize::new(0), 0, 0, 8).is_none());
    assert_eq!(claim(&AtomicUsize::new(0), 2, 5, 8), Some((0, 1)));
}

/// Every number is worked once, whatever the chunk and however few.
#[test]
fn every_number_is_worked_once_whatever_the_chunk() {
    for (n, single, chunk) in [(0, 0, 8), (1, 0, 8), (7, 0, 8), (100, 0, 8), (1000, 3, 16), (300, 300, 4), (257, 1, 1), (9, 2, 256)] {
        let worked: Arc<Vec<AtomicU32>> = Arc::new((0..n).map(|_| AtomicU32::new(0)).collect());
        let counted = worked.clone();
        wide_each_from(n, single, chunk, move |i| {
            counted[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(worked.iter().all(|w| w.load(Ordering::Relaxed) == 1), "n {n}, single {single}, chunk {chunk}");
    }
}

#[test]
fn word_runs_and_update_into_matches_scalar_across_simd_widths_and_tails() {
    use super::{dword_runs, word_runs_and_update_into, word_runs_into};

    for &len in &[0usize, 4, 8, 60, 64, 68, 252, 256, 260, 512, 772, 4096] {
        let mut held_orig = vec![0u8; len];
        let mut title = vec![0u8; len];
        for (i, b) in held_orig.iter_mut().enumerate() {
            *b = ((i * 29 + 7) & 0xff) as u8;
        }
        title.copy_from_slice(&held_orig);
        // Mutate a mix of single dwords, 64-byte boundary-crossing runs, and 256-byte straddlers.
        let words = len / 4;
        for w in 0..words {
            let mutate = (w % 17 == 0)
                || (w % 17 == 1)
                || (14..=18).contains(&w)
                || (62..=67).contains(&w)
                || (120..=195).contains(&w);
            if mutate {
                title[w * 4] ^= 0x5A;
                if w % 3 == 0 {
                    title[w * 4 + 3] ^= 0xA5;
                }
            }
        }
        let expected: Vec<(usize, usize)> = dword_runs(0, &title, &held_orig, 0);

        for &base_off in &[0usize, 4096usize] {
            let expected_off: Vec<(usize, usize)> = expected.iter().map(|&(r, m)| (base_off + r, m)).collect();

            let mut got_runs = Vec::new();
            word_runs_into(0, &title, &held_orig, base_off, &mut got_runs);
            assert_eq!(got_runs, expected_off, "word_runs_into mismatch len={len} base_off={base_off}");

            let mut held_mut = held_orig.clone();
            let mut got_fused = Vec::new();
            word_runs_and_update_into(0, &title, &mut held_mut, base_off, &mut got_fused);
            assert_eq!(got_fused, expected_off, "word_runs_and_update_into mismatch len={len} base_off={base_off}");
            assert_eq!(held_mut, title, "held buffer not updated identically len={len}");

            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx2") {
                let mut avx2_runs = Vec::new();
                // SAFETY: AVX2 checked above; equal 4-byte-multiple lengths.
                unsafe { super::word_runs_avx2_into(&title, &held_orig, base_off, &mut avx2_runs) };
                assert_eq!(avx2_runs, expected_off, "avx2 runs mismatch len={len}");

                let mut held_avx2 = held_orig.clone();
                let mut avx2_fused = Vec::new();
                // SAFETY: AVX2 checked above; equal 4-byte-multiple lengths.
                unsafe { super::word_runs_and_update_avx2_into(&title, &mut held_avx2, base_off, &mut avx2_fused) };
                assert_eq!(avx2_fused, expected_off, "avx2 fused mismatch len={len}");
                assert_eq!(held_avx2, title, "avx2 held mismatch len={len}");
            }

            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx512f") {
                let mut avx512_runs = Vec::new();
                // SAFETY: AVX-512F checked above; equal 4-byte-multiple lengths.
                unsafe { super::word_runs_avx512_into(&title, &held_orig, base_off, &mut avx512_runs) };
                assert_eq!(avx512_runs, expected_off, "avx512 runs mismatch len={len}");

                let mut held_avx512 = held_orig.clone();
                let mut avx512_fused = Vec::new();
                // SAFETY: AVX-512F checked above; equal 4-byte-multiple lengths.
                unsafe { super::word_runs_and_update_avx512_into(&title, &mut held_avx512, base_off, &mut avx512_fused) };
                assert_eq!(avx512_fused, expected_off, "avx512 fused mismatch len={len}");
                assert_eq!(held_avx512, title, "avx512 held mismatch len={len}");
            }
        }
    }
}

//! The bounded VRAM test amdgpud runs through BAR0 after the MC is up (M2):
//! where to probe (free pages spread over the CPU-visible aperture, never a
//! reservation or allocation), what to write and how a readback is judged.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::mem::vram_test::{
    first_mismatch, pattern_word, probe_pages, Mismatch, PATTERNS, WORDS_PER_PAGE,
};
use amdgpu_logic::mem::{AllocRequest, Extent, RangeAllocator};

const VISIBLE: u64 = 65536; // 256 MiB of 4 KiB pages

fn ext(start: u64, pages: u64) -> Extent {
    Extent { start, pages }
}

#[test]
fn probes_spread_evenly_over_a_free_aperture() {
    let p = probe_pages(&[ext(0, 524_288)], VISIBLE, 5);
    assert_eq!(p, [0, 16383, 32767, 49151, 65535]);
}

#[test]
fn probes_skip_used_space_to_the_next_free_page() {
    // Pages 0..2304 reserved (9 MiB), 30000..40000 allocated.
    let free = [ext(2304, 30000 - 2304), ext(40000, 524_288 - 40000)];
    let p = probe_pages(&free, VISIBLE, 5);
    assert_eq!(p, [2304, 16383, 40000, 49151, 65535]);
    for page in &p {
        assert!(free.iter().any(|e| *page >= e.start && *page < e.end()));
    }
}

#[test]
fn probes_stay_inside_the_visible_window_and_are_unique() {
    // Only a little space is free, partly above the window.
    let free = [ext(100, 2), ext(65530, 100)];
    let p = probe_pages(&free, VISIBLE, 64);
    assert!(!p.is_empty());
    assert!(p.iter().all(|&pg| pg < VISIBLE));
    let mut sorted = p.clone();
    sorted.dedup();
    assert_eq!(sorted, p, "sorted and unique");
    assert!(p
        .iter()
        .all(|&pg| (100..102).contains(&pg) || (65530..VISIBLE).contains(&pg)));
}

#[test]
fn no_free_space_or_no_points_means_no_probes() {
    assert!(probe_pages(&[], VISIBLE, 64).is_empty());
    assert!(probe_pages(&[ext(70000, 10)], VISIBLE, 64).is_empty());
    assert!(probe_pages(&[ext(0, 10)], VISIBLE, 0).is_empty());
    assert!(probe_pages(&[ext(0, 10)], 0, 64).is_empty());
}

#[test]
fn one_point_probes_the_first_free_page() {
    assert_eq!(probe_pages(&[ext(7, 10)], VISIBLE, 1), [7]);
}

#[test]
fn allocator_reports_its_free_extents() {
    let mut a = RangeAllocator::new(1000, 500).unwrap();
    a.reserve(0, 10).unwrap();
    let mut req = AllocRequest::pages(20);
    req.contiguous = true;
    let id = a.alloc(&req).unwrap();
    assert_eq!(a.free_extents(), [ext(30, 970)]);
    a.free(id).unwrap();
    assert_eq!(a.free_extents(), [ext(10, 990)]);
}

#[test]
fn patterns_differ_per_pass_and_catch_aliasing() {
    assert_eq!(PATTERNS, 4);
    assert_eq!(WORDS_PER_PAGE, 1024);
    // Every pass writes different words to the same place.
    for w in [0, 1, 31, 1023] {
        let words: Vec<u32> = (0..PATTERNS).map(|p| pattern_word(p, 5, w)).collect();
        for i in 0..words.len() {
            for j in i + 1..words.len() {
                assert_ne!(words[i], words[j], "word {w} passes {i}/{j}");
            }
        }
    }
    // The address pass gives every probed page different contents, so a
    // page that aliases another reads back the wrong words.
    let last = PATTERNS - 1;
    assert_ne!(pattern_word(last, 0, 0), pattern_word(last, 1, 0));
    assert_ne!(pattern_word(last, 0, 0), pattern_word(last, 1 << 16, 0));
    assert_ne!(pattern_word(last, 3, 7), pattern_word(last, 3, 8));
}

#[test]
fn both_bit_polarities_are_exercised() {
    assert_eq!(pattern_word(0, 9, 3), 0x5555_5555);
    assert_eq!(pattern_word(1, 9, 3), 0xAAAA_AAAA);
    // Walking ones.
    assert_eq!(pattern_word(2, 9, 0), 1);
    assert_eq!(pattern_word(2, 9, 33), 2);
}

#[test]
fn readback_check_finds_the_first_wrong_word() {
    let page = 1234;
    let mut words: Vec<u32> = (0..WORDS_PER_PAGE)
        .map(|w| pattern_word(3, page, w))
        .collect();
    assert_eq!(first_mismatch(3, page, &words), None);
    let good = words[700];
    words[700] ^= 0x10;
    words[900] = 0;
    assert_eq!(
        first_mismatch(3, page, &words),
        Some(Mismatch {
            page,
            word: 700,
            expected: good,
            found: good ^ 0x10
        })
    );
}

#[test]
fn readback_of_all_ones_is_a_mismatch() {
    // What a dead BAR (or a GPU that fell off the bus) returns.
    let words = vec![u32::MAX; WORDS_PER_PAGE];
    for pass in 0..PATTERNS {
        assert!(first_mismatch(pass, 42, &words).is_some(), "pass {pass}");
    }
}

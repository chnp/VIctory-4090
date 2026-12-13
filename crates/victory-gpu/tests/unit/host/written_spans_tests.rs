use super::{Touch, front_spans, split, written_spans};

#[test]
fn everything_is_refreshed_in_front_but_what_a_part_gave_its_shaders() {
    use Touch::{Nothing, Part, Refresh, Title, Write};
    let found = front_spans(
        [
            Refresh(1, 10, 20),
            Refresh(1, 12, 25),
            Refresh(2, 0, 5),
            Nothing,
            Write(1),
            // (Around what the part's own shaders write.)
            Refresh(1, 0, 100),
            Write(3),
            Refresh(3, 1, 2),
            Part,
            // A later joined part's refresh of copy 1 must NOT be hoisted
            // ahead of part 1's `Write(1)`.
            Refresh(1, 30, 40),
            Refresh(4, 7, 9),
            Write(4),
            Refresh(4, 0, 9),
            Title,
            // Refreshes after an unknown title-memory write stay in place.
            Refresh(5, 0, 16),
        ]
        .into_iter(),
    );
    assert_eq!(found, [(1, 10, 25), (2, 0, 5), (4, 7, 9)]);
}

#[test]
fn a_submission_is_cut_between_its_lists() {
    // Lists c and e are in neither half's order: they go with the first.
    let Ok([first, second]) = split(vec!['a', 'b', 'c', 'd', 'e'], vec![1, 3, 0], 1) else {
        panic!("no list is named twice");
    };
    let run = |(lists, order): &(Vec<char>, Vec<usize>)| order.iter().map(|&i| lists[i]).collect::<String>();
    assert_eq!((run(&first), run(&second)), ("b".into(), "da".into()));
    assert_eq!(first.0.len() + second.0.len(), 5);
    assert!(split(vec!['a', 'b'], vec![0, 1, 0], 2).is_err());
    assert!(split(vec!['a', 'b'], vec![0, 1], 0).is_err());
}

#[test]
fn what_is_written_is_refreshed_ahead_up_to_its_write_and_to_title_writes() {
    use Touch::{Nothing, Refresh, Title, Write};
    let mut found = written_spans(
        [
            Refresh(1, 10, 20),
            Refresh(2, 0, 5),
            Nothing,
            Refresh(1, 30, 40),
            Write(1),
            Refresh(1, 0, 100),
            Write(3),
            Refresh(3, 1, 2),
            Refresh(4, 7, 9),
            Write(4),
            Title,
            Write(2),
        ]
        .into_iter(),
    );
    found.sort_unstable();
    assert_eq!(found, [(1, 10, 40), (4, 7, 9)]);
}

#[test]
fn span_index_handles_insert_get_clear_growth_and_gen_wrap() {
    use super::SpanIndex;

    let mut idx = SpanIndex::with_min_capacity(16);
    assert!(idx.is_empty());
    assert_eq!(idx.get(0x1000), None);

    // Insert 400 aligned heap-like keys + 64 small sequential keys (forces multiple grows).
    for i in 0..400usize {
        let key = 0x1_0000_0000usize + i * 0x40;
        assert_eq!(idx.get_or_insert_with(key, || i), (i, true));
        assert_eq!(idx.get_or_insert_with(key, || 999_999), (i, false));
    }
    for i in 0..64usize {
        idx.insert(i, 10_000 + i);
    }
    assert!(!idx.is_empty());
    for i in 0..400usize {
        assert_eq!(idx.get(0x1_0000_0000usize + i * 0x40), Some(i));
    }
    for i in 0..64usize {
        assert_eq!(idx.get(i), Some(10_000 + i));
    }
    // Overwrite existing key.
    idx.insert(42, 77_777);
    assert_eq!(idx.get(42), Some(77_777));

    // O(1) generation clear invalidates every prior key.
    idx.clear();
    assert!(idx.is_empty());
    assert_eq!(idx.get(42), None);
    assert_eq!(idx.get(0x1_0000_0000), None);

    // Re-insert cleanly after clear.
    assert_eq!(idx.get_or_insert_with(42, || 5), (5, true));
    assert_eq!(idx.get(42), Some(5));

    // Verify u32::MAX generation wrap-around cleanly resets stale tags.
    idx.force_gen_max();
    idx.insert(0x2000, 123);
    assert_eq!(idx.get(0x2000), Some(123));
    idx.clear();
    assert!(idx.is_empty());
    assert_eq!(idx.get(0x2000), None);
    assert_eq!(idx.get(42), None);
    assert_eq!(idx.get_or_insert_with(0x2000, || 456), (456, true));
    assert_eq!(idx.get(0x2000), Some(456));
}

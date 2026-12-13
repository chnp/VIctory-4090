use super::*;

#[test]
fn clipping_preuploads_keeps_other_readers_and_exact_byte_boundaries() {
    let mut d = crate::shadow::DirtyRuns::default();
    d.runs = vec![(100, 110), (113, 122), (130, 136)];
    d.bytes = 25;
    let cuts = [(1, 0, 500), (2, 100, 101), (2, 104, 116), (2, 115, 120), (2, 122, 130), (3, 130, 136)];
    subtract_forwarded(2, &mut d, &cuts);
    assert_eq!(d.runs, [(101, 104), (120, 122), (130, 136)]);
    assert_eq!(d.bytes, 11);
    subtract_forwarded(1, &mut d, &cuts);
    assert!(d.runs.is_empty());
    assert_eq!(d.bytes, 0);
}

#[test]
fn packed_preuploads_match_the_old_per_byte_gpu_exclusion() {
    // All pairs of overlapping, touching, disjoint and empty cuts on
    // either side of a 64 KiB boundary, including cuts over multiple holes.
    let base = (64 << 10) - 6;
    for a in 0..=12 {
        for b in a..=12 {
            for c in 0..=12 {
                for e in c..=12 {
                    let mut d = crate::shadow::DirtyRuns::default();
                    d.runs = vec![(base, base + 3), (base + 4, base + 8), (base + 9, base + 12)];
                    d.bytes = 10;
                    let mut cuts = [(3, base + a, base + b), (3, base + c, base + e), (4, base, base + 12)];
                    cuts.sort_unstable();
                    let wanted: Vec<_> = d.runs.iter().flat_map(|&(lo, hi)| lo..hi)
                        .filter(|&p| !cuts.iter().any(|&(k, lo, hi)| k == 3 && lo <= p && p < hi))
                        .collect();
                    subtract_forwarded(3, &mut d, &cuts);
                    let packed: Vec<_> = d.runs.iter().flat_map(|&(lo, hi)| lo..hi).collect();
                    assert_eq!(packed, wanted, "{cuts:?}");
                    assert_eq!(d.bytes, wanted.len());
                    assert!(d.runs.iter().all(|&(lo, hi)| lo < hi));
                }
            }
        }
    }
}

#[test]
fn watchdog_returns_immediately_for_an_already_signalled_auto_reset_event() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    // SAFETY: our event is live until the final close, with no other waiters.
    unsafe {
        let event = CreateEventW(None, false, true, None).expect("create test event");
        let first = wait_event_watchdog(None, event, "test");
        let next = WaitForSingleObject(event, 0);
        CloseHandle(event).expect("close test event");
        assert_eq!(first, WAIT_OBJECT_0);
        assert_eq!(next, WAIT_TIMEOUT);
    }
}

#[test]
fn single_writer_clamped_to_reader_span() {
    let events = vec![(WriteEvent::Back(2, "w2"), 100, 300)];
    let got = resolve_reader_overlaps(1, 150, 250, &events);
    assert_eq!(got, vec![("w2", 150, 250)]);
}

#[test]
fn later_reader_write_subtracts_older_writer() {
    let events = vec![
        (WriteEvent::Back(2, "w2"), 100, 300),
        (WriteEvent::Back(1, "r1"), 150, 220),
    ];
    let got = resolve_reader_overlaps(1, 0, 400, &events);
    assert_eq!(got, vec![("w2", 100, 150), ("w2", 220, 300)]);
}

#[test]
fn later_other_writer_replaces_middle_and_adjacent_same_writer_coalesces() {
    let events = vec![
        (WriteEvent::Back(2, "w2"), 100, 200),
        (WriteEvent::Back(2, "w2"), 200, 300),
        (WriteEvent::Back(3, "w3"), 140, 260),
        (WriteEvent::Other, 180, 210),
    ];
    let got = resolve_reader_overlaps(1, 50, 350, &events);
    assert_eq!(
        got,
        vec![
            ("w2", 100, 140),
            ("w3", 140, 180),
            ("w3", 210, 260),
            ("w2", 260, 300),
        ]
    );
}

#[test]
fn same_writer_overlapping_flights_coalesce() {
    let events = vec![
        (WriteEvent::Back(2, "w2"), 100, 200),
        (WriteEvent::Back(2, "w2"), 180, 260),
    ];
    let got = resolve_reader_overlaps(1, 0, 500, &events);
    assert_eq!(got, vec![("w2", 100, 260)]);
}

#[test]
fn older_reader_write_overridden_by_newer_other_writer() {
    let events = vec![
        (WriteEvent::Back(1, "r1"), 100, 300),
        (WriteEvent::Back(2, "w2"), 120, 200),
    ];
    let got = resolve_reader_overlaps(1, 0, 400, &events);
    assert_eq!(got, vec![("w2", 120, 200)]);
}

#[test]
fn reverse_covered_resolver_matches_bytewise_oracle() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next_u64 = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        seed
    };
    const DOMAIN: usize = 256;
    for _ in 0..100 {
        let n_events = (next_u64() % 40) as usize;
        let mut events = Vec::with_capacity(n_events);
        let mut oracle = [0usize; DOMAIN];
        for _ in 0..n_events {
            let a = (next_u64() % DOMAIN as u64) as usize;
            let b = (a + 1 + (next_u64() % (DOMAIN - a) as u64) as usize).min(DOMAIN);
            let kind = next_u64() % 5;
            if kind == 0 {
                events.push((WriteEvent::Other, a, b));
                for slot in &mut oracle[a..b] {
                    *slot = 0;
                }
            } else {
                let wid = kind as usize; // 1..=4
                events.push((WriteEvent::Back(wid, wid), a, b));
                for slot in &mut oracle[a..b] {
                    *slot = wid;
                }
            }
        }
        let latest = resolve_latest_writers(&events);
        for reader in 1..=5usize {
            let r_from = (next_u64() % DOMAIN as u64) as usize;
            let r_to = (r_from + (next_u64() % (DOMAIN - r_from + 1) as u64) as usize).min(DOMAIN);
            let got: Vec<(usize, usize, usize)> = query_latest_writers(&latest, reader, r_from, r_to)
                .filter_map(|(w, lo, hi)| w.map(|&v| (v, lo, hi)))
                .collect();
            let clamped_events: Vec<_> = events
                .iter()
                .filter_map(|(ev, a, b)| {
                    let lo = (*a).max(r_from);
                    let hi = (*b).min(r_to);
                    (lo < hi).then(|| (ev.clone(), lo, hi))
                })
                .collect();
            let latest_clamped = resolve_latest_writers(&clamped_events);
            let got_clamped: Vec<(usize, usize, usize)> = query_latest_writers(&latest_clamped, reader, r_from, r_to)
                .filter_map(|(w, lo, hi)| w.map(|&v| (v, lo, hi)))
                .collect();
            let mut expected: Vec<(usize, usize, usize)> = Vec::new();
            for (pos, &w) in oracle.iter().enumerate().take(r_to).skip(r_from) {
                if w != 0 && w != reader {
                    if let Some(prev) = expected.last_mut()
                        && prev.0 == w
                        && prev.2 == pos
                    {
                        prev.2 = pos + 1;
                    } else {
                        expected.push((w, pos, pos + 1));
                    }
                }
            }
            assert_eq!(got, expected);
            assert_eq!(got_clamped, expected);
        }
    }
}

#[test]
fn same_list_overlaps_resolve_latest_and_exclude_self_overwrites() {
    let writes = vec![
        (2usize, "w2", 100usize, 300usize, 1u64),
        (3usize, "w3", 200usize, 400usize, 2u64),
        (1usize, "self", 150usize, 250usize, 3u64),
    ];
    // Reader 1 sees w2 on [100, 150) (seq 1) and w3 on [250, 350) (seq 2),
    // skipping [150, 250) where reader 1 itself wrote newer output.
    let got = resolve_same_list_overlaps(1, 100, 350, &writes);
    assert_eq!(got, vec![("w2", 100, 150, 1), ("w3", 250, 350, 2)]);
    // Same shadow only -> empty.
    assert!(resolve_same_list_overlaps(2, 100, 200, &[(2, "w2", 100, 300, 1)]).is_empty());
    // Disjoint range -> empty.
    assert!(resolve_same_list_overlaps(1, 400, 500, &writes).is_empty());
}

#[test]
fn ring_state_wraps_and_reclaims_out_of_order_without_overlap() {
    let mut r = RingState::new(1024);
    let (o1, t1) = r.try_alloc(400).unwrap();
    let (o2, t2) = r.try_alloc(400).unwrap();
    assert_eq!((o1, o2), (0, 400));
    // Only 224 bytes remain at the tail, and 0 at front -> 300 refuses.
    assert!(r.try_alloc(300).is_none());
    // Release out-of-order (t2 first): tail stays at 0 until t1 frees.
    r.release(t2);
    assert!(r.try_alloc(300).is_none());
    // Now release t1 -> both reclaim and reset to 0.
    r.release(t1);
    let (o3, t3) = r.try_alloc(600).unwrap();
    assert_eq!(o3, 0);
    let (o4, t4) = r.try_alloc(300).unwrap();
    assert_eq!(o4, 600);
    r.release(t3);
    // Wraps to 0 (600 bytes free before tail=600).
    let (o5, t5) = r.try_alloc(500).unwrap();
    assert_eq!(o5, 0);
    // Must not overlap [600, 900).
    assert!(r.try_alloc(200).is_none());
    r.release(t4);
    r.release(t5);
    assert!(r.live.is_empty());
    assert_eq!((r.head, r.tail), (0, 0));
}

#[test]
fn prebatch_upload_writers_selects_only_upload_dsts_used_first_as_writer() {
    let uploads = [10usize, 20, 30, 40];
    let ops = [
        (10, 99), // 10 used first as writer -> flip
        (99, 20), // 20 used first as reader -> stays COPY_DEST
        (20, 88), // 20 later used as writer -> must NOT be pre-flipped before (99, 20)
        (30, 77), // 30 used first as writer -> flip
        (10, 66), // duplicate 10 -> deduplicated
    ];
    let flip = prebatch_upload_writers(|k| uploads.contains(&k), ops);
    assert_eq!(flip, vec![10, 30]);
}

#[test]
fn cross_buf_state_transitions_preserve_flush_and_war_semantics() {
    // 1. CopyDest -> CopySource flushes write to BUF_SYNC_ALL / COMMON once,
    //    then subsequent ComputeSrv read is hazard-free RAR (no barrier) and
    //    done issues combined COPY|COMPUTE WAR sync (BUF_SYNC_WRITERS / COMMON).
    let mut s = CrossBufState::CopyDest;
    assert_eq!(
        s.enter_copy_source(),
        Some((
            D3D12_BARRIER_SYNC_COPY,
            place::BUF_SYNC_ALL,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_ACCESS_COMMON,
        )),
    );
    assert_eq!(s, CrossBufState::CopySource);
    assert_eq!(s.enter_copy_source(), None);
    assert_eq!(s.enter_compute_srv(), None);
    assert_eq!(s, CrossBufState::CopySourceAndComputeSrv);
    assert_eq!(
        s.to_done(),
        (
            D3D12_BARRIER_SYNC(D3D12_BARRIER_SYNC_COPY.0 | D3D12_BARRIER_SYNC_COMPUTE_SHADING.0),
            place::BUF_SYNC_WRITERS,
            D3D12_BARRIER_ACCESS(D3D12_BARRIER_ACCESS_COPY_SOURCE.0 | D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0),
            D3D12_BARRIER_ACCESS_COMMON,
        ),
    );

    // 2. CopyDest -> ComputeSrv flushes write to BUF_SYNC_ALL / COMMON once;
    //    done issues compute WAR sync only.
    let mut s2 = CrossBufState::CopyDest;
    assert_eq!(
        s2.enter_compute_srv(),
        Some((
            D3D12_BARRIER_SYNC_COPY,
            place::BUF_SYNC_ALL,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_ACCESS_COMMON,
        )),
    );
    assert_eq!(s2, CrossBufState::ComputeSrv);
    assert_eq!(
        s2.to_done(),
        (
            D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            place::BUF_SYNC_WRITERS,
            D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
            D3D12_BARRIER_ACCESS_COMMON,
        ),
    );

    // 3. CopySource -> CopyDest emits copy-to-copy WAR; done flushes COPY_DEST.
    let mut s3 = CrossBufState::CopySource;
    assert_eq!(
        s3.enter_copy_dest(),
        Some((
            D3D12_BARRIER_SYNC_COPY,
            D3D12_BARRIER_SYNC_COPY,
            D3D12_BARRIER_ACCESS_COPY_SOURCE,
            D3D12_BARRIER_ACCESS_COPY_DEST,
        )),
    );
    assert_eq!(s3, CrossBufState::CopyDest);
    assert_eq!(
        s3.to_done(),
        (
            D3D12_BARRIER_SYNC_COPY,
            place::BUF_SYNC_ALL,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_ACCESS_COMMON,
        ),
    );
}

#[test]
fn slab_keep_target_preserves_hot_bar_and_sysram_slabs_under_policy() {
    // BAR VRAM slabs stay warm (2 slabs) even under host commit pressure,
    // and only drop to 0 when local VRAM usage becomes tight.
    assert_eq!(slab_keep_target(true, false, false, false, false), 2);
    assert_eq!(slab_keep_target(true, true, false, false, false), 2);
    assert_eq!(slab_keep_target(true, false, true, false, false), 0);
    assert_eq!(slab_keep_target(true, true, true, true, false), 0);

    // SysRAM slabs keep 2 warm on roomy hosts, 1 on small shared-budget hosts,
    // and release to 0 under critical host commit or BAR recovery promotion.
    assert_eq!(slab_keep_target(false, false, false, false, false), 2);
    assert_eq!(slab_keep_target(false, false, true, false, false), 2);
    assert_eq!(slab_keep_target(false, false, false, true, false), 1);
    assert_eq!(slab_keep_target(false, true, false, false, false), 0);
    assert_eq!(slab_keep_target(false, true, false, true, false), 0);
    // Promotion from SysRAM back to BAR drops idle SysRAM slabs to 0.
    assert_eq!(slab_keep_target(false, false, false, false, true), 0);
    assert_eq!(slab_keep_target(false, false, false, true, true), 0);
}

#[test]
fn bake_async_upload_and_queue_barrier_complete_cleanly_on_host() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let Some(h) = super::super::host() else {
        return;
    };
    let Ok(list) = h.new_list() else {
        return;
    };
    let ran = Arc::new(AtomicUsize::new(0));
    let on_sender = Arc::new(AtomicBool::new(false));
    {
        let ran = ran.clone();
        let on_sender = on_sender.clone();
        list.defer_host(move || {
            ran.fetch_add(1, Ordering::AcqRel);
            if std::thread::current().name() == Some("victory-send") {
                on_sender.store(true, Ordering::Release);
            }
        });
    }
    let before = super::super::flight::BAKE_FENCE_VAL.load(Ordering::Acquire);
    list.close();
    h.execute_bake_upload(&list);
    list.reset();
    assert_eq!(ran.load(Ordering::Acquire), 1, "bake Step::Host must execute before GPU submission");
    if super::super::split_send() && super::super::late() && super::super::flight::bake_async_submit() {
        assert!(
            on_sender.load(Ordering::Acquire),
            "bake Step::Host must run on victory-send without falling back to execute_sync_internal"
        );
        assert!(
            super::super::flight::BAKE_FENCE_VAL.load(Ordering::Acquire) > before,
            "execute_bake_upload must advance BAKE_FENCE_VAL on the non-blocking path"
        );
    }
    h.wait_bake_queue_barrier();
}

#[test]
fn pack_upload_batches_splits_at_slab_limit_and_keeps_single_batch_when_small() {
    assert_eq!(pack_upload_batches(&[], 32), Vec::<(usize, usize, usize)>::new());
    // Under limit: stays one single batch (zero extra overhead on the common path).
    assert_eq!(pack_upload_batches(&[10, 12, 8], 32), vec![(0, 3, 30)]);
    // Exceeds one 32-unit slab: cleanly splits into two ring-slab batches.
    assert_eq!(pack_upload_batches(&[16, 12, 10, 8], 32), vec![(0, 2, 28), (2, 4, 18)]);
    // Single item larger than slab_limit forms its own standalone batch without looping.
    assert_eq!(pack_upload_batches(&[4, 40, 5, 6], 32), vec![(0, 1, 4), (1, 2, 40), (2, 4, 11)]);
}

#[test]
fn bar_budget_percent_defaults_and_clamps_safely() {
    assert_eq!(super::super::send::parse_bar_budget_percent(None), 82);
    assert_eq!(super::super::send::parse_bar_budget_percent(Some("not-a-num")), 82);
    assert_eq!(super::super::send::parse_bar_budget_percent(Some("10")), 50);
    assert_eq!(super::super::send::parse_bar_budget_percent(Some("88")), 88);
    assert_eq!(super::super::send::parse_bar_budget_percent(Some("99")), 92);
}

#[test]
fn async_present_cap_bounds_fg_to_single_in_flight_present() {
    assert_eq!(super::super::flight::async_present_cap(true), 1);
    assert_eq!(super::super::flight::async_present_cap(false), 2);
}

#[test]
fn host_list_close_recovers_from_e_invalidarg_preserving_writes_on_host() {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

    let Some(h) = super::super::host() else {
        return;
    };
    let Ok(list) = h.new_list() else {
        return;
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 32,
        Height: 32,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let mut tex: Option<ID3D12Resource> = None;
    // SAFETY: valid Texture2D desc on live host device.
    unsafe {
        h.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut tex)
            .expect("create test texture");
    }
    let tex = tex.expect("texture");

    // Queue a CPU-side bottom-of-pipe write (simulating `write64` fence signal)
    // and intentionally poison the command list with an illegal write+read
    // state combination so retail `D3D12Core.dll` returns `E_INVALIDARG` on `Close()`.
    let mut signal_target: u64 = 0;
    list.defer_write(&raw mut signal_target as *mut u8, crate::queue::Written::Value(0x51A7_E000_C0DE_BEEFu64), 8);
    let invalid_state = D3D12_RESOURCE_STATE_RENDER_TARGET | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
    let bad = super::super::transition(&tex, invalid_state, D3D12_RESOURCE_STATE_COMMON);
    // SAFETY: deliberately recording an invalid transition to exercise `Close() -> E_INVALIDARG` recovery.
    unsafe {
        list.list.ResourceBarrier(&[bad]);
    }

    let before = super::super::list_ops::recovered_invalid_closes();
    list.close();
    let after = super::super::list_ops::recovered_invalid_closes();
    assert!(
        after > before,
        "HostList::close() must quarantine E_INVALIDARG without aborting (before={before} after={after})"
    );
    assert!(list.is_poisoned_close(), "quarantined list must be marked poisoned");
    assert!(list.deferred().copies.is_empty(), "quarantined list must clear deferred copies");
    assert_eq!(list.deferred().writes.len(), 1, "quarantined list must preserve bottom-of-pipe writes");

    // Execute the quarantined list on the real GPU queue: submission must omit
    // the dead COM command list, fire the preserved bottom-of-pipe write, and
    // leave the device and a subsequent fresh list 100% healthy.
    h.execute(&[&list]);
    drop(list);
    assert_eq!(signal_target, 0x51A7_E000_C0DE_BEEFu64, "bottom-of-pipe write must still fire after quarantine");
    let fresh = h.new_list().expect("fresh host list after quarantine");
    fresh.close();
    h.execute(&[&fresh]);
    fresh.reset();
    // SAFETY: plain device health query.
    unsafe { h.device.GetDeviceRemovedReason() }.expect("device must remain healthy after quarantine");
}

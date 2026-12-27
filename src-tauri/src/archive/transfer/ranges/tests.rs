use super::*;

const MIB: u64 = 1024 * KIB;
const BLOCK: u64 = 4 * MIB;
const QUARTER_MIB: u64 = MIB / 4;

fn start_next(schedule: &mut Schedule<'_>, limit: usize, now: Instant) -> u64 {
    let work = schedule.next(limit, now).unwrap();
    assert_eq!(work.donor, None);
    schedule.start(&work, now).unwrap();
    work.start
}

fn progress(part: &mut Part, n: u64, now: Instant, rate: u64) {
    part.cursor += n;
    part.last_write = Some(now);
    part.recent_rate = Some(rate);
}

#[test]
fn initial_parts_cover_the_asset_in_exactly_the_configured_number_of_ranges() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    for total in [MIB + 1, 16 * MIB, 200 * MIB + 15, u64::MAX] {
        for threads in 2..=crate::archive::MAX_SEGMENTS {
            let mut schedule = Schedule::for_threads(total, threads, &takeover_used);
            let mut cursor = 0;
            for _ in 0..threads {
                let work = schedule.next(threads as usize, now).unwrap();
                assert_eq!(work.start, cursor);
                assert!(work.end > work.start);
                assert_eq!(work.donor, None);
                cursor = work.end;
                schedule.start(&work, now).unwrap();
            }
            assert_eq!(cursor, total);
        }
    }
}

#[test]
fn untouched_work_has_priority_and_the_front_is_not_special() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(3 * BLOCK, BLOCK, &takeover_used);
    for _ in 0..2 {
        start_next(&mut schedule, 2, now);
    }
    progress(schedule.active.get_mut(&0).unwrap(), MIB, now, MIB);
    progress(
        schedule.active.get_mut(&BLOCK).unwrap(),
        MIB,
        now,
        QUARTER_MIB,
    );
    assert_eq!(start_next(&mut schedule, 3, now), 2 * BLOCK);
    let last = schedule.active.get_mut(&(2 * BLOCK)).unwrap();
    last.cursor = last.end;
    schedule.finish(2 * BLOCK, now + RATE_WINDOW);
    let helper = schedule.next(3, now + RATE_WINDOW).unwrap();
    assert_eq!(helper.donor, Some(BLOCK));
    assert_eq!(helper.start, BLOCK + MIB + 3 * MIB / 2);
    // A previous stalled connection takeover does not spend a split slot.
    takeover_used.store(true, Ordering::Relaxed);
    schedule.start(&helper, now + RATE_WINDOW).unwrap();
    assert_eq!(schedule.active[&BLOCK].end, helper.start);
}

#[test]
fn splits_equally_slow_tails_until_all_sixteen_slots_are_used() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(8 * BLOCK, BLOCK, &takeover_used);
    for i in 0..8 {
        let start = start_next(&mut schedule, 16, now);
        assert_eq!(start, i * BLOCK);
        progress(schedule.active.get_mut(&start).unwrap(), MIB, now, MIB);
    }
    for i in 0..8 {
        let work = schedule.next(16, now).unwrap();
        assert_eq!(work.donor, Some(i * BLOCK));
        assert_eq!(work.end - work.start, 3 * MIB / 2);
        schedule.start(&work, now).unwrap();
    }
    assert_eq!(schedule.active.len(), 16);
    assert!(schedule.next(16, now).is_none());
    assert!(!takeover_used.load(Ordering::Relaxed));
    assert_eq!(schedule.segments(now).len(), 16);
}

#[test]
fn keeps_splitting_a_slow_tail_until_only_32_kib_remains() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(9 * MIB, 9 * MIB, &takeover_used);
    let donor = start_next(&mut schedule, 16, now);
    progress(
        schedule.active.get_mut(&donor).unwrap(),
        MIB,
        now,
        QUARTER_MIB,
    );

    let mut donor_end = 9 * MIB;
    let mut remaining = 8 * MIB;
    while remaining > MIN_PART_SIZE {
        let helper_size = if remaining > 2 * MIN_PART_SIZE {
            remaining / 2
        } else {
            MIN_PART_SIZE
        };
        let work = schedule.next(16, now).unwrap();
        assert_eq!(work.donor, Some(donor));
        assert_eq!((work.start, work.end), (donor_end - helper_size, donor_end));
        schedule.start(&work, now).unwrap();
        donor_end -= helper_size;
        remaining -= helper_size;
    }

    assert_eq!(remaining, MIN_PART_SIZE);
    assert_eq!(
        schedule.active[&donor].end - schedule.active[&donor].cursor,
        MIN_PART_SIZE
    );
    assert!(schedule.next(16, now).is_none());
}

#[test]
fn splits_remaining_ranges_using_the_32_kib_takeover_floor() {
    let now = Instant::now();

    for (remaining, expected_helper) in [
        (50 * KIB, Some(32 * KIB)),
        (64 * KIB, Some(32 * KIB)),
        (96 * KIB, Some(48 * KIB)),
        (32 * KIB, None),
        (32 * KIB - 1, None),
    ] {
        let takeover_used = AtomicBool::new(false);
        let total = 2 * remaining;
        let mut schedule = Schedule::new(total, total, &takeover_used);
        let donor = start_next(&mut schedule, 2, now);
        progress(
            schedule.active.get_mut(&donor).unwrap(),
            remaining,
            now,
            KIB,
        );

        match (expected_helper, schedule.next(2, now)) {
            (Some(helper_size), Some(work)) => {
                assert_eq!(work.donor, Some(donor));
                assert_eq!((work.start, work.end), (total - helper_size, total));
                assert_eq!(work.end - work.start, helper_size);
            }
            (None, None) => {}
            (expected, actual) => panic!("expected helper {expected:?}, got {actual:?}"),
        }
    }
}

#[test]
fn a_completed_helper_frees_a_slot_to_split_the_slow_tail_again() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 2, now);
    let peer = start_next(&mut schedule, 2, now);
    progress(
        schedule.active.get_mut(&donor).unwrap(),
        MIB,
        now,
        QUARTER_MIB,
    );
    schedule.active.get_mut(&peer).unwrap().cursor = 2 * BLOCK;
    schedule.finish(peer, now + RATE_WINDOW);

    let first = schedule.next(2, now + RATE_WINDOW).unwrap();
    assert_eq!(first.donor, Some(donor));
    schedule.start(&first, now + RATE_WINDOW).unwrap();
    let first_helper = schedule.active.get_mut(&first.start).unwrap();
    first_helper.cursor = first_helper.end;
    schedule.finish(first.start, now + 2 * RATE_WINDOW);

    let second = schedule.next(2, now + 2 * RATE_WINDOW).unwrap();
    assert_eq!(second.donor, Some(donor));
    assert!(second.start > schedule.active[&donor].cursor);
    assert_eq!(schedule.active.len(), 1);
    schedule.start(&second, now + 2 * RATE_WINDOW).unwrap();
    assert_eq!(schedule.active.len(), 2);
}

#[test]
fn stalls_take_over_from_the_cursor_without_another_proactive_request() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 2, now);
    let peer = start_next(&mut schedule, 2, now);
    let (stop, mut stopped) = oneshot::channel();
    let part = schedule.active.get_mut(&donor).unwrap();
    part._stop = Some(stop);
    progress(part, BLOCK - QUARTER_MIB, now, 0);
    schedule.active.get_mut(&peer).unwrap().cursor = 2 * BLOCK;
    schedule.finish(peer, now + RATE_WINDOW);
    assert!(schedule.next(2, now + RATE_WINDOW).is_none());

    let later = now + STALLED;
    let work = schedule.next(2, later).unwrap();
    assert_eq!(work.donor, Some(donor));
    assert_eq!((work.start, work.end), (BLOCK - QUARTER_MIB, BLOCK));
    let part = schedule.start(&work, later).unwrap();
    assert!(part.single_owner);
    assert_eq!(part.retries, 1);
    assert!(matches!(
        stopped.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    assert!(schedule.next(2, later + ZERO_PROGRESS_RETRY).is_none());
    let part = schedule.active.get_mut(&work.start).unwrap();
    assert!(part.retry(later + ZERO_PROGRESS_RETRY));
    assert_eq!(part.attempt_start, work.start);
    part.cursor = part.end;
    schedule.finish(work.start, later + ZERO_PROGRESS_RETRY);
    let segments = schedule.segments(later + ZERO_PROGRESS_RETRY);
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].downloaded, 2 * BLOCK);
}

#[test]
fn stalled_handoff_leaves_a_suffix_smaller_than_32_kib_to_the_donor() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 2, now);
    let peer = start_next(&mut schedule, 2, now);
    progress(
        schedule.active.get_mut(&donor).unwrap(),
        BLOCK - (MIN_TAKEOVER_SIZE - 1),
        now,
        MIB,
    );
    schedule.active.get_mut(&peer).unwrap().cursor = 2 * BLOCK;
    schedule.finish(peer, now + RATE_WINDOW);

    assert!(schedule.next(2, now + STALLED).is_none());
}

#[test]
fn stalled_handoff_takes_over_exactly_32_kib() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 2, now);
    let peer = start_next(&mut schedule, 2, now);
    progress(
        schedule.active.get_mut(&donor).unwrap(),
        BLOCK - MIN_TAKEOVER_SIZE,
        now,
        0,
    );
    schedule.active.get_mut(&peer).unwrap().cursor = 2 * BLOCK;
    schedule.finish(peer, now + RATE_WINDOW);

    let work = schedule.next(2, now + STALLED).unwrap();
    assert_eq!(work.donor, Some(donor));
    assert_eq!((work.start, work.end), (BLOCK - MIN_TAKEOVER_SIZE, BLOCK));
}

#[test]
fn stalled_handoff_waits_five_seconds_even_after_a_zero_rate_sample() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 2, now);
    let peer = start_next(&mut schedule, 2, now);
    progress(
        schedule.active.get_mut(&donor).unwrap(),
        BLOCK - MIN_TAKEOVER_SIZE,
        now,
        0,
    );
    schedule.active.get_mut(&peer).unwrap().cursor = 2 * BLOCK;
    schedule.finish(peer, now + RATE_WINDOW);

    assert!(schedule.next(2, now + Duration::from_secs(1)).is_none());
    let work = schedule.next(2, now + STALLED).unwrap();
    assert_eq!(work.donor, Some(donor));
    assert_eq!(work.start, BLOCK - MIN_TAKEOVER_SIZE);
}

#[test]
fn retry_limit_is_per_part_even_when_each_attempt_makes_progress() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK, &takeover_used);
    for _ in 0..2 {
        start_next(&mut schedule, 2, now);
    }
    let first = schedule.active.get_mut(&0).unwrap();
    for attempt in 1..=MAX_PART_RETRIES {
        progress(first, QUARTER_MIB, now, MIB);
        assert!(first.retry(now));
        assert_eq!(first.attempt_start, u64::from(attempt) * QUARTER_MIB);
    }
    assert!(!first.retry(now));
    assert!(schedule.active.get_mut(&BLOCK).unwrap().retry(now));
    assert_eq!(MAX_PART_RETRIES, 10);
    assert_eq!(schedule.segments(now)[0].downloaded, 10 * QUARTER_MIB);
}

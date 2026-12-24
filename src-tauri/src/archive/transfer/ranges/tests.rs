use super::*;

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
fn initial_parts_fit_one_round_without_tiny_remainders() {
    assert_eq!(initial_block_size(200 * MIB, 8), 25 * MIB);
    assert_eq!(initial_block_size(16 * MIB, 8), BLOCK);
    assert_eq!(initial_block_size(200 * MIB + 15, 8), 25 * MIB + 2);
    assert_eq!(initial_block_size(BLOCK + 1, 8), BLOCK + 1);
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
fn splits_the_same_slow_tail_repeatedly_down_to_one_mib() {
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
    for half in [4 * MIB, 2 * MIB, MIB] {
        let work = schedule.next(16, now).unwrap();
        assert_eq!(work.donor, Some(donor));
        assert_eq!((work.start, work.end), (MIB + half, MIB + 2 * half));
        schedule.start(&work, now).unwrap();
    }
    assert_eq!(
        schedule.active[&donor].end - schedule.active[&donor].cursor,
        MIB
    );
    assert!(schedule.next(16, now).is_none());
}

#[test]
fn does_not_split_a_quickly_finishing_range() {
    let now = Instant::now();
    let takeover_used = AtomicBool::new(false);
    let mut schedule = Schedule::new(BLOCK, BLOCK, &takeover_used);
    let donor = start_next(&mut schedule, 16, now);
    progress(schedule.active.get_mut(&donor).unwrap(), MIB, now, 8 * MIB);
    assert!(schedule.next(16, now).is_none());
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
    progress(part, BLOCK - QUARTER_MIB, now, MIB);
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

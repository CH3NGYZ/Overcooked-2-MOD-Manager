use super::*;

const BLOCK: u64 = 4 * MIB;
const QUARTER_MIB: u64 = MIB / 4;

#[test]
fn initial_blocks_use_half_the_asset_spread_across_configured_threads() {
    assert_eq!(initial_block_size(200 * MIB, 8), 12 * MIB + MIB / 2);
    assert_eq!(initial_block_size(16 * MIB, 8), BLOCK);
    assert_eq!(initial_block_size(200 * MIB + 15, 8), 12 * MIB + MIB / 2);
    let mut short = Schedule::new(MIB + 1, initial_block_size(MIB + 1, 8));
    let only = short.next(8, Instant::now()).unwrap();
    short.start(&only, Instant::now());
    assert_eq!((only.start, only.end), (0, MIB + 1));
    assert!(short.next(8, Instant::now()).is_none());
}

#[test]
fn idle_slot_splits_the_earliest_progressed_gap_before_larger_gaps_and_untouched_blocks() {
    let now = Instant::now();
    let mut schedule = Schedule::new(3 * BLOCK, BLOCK);
    for _ in 0..2 {
        let work = schedule.next(2, now).unwrap();
        schedule.start(&work, now);
    }
    for (part, cursor) in schedule.active.values_mut().zip([MIB, QUARTER_MIB]) {
        part.cursor += cursor;
        part.last_write = Some(now);
    }
    assert!(schedule.next(2, now).is_none());

    // The first 4 MiB block has written 1 MiB: the helper gets its last 1.5 MiB.
    let later = now;
    let helper = schedule.next(3, later).unwrap();
    assert_eq!(
        helper,
        Assignment {
            start: 2 * MIB + MIB / 2,
            end: BLOCK,
            donor: Some(0),
        }
    );
    schedule.start(&helper, later);
    assert_eq!(schedule.active[&0].end, helper.start);
    assert!(schedule.next(3, later).is_none());

    for start in [helper.start, 0, BLOCK] {
        let part = schedule.active.get_mut(&start).unwrap();
        part.cursor = part.end;
        schedule.finish(start, later);
    }
    let queued = schedule.next(3, later).unwrap();
    assert_eq!(queued.start, 2 * BLOCK);
    let part = schedule.start(&queued, later);
    part.cursor = part.end;
    schedule.finish(queued.start, later);
    let segments = schedule.segments(later);
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].downloaded, 3 * BLOCK);
    assert!(!segments[0].active);
}

#[test]
fn at_least_one_mib_per_half_and_short_unwritten_tails_only_replace_when_slow() {
    let now = Instant::now();
    let mut part = Part::new(0, BLOCK, now);
    assert_eq!(part.handoff_start(now + STALLED, BLOCK), None);
    part.last_write = Some(now);
    part.cursor = BLOCK - 2 * MIB;
    assert_eq!(part.handoff_start(now, BLOCK), Some(BLOCK - MIB));
    part.cursor += 1;
    assert_eq!(part.handoff_start(now, BLOCK), None);
    assert_eq!(part.handoff_start(now + STALLED, BLOCK), Some(part.cursor));
    part.cursor = BLOCK - 1;
    assert_eq!(part.handoff_start(now + STALLED, BLOCK), Some(BLOCK - 1));
    part.cursor = BLOCK;
    assert_eq!(part.handoff_start(now + STALLED, BLOCK), None);
}

#[test]
fn takes_over_the_small_final_tail_without_leaving_the_old_request_active() {
    let now = Instant::now();
    let mut schedule = Schedule::new(MIB, BLOCK);
    let work = schedule.next(2, now).unwrap();
    let part = schedule.start(&work, now);
    let (stop, mut stopped) = oneshot::channel();
    part._stop = Some(stop);
    part.cursor = QUARTER_MIB;
    part.last_write = Some(now);

    let later = now + STALLED;
    let helper = schedule.next(2, later).unwrap();
    assert_eq!(helper.start, QUARTER_MIB);
    assert_eq!(helper.end, MIB);
    assert_eq!(helper.donor, Some(0));
    schedule.start(&helper, later);
    assert!(matches!(
        stopped.try_recv(),
        Err(oneshot::error::TryRecvError::Closed)
    ));
    let segments = schedule.segments(later);
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].downloaded, helper.start);
    assert!(!segments[0].active);
    assert!(segments[1].active);

    let replacement = schedule.active.get_mut(&helper.start).unwrap();
    replacement.cursor += QUARTER_MIB;
    replacement.last_write = Some(later);
    assert!(
        schedule
            .next(2, later + ZERO_PROGRESS_RETRY - TICK)
            .is_none()
    );
    let retry_time = later + ZERO_PROGRESS_RETRY;
    let retry = schedule.next(2, retry_time).unwrap();
    assert_eq!(
        (retry.start, retry.end, retry.donor),
        (MIB / 2, MIB, Some(helper.start))
    );
    schedule.start(&retry, retry_time).cursor = retry.end;
    schedule.finish(retry.start, retry_time);
    assert_eq!(schedule.segments(retry_time).len(), 1);
}

#[test]
fn retry_limit_is_per_part_and_keeps_the_written_prefix() {
    let now = Instant::now();
    let mut schedule = Schedule::new(2 * BLOCK, BLOCK);
    for _ in 0..2 {
        let work = schedule.next(2, now).unwrap();
        schedule.start(&work, now);
    }
    for part in schedule.active.values_mut() {
        part.cursor += QUARTER_MIB;
        part.last_write = Some(now);
    }
    let later = now + ZERO_PROGRESS_RETRY;
    let first = schedule.active.get_mut(&0).unwrap();
    for _ in 0..MAX_ZERO_PROGRESS_RETRIES {
        assert!(first.retry(later));
        assert_eq!(first.attempt_start, QUARTER_MIB);
    }
    assert!(!first.retry(later));
    assert!(schedule.active.get_mut(&BLOCK).unwrap().retry(later));
    let segments = schedule.segments(later);
    assert_eq!(segments.len(), 2);
    assert!(
        segments
            .iter()
            .all(|part| part.active && part.downloaded == QUARTER_MIB)
    );
}

//! The ring's real code over a real region (no model of it): every size and kind round-trips; a stress across the
//! counters' wrap with each wait path forced (spin only, futex only, mixed) and every wait under a 1 s deadline, so a
//! lost wake-up fails it; and the host's rules (the crate doc) against a HOSTILE child: each counter and slot-head cell
//! corrupted alone at every edge value, a hostile thread rewriting the region at random while the host reads and
//! writes, a child that moves the host's counters, never reads, or wakes the host for nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::layout::{
    FROM_CHILD_HEAD, FROM_CHILD_SLOTS, FROM_CHILD_TAIL, FROM_CHILD_WAIT, SLOT_CELLS, SLOT_COUNT,
    SLOT_HEAD_CELLS, SLOT_PAYLOAD, SPURIOUS_WAKES_MAX, TO_CHILD_SLOTS, TO_CHILD_TAIL,
    TO_CHILD_WAIT,
};
use crate::{
    Recv, RingShmChild, RingShmFault, RingShmHost, RingShmReader, RingShmWake, RingShmWriter,
    SlotKind, Wait,
};

/// A start just under the wrap: every test that passes a few slots crosses `u32::MAX`.
const NEAR_WRAP: u32 = u32::MAX - 5;

/// One region's handles: the host's three, the child's two, and a second view of the same memory, the hostile child's.
struct Ends {
    to_child: RingShmWriter,
    from_child: RingShmReader,
    wake: RingShmWake,
    child_in: RingShmReader,
    child_out: RingShmWriter,
    hostile: RingShmChild,
}

fn ends(start: u32) -> Ends {
    let host = RingShmHost::create_at(start).expect("a region");
    let child = RingShmChild::attach(host.file()).expect("the child attaches");
    let hostile = RingShmChild::attach(host.file()).expect("a second view of it");
    let (to_child, from_child, wake) = host.split();
    let (child_in, child_out) = child.split();
    Ends { to_child, from_child, wake, child_in, child_out, hostile }
}

/// A wait that spins 20 µs and gives up after `ms`.
fn within(ms: u64) -> Wait {
    Wait {
        spin: Duration::from_micros(20),
        deadline: Some(Instant::now() + Duration::from_millis(ms)),
    }
}

/// A buffer as the callers make it: room for one slot's payload, so a read never grows it.
fn buffer() -> Vec<u8> {
    Vec::with_capacity(SLOT_PAYLOAD)
}

/// Message `i` of a stream: a length and bytes drawn from `i` (three in four short, one in four up to a whole slot).
fn message(i: u32) -> Vec<u8> {
    let mut x = u64::from(i).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let len =
        if next() % 4 == 0 { next() as usize % (SLOT_PAYLOAD + 1) } else { next() as usize % 512 };
    (0..len).map(|_| next() as u8).collect()
}

/// Every payload length (the word edges, a whole slot) and every kind crosses both rings whole, across the wrap; the
/// reader's buffer never grows; a payload over a slot, or one on a kind that carries none, is refused, sticky.
#[test]
fn every_size_and_kind_round_trips_across_the_wrap() {
    let mut e = ends(NEAR_WRAP);
    let mut buf = buffer();
    let room = buf.capacity();
    for len in [0, 1, 2, 3, 4, 5, 63, 64, 65, 4095, SLOT_PAYLOAD - 1, SLOT_PAYLOAD] {
        let payload: Vec<u8> = (0..len).map(|i| (i * 7 + len) as u8).collect();
        e.to_child.send(SlotKind::Message, &payload).expect("to the child");
        assert_eq!(e.child_in.recv(&mut buf, &within(1000)), Ok(Recv::Message), "{len}");
        assert_eq!(buf, payload, "{len} to the child");
        e.child_out.send(SlotKind::Message, &payload).expect("to the host");
        assert_eq!(e.from_child.recv(&mut buf, &within(1000)), Ok(Recv::Message), "{len}");
        assert_eq!(buf, payload, "{len} to the host");
    }
    assert_eq!(buf.capacity(), room, "a read never grew the buffer");
    for (kind, recv) in [(SlotKind::OnSocket, Recv::OnSocket), (SlotKind::Close, Recv::Close)] {
        e.child_out.send(kind, &[]).expect("a bare kind");
        assert_eq!(e.from_child.recv(&mut buf, &within(1000)), Ok(recv));
        assert!(buf.is_empty());
    }
    let over = vec![0; SLOT_PAYLOAD + 1];
    assert_eq!(e.to_child.send(SlotKind::Message, &over), Err(RingShmFault::Len(16_321)));
    assert_eq!(e.to_child.send(SlotKind::Message, b"x"), Err(RingShmFault::Len(16_321)), "sticky");
    assert_eq!(e.child_out.send(SlotKind::Close, b"x"), Err(RingShmFault::Len(1)));
}

/// A wait with nothing published ends at its deadline; a poke from another thread ends a sleeping wait at once; a slot
/// published before a poke is taken first.
#[test]
fn a_wait_ends_at_its_deadline_or_at_a_poke() {
    let mut e = ends(0);
    let mut buf = buffer();
    let t = Instant::now();
    assert_eq!(e.from_child.recv(&mut buf, &within(50)), Ok(Recv::Timeout));
    let took = t.elapsed();
    assert!(took >= Duration::from_millis(50) && took < Duration::from_millis(550), "{took:?}");
    let wake = e.wake.clone();
    let poker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        wake.wake();
    });
    let t = Instant::now();
    let asleep = Wait { spin: Duration::ZERO, deadline: Some(t + Duration::from_secs(5)) };
    assert_eq!(e.from_child.recv(&mut buf, &asleep), Ok(Recv::Poked));
    assert!(t.elapsed() < Duration::from_secs(2), "woken, not timed out: {:?}", t.elapsed());
    poker.join().expect("the poker");
    e.child_out.send(SlotKind::Message, b"first").expect("send");
    e.wake.wake();
    assert_eq!(e.from_child.recv(&mut buf, &within(1000)), Ok(Recv::Message));
    assert_eq!(buf, b"first");
    assert_eq!(e.from_child.recv(&mut buf, &within(1000)), Ok(Recv::Poked));
    assert!(!e.from_child.pending());
}

/// The stress: the host streams `n` messages to a child thread, at most four ahead of the child's acknowledgements on the
/// other ring, across the wrap, every wait under a 1 s deadline (a timeout is a lost wake-up and fails), each message
/// compared whole. `spin` forces the wait path: a long spin never sleeps, none always does.
fn stress(spin: Duration, n: u32) {
    const AHEAD: u32 = 4;
    let Ends { mut to_child, mut from_child, mut child_in, mut child_out, .. } = ends(NEAR_WRAP);
    let wait = move || Wait { spin, deadline: Some(Instant::now() + Duration::from_secs(1)) };
    let child = std::thread::spawn(move || {
        let mut buf = buffer();
        for i in 0..n {
            assert_eq!(child_in.recv(&mut buf, &wait()), Ok(Recv::Message), "message {i}");
            assert_eq!(buf, message(i), "message {i}");
            child_out.send(SlotKind::Message, &i.to_le_bytes()).expect("the acknowledgement");
        }
    });
    let mut buf = buffer();
    let mut acked = 0;
    for i in 0..n {
        while i - acked >= AHEAD {
            assert_eq!(from_child.recv(&mut buf, &wait()), Ok(Recv::Message), "ack {acked}");
            assert_eq!(buf, acked.to_le_bytes(), "ack {acked}");
            acked += 1;
        }
        to_child.send(SlotKind::Message, &message(i)).expect("room: at most four ahead");
    }
    while acked < n {
        assert_eq!(from_child.recv(&mut buf, &wait()), Ok(Recv::Message), "ack {acked}");
        acked += 1;
    }
    child.join().expect("the child's checks");
}

#[test]
fn the_stress_holds_spinning_only() {
    stress(Duration::from_secs(1), 20_000);
}

#[test]
fn the_stress_holds_sleeping_only() {
    stress(Duration::ZERO, 20_000);
}

#[test]
fn the_stress_holds_mixed() {
    stress(Duration::from_micros(2), 20_000);
}

/// The host reads ONE honest message after a hostile child set `cell` to `value`: its outcome (and the payload), with the
/// host's invariants checked on the way: a read ends by its deadline, a payload fits a slot, a fault is sticky.
fn after_corrupting(cell: usize, value: u32) -> (Result<Recv, RingShmFault>, Vec<u8>) {
    let mut e = ends(NEAR_WRAP);
    e.child_out.send(SlotKind::Message, b"hello, host").expect("the honest send");
    e.hostile.raw_cells()[cell].store(value, Ordering::Relaxed);
    let mut buf = buffer();
    let t = Instant::now();
    let got = e.from_child.recv(&mut buf, &within(20));
    assert!(t.elapsed() < Duration::from_millis(500), "cell {cell} = {value}: {:?}", t.elapsed());
    match &got {
        Ok(Recv::Message) => assert!(buf.len() <= SLOT_PAYLOAD),
        Ok(Recv::OnSocket | Recv::Close) => assert!(buf.is_empty()),
        Ok(Recv::Timeout) => {}
        Ok(Recv::Poked) => panic!("nothing poked"),
        Err(fault) => {
            let again = e.from_child.recv(&mut buf, &within(1));
            assert_eq!(again, Err(fault.clone()), "cell {cell} = {value}: sticky");
        }
    }
    (got, buf)
}

/// **Each counter and slot-head cell of the from-child ring, corrupted ALONE at every edge value**, after one honest
/// message: never a panic, every read ends, a fault sticks, and each refusal is the named one: a head out of its window
/// (`Counter`), a slot not at its position (`Seq`), an unknown kind (`Kind`), a length over the slot or on a bare kind
/// (`Len`). What the host owns (its tail) the child cannot move: the host never reads it back.
#[test]
fn each_counter_and_slot_head_cell_corrupted_alone_is_refused_or_harmless() {
    let base = NEAR_WRAP;
    // the honest message's slot: its position's low bits
    let slot = FROM_CHILD_SLOTS + (base as usize % SLOT_COUNT) * SLOT_CELLS;
    let edges = [
        0,
        1,
        2,
        3,
        4,
        11,
        12,
        SLOT_PAYLOAD as u32 - 1,
        SLOT_PAYLOAD as u32,
        SLOT_PAYLOAD as u32 + 1,
        u32::MAX,
        base.wrapping_sub(1),
        base,
        base.wrapping_add(1),
        base.wrapping_add(2),
        base.wrapping_add(SLOT_COUNT as u32),
        base.wrapping_add(SLOT_COUNT as u32 + 1),
    ];
    let cells = [
        FROM_CHILD_HEAD,
        FROM_CHILD_TAIL,
        FROM_CHILD_WAIT,
        slot,
        slot + 1,
        slot + 2,
        slot + 3,
        slot + SLOT_HEAD_CELLS,
    ];
    for cell in cells {
        for value in edges {
            // the invariants are checked inside; the outcome of each edge is the next lines' to name
            let _ = after_corrupting(cell, value);
        }
    }
    let counter = |seen| -> Result<Recv, RingShmFault> {
        Err(RingShmFault::Counter { what: "head", seen, held: base })
    };
    assert_eq!(after_corrupting(FROM_CHILD_HEAD, base).0, Ok(Recv::Timeout), "nothing published");
    assert_eq!(after_corrupting(FROM_CHILD_HEAD, base.wrapping_add(8)).0, Ok(Recv::Message));
    let nine = base.wrapping_add(9);
    assert_eq!(after_corrupting(FROM_CHILD_HEAD, nine).0, counter(nine), "past the window");
    let back = base.wrapping_sub(1);
    assert_eq!(after_corrupting(FROM_CHILD_HEAD, back).0, counter(back), "behind the tail");
    let (got, buf) = after_corrupting(FROM_CHILD_TAIL, 3);
    assert_eq!(
        (got, buf.as_slice()),
        (Ok(Recv::Message), &b"hello, host"[..]),
        "the host's own tail"
    );
    assert_eq!(after_corrupting(slot, 7).0, Err(RingShmFault::Seq { seen: 7, held: base }));
    assert_eq!(after_corrupting(slot + 1, 16_321).0, Err(RingShmFault::Len(16_321)));
    let (got, buf) = after_corrupting(slot + 1, 3);
    assert_eq!(
        (got, buf.as_slice()),
        (Ok(Recv::Message), &b"hel"[..]),
        "a shorter length is a shorter message"
    );
    assert_eq!(after_corrupting(slot + 2, 0).0, Err(RingShmFault::Kind(0)));
    assert_eq!(after_corrupting(slot + 2, 4).0, Err(RingShmFault::Kind(4)));
    assert_eq!(
        after_corrupting(slot + 2, 3).0,
        Err(RingShmFault::Len(11)),
        "a close carries no bytes"
    );
}

/// The host's WRITER against a child that moves the to-child tail out of its bounds (backwards, or past what the host
/// published) or never reads: each a fault, sticky, never a slot written past the child's.
#[test]
fn a_child_moving_the_hosts_window_or_reading_nothing_is_refused() {
    let base = NEAR_WRAP;
    let mut e = ends(base);
    let mut buf = buffer();
    e.to_child.send(SlotKind::Message, b"one").expect("send");
    assert_eq!(e.child_in.recv(&mut buf, &within(1000)), Ok(Recv::Message));
    e.to_child.send(SlotKind::Message, b"two").expect("the tail moved forward by one");
    e.hostile.raw_cells()[TO_CHILD_TAIL].store(base, Ordering::Relaxed);
    let backwards = e.to_child.send(SlotKind::Message, b"three");
    assert_eq!(
        backwards,
        Err(RingShmFault::Counter { what: "tail", seen: base, held: base.wrapping_add(1) })
    );
    assert_eq!(e.to_child.send(SlotKind::Message, b"four"), backwards, "sticky");

    let mut e = ends(base);
    e.to_child.send(SlotKind::Message, b"one").expect("send");
    e.hostile.raw_cells()[TO_CHILD_TAIL].store(base.wrapping_add(5), Ordering::Relaxed);
    let past = e.to_child.send(SlotKind::Message, b"two");
    assert_eq!(
        past,
        Err(RingShmFault::Counter { what: "tail", seen: base.wrapping_add(5), held: base })
    );

    let mut e = ends(base);
    for i in 0..SLOT_COUNT {
        e.to_child.send(SlotKind::Message, &[i as u8]).expect("room");
    }
    assert_eq!(e.to_child.send(SlotKind::Message, b"one too many"), Err(RingShmFault::Full));
}

/// A child that wakes the host for nothing (clears its futex word and wakes it, over and over) ends the host's wait as
/// [`RingShmFault::Spurious`] after [`SPURIOUS_WAKES_MAX`] such wake-ups, long before its deadline.
#[test]
fn a_child_waking_the_host_for_nothing_is_refused_at_the_cap() {
    let mut e = ends(0);
    let stop = Arc::new(AtomicBool::new(false));
    let (hostile, stopping) = (e.hostile, Arc::clone(&stop));
    let waker = std::thread::spawn(move || {
        let word: &AtomicU32 = &hostile.raw_cells()[FROM_CHILD_WAIT];
        while !stopping.load(Ordering::Relaxed) {
            word.store(0, Ordering::Relaxed);
            let _ = rustix::thread::futex::wake(word, rustix::thread::futex::Flags::empty(), 1);
        }
    });
    let mut buf = buffer();
    let t = Instant::now();
    let asleep = Wait { spin: Duration::ZERO, deadline: Some(t + Duration::from_secs(10)) };
    let got = e.from_child.recv(&mut buf, &asleep);
    stop.store(true, Ordering::Relaxed);
    waker.join().expect("the hostile waker");
    assert_eq!(got, Err(RingShmFault::Spurious(SPURIOUS_WAKES_MAX + 1)));
    assert!(t.elapsed() < Duration::from_secs(5), "refused at the cap, not the deadline");
}

/// **A hostile thread rewriting the region at random** (both rings' counters, futex words and every slot's head, values
/// near the honest ones and anywhere) while an honest child sends and the host reads and writes: the host never panics,
/// every read ends by its deadline (plus scheduling slack), a payload fits a slot, and a fault sticks on both halves.
#[test]
fn a_hostile_child_rewriting_the_region_never_breaks_the_hosts_rules() {
    for seed in 1..=24_u64 {
        let Ends { mut to_child, mut from_child, child_out, hostile, .. } = ends(NEAR_WRAP);
        let stop = Arc::new(AtomicBool::new(false));
        let honest = {
            let (stop, mut child_out) = (Arc::clone(&stop), child_out);
            std::thread::spawn(move || {
                let mut i = 0;
                while !stop.load(Ordering::Relaxed)
                    && child_out.send(SlotKind::Message, &message(i)).is_ok()
                {
                    i += 1;
                    std::thread::yield_now();
                }
            })
        };
        let rewriter = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut x = seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1;
                let mut next = move || {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x
                };
                let mut writes = 0_u32;
                while !stop.load(Ordering::Relaxed) && writes < 20_000 {
                    let pick = next() as usize;
                    let slot_head = |ring: usize| {
                        ring + (pick >> 8) % SLOT_COUNT * SLOT_CELLS + (pick >> 4) % 4
                    };
                    let cell = match pick % 8 {
                        0 => FROM_CHILD_HEAD,
                        1 => FROM_CHILD_WAIT,
                        2 => TO_CHILD_TAIL,
                        3 => TO_CHILD_WAIT,
                        4 => slot_head(TO_CHILD_SLOTS),
                        _ => slot_head(FROM_CHILD_SLOTS),
                    };
                    let near = NEAR_WRAP.wrapping_add((next() % 24) as u32).wrapping_sub(8);
                    let value = if next() % 2 == 0 { near } else { next() as u32 };
                    hostile.raw_cells()[cell].store(value, Ordering::Relaxed);
                    writes += 1;
                    if writes.is_multiple_of(64) {
                        std::thread::sleep(Duration::from_micros(50));
                    }
                }
            })
        };
        let mut buf = buffer();
        let (mut read_fault, mut write_fault) = (None, None);
        for i in 0..2_000_u32 {
            if read_fault.is_none() {
                let t = Instant::now();
                match from_child.recv(&mut buf, &within(2)) {
                    Ok(Recv::Message) => assert!(buf.len() <= SLOT_PAYLOAD),
                    Ok(Recv::OnSocket | Recv::Close) => assert!(buf.is_empty()),
                    Ok(Recv::Timeout | Recv::Poked) => {}
                    Err(fault) => read_fault = Some(fault),
                }
                assert!(
                    t.elapsed() < Duration::from_millis(300),
                    "seed {seed}: a read held {:?}",
                    t.elapsed()
                );
            } else {
                assert_eq!(
                    from_child.recv(&mut buf, &within(1)).err(),
                    read_fault,
                    "seed {seed}: sticky"
                );
            }
            match (&write_fault, to_child.send(SlotKind::Message, &message(i))) {
                (None, Err(fault)) => write_fault = Some(fault),
                (Some(held), sent) => {
                    assert_eq!(sent.err().as_ref(), Some(held), "seed {seed}: sticky")
                }
                (None, Ok(())) => {}
            }
        }
        stop.store(true, Ordering::Relaxed);
        honest.join().expect("the honest child");
        rewriter.join().expect("the rewriter");
    }
}

//! [`Signal`]'s byte law: each signal's number, both ways, and a byte no signal has.

use super::Signal;

#[test]
fn a_signal_is_its_byte_both_ways() {
    let law = [(Signal::Hold, 0), (Signal::Long, 1), (Signal::Short, 2), (Signal::Close, 3)];
    for (signal, byte) in law {
        assert_eq!(signal.byte(), byte);
        assert_eq!(Signal::from_byte(byte).map(Signal::byte), Some(byte));
    }
    assert!(
        (4..=u8::MAX).all(|byte| Signal::from_byte(byte).is_none()),
        "a byte no signal has is none, never a guess"
    );
}

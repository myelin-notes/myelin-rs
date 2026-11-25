use super::*;

#[test]
fn replays_latest_to_late_subscriber() {
    let phases = Subscriber::<u8>::replaying();
    phases.emit(1);
    phases.emit(2);
    let mut rx = phases.subscribe();
    phases.emit(3);
    assert_eq!(rx.try_recv().ok(), Some(2));
    assert_eq!(rx.try_recv().ok(), Some(3));
}

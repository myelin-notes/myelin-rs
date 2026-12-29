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

#[test]
fn sends_to_every_subscriber_until_its_receiver_drops() {
    let samples = Subscriber::<u8>::new();
    let (mut first, second) = (samples.subscribe(), samples.subscribe());
    let mut third = samples.subscribe();
    drop(second);
    samples.emit(1);
    assert_eq!(first.try_recv().ok(), Some(1));
    assert_eq!(third.try_recv().ok(), Some(1));
    assert_eq!(samples.tx.lock().unwrap().len(), 2);
}

use myelin_core::synth::generate;

#[test]
fn deterministic() {
    let run = || {
        let (mut n, mut sum) = (0, 0.0f64);
        generate(0, 600, |pts, _| {
            n += 1;
            sum += pts.iter().map(|p| (p[0] + p[1]) as f64).sum::<f64>();
        });
        (n, sum)
    };
    assert_eq!(run(), run());
    assert_eq!(run().0, 600);
}

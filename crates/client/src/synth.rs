//! Deterministic handwriting-like strokes for the stress test.

use crate::ink::{P3, radius};

const COLS: u32 = 8;
const PAGE: [f32; 2] = [1000.0, 1400.0];
const GAP: f32 = 100.0;
const STROKES_PER_PAGE: u32 = 250;
const WIDTHS: [f32; 6] = [1.0, 2.0, 3.0, 4.0, 6.0, 8.0];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn int(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next() % (hi - lo + 1) as u64) as u32
    }
}

/// Generates `n` strokes starting at global stroke index `first`, calling `sink(points, colour)`;
/// `points` is a reused buffer. Strokes fill pages left to right, top to bottom, forever.
pub fn generate(first: u32, n: u32, mut sink: impl FnMut(&mut Vec<P3>, u8)) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ (first as u64 + 1).wrapping_mul(0xd1b5_4a32_d192_ed03));
    let mut pts: Vec<P3> = Vec::with_capacity(160);
    let (mut line_x, mut line_y, mut word_left) = (0.0f32, 0.0f32, 0u32);
    let mut done = 0;
    while done < n {
        let page = (first + done) / STROKES_PER_PAGE;
        let origin = [
            (page % COLS) as f32 * (PAGE[0] + GAP) + 50.0,
            (page / COLS) as f32 * (PAGE[1] + GAP) + 50.0,
        ];
        // New page or first call: restart the cursor at the page's top-left.
        if done == 0 || (first + done).is_multiple_of(STROKES_PER_PAGE) {
            (line_x, line_y, word_left) = (0.0, 0.0, 0);
        }
        if word_left == 0 {
            word_left = rng.int(2, 6);
            if line_x > PAGE[0] - 300.0 {
                (line_x, line_y) = (0.0, line_y + 50.0);
            }
            line_x += 20.0;
        }
        let colour = rng.int(1, 8) as u8;
        let width = WIDTHS[rng.int(0, 5) as usize];
        let count = rng.int(40, 150);
        let spacing = rng.range(1.0, 3.0);
        let (a, b) = (rng.range(6.0, 12.0), rng.range(8.0, 14.0));
        let (w, phase) = (spacing / (1.5 * a), rng.range(0.0, std::f32::consts::TAU));
        let drift = spacing * 0.15;
        let x0 = origin[0] + line_x;
        let y0 = origin[1] + line_y % PAGE[1];
        let mut ema = 0.5;
        pts.clear();
        for i in 0..count {
            let t = i as f32;
            let raw = 0.3 + 0.6 * (0.5 + 0.5 * (t * 0.07 + phase).sin());
            pts.push([
                x0 + drift * t + a * (w * t).sin(),
                y0 + b * (w * 1.7 * t + phase).cos(),
                radius(width, &mut ema, raw),
            ]);
        }
        line_x += drift * count as f32;
        word_left -= 1;
        sink(&mut pts, colour);
        done += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_in_range() {
        let run = || {
            let (mut n, mut sum) = (0, 0.0f64);
            generate(0, 600, |pts, c| {
                assert!((40..=150).contains(&pts.len()) && (1..=8).contains(&c));
                n += 1;
                sum += pts.iter().map(|p| (p[0] + p[1]) as f64).sum::<f64>();
            });
            (n, sum)
        };
        assert_eq!(run(), run());
        assert_eq!(run().0, 600);
    }
}

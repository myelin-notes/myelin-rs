pub struct Stats {
    pub total: u64,
    pub samples: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
}

/// Stats over the frames drawn after frame number `after` (at most the last 240).
pub fn read(after: u64) -> Stats {
    let (total, mut ns) = gpui::recent_frame_times();
    let fresh = (total.saturating_sub(after) as usize).min(ns.len());
    ns.drain(..ns.len() - fresh);
    ns.sort_unstable();
    let pct = |p: f64| ns.get(((ns.len() as f64 * p).ceil() as usize).saturating_sub(1)).map_or(0.0, |n| *n as f64 / 1e6);
    Stats { total, samples: ns.len(), p50_ms: pct(0.5), p95_ms: pct(0.95), max_ms: pct(1.0) }
}

#[cfg(all(debug_assertions, any(target_os = "ios", target_os = "android")))]
pub fn log_every_5s(cx: &mut gpui::App) {
    cx.spawn(async move |cx| {
        let mut last = 0;
        loop {
            cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
            let s = read(last);
            if s.total != last {
                log::info!("frames +{} p50 {:.2} ms p95 {:.2} ms max {:.2} ms", s.total - last, s.p50_ms, s.p95_ms, s.max_ms);
                last = s.total;
            }
        }
    })
    .detach();
}

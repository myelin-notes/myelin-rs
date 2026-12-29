#![cfg(not(target_family = "wasm"))]

use chrono::NaiveDate;
use client::templates::field;

/// Rendered by `Intl.DateTimeFormat`, whose padding and word order differ by language.
#[test]
fn dates_read_as_the_tauri_app_writes_them() {
    let at = NaiveDate::from_ymd_opt(2026, 1, 2)
        .and_then(|d| d.and_hms_opt(0, 7, 0))
        .unwrap();
    for (locale, long, short, full, time) in [
        (
            "en",
            "January 2, 2026",
            "1/2/26",
            "Friday, January 2, 2026",
            "12:07 AM",
        ),
        (
            "es",
            "2 de enero de 2026",
            "2/1/26",
            "viernes, 2 de enero de 2026",
            "0:07",
        ),
        (
            "fr",
            "2 janvier 2026",
            "02/01/2026",
            "vendredi 2 janvier 2026",
            "00:07",
        ),
        (
            "tr",
            "2 Ocak 2026",
            "2.01.2026",
            "2 Ocak 2026 Cuma",
            "00:07",
        ),
        (
            "zh-hans",
            "2026年1月2日",
            "2026/1/2",
            "2026年1月2日星期五",
            "00:07",
        ),
    ] {
        let read = |name| field(name, "", "", at, locale).unwrap();
        let all = ["date", "date:short", "date:full", "time"].map(read);
        assert_eq!(all, [long, short, full, time], "{locale}");
    }
}

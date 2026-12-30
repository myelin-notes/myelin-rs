//! Dates as `Intl.DateTimeFormat` writes them in the app's languages, so notes read the same as Tauri's.
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

struct Language {
    /// Sunday first.
    days: [&'static str; 7],
    months: [&'static str; 12],
    /// From the date and its month's name.
    long: fn(NaiveDate, &str) -> String,
    /// From the weekday and the long date.
    full: fn(&str, &str) -> String,
    short: fn(NaiveDate) -> String,
    time: fn(NaiveTime) -> String,
}

const EN: Language = Language {
    days: [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ],
    months: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    long: |d, month| format!("{month} {}, {}", d.day(), d.year()),
    full: |day, long| format!("{day}, {long}"),
    short: |d| format!("{}/{}/{:02}", d.month(), d.day(), d.year().rem_euclid(100)),
    time: |t| {
        let (pm, h) = t.hour12();
        format!("{h}:{:02} {}", t.minute(), if pm { "PM" } else { "AM" })
    },
};
const ES: Language = Language {
    days: [
        "domingo",
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábado",
    ],
    months: [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ],
    long: |d, month| format!("{} de {month} de {}", d.day(), d.year()),
    full: |day, long| format!("{day}, {long}"),
    short: |d| format!("{}/{}/{:02}", d.day(), d.month(), d.year().rem_euclid(100)),
    time: |t| format!("{}:{:02}", t.hour(), t.minute()),
};
const FR: Language = Language {
    days: [
        "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi",
    ],
    months: [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ],
    long: |d, month| format!("{} {month} {}", d.day(), d.year()),
    full: |day, long| format!("{day} {long}"),
    short: |d| format!("{:02}/{:02}/{}", d.day(), d.month(), d.year()),
    time: |t| format!("{:02}:{:02}", t.hour(), t.minute()),
};
const TR: Language = Language {
    days: [
        "Pazar",
        "Pazartesi",
        "Salı",
        "Çarşamba",
        "Perşembe",
        "Cuma",
        "Cumartesi",
    ],
    months: [
        "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül",
        "Ekim", "Kasım", "Aralık",
    ],
    long: |d, month| format!("{} {month} {}", d.day(), d.year()),
    full: |day, long| format!("{long} {day}"),
    short: |d| format!("{}.{:02}.{}", d.day(), d.month(), d.year()),
    time: |t| format!("{:02}:{:02}", t.hour(), t.minute()),
};
const ZH: Language = Language {
    days: [
        "星期日",
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
    ],
    months: [
        "1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月",
    ],
    long: |d, month| format!("{}年{month}{}日", d.year(), d.day()),
    full: |day, long| format!("{long}{day}"),
    short: |d| format!("{}/{}/{}", d.year(), d.month(), d.day()),
    time: |t| format!("{:02}:{:02}", t.hour(), t.minute()),
};

/// `locale` is one of `ui::i18n::LOCALES`.
fn language(locale: &str) -> &'static Language {
    match locale {
        "es" => &ES,
        "fr" => &FR,
        "tr" => &TR,
        "zh-hans" => &ZH,
        _ => &EN,
    }
}

pub fn weekday(at: NaiveDateTime, locale: &str) -> &'static str {
    language(locale).days[at.weekday().num_days_from_sunday() as usize]
}

pub fn long(at: NaiveDateTime, locale: &str) -> String {
    let language = language(locale);
    (language.long)(at.date(), language.months[at.month0() as usize])
}

pub fn full(at: NaiveDateTime, locale: &str) -> String {
    (language(locale).full)(weekday(at, locale), &long(at, locale))
}

pub fn short(at: NaiveDateTime, locale: &str) -> String {
    (language(locale).short)(at.date())
}

pub fn time(at: NaiveDateTime, locale: &str) -> String {
    (language(locale).time)(at.time())
}

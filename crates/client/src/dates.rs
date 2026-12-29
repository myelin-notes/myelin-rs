//! Dates as `Intl.DateTimeFormat` writes them in the app's languages, so notes read the same as Tauri's.
use chrono::{Datelike, NaiveDateTime, Timelike};

struct Names {
    /// Sunday first.
    days: [&'static str; 7],
    months: [&'static str; 12],
}

const EN: Names = Names {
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
};
const ES: Names = Names {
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
};
const FR: Names = Names {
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
};
const TR: Names = Names {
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
};
const ZH_DAYS: [&str; 7] = [
    "星期日",
    "星期一",
    "星期二",
    "星期三",
    "星期四",
    "星期五",
    "星期六",
];

fn names(locale: &str) -> &'static Names {
    match locale {
        "es" => &ES,
        "fr" => &FR,
        "tr" => &TR,
        _ => &EN,
    }
}

pub fn weekday(at: NaiveDateTime, locale: &str) -> &'static str {
    let day = at.weekday().num_days_from_sunday() as usize;
    match locale {
        "zh-hans" => ZH_DAYS[day],
        _ => names(locale).days[day],
    }
}

pub fn long(at: NaiveDateTime, locale: &str) -> String {
    let (y, m, d) = (at.year(), at.month(), at.day());
    let month = names(locale).months[m as usize - 1];
    match locale {
        "es" => format!("{d} de {month} de {y}"),
        "fr" | "tr" => format!("{d} {month} {y}"),
        "zh-hans" => format!("{y}年{m}月{d}日"),
        _ => format!("{month} {d}, {y}"),
    }
}

pub fn full(at: NaiveDateTime, locale: &str) -> String {
    let (day, date) = (weekday(at, locale), long(at, locale));
    match locale {
        "fr" => format!("{day} {date}"),
        "tr" => format!("{date} {day}"),
        "zh-hans" => format!("{date}{day}"),
        _ => format!("{day}, {date}"),
    }
}

pub fn short(at: NaiveDateTime, locale: &str) -> String {
    let (y, m, d) = (at.year(), at.month(), at.day());
    let yy = y.rem_euclid(100);
    match locale {
        "es" => format!("{d}/{m}/{yy:02}"),
        "fr" => format!("{d:02}/{m:02}/{y}"),
        "tr" => format!("{d}.{m:02}.{y}"),
        "zh-hans" => format!("{y}/{m}/{d}"),
        _ => format!("{m}/{d}/{yy:02}"),
    }
}

pub fn time(at: NaiveDateTime, locale: &str) -> String {
    let (h, m) = (at.hour(), at.minute());
    match locale {
        "es" => format!("{h}:{m:02}"),
        "fr" | "tr" | "zh-hans" => format!("{h:02}:{m:02}"),
        _ => {
            let (pm, h) = at.hour12();
            format!("{h}:{m:02} {}", if pm { "PM" } else { "AM" })
        }
    }
}

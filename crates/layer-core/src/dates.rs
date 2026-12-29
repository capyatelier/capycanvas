pub fn date(timestamp_ms: u64) -> String {
    let z = (timestamp_ms / 86_400_000) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    format!("{:04}-{:02}-{:02}", y + i64::from(m <= 2), m, d)
}

pub fn date_time(timestamp_ms: u64) -> String {
    let ms = timestamp_ms % 86_400_000;
    format!("{} {:02}:{:02}:{:02}.{:03}", date(timestamp_ms), ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

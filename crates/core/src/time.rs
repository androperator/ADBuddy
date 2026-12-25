//! Times in UTC, such as `2026-12-24T06:03:00.123456Z`.

const DAY: i64 = 24 * 60 * 60;

/// Writes microseconds since 1970.
pub fn text(micros: i64) -> String {
    let seconds = micros.div_euclid(1_000_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(DAY));
    let second = seconds.rem_euclid(DAY);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    let micros = micros.rem_euclid(1_000_000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

/// Reads what [`text`] writes, with up to 9 digits after the second or none, as microseconds
/// since 1970.
pub fn parse(given: &str) -> Option<i64> {
    let (start, fraction) = match given.strip_suffix('Z')?.split_once('.') {
        Some((start, fraction)) if (1..=9).contains(&fraction.len()) => (start, fraction),
        Some(_) => return None,
        None => (given.strip_suffix('Z')?, "0"),
    };
    if !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let micros: i64 = format!("{fraction:0<6}")[..6].parse().ok()?;
    let number = |from: usize, to: usize| start.get(from..to)?.parse::<i64>().ok();
    let days = days_from_civil(number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let second = number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?;
    let time = (days * DAY + second) * 1_000_000 + micros;
    // Writing it again finds anything out of range, such as 30 February.
    text(time)
        .strip_suffix(&format!(".{micros:06}Z"))
        .is_some_and(|it| it == start)
        .then_some(time)
}

// Howard Hinnant's calendar algorithms, which count years from March so that a leap day
// comes last. An era is 400 years.

/// Days since 1970.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year, month and day.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_the_same_time() {
        for (written, micros) in [
            ("1970-01-01T00:00:00.000000Z", 0),
            ("2026-12-24T06:03:07.045123Z", 1_798_092_187_045_123),
            ("2028-02-29T23:59:59.999999Z", 1_835_481_599_999_999),
            ("1969-12-31T23:59:59.999999Z", -1),
        ] {
            assert_eq!(parse(written), Some(micros), "{written}");
            assert_eq!(text(micros), written);
        }
        for (given, micros) in [("", 0), (".5", 500_000), (".000001999", 1)] {
            let given = format!("1970-01-01T00:00:00{given}Z");
            assert_eq!(parse(&given), Some(micros), "{given}");
        }
    }

    #[test]
    fn refuses_other_forms_and_impossible_dates() {
        for given in [
            "",
            "Z",
            "2026-12-24",
            "2026-12-24T06:03:07",
            "2026-12-24T06:03:07.Z",
            "2026-12-24T06:03:07.+5Z",
            "2026-12-24T06:03:07.0123456789Z",
            "2026-12-24T06:03:07+00:00",
            "2026-02-30T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-1é-01T00:00:00Z",
            "+026-01-01T00:00:00Z",
        ] {
            assert_eq!(parse(given), None, "{given}");
        }
    }
}

//! inbox.txt: `ticks\tread\taccountId\ttitle\tbody`, newest first, same as the C# app.

pub const MAX: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub ticks: i64, // .NET ticks, local time
    pub read: bool,
    pub account: String,
    pub title: String,
    pub body: String,
}

fn escape(s: &str) -> String {
    s.replace('\\', r"\\").replace('\t', r"\t").replace('\n', r"\n").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

pub fn parse(text: &str) -> Vec<Entry> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let p: Vec<&str> = line.split('\t').collect();
            let [ticks, read, account, title, body] = p[..] else { return None };
            Some(Entry {
                ticks: ticks.parse().ok()?,
                read: read == "1",
                account: account.into(),
                title: unescape(title),
                body: unescape(body),
            })
        })
        .take(MAX)
        .collect()
}

pub fn format(entries: &[Entry]) -> String {
    entries
        .iter()
        .take(MAX)
        .map(|e| {
            format!("{}\t{}\t{}\t{}\t{}\r\n", e.ticks, e.read as u8, e.account, escape(&e.title), escape(&e.body))
        })
        .collect()
}

/// "HH:mm" today, "dd/MM HH:mm" before that.
pub fn when(ticks: i64, now: i64) -> String {
    const DAY: i64 = 864_000_000_000;
    let minutes = ticks % DAY / 600_000_000;
    let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    if ticks / DAY == now / DAY {
        return time;
    }
    // Days since 0001-01-01 to a calendar date (Howard Hinnant's civil_from_days, shifted to 0000-03-01).
    let z = ticks / DAY + 306;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{day:02}/{month:02} {time}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let e = Entry { ticks: 638_000_000_000_000_000, read: false, account: "a".into(), title: "x\\t\ty".into(), body: "1\n2".into() };
        assert_eq!(parse(&format(std::slice::from_ref(&e))), vec![e]);
        assert!(parse("junk\n1\t0\ta\tonly").is_empty());
    }

    #[test]
    fn dates() {
        // .NET: new DateTime(2026, 12, 24, 9, 5, 0).Ticks
        let t = 639_130_000_000_000_000_i64;
        assert_eq!(when(t, t).len(), 5);
        let day = 864_000_000_000;
        assert_eq!(when(0, day), "01/01 00:00");
        assert_eq!(when(59 * day, 0), "01/03 00:00"); // year 1 is not a leap year
    }
}

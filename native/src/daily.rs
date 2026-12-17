//! Everyday diary helpers: inbox capture, on-this-day, mood strip,
//! future letters, saved searches and week-as-email. Pure logic, no UI,
//! so every rule is unit-testable and the data stays inside .eml pages.

/// One inbox line as it lands on today's page: `09:41 — text`.
pub fn inbox_line(time: &str, text: &str) -> String {
    format!("{} \u{2014} {}", time.trim(), text.trim())
}

/// Subjects of day pages from previous years on the same month/day,
/// newest first. Day pages are titled by ISO date (`YYYY-MM-DD`).
pub fn on_this_day(subjects: &[String], today: &str) -> Vec<String> {
    if today.len() != 10 {
        return Vec::new();
    }
    let (year, md) = (&today[..4], &today[5..]);
    let mut hits: Vec<String> = subjects
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 10 && &s[5..] == md && &s[..4] < year)
        .collect();
    hits.sort();
    hits.dedup();
    hits.reverse();
    hits
}

/// Mood score 0..=5 from a day page's text: filled circles \u{25cf}.
pub fn mood_score(text: &str) -> Option<u8> {
    let filled = text.matches('\u{25cf}').count();
    if filled == 0 {
        None
    } else {
        Some(filled.min(5) as u8)
    }
}

/// Month mood strip: one glyph per day, `\u{b7}` when unrecorded.
pub fn mood_strip(days_in_month: u32, scores: &[(u32, u8)]) -> String {
    const GLYPHS: [char; 6] = [
        '\u{b7}', '\u{2581}', '\u{2583}', '\u{2585}', '\u{2587}', '\u{2588}',
    ];
    (1..=days_in_month)
        .map(|d| {
            scores
                .iter()
                .find(|(day, _)| *day == d)
                .map(|(_, s)| GLYPHS[(*s).min(5) as usize])
                .unwrap_or(GLYPHS[0])
        })
        .collect()
}

/// A future letter is due when its open date has arrived.
pub fn letter_due(open_date: &str, today: &str) -> bool {
    open_date.len() == 10 && open_date <= today
}

/// Add a saved search: trimmed, de-duplicated, newest first, capped.
pub fn add_saved_search(list: &mut Vec<String>, query: &str) {
    let q = query.trim().to_string();
    if q.is_empty() {
        return;
    }
    list.retain(|x| x != &q);
    list.insert(0, q);
    list.truncate(12);
}

/// Upcoming month/day dates (birthdays etc.) within `window` days of
/// `today`, as `(label, days_until)` sorted by proximity. Wraps the year.
pub fn upcoming_dates(
    entries: &[(String, String)],
    today: &str,
    window: i64,
) -> Vec<(String, i64)> {
    let Some(today_d) = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d").ok() else {
        return Vec::new();
    };
    use chrono::Datelike;
    let mut out = Vec::new();
    for (label, md) in entries {
        if md.len() != 5 {
            continue;
        }
        for year in [today_d.year(), today_d.year() + 1] {
            if let Ok(d) = chrono::NaiveDate::parse_from_str(&format!("{year}-{md}"), "%Y-%m-%d") {
                let delta = (d - today_d).num_days();
                if (0..=window).contains(&delta) {
                    out.push((label.clone(), delta));
                    break;
                }
            }
        }
    }
    out.sort_by_key(|(_, d)| *d);
    out
}

/// Build a plain RFC 5322 .eml carrying the week's day pages as text,
/// so a week can be mailed to yourself and re-imported by drag-and-drop.
pub fn week_eml(week_start: &str, pages: &[(String, String)]) -> String {
    let mut out = format!(
        "From: CapsuleCraft <capsulecraft@localhost>\r\nSubject: Week of {week_start}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n"
    );
    for (subject, body) in pages {
        out.push_str(&format!("# {subject}\n\n{}\n\n", body.trim()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inbox_and_on_this_day() {
        assert_eq!(inbox_line("09:41", " milk "), "09:41 \u{2014} milk");
        let subs = vec![
            "2025-12-17".into(),
            "2024-12-17".into(),
            "2026-12-17".into(),
            "2025-12-18".into(),
            "Notes".into(),
        ];
        assert_eq!(
            on_this_day(&subs, "2026-12-17"),
            vec!["2025-12-17", "2024-12-17"]
        );
    }
    #[test]
    fn mood_and_strip() {
        assert_eq!(
            mood_score("\u{25cf}\u{25cf}\u{25cf} \u{25cb}\u{25cb}"),
            Some(3)
        );
        assert_eq!(mood_score("\u{25cb}\u{25cb}"), None);
        assert_eq!(mood_strip(5, &[(1, 5), (3, 1)]).chars().count(), 5);
    }
    #[test]
    fn letters_searches_dates_week() {
        assert!(letter_due("2026-12-17", "2026-12-17"));
        assert!(!letter_due("2027-12-17", "2026-12-17"));
        let mut list = vec!["rust".to_string()];
        add_saved_search(&mut list, " rust ");
        add_saved_search(&mut list, "diary");
        assert_eq!(list, vec!["diary", "rust"]);
        let up = upcoming_dates(
            &[
                ("Mum".into(), "01-02".into()),
                ("Far".into(), "06-01".into()),
            ],
            "2026-12-30",
            7,
        );
        assert_eq!(up, vec![("Mum".to_string(), 3)]);
        let eml = week_eml("2026-12-14", &[("2026-12-14".into(), "hello".into())]);
        assert!(eml.contains("Subject: Week of 2026-12-14") && eml.contains("# 2026-12-14"));
    }
}

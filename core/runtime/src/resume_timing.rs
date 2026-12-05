//! Startup recovery age reporting shared by every host.

/// How long ago the checkpoint was written, in minutes — `None` when the stamp is unreadable.
///
/// `updated_at` comes from SQLite's `datetime('now')`: UTC, second resolution, no zone marker.
/// A stamp we cannot parse is not treated as stale: refusing to resume costs the human work
/// they asked for, while resuming is exactly what the old rule did. Unknown is a reason to be
/// loud on stderr, not a reason to throw a turn away.
pub fn age_minutes(updated_at: &str, now: chrono::NaiveDateTime) -> Option<i64> {
    let at = chrono::NaiveDateTime::parse_from_str(updated_at.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    Some((now - at).num_minutes())
}

/// 90 → `1 hour`, 3000 → `2 days`. Rounded down on purpose: "2 days ago" must not read as 1.
pub fn humanize(minutes: i64) -> String {
    if minutes >= 1_440 {
        format!("{} days", minutes / 1_440)
    } else if minutes >= 60 {
        format!("{} hours", minutes / 60)
    } else {
        format!("{} minutes", minutes.max(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_stamp_is_not_stale() {
        let now = chrono::NaiveDateTime::parse_from_str("2026-11-30 12:00:00", "%Y-%m-%d %H:%M:%S")
            .unwrap();
        assert_eq!(age_minutes("2026-11-30 11:59:00", now), Some(1));
        assert_eq!(age_minutes("2026-11-30 12:30:00", now), Some(-30));
        assert_eq!(age_minutes("broken", now), None);
    }

    #[test]
    fn ages_round_down() {
        assert_eq!(humanize(0), "0 minutes");
        assert_eq!(humanize(59), "59 minutes");
        assert_eq!(humanize(90), "1 hours");
        assert_eq!(humanize(1_439), "23 hours");
        assert_eq!(humanize(1_440), "1 days");
        assert_eq!(humanize(3_000), "2 days");
        assert_eq!(humanize(-1), "0 minutes");
    }
}

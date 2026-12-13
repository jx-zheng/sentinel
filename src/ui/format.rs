use chrono::{DateTime, Local, Utc};

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;
    let b = bytes as f64;
    if b >= TIB {
        format!("{:.1}T", b / TIB)
    } else if b >= GIB {
        format!("{:.1}G", b / GIB)
    } else if b >= MIB {
        format!("{:.0}M", b / MIB)
    } else if b >= KIB {
        format!("{:.0}K", b / KIB)
    } else {
        format!("{}B", bytes)
    }
}

pub fn format_rate(bps: u64) -> String {
    format!("{}/s", format_bytes(bps))
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

pub fn format_reset_time(reset_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local_dt: DateTime<Local> = reset_at.with_timezone(&Local);
    let diff = reset_at.signed_duration_since(now);
    let secs = diff.num_seconds();
    let ts_str = local_dt.format("%m-%d %H:%M");
    if secs <= 0 {
        return format!("reset due ({})", ts_str);
    }
    if secs < 60 {
        return format!("resets <1m ({})", ts_str);
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    let countdown = if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins.max(1))
    };
    format!("resets in {} ({})", countdown, ts_str)
}

/// Split a progress bar into `(filled, empty)` segments for two-tone rendering.
pub fn render_bar_parts(pct: f32, width: usize, ascii: bool) -> (String, String) {
    let clamped = pct.clamp(0.0, 100.0);
    let filled = ((clamped / 100.0) * width as f32).round() as usize;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);
    let (fill_ch, empty_ch) = if ascii { ('#', '-') } else { ('█', '─') };
    let mut f = String::with_capacity(filled * 3);
    for _ in 0..filled {
        f.push(fill_ch);
    }
    let mut e = String::with_capacity(empty * 3);
    for _ in 0..empty {
        e.push(empty_ch);
    }
    (f, e)
}

/// Render a compact bar into a single `String`.
#[allow(dead_code)]
pub fn render_bar(pct: f32, width: usize, ascii: bool) -> String {
    let (mut f, e) = render_bar_parts(pct, width, ascii);
    f.push_str(&e);
    f
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars <= 1 {
        return s.chars().take(max_chars).collect();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('~');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn formats_bytes_and_uptime() {
        assert_eq!(format_bytes(512), "512B");
        assert_eq!(format_bytes(2048), "2K");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5M");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0G");
        assert_eq!(format_uptime(90_060), "1d 1h 1m");
        assert_eq!(format_uptime(3660), "1h 1m");
    }

    #[test]
    fn formats_reset_countdown() {
        let now = Utc::now();
        let target = now + Duration::hours(2) + Duration::minutes(14) + Duration::seconds(10);
        let s = format_reset_time(target, now);
        assert!(s.starts_with("resets in 2h 14m"));

        let due = now - Duration::seconds(5);
        assert!(format_reset_time(due, now).starts_with("reset due"));

        let under_min = now + Duration::seconds(25);
        assert!(format_reset_time(under_min, now).starts_with("resets <1m"));
    }

    #[test]
    fn renders_bar_parts_for_unicode_and_ascii() {
        let (f, e) = render_bar_parts(50.0, 4, false);
        assert_eq!(f, "██");
        assert_eq!(e, "──");

        let (fa, ea) = render_bar_parts(25.0, 4, true);
        assert_eq!(fa, "#");
        assert_eq!(ea, "---");
    }
}

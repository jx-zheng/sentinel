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
    let countdown = if secs <= 0 {
        "now".to_string()
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        let mins = (secs % 3600) / 60;
        if days > 0 {
            format!("{}d {}h", days, hours)
        } else if hours > 0 {
            format!("{}h {}m", hours, mins)
        } else {
            format!("{}m", mins.max(1))
        }
    };
    format!(
        "resets in {} ({})",
        countdown,
        local_dt.format("%m-%d %H:%M")
    )
}

/// Render a compact bar into `out` (reusing string buffer).
pub fn render_bar(pct: f32, width: usize, ascii: bool) -> String {
    let clamped = pct.clamp(0.0, 100.0);
    let filled = ((clamped / 100.0) * width as f32).round() as usize;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);
    let (fill_ch, empty_ch) = if ascii { ('#', '-') } else { ('█', '░') };
    let mut s = String::with_capacity(width * 3);
    for _ in 0..filled {
        s.push(fill_ch);
    }
    for _ in 0..empty {
        s.push(empty_ch);
    }
    s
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
    }
}

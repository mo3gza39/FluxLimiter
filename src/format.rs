//! Formatting helpers.
//!
//! The user's standing decision from the previous (C#) project: speeds
//! and limits are shown in **KB/s** (binary, 1 KB = 1024 bytes). Totals
//! use B/KB/MB/GB. A bits-per-second display can be enabled in settings.

pub fn format_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = n as f64;
    let mut i = 0;
    // 1023.95+ would print as "1024.0" of the smaller unit.
    while v >= 1023.95 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", n, UNITS[i])
    } else if v < 10.0 {
        let s = format!("{v:.2}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        format!("{s} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Format a byte rate as KB/s (default) or Mbps (when `bits` is set).
pub fn format_speed(bytes_per_sec: f64, bits: bool) -> String {
    if bits {
        let mut v = bytes_per_sec.max(0.0) * 8.0;
        const U: [&str; 4] = ["bps", "Kbps", "Mbps", "Gbps"];
        let mut i = 0;
        while v >= 1000.0 && i < U.len() - 1 {
            v /= 1000.0;
            i += 1;
        }
        if v > 0.0 && v < 0.05 {
            format!("<0.1 {}", U[i])
        } else {
            format!("{v:.1} {}", U[i])
        }
    } else {
        let kb = bytes_per_sec.max(0.0) / 1024.0;
        if kb < 1023.95 {
            if kb > 0.0 && kb < 0.05 {
                // A live trickle must not read as zero
                // (the user's spec file, 2026-11-25).
                "<0.1 KB/s".to_string()
            } else {
                format!("{kb:.1} KB/s")
            }
        } else {
            format!("{:.2} MB/s", kb / 1024.0)
        }
    }
}

/// What a typed limit means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitText {
    Unlimited,
    Kbps(u32),
    /// Not a limit. The caller must say so and keep the old
    /// value: reading it as "unlimited" removed the app's limit
    /// after a typo.
    Invalid,
}

/// Read a typed limit. Limits are entered in KB/s (binary),
/// matching the previous project.
///
/// Bit rates are separate units on purpose: "2 Mbps" is an
/// eighth of 2 MB/s, not the same thing. Mbps/Kbps are decimal, as ISPs quote them, and convert
/// through bytes (8 bits = 1 byte). A value that rounds to 0 is
/// invalid, like in the service: a zero limit is not a limit,
/// and storing one would read as a total block that does not
/// exist.
pub fn parse_limit(text: &str) -> LimitText {
    let t = text.trim().to_ascii_lowercase();
    if matches!(t.as_str(), "" | "unlimited" | "\u{2014}" | "-") {
        return LimitText::Unlimited;
    }
    let split = t.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let Ok(v) = num.parse::<f64>() else {
        return LimitText::Invalid;
    };
    // The whole rest has to be a known unit: "1,5 MB" must not
    // pass as 1 KB/s.
    let kbps = match unit.trim() {
        "" | "k" | "kb" | "kb/s" | "kbs" => v,
        "m" | "mb" | "mb/s" | "mbs" => v * 1024.0,
        "g" | "gb" | "gb/s" | "gbs" => v * 1024.0 * 1024.0,
        "bps" | "bit" | "bit/s" => v / 8.0 / 1024.0,
        "kbps" | "kbit" | "kbit/s" => v * 1e3 / 8.0 / 1024.0,
        "mbps" | "mbit" | "mbit/s" => v * 1e6 / 8.0 / 1024.0,
        "gbps" | "gbit" | "gbit/s" => v * 1e9 / 8.0 / 1024.0,
        _ => return LimitText::Invalid,
    };
    let rounded = kbps.round();
    if (1.0..=u32::MAX as f64).contains(&rounded) {
        LimitText::Kbps(rounded as u32)
    } else {
        LimitText::Invalid
    }
}

/// The limit in a preset label ("512 KB/s", "Unlimited").
/// Only for text the app wrote itself: typed text goes through
/// [`parse_limit`], which can say that it is not a limit.
pub fn parse_limit_kbps(text: &str) -> Option<u32> {
    match parse_limit(text) {
        LimitText::Kbps(v) => Some(v),
        LimitText::Unlimited | LimitText::Invalid => None,
    }
}

pub const LIMIT_PRESETS_KBPS: [&str; 9] = [
    "Unlimited", "64 KB/s", "128 KB/s", "256 KB/s", "512 KB/s",
    "1 MB/s", "2 MB/s", "5 MB/s", "10 MB/s",
];

pub fn limit_label(limit_kbps: Option<u32>) -> String {
    match limit_kbps {
        None => "Unlimited".to_string(),
        Some(v) if v >= 1024 && v % 1024 == 0 => format!("{} MB/s", v / 1024),
        Some(v) => format!("{v} KB/s"),
    }
}

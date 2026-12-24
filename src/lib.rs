//! Drive Catalog: records what is on a drive in SQLite so it can be searched while the
//! drive is unplugged. Names, folders, sizes and dates only; file contents are never read
//! and nothing is ever written to a scanned drive.
pub mod db;
pub mod scan;
pub mod volume;

pub const APP_NAME: &str = "Drive Catalog";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn human(n: i64) -> String {
    let mut x = n as f64;
    if x < 1024.0 {
        return format!("{x:.0} B");
    }
    for unit in ["KB", "MB", "GB"] {
        x /= 1024.0;
        if x < 1024.0 {
            return format!("{x:.1} {unit}");
        }
    }
    format!("{:.2} TB", x / 1024.0)
}

pub fn when(ts: Option<f64>) -> String {
    ts.and_then(|t| chrono::DateTime::from_timestamp(t.floor() as i64, 0))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "?".into())
}

/// 1234567 -> "1,234,567"
pub fn commas(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 && !out.ends_with('-') {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(4_000_768_323_584), "3.64 TB");
        assert_eq!(commas(1), "1");
        assert_eq!(commas(1000), "1,000");
        assert_eq!(commas(1_494_086), "1,494,086");
        assert_eq!(when(None), "?");
    }
}

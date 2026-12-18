use anyhow::{bail, Result};

/// Formatea segundos como `HH:MM:SS.mmm` (o `MM:SS.mmm` si es < 1 h).
pub fn format_hms(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "00:00.000".to_string();
    }
    let total_ms = (seconds * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let s = (total_ms / 1000) % 60;
    let m = (total_ms / 60_000) % 60;
    let h = total_ms / 3_600_000;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}.{ms:03}")
    } else {
        format!("{m:02}:{s:02}.{ms:03}")
    }
}

/// Formato compacto para duraciones totales: `05m18s`, o `02h05m12s` si hay
/// horas. Los milisegundos se omiten (se truncan, no se redondean).
pub fn format_hms_short(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "00m00s".to_string();
    }
    let total = seconds.floor() as u64;
    let s = total % 60;
    let m = (total / 60) % 60;
    let h = total / 3600;
    if h > 0 {
        format!("{h:02}h{m:02}m{s:02}s")
    } else {
        format!("{m:02}m{s:02}s")
    }
}

/// Formatea un tamaño en bytes como MB o GB (KB/B solo para archivos chicos).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Parsea `"90"`, `"1:30"`, `"00:01:30.5"` a segundos.
pub fn parse_hms(text: &str) -> Result<f64> {
    let text = text.trim();
    if text.is_empty() {
        bail!("hora vacia");
    }
    let mut total = 0.0f64;
    for part in text.split(':') {
        let value: f64 = part
            .parse()
            .map_err(|_| anyhow::anyhow!("no se pudo parsear como numero: '{part}'"))?;
        if value < 0.0 {
            bail!("los tiempos no pueden ser negativos");
        }
        total = total * 60.0 + value;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_hms(0.0), "00:00.000");
        assert_eq!(format_hms(61.5), "01:01.500");
        assert_eq!(format_hms(3661.25), "01:01:01.250");
    }

    #[test]
    fn formats_short() {
        assert_eq!(format_hms_short(0.0), "00m00s");
        assert_eq!(format_hms_short(318.416), "05m18s");
        assert_eq!(format_hms_short(59.9), "00m59s");
        assert_eq!(format_hms_short(7512.0), "02h05m12s");
        assert_eq!(format_hms_short(3661.25), "01h01m01s");
        assert_eq!(format_hms_short(-5.0), "00m00s");
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(412_000_000), "392.9 MB");
        assert_eq!(format_bytes(1_500_000_000), "1.40 GB");
    }

    #[test]
    fn parses() {
        assert!((parse_hms("90").unwrap() - 90.0).abs() < 1e-9);
        assert!((parse_hms("1:30").unwrap() - 90.0).abs() < 1e-9);
        assert!((parse_hms("00:01:30.5").unwrap() - 90.5).abs() < 1e-9);
        assert!(parse_hms("").is_err());
        assert!(parse_hms("abc").is_err());
        assert!(parse_hms("-5").is_err());
    }
}

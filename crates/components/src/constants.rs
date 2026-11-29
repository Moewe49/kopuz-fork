// Desktop: zero-min flexible columns, same as Android. The old fixed mins
// (200/150/150) summed with the gaps to a ~760px floor, so any content area
// narrower than that — a portrait secondary monitor, the queue panel open —
// overflowed into a horizontal scrollbar and the columns looked stretched. The
// fr ratios still split a wide row exactly as before; only a narrow one now
// shrinks and truncates instead of forcing a sideways scroll.
#[cfg(not(target_os = "android"))]
pub const COLUMNS_MODERN: &str = "40px minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) 64px 40px";
#[cfg(not(target_os = "android"))]
pub const COLUMNS_NORMAL: &str = "20px minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) 64px 40px";
#[cfg(not(target_os = "android"))]
pub const COLUMNS_MODERN_ALBUM: &str = "40px minmax(0, 2fr) minmax(0, 1fr) 64px 40px";
#[cfg(not(target_os = "android"))]
pub const COLUMNS_NORMAL_ALBUM: &str = "20px minmax(0, 2fr) minmax(0, 1fr) 64px 40px";

// Android: zero column mins so the grid never exceeds the viewport width (no
// horizontal scroll). Secondary text columns collapse first; title keeps the
// largest fr share.
#[cfg(target_os = "android")]
pub const COLUMNS_MODERN: &str = "28px minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) 48px 28px";
#[cfg(target_os = "android")]
pub const COLUMNS_NORMAL: &str = "18px minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr) 48px 28px";
#[cfg(target_os = "android")]
pub const COLUMNS_MODERN_ALBUM: &str = "28px minmax(0, 2fr) minmax(0, 1fr) 48px 28px";
#[cfg(target_os = "android")]
pub const COLUMNS_NORMAL_ALBUM: &str = "18px minmax(0, 2fr) minmax(0, 1fr) 48px 28px";

/// Width of the optional "Quality" (bit depth / sample rate) column.
const QUALITY_COLUMN: &str = "112px";

/// True when the quality column should be rendered. Never on Android: the
/// narrow grid has no room for it.
pub fn shows_quality_column(enabled: bool) -> bool {
    !cfg!(target_os = "android") && enabled
}

/// Returns `columns` with the quality column inserted just before the
/// trailing duration + menu columns (every grid above ends with those two).
pub fn track_columns(columns: &str, quality: bool) -> String {
    if !quality {
        return columns.to_string();
    }
    let mut parts = columns.rsplitn(3, ' ');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(menu), Some(duration), Some(head)) => {
            format!("{head} {QUALITY_COLUMN} {duration} {menu}")
        }
        _ => columns.to_string(),
    }
}

/// "24-bit / 96 kHz"; either half alone when only one is known, empty when
/// neither is.
pub fn quality_label(bit_depth: u8, hz: u32) -> String {
    let parts = [
        reader::models::format_bit_depth(bit_depth),
        reader::models::format_sample_rate(hz),
    ];
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_column_goes_before_duration_and_menu() {
        let cols = track_columns("40px minmax(0, 2fr) 64px 40px", true);
        assert_eq!(cols, "40px minmax(0, 2fr) 112px 64px 40px");
    }

    #[test]
    fn columns_unchanged_when_disabled() {
        assert_eq!(
            track_columns("40px 1fr 64px 40px", false),
            "40px 1fr 64px 40px"
        );
    }

    #[test]
    fn labels_combine_known_parts() {
        assert_eq!(quality_label(24, 96_000), "24-bit / 96 kHz");
        assert_eq!(quality_label(0, 44_100), "44.1 kHz");
        assert_eq!(quality_label(16, 0), "16-bit");
        assert_eq!(quality_label(0, 0), "");
    }
}

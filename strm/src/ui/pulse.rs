use super::launch::{interpolate, paint, theme, Theme};
use std::{fmt::Write, time::Duration};

pub(crate) struct Pulse {
    theme: Option<Theme>,
    truecolor: bool,
}

impl Pulse {
    pub(crate) fn new(color: bool, truecolor: bool) -> Self {
        Self {
            theme: color.then(theme).flatten(),
            truecolor,
        }
    }

    pub(crate) fn accent(&self, out: &mut String, text: &str) {
        if let Some(t) = &self.theme {
            paint(out, text, t.pulse, self.truecolor, true);
        } else {
            out.push_str(text);
        }
    }

    // Keep the label and fill boundary still while the crest travels over them.
    pub(crate) fn draw(
        &self,
        out: &mut String,
        width: usize,
        elapsed: Duration,
        wait: Option<Duration>,
        motion: bool,
    ) {
        let seconds = wait.map(|total| {
            total
                .saturating_sub(elapsed)
                .as_nanos()
                .div_ceil(1_000_000_000)
        });
        let mut draw = |len, text: std::fmt::Arguments<'_>| {
            let n = width.saturating_sub(len + 2).min(42);
            if let Some(t) = self.theme.as_ref().filter(|_| n >= 4) {
                self.track(out, t, n, elapsed, wait, motion);
                out.push_str("  ");
                paint(out, text, t.text, self.truecolor, true);
            } else {
                let _ = out.write_fmt(text);
            }
        };
        match seconds {
            Some(s) if width >= "Next check in 00s".len() => draw(
                "Next check in 00s".len(),
                format_args!("Next check in {s:02}s"),
            ),
            Some(s) if width >= 2 + usize::from(s >= 10) => {
                let _ = write!(out, "{s}s");
            }
            None if width >= 8 => draw(8, format_args!("Checking")),
            None if width >= 5 => out.push_str("Check"),
            _ => (),
        }
    }

    fn track(
        &self,
        out: &mut String,
        t: &Theme,
        n: usize,
        elapsed: Duration,
        wait: Option<Duration>,
        motion: bool,
    ) {
        let progress = wait.map_or(0.0, |total| {
            if total.is_zero() {
                1.0
            } else {
                (elapsed.as_secs_f64() / total.as_secs_f64()).min(1.0)
            }
        });
        let filled = (progress * n as f64) as usize;
        let duration = if wait.is_some() { 3.6 } else { 1.5 };
        let head = elapsed.as_secs_f64() / duration % 1.0 * (n + 10) as f64 - 2.0;
        let dim = interpolate(&[t.back, t.secondary], 0.44);
        for i in 0..n {
            let d = head - i as f64;
            let heat = if motion {
                (1.0 - d.abs() / if d < 0.0 { 2.2 } else { 8.0 })
                    .max(0.0)
                    .powi(2)
            } else {
                0.0
            };
            let base = if i < filled { t.pulse } else { dim };
            let rgb = interpolate(&[base, t.pulse, t.text], heat);
            let glyph = if heat > 0.04 {
                ["▂", "▃", "▄", "▅", "▆", "▇", "█"][(heat * 6.0).round() as usize]
            } else if i < filled {
                "━"
            } else {
                "─"
            };
            paint(out, glyph, rgb, self.truecolor, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crest_moves_between_seconds_without_shifting_the_countdown() {
        let pulse = Pulse::new(true, true);
        let frame = |ms, motion| {
            let mut out = String::new();
            pulse.draw(
                &mut out,
                68,
                Duration::from_millis(ms),
                Some(Duration::from_secs(45)),
                motion,
            );
            out
        };
        assert_ne!(frame(310, true), frame(720, true));
        assert_eq!(frame(310, false), frame(720, false));
        assert!(frame(720, true).contains("Next check in 45s"));
        assert!(frame(45_200, true).contains("Next check in 00s"));
    }

    #[test]
    fn ascii_countdown_fits_a_narrow_terminal() {
        for width in 0..24 {
            let mut out = String::new();
            Pulse::new(false, false).draw(
                &mut out,
                width,
                Duration::from_millis(40_501),
                Some(Duration::from_secs(45)),
                true,
            );
            assert!(out.len() <= width && !out.contains('\x1b'));
            if width >= 2 {
                assert!(out.ends_with("5s"));
            }
        }
    }
}

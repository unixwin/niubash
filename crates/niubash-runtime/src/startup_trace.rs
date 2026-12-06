//! Opt-in startup timing diagnostics.
//!
//! Set `NIU_TRACE_STARTUP=1` (also `true`/`on`) to print per-stage elapsed
//! timings to **stderr**. Output is silent unless explicitly enabled, which
//! keeps `niu -c` and script runs deterministic and banner-free by default.
//!
//! The clock starts at the first [`tick`]. The `niu` host ticks
//! `main: entry` as the first statement of `main` (niubash#352), so the
//! cumulative column covers the whole wrapper prologue — readline ABI
//! initialization, the worker-thread spawn, the console and stdout guards —
//! and not only `Shell::new`, which is where the clock used to start. The
//! stages run on two threads (the process main thread, then the `niu-main`
//! worker), so the per-stage delta is process-wide: every line's delta is
//! the time since the previous line, whichever thread printed it.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();

/// Microseconds since [`START`] at the previous tick; `u64::MAX` before the
/// first one.
static LAST_MICROS: AtomicU64 = AtomicU64::new(u64::MAX);

fn is_enabled() -> bool {
    *ENABLED.get_or_init(|| {
        std::env::var("NIU_TRACE_STARTUP")
            .map(|value| {
                ["1", "true", "on"]
                    .iter()
                    .any(|name| value.eq_ignore_ascii_case(name))
            })
            .unwrap_or(false)
    })
}

/// Record a stage boundary. Prints cumulative and per-stage milliseconds.
pub fn tick(label: &str) {
    if !is_enabled() {
        return;
    }
    let start = *START.get_or_init(Instant::now);
    let total_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX - 1);
    let previous = LAST_MICROS.swap(total_micros, Ordering::Relaxed);
    let delta_micros = (previous != u64::MAX).then(|| total_micros.saturating_sub(previous));
    let _ = std::io::stderr().write_all(format_line(total_micros, delta_micros, label).as_bytes());
}

/// One trace line. The shape is a parsed interface: scripts/perf/ttp-bench.py
/// reads `NIU_TRACE_STARTUP: <cumulative> ms  (delta <ms>)  <label>`.
fn format_line(total_micros: u64, delta_micros: Option<u64>, label: &str) -> String {
    let delta = delta_micros
        .map(|micros| (micros as f64 / 1000.0).to_string())
        .unwrap_or_else(|| "-".to_string());
    format!(
        "NIU_TRACE_STARTUP: {:>8.1} ms  (delta {:>8})  {}\n",
        total_micros as f64 / 1000.0,
        delta,
        label
    )
}

#[cfg(test)]
mod tests {
    use super::format_line;

    #[test]
    fn trace_line_keeps_the_parsed_shape() {
        // The first line has no previous stage; later lines carry the
        // process-wide delta in milliseconds.
        assert_eq!(
            format_line(0, None, "main: entry"),
            "NIU_TRACE_STARTUP:      0.0 ms  (delta        -)  main: entry\n"
        );
        assert_eq!(
            format_line(8_726, Some(8_726), "winuxcmd selected"),
            "NIU_TRACE_STARTUP:      8.7 ms  (delta    8.726)  winuxcmd selected\n"
        );
        // scripts/perf/ttp-bench.py splits on the marker, then on `ms`, and
        // keys the stage by everything after the closing parenthesis.
        let line = format_line(12_345, Some(57), "Shell::new done");
        let after = line.split("NIU_TRACE_STARTUP:").nth(1).unwrap().trim();
        let (cumulative, rest) = after.split_once(" ms").unwrap();
        assert_eq!(cumulative.trim(), "12.3");
        assert_eq!(rest.split_once(')').unwrap().1.trim(), "Shell::new done");
    }
}

//! The display's own refreshes, for the frame clock (`super::next_tick`):
//! natively the title's frames begin on the display's vertical blanks.
//!
//! A clock of its own ticking every 16.667 ms drifts against a display that
//! refreshes at 59.94 or 60.02 a second: the presents slide across the
//! refresh until one lands past it, and a frame shows twice and the next
//! not at all, every few seconds (a beat). Here a thread of ours waits for
//! each blank of the output the title's window is on
//! (`IDXGIOutput::WaitForVBlank`), keeping when the last one was, how many
//! there were and how long one lasts; the clock then ticks on every `n`th
//! blank, where the title's interval is `n` refreshes (33.333 ms: every
//! second blank at 60 Hz, every fourth at 120 Hz). Where the interval is no
//! whole number of refreshes, or the blanks stop (the display off, the
//! window gone), the clock ticks on its own as before.
//!
//! `PROJECT_FRAME_CLOCK=own` keeps the clock of its own throughout.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::clock::Instant;

/// The blanks seen: how many, when the last one was, and a refresh's
/// length (smoothed).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Blanks {
    pub count: u64,
    pub at: Instant,
    pub period: Duration,
}

static BLANKS: Mutex<Option<Blanks>> = Mutex::new(None);

/// Whether the clock follows the display (`PROJECT_FRAME_CLOCK`, read once;
/// the thread starts on the first asking).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("PROJECT_FRAME_CLOCK").as_deref() != Ok("own");
        if on {
            let _ = std::thread::Builder::new()
                .name("project-display-blanks".into())
                .spawn(watch);
        }
        tracing::info!(
            display = on,
            "frame clock: {}",
            if on {
                "the title's frames begin on the display's refreshes (PROJECT_FRAME_CLOCK=own: a clock of its own)"
            } else {
                "a clock of its own (PROJECT_FRAME_CLOCK=own)"
            }
        );
        on
    })
}

/// The display's latest blanks, if they are recent (within four refreshes)
/// and steady.
pub(crate) fn blanks() -> Option<Blanks> {
    if !on() {
        return None;
    }
    let b = (*BLANKS.lock().unwrap_or_else(|e| e.into_inner()))?;
    (b.count >= 8 && b.at.elapsed() < b.period * 4).then_some(b)
}

/// How many refreshes `interval` is, if a whole number of them (within 2%).
pub(crate) fn refreshes(interval: Duration, period: Duration) -> Option<u64> {
    let ratio = interval.as_secs_f64() / period.as_secs_f64();
    let n = ratio.round();
    (n >= 1.0 && ((ratio - n) / n).abs() < 0.02).then_some(n as u64)
}

/// The monitor of the foreground window if it is ours, else the primary.
fn monitor() -> HMONITOR {
    // SAFETY: plain queries of windows and monitors.
    unsafe {
        let window: HWND = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if !window.is_invalid() && pid == std::process::id() {
            return MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY);
        }
        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
    }
}

/// The output showing `monitor`.
fn output(factory: &IDXGIFactory1, monitor: HMONITOR) -> Option<IDXGIOutput> {
    let mut first = None;
    // SAFETY: enumeration until the first index past the end.
    unsafe {
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else {
                break;
            };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else {
                    break;
                };
                if output.GetDesc().is_ok_and(|d| d.Monitor == monitor) {
                    return Some(output);
                }
                first.get_or_insert(output);
            }
        }
    }
    first
}

/// The thread: waits for every blank and notes it; looks for the window's
/// output again every two seconds.
fn watch() {
    // SAFETY: plain factory creation.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        tracing::warn!("frame clock: no DXGI factory; a clock of its own");
        return;
    };
    let mut shown = None;
    let mut current: Option<IDXGIOutput> = None;
    let mut chosen = Instant::now();
    let mut quick = 0u32;
    loop {
        if current.is_none() || chosen.elapsed() > Duration::from_secs(2) {
            let m = monitor();
            if shown != Some(m.0 as usize) || current.is_none() {
                current = output(&factory, m);
                shown = Some(m.0 as usize);
            }
            chosen = Instant::now();
        }
        let Some(o) = &current else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        // SAFETY: an output of ours; blocks until its next blank.
        let waited = unsafe { o.WaitForVBlank() };
        let now = Instant::now();
        let mut slot = BLANKS.lock().unwrap_or_else(|e| e.into_inner());
        let since = slot.map(|b| now.saturating_duration_since(b.at));
        // A blank sooner than 4 ms (a display that is off answers at once)
        // or a failed wait is not a refresh.
        if waited.is_err() || since.is_some_and(|d| d < Duration::from_millis(4)) {
            drop(slot);
            quick += 1;
            if quick > 8 {
                *BLANKS.lock().unwrap_or_else(|e| e.into_inner()) = None;
                current = None;
                std::thread::sleep(Duration::from_millis(100));
                quick = 0;
            }
            continue;
        }
        quick = 0;
        *slot = Some(match (*slot, since) {
            // One refresh since the last: the period follows it slowly;
            // a missed blank or two count as such.
            (Some(b), Some(d)) if d < b.period * 7 / 2 => {
                let missed = (d.as_secs_f64() / b.period.as_secs_f64()).round().max(1.0);
                let sample = d.div_f64(missed);
                let period = if b.count < 8 {
                    sample
                } else {
                    b.period.mul_f64(0.95) + sample.mul_f64(0.05)
                };
                Blanks {
                    count: b.count + missed as u64,
                    at: now,
                    period,
                }
            }
            // The first, or after a long gap: begin again.
            _ => Blanks {
                count: slot.map_or(0, |b| b.count) + 1,
                at: now,
                period: slot.map_or(Duration::from_micros(16_667), |b| b.period),
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_are_whole_refreshes_or_not() {
        let sixty = Duration::from_micros(16_667);
        let ntsc = Duration::from_nanos(16_683_350);
        let one_twenty = Duration::from_nanos(8_333_333);
        let thirty = Duration::from_micros(33_333);
        assert_eq!(refreshes(thirty, sixty), Some(2));
        assert_eq!(refreshes(thirty, ntsc), Some(2));
        assert_eq!(refreshes(thirty, one_twenty), Some(4));
        assert_eq!(refreshes(sixty, ntsc), Some(1));
        // 30 a second on a 144 Hz display: 4.8 refreshes, no.
        assert_eq!(refreshes(thirty, Duration::from_nanos(6_944_444)), None);
        assert_eq!(refreshes(Duration::from_millis(5), sixty), None);
    }

    /// This PC's display: blanks arrive one refresh apart, and the refresh
    /// is one a display has (between 4 and 50 ms).
    #[test]
    fn the_displays_blanks_are_seen() {
        if !on() {
            return;
        }
        let started = std::time::Instant::now();
        while blanks().is_none() && started.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let Some(b) = blanks() else {
            eprintln!("no display blanks (no display on?); skipped");
            return;
        };
        assert!(
            b.period > Duration::from_millis(4) && b.period < Duration::from_millis(50),
            "{b:?}"
        );
        let first = b.count;
        std::thread::sleep(Duration::from_millis(500));
        let later = blanks().expect("still blanking");
        let expected = 0.5 / later.period.as_secs_f64();
        let seen = (later.count - first) as f64;
        assert!(
            (seen - expected).abs() <= expected * 0.1 + 2.0,
            "{seen} blanks in 0.5 s, {expected:.1} expected"
        );
        eprintln!(
            "display refresh {:.3} ms ({:.2} Hz)",
            later.period.as_secs_f64() * 1e3,
            1.0 / later.period.as_secs_f64()
        );
    }
}

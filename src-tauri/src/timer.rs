use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
};

/// Sub-millisecond sleeps without burning a CPU core.
///
/// Uses a Windows high-resolution waitable timer (Windows 10 1803+), which wakes within
/// ~0.5 ms without raising the system-wide timer resolution. Falls back to
/// `std::thread::sleep` on systems that do not support it.
pub struct PreciseSleeper {
    timer: Option<HANDLE>,
}

// The timer handle is only ever used from the thread that owns the sleeper.
unsafe impl Send for PreciseSleeper {}

impl PreciseSleeper {
    pub fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok()
        .filter(|h| !h.is_invalid());
        if timer.is_none() {
            tracing::warn!("High-resolution waitable timer unavailable; using thread::sleep pacing");
        }
        Self { timer }
    }

    pub fn sleep(&self, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        if let Some(timer) = self.timer {
            // Negative due time = relative interval in 100ns units.
            let due = -((dur.as_nanos() / 100).max(1) as i64);
            let armed = unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) };
            if armed.is_ok() {
                unsafe {
                    WaitForSingleObject(timer, INFINITE);
                }
                return;
            }
        }
        std::thread::sleep(dur);
    }

    /// Sleep until `deadline` (returns immediately if it already passed).
    pub fn sleep_until(&self, deadline: Instant) {
        let now = Instant::now();
        if deadline > now {
            self.sleep(deadline - now);
        }
    }
}

impl Drop for PreciseSleeper {
    fn drop(&mut self) {
        if let Some(h) = self.timer.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

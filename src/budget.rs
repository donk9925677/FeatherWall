use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{FILETIME, HANDLE},
    System::Threading::{GetCurrentProcess, GetProcessTimes},
};

fn ticks_for(process: HANDLE) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [create, exit, kernel, user] = &mut times;
    unsafe {
        GetProcessTimes(process, create, exit, kernel, user).ok()?;
    }
    let value = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some(value(kernel) + value(user))
}

fn percent(delta: u64, wall: Duration, cores: usize) -> f64 {
    delta as f64 / 100_000.0 / wall.as_secs_f64() / cores as f64
}

pub struct Budget {
    timestamp: Instant,
    baseline: u64,
    cores: usize,
    child: Option<HANDLE>,
}

impl Budget {
    pub fn new() -> Option<Self> {
        Self::with_child(None)
    }

    pub fn with_child(child: Option<HANDLE>) -> Option<Self> {
        Some(Self {
            timestamp: Instant::now(),
            baseline: Self::ticks(child)?,
            cores: std::thread::available_parallelism().ok()?.get(),
            child,
        })
    }
    fn ticks(child: Option<HANDLE>) -> Option<u64> {
        let host = ticks_for(unsafe { GetCurrentProcess() })?;
        Some(host + child.map(ticks_for).unwrap_or(Some(0))?)
    }
    pub fn sample(&mut self) -> Option<f64> {
        let elapsed = self.timestamp.elapsed();
        if elapsed < Duration::from_secs(10) {
            return None;
        }
        let now = Self::ticks(self.child)?;
        let pct = percent(now.saturating_sub(self.baseline), elapsed, self.cores);
        self.timestamp = Instant::now();
        self.baseline = now;
        Some(pct)
    }
}

#[test]
fn normalized_to_whole_machine() {
    assert!((percent(1_200_000, Duration::from_secs(10), 12) - 0.1).abs() < 1e-8);
    assert!(percent(1_300_000, Duration::from_secs(10), 12) > 0.1);
    assert_eq!(percent(0, Duration::from_secs(10), 1), 0.0);
}

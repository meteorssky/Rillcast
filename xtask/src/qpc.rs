//! QPC observations in 100 ns units, for capture diagnostics only.
use std::io;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub struct QpcClock {
    frequency: i64,
}
impl QpcClock {
    pub fn new() -> io::Result<Self> {
        let mut frequency = 0_i64;
        // SAFETY: the pointer refers to valid writable storage for the duration of the call.
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if frequency <= 0 {
            return Err(io::Error::other("invalid QPC frequency"));
        }
        Ok(Self { frequency })
    }
    pub fn now_100ns(&self) -> io::Result<u64> {
        let mut counter = 0_i64;
        // SAFETY: the pointer refers to valid writable storage for the duration of the call.
        if unsafe { QueryPerformanceCounter(&mut counter) } == 0 {
            return Err(io::Error::last_os_error());
        }
        convert(counter, self.frequency)
    }
}

fn convert(counter: i64, frequency: i64) -> io::Result<u64> {
    if counter < 0 || frequency <= 0 {
        return Err(io::Error::other("invalid QPC value"));
    }
    let ticks = i128::from(counter) * 10_000_000 / i128::from(frequency);
    u64::try_from(ticks).map_err(|_| io::Error::other("QPC timestamp overflow"))
}

#[cfg(test)]
mod tests {
    use super::{QpcClock, convert};
    #[test]
    fn converts_without_float_rounding_and_rejects_invalid_values() {
        assert_eq!(convert(12_345_678, 10_000_000).ok(), Some(12_345_678));
        assert_eq!(convert(3, 2).ok(), Some(15_000_000));
        assert!(convert(-1, 10).is_err());
        assert!(convert(1, 0).is_err());
        assert!(convert(i64::MAX, 1).is_err());
    }

    #[test]
    fn system_counter_is_monotonic() -> std::io::Result<()> {
        let clock = QpcClock::new()?;
        let first = clock.now_100ns()?;
        let second = clock.now_100ns()?;
        assert!(first > 0 && second >= first);
        Ok(())
    }
}

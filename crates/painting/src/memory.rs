//! Whether there is room for a large piece of work.
//!
//! The amount of geometry has no fixed limit. Work that would need more memory than
//! the computer has free is refused before it begins, because running out half way
//! would end the program and lose what is not saved.

use std::fmt;

/// Left to the rest of the system.
const RESERVE: u64 = 1 << 30;
/// Less than this is not worth a look.
const SMALL: u64 = 64 << 20;

/// There is not enough free memory for something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortage {
    /// Bytes that the work would take.
    pub needed: u64,
    /// Bytes that it could have.
    pub free: u64,
}

impl fmt::Display for Shortage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [needed, free] = [self.needed, self.free].map(|n| n as f64 / 1.0e9);
        write!(
            f,
            "This would need about {needed:.1} GB of memory, and {free:.1} GB are free. Close other programs or use less geometry."
        )
    }
}

impl std::error::Error for Shortage {}

/// Bytes that programs can still get without pushing others out of memory, if the
/// system tells.
pub fn available() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kilobytes: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kilobytes * 1024)
}

/// Bytes that work may take now, if the system tells.
pub fn room() -> Option<u64> {
    available().map(|bytes| bytes.saturating_sub(RESERVE))
}

/// Refuse work that needs more bytes than there are.
pub fn room_for(needed: u64) -> Result<(), Shortage> {
    if needed < SMALL {
        return Ok(());
    }
    compared(needed, available())
}

/// A system that does not tell is trusted to have enough.
fn compared(needed: u64, available: Option<u64>) -> Result<(), Shortage> {
    match available.map(|bytes| bytes.saturating_sub(RESERVE)) {
        Some(free) if needed > free => Err(Shortage { needed, free }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_does_not_fit_is_refused_with_both_amounts() {
        let refused = compared(12_000_000_000, Some(9_073_741_824)).unwrap_err();
        let text = refused.to_string();
        assert!(text.contains("12.0 GB"), "{text}");
        assert!(text.contains("8.0 GB are free"), "{text}");
        assert!(compared(7_000_000_000, Some(9_073_741_824)).is_ok());
        assert!(compared(u64::MAX, None).is_ok());
        assert!(room_for(1000).is_ok());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_system_tells_how_much_is_free() {
        assert!(available().unwrap() > 0);
        assert!(room_for(u64::MAX).is_err());
    }
}

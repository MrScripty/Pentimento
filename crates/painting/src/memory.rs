//! Whether there is room for a large piece of work.
//!
//! The amount of geometry has no fixed limit. Work that would need more memory than
//! the computer has free is refused before it begins, because running out half way
//! would end the program and lose what is not saved.

use std::fmt;

/// Largest allowance for other applications on a machine with ample RAM.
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
        let [needed, free] = [self.needed, self.free].map(amount);
        write!(
            f,
            "This would need about {needed} of memory, and {free} are free. Close other programs and try again."
        )
    }
}

/// A readable memory or device buffer size, including small allocations.
pub fn amount(bytes: u64) -> String {
    match bytes {
        0..=999_999 => format!("{bytes} bytes"),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1.0e6),
        _ => format!("{:.1} GB", bytes as f64 / 1.0e9),
    }
}

impl std::error::Error for Shortage {}

/// Memory added by a sequence of operations. Results stay in memory together,
/// but the temporary arrays are released after each operation.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Workspace {
    pub retained: u64,
    pub temporary: u64,
}

impl Workspace {
    pub fn include(&mut self, part: Self) {
        self.retained = self.retained.saturating_add(part.retained);
        self.temporary = self.temporary.max(part.temporary);
    }

    /// An additional array that remains in the result.
    pub fn keep<T>(&mut self, count: usize) {
        let bytes = (count as u64).saturating_mul(size_of::<T>() as u64);
        self.retained = self.retained.saturating_add(bytes);
    }

    pub fn bytes(self) -> u64 {
        self.retained.saturating_add(self.temporary)
    }

    /// Check even a small project against a constrained process's budget.
    pub fn check(self) -> Result<(), Shortage> {
        compared(self.bytes(), room())
    }
}

/// Bytes that programs can still get without pushing others out of memory, if the
/// system tells.
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn physical() -> Option<u64> {
    let mut system = sysinfo::System::new();
    system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
    (system.total_memory() != 0).then(|| system.available_memory())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn physical() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kilobytes: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kilobytes.checked_mul(1024)
}

// Containers and supervised processes may have much less memory than the
// host. A small reserve in that budget covers bookkeeping and worker stacks.
// The host's reserve is applied only to physical memory.
#[cfg(target_os = "linux")]
#[path = "memory_linux.rs"]
mod linux;

fn usable(bytes: u64) -> u64 {
    bytes - (bytes / 8).min(RESERVE)
}

fn remaining(physical: Option<u64>, reserve: bool) -> Option<u64> {
    let free = physical.map(|n| if reserve { usable(n) } else { n });
    #[cfg(target_os = "linux")]
    let free = free.into_iter().chain(linux::remaining(reserve)).min();
    #[cfg(target_arch = "wasm32")]
    let free = Some(free.unwrap_or(u32::MAX as u64).min(u32::MAX as u64));
    free
}

/// Free memory, including any smaller process or container limit.
pub fn available() -> Option<u64> {
    remaining(physical(), false)
}

/// Bytes that work may take now, if the system tells.
pub fn room() -> Option<u64> {
    remaining(physical(), true)
}

/// Refuse work that needs more bytes than there are.
pub fn room_for(needed: u64) -> Result<(), Shortage> {
    if needed < SMALL {
        return Ok(());
    }
    compared(needed, room())
}

/// A system that does not tell is trusted to have enough.
fn compared(needed: u64, available: Option<u64>) -> Result<(), Shortage> {
    match available {
        Some(free) if needed > free => Err(Shortage { needed, free }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successive_operations_reuse_only_temporary_memory() {
        let mut work = Workspace::default();
        work.keep::<u32>(7);
        work.include(Workspace {
            retained: 10,
            temporary: 6,
        });
        work.include(Workspace {
            retained: 15,
            temporary: 4,
        });
        assert_eq!(work.bytes(), 28 + 10 + 15 + 6);
        work.include(Workspace {
            retained: u64::MAX,
            temporary: 0,
        });
        assert_eq!(work.bytes(), u64::MAX);
    }

    #[test]
    fn smaller_machines_can_still_open_projects_that_fit() {
        assert_eq!(usable(0), 0);
        assert_eq!(usable(512 << 20), 448 << 20);
        assert_eq!(usable(32 << 30), 31 << 30);
        let problem = compared(4 << 20, Some(2048)).unwrap_err().to_string();
        assert!(
            problem.contains("4.2 MB") && problem.contains("2048 bytes"),
            "{problem}"
        );
    }

    #[test]
    fn work_that_does_not_fit_is_refused_with_both_amounts() {
        let refused = compared(12_000_000_000, Some(8_000_000_000)).unwrap_err();
        let text = refused.to_string();
        assert!(text.contains("12.0 GB"), "{text}");
        assert!(text.contains("8.0 GB are free"), "{text}");
        assert!(compared(7_000_000_000, Some(9_073_741_824)).is_ok());
        assert!(compared(u64::MAX, None).is_ok());
        assert!(room_for(1000).is_ok());
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn the_system_tells_how_much_is_free() {
        assert!(available().unwrap() > 0);
        assert!(room_for(u64::MAX).is_err());
    }
}

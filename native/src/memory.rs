//! Testable memory policy for one MPR preparation.
//!
//! The policy uses controlled CPU allocation estimates in bytes:
//! compact HU storage, metadata, read/ZIP/decode working buffers, visible
//! plane buffers and one temporary replacement plane. It is not a measurement
//! of process RSS or GPU texture memory; the OS/UI reserve leaves room for
//! those and for allocations outside MPR.
//!
//! On Linux the limit is the tightest reliable estimate of:
//! - `/proc/meminfo` `MemAvailable` (not `MemTotal` and not swap),
//! - cgroup v2 (or v1) finite limit minus current usage,
//! - process address-space soft limit minus `VmSize`.
//! The reserve is `max(256 MiB, limit / 4)`. Without a reliable estimate the
//! documented conservative fallback is 1 GiB.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::fs;

/// Binary mebibyte used in policy constants and user-facing messages.
pub const MIB: u64 = 1024 * 1024;
/// Conservative limit when no reliable memory estimate is available.
pub const FALLBACK_BUDGET_BYTES: u64 = 1024 * MIB;
/// Minimum reserve kept for the OS, UI and GPU staging.
pub const MIN_OS_UI_RESERVE_BYTES: u64 = 256 * MIB;
const RESERVE_DENOMINATOR: u64 = 4;
#[cfg(target_os = "linux")]
const UNLIMITED_CGROUP_V1: u64 = 1_u64 << 60;

/// Point-in-time resource estimates supplied by a testable source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemorySnapshot {
    /// Linux `MemAvailable` in bytes (not total RAM and not swap).
    pub available_bytes: Option<u64>,
    /// Tightest finite cgroup limit minus current usage, in bytes.
    pub cgroup_headroom_bytes: Option<u64>,
    /// Finite address-space soft limit minus current `VmSize`, in bytes.
    pub process_headroom_bytes: Option<u64>,
}

/// Injectable source of system memory estimates.
pub type MemorySource = Arc<dyn Fn() -> MemorySnapshot + Send + Sync>;

/// Default source used by the application.
pub fn default_memory_source() -> MemorySource {
    Arc::new(system_memory_snapshot)
}

/// Turn a snapshot into the byte budget for controlled MPR allocations.
/// Ignore total RAM and swap; take only reliable available/headroom values.
pub fn policy_budget_bytes(snapshot: MemorySnapshot) -> usize {
    let limit = [
        snapshot.available_bytes,
        snapshot.cgroup_headroom_bytes,
        snapshot.process_headroom_bytes,
    ]
    .into_iter()
    .flatten()
    .min();
    let budget = match limit {
        Some(limit) => {
            let reserve = MIN_OS_UI_RESERVE_BYTES.max(limit / RESERVE_DENOMINATOR);
            limit.saturating_sub(reserve)
        }
        None => FALLBACK_BUDGET_BYTES,
    };
    usize::try_from(budget).unwrap_or(usize::MAX)
}

/// Read the current platform estimate without touching files on non-Linux.
pub fn system_memory_snapshot() -> MemorySnapshot {
    #[cfg(target_os = "linux")]
    {
        linux_memory_snapshot()
    }
    #[cfg(not(target_os = "linux"))]
    {
        MemorySnapshot::default()
    }
}

#[cfg(target_os = "linux")]
fn linux_memory_snapshot() -> MemorySnapshot {
    let available_bytes = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| parse_meminfo_available(&text));
    let cgroup_headroom_bytes = cgroup_headroom();
    let process_headroom_bytes = process_headroom();
    MemorySnapshot {
        available_bytes,
        cgroup_headroom_bytes,
        process_headroom_bytes,
    }
}

#[cfg(target_os = "linux")]
fn cgroup_headroom() -> Option<u64> {
    let text = fs::read_to_string("/proc/self/cgroup").ok()?;
    let root = Path::new("/sys/fs/cgroup");
    cgroup_v2_headroom(&text, root).or_else(|| cgroup_v1_headroom(&text, &root.join("memory")))
}

#[cfg(target_os = "linux")]
fn cgroup_v2_headroom(proc_text: &str, mount: &Path) -> Option<u64> {
    let relative = parse_cgroup_v2_path(proc_text)?;
    let dirs = cgroup_dirs(mount, relative)?;
    let mut headroom: Option<u64> = None;
    for dir in dirs.iter().rev() {
        let Some(max_text) = fs::read_to_string(dir.join("memory.max")).ok() else {
            continue;
        };
        let Some(limit) = parse_cgroup_limit(&max_text) else {
            continue;
        };
        let Some(current_text) = fs::read_to_string(dir.join("memory.current")).ok() else {
            continue;
        };
        let Some(current) = parse_cgroup_current(&current_text) else {
            continue;
        };
        let available = limit.saturating_sub(current);
        headroom = Some(headroom.map_or(available, |old| old.min(available)));
    }
    headroom
}

#[cfg(target_os = "linux")]
fn cgroup_v1_headroom(proc_text: &str, mount: &Path) -> Option<u64> {
    let relative = parse_cgroup_v1_path(proc_text)?;
    let dirs = cgroup_dirs(mount, relative)?;
    let mut headroom: Option<u64> = None;
    for dir in dirs.iter().rev() {
        let Some(limit_text) = fs::read_to_string(dir.join("memory.limit_in_bytes")).ok() else {
            continue;
        };
        let Some(limit) = parse_cgroup_current(&limit_text) else {
            continue;
        };
        if limit >= UNLIMITED_CGROUP_V1 {
            continue;
        }
        let Some(current_text) = fs::read_to_string(dir.join("memory.usage_in_bytes")).ok() else {
            continue;
        };
        let Some(current) = parse_cgroup_current(&current_text) else {
            continue;
        };
        let available = limit.saturating_sub(current);
        headroom = Some(headroom.map_or(available, |old| old.min(available)));
    }
    headroom
}

#[cfg(target_os = "linux")]
fn process_headroom() -> Option<u64> {
    let limits = fs::read_to_string("/proc/self/limits").ok()?;
    let soft = parse_proc_soft_limit(&limits, "Max address space")?;
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let vm_size = parse_status_kib(&status, "VmSize:")?;
    Some(soft.saturating_sub(vm_size))
}

fn parse_meminfo_available(text: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("MemAvailable:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let value = parts.next()?.parse::<u64>().ok()?;
        if parts.next()? != "kB" {
            return None;
        }
        return value.checked_mul(1024);
    }
    None
}

fn parse_cgroup_limit(text: &str) -> Option<u64> {
    let token = text.split_whitespace().next()?;
    if token == "max" {
        return None;
    }
    token.parse::<u64>().ok()
}

fn parse_cgroup_current(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse::<u64>().ok()
}

fn parse_cgroup_v2_path(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let path = line.strip_prefix("0::")?;
        path.starts_with('/').then_some(path)
    })
}

fn parse_cgroup_v1_path(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        let mut parts = line.splitn(3, ':');
        let _hierarchy = parts.next()?;
        let controllers = parts.next()?;
        let path = parts.next()?;
        (controllers
            .split(',')
            .any(|controller| controller == "memory")
            && path.starts_with('/'))
        .then_some(path)
    })
}

fn cgroup_dirs(mount: &Path, relative: &str) -> Option<Vec<PathBuf>> {
    if !relative.starts_with('/') {
        return None;
    }
    let mut dirs = vec![mount.to_path_buf()];
    for component in relative.split('/') {
        if component.is_empty() {
            continue;
        }
        if component == "." || component == ".." {
            return None;
        }
        let next = dirs.last()?.join(component);
        dirs.push(next);
    }
    Some(dirs)
}

fn parse_proc_soft_limit(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        if !matches!(rest.chars().next(), Some(' ' | '\t')) {
            continue;
        }
        let soft = rest.split_whitespace().next()?;
        if soft == "unlimited" {
            return None;
        }
        return soft.parse::<u64>().ok();
    }
    None
}

fn parse_status_kib(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let value = parts.next()?.parse::<u64>().ok()?;
        if parts.next()? != "kB" {
            return None;
        }
        return value.checked_mul(1024);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_uses_available_not_total_and_keeps_reserve() {
        let meminfo = "MemTotal:       16384000 kB\n\
MemFree:          100000 kB\n\
MemAvailable:     200000 kB\n\
SwapFree:        4000000 kB\n";
        assert_eq!(parse_meminfo_available(meminfo), Some(200_000 * 1024));
        assert_eq!(parse_meminfo_available("MemTotal: 1 kB\n"), None);

        let snapshot = MemorySnapshot {
            available_bytes: Some(4 * MIN_OS_UI_RESERVE_BYTES),
            cgroup_headroom_bytes: None,
            process_headroom_bytes: None,
        };
        assert_eq!(
            policy_budget_bytes(snapshot),
            3 * usize::try_from(MIN_OS_UI_RESERVE_BYTES).unwrap()
        );
    }

    #[test]
    fn policy_takes_tightest_limit_and_handles_boundary_overflow_and_unknown() {
        let available = 16 * MIN_OS_UI_RESERVE_BYTES;
        let cgroup = 4 * MIN_OS_UI_RESERVE_BYTES;
        let process = 8 * MIN_OS_UI_RESERVE_BYTES;
        let snapshot = MemorySnapshot {
            available_bytes: Some(available),
            cgroup_headroom_bytes: Some(cgroup),
            process_headroom_bytes: Some(process),
        };
        let cgroup_usize = usize::try_from(cgroup).unwrap();
        let reserve = usize::try_from(MIN_OS_UI_RESERVE_BYTES)
            .unwrap()
            .max(cgroup_usize / 4);
        assert_eq!(policy_budget_bytes(snapshot), cgroup_usize - reserve);

        let unknown = MemorySnapshot::default();
        assert_eq!(
            policy_budget_bytes(unknown),
            usize::try_from(FALLBACK_BUDGET_BYTES).unwrap_or(usize::MAX)
        );
        let zero = MemorySnapshot {
            available_bytes: Some(0),
            ..Default::default()
        };
        assert_eq!(policy_budget_bytes(zero), 0);
        let at_reserve = MemorySnapshot {
            available_bytes: Some(MIN_OS_UI_RESERVE_BYTES),
            ..Default::default()
        };
        assert_eq!(policy_budget_bytes(at_reserve), 0);
        let over = MemorySnapshot {
            available_bytes: Some(u64::MAX),
            ..Default::default()
        };
        assert_eq!(
            policy_budget_bytes(over),
            usize::try_from(u64::MAX - u64::MAX / 4).unwrap_or(usize::MAX)
        );
    }

    #[test]
    fn linux_parsers_read_cgroup_limits_and_process_headroom() {
        assert_eq!(parse_cgroup_limit("max\n"), None);
        assert_eq!(parse_cgroup_limit("536870912\n"), Some(536_870_912));
        assert_eq!(parse_cgroup_current("12345\n"), Some(12_345));
        assert_eq!(
            parse_cgroup_v2_path("0::/user.slice/session-1.scope\n"),
            Some("/user.slice/session-1.scope")
        );
        assert_eq!(parse_cgroup_v2_path("1:memory:/legacy\n"), None);
        assert_eq!(
            parse_cgroup_v1_path("4:memory,cpu:/docker/abc\n"),
            Some("/docker/abc")
        );
        assert_eq!(parse_cgroup_v1_path("0::/\n"), None);

        let dirs = cgroup_dirs(Path::new("/sys/fs/cgroup"), "/user.slice/app").unwrap();
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/sys/fs/cgroup"),
                PathBuf::from("/sys/fs/cgroup/user.slice"),
                PathBuf::from("/sys/fs/cgroup/user.slice/app"),
            ]
        );
        assert!(cgroup_dirs(Path::new("/sys/fs/cgroup"), "/../etc").is_none());
        assert!(cgroup_dirs(Path::new("/sys/fs/cgroup"), "relative").is_none());

        let limits = "Limit                     Soft Limit           Hard Limit           Units\n\
Max address space         unlimited            unlimited            bytes\n\
Max data size             2147483648           2147483648           bytes\n";
        assert_eq!(parse_proc_soft_limit(limits, "Max address space"), None);
        assert_eq!(
            parse_proc_soft_limit(limits, "Max data size"),
            Some(2_147_483_648)
        );
        let status = "Name:\tkddv-native\n\
VmSize:\t    1048576 kB\n\
VmRSS:\t      2048 kB\n";
        assert_eq!(
            parse_status_kib(status, "VmSize:"),
            Some(1024 * 1024 * 1024)
        );
        assert_eq!(parse_status_kib(status, "VmRSS:"), Some(2048 * 1024));
        assert_eq!(parse_status_kib(status, "Missing:"), None);
    }
}

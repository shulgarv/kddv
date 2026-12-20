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

use crate::frame::CoverageMask;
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

/// Controlled bytes of one visible MPR plane: `f64` HU slots plus its
/// one-bit coverage mask, matching `frame::Image::bytes_used` worst case.
pub fn plane_storage_bytes(pixels: usize) -> Option<usize> {
    let hu_bytes = pixels.checked_mul(std::mem::size_of::<f64>())?;
    let mask_bytes = CoverageMask::bytes_for(pixels)?;
    hu_bytes.checked_add(mask_bytes)
}

/// Controlled display storage of a linked pair of MPR dates. Masks are
/// included; old and new panes are counted together while a view is prepared
/// for atomic publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairPanelPeak {
    /// One pane per date in the shared projection, worst projection.
    pub pair_bytes: usize,
    /// Three panes of one date while the other date's pane is retained
    /// (correction transition), including masks.
    pub triptych_bytes: usize,
    /// Retained old panes plus the new view prepared before publication.
    pub transition_bytes: usize,
}

/// Calculate controlled display bytes for the pair from per-date pane pixel
/// counts `[axial, sagittal, coronal]`. `retained_old_bytes` is the already
/// displayed state kept while new panes are prepared (zero on first entry).
pub fn pair_panel_peak(
    plane_pixels: [[usize; 3]; 2],
    retained_old_bytes: usize,
) -> Option<PairPanelPeak> {
    let mut storage = [[0usize; 3]; 2];
    for (side, slots) in plane_pixels.iter().enumerate() {
        for (slot, &pixels) in slots.iter().enumerate() {
            if pixels == 0 {
                return None;
            }
            storage[side][slot] = plane_storage_bytes(pixels)?;
        }
    }
    let mut pair_bytes = 0usize;
    for slot in 0..3 {
        pair_bytes = pair_bytes.max(storage[0][slot].checked_add(storage[1][slot])?);
    }
    let max_pane = |side: usize| storage[side][0].max(storage[side][1]).max(storage[side][2]);
    let sum_panes = |side: usize| -> Option<usize> {
        storage[side][0]
            .checked_add(storage[side][1])?
            .checked_add(storage[side][2])
    };
    let triptych_bytes = [
        sum_panes(0)?.checked_add(max_pane(1))?,
        sum_panes(1)?.checked_add(max_pane(0))?,
    ]
    .into_iter()
    .max()
    .unwrap_or(0);
    let new_view_bytes = pair_bytes.max(triptych_bytes);
    // The pair view itself is the minimum old state retained during the
    // transition to a correction triptych; an explicitly supplied old view
    // (for example a triptych or rebuilt panes) may be larger.
    let old_state = retained_old_bytes.max(pair_bytes);
    let transition_bytes = old_state.checked_add(new_view_bytes)?;
    Some(PairPanelPeak {
        pair_bytes,
        triptych_bytes,
        transition_bytes,
    })
}

/// Controlled CPU inputs for a linked pair of MPR dates. Occupied session
/// bytes and the single shared build workspace are counted once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairBudgetInputs {
    /// Total controlled CPU budget for the session (policy budget or test).
    pub budget_bytes: usize,
    /// Bytes already held outside this pair: hidden places, shown frames,
    /// thumbnail cache/workers, in-flight decodes and other MPR caches.
    pub occupied_bytes: usize,
    /// Compact HU data plus metadata per date (exact or lower bound).
    pub volume_bytes: [usize; 2],
    /// One-frame read/ZIP/decode workspace per date. Only the maximum is
    /// spent because the single worker builds the dates one after another.
    pub temporary_bytes: [usize; 2],
    /// Pane pixel counts `[axial, sagittal, coronal]` per date.
    pub plane_pixels: [[usize; 3]; 2],
    /// Old panes retained while preparing the pair (zero on first entry).
    pub retained_panel_bytes: usize,
}

/// Checked controlled memory plan for a linked pair of MPR dates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairBudgetPlan {
    pub budget_bytes: usize,
    pub occupied_bytes: usize,
    /// Budget left for the pair after occupied session bytes, counted once.
    pub available_bytes: usize,
    pub volume_bytes: [usize; 2],
    pub panel: PairPanelPeak,
    /// Maximum of both per-date build workspaces, counted once.
    pub shared_temporary_bytes: usize,
    pub retained_panel_bytes: usize,
    /// Maximum working reserve during build (shared temporary plus retained
    /// old panes) or during transactional display of old and new panes.
    pub working_peak_bytes: usize,
    /// Pair-owned bytes required: both volumes plus the working peak.
    pub required_bytes: usize,
    /// Full session peak including occupied bytes counted once.
    pub peak_bytes: usize,
}

impl PairBudgetPlan {
    /// Controlled bytes demanded by the pair with `volume_bytes` substituted
    /// for the planned (or previously refined) volume storage.
    pub fn required_for(&self, volume_bytes: [usize; 2]) -> Option<usize> {
        volume_bytes[0]
            .checked_add(volume_bytes[1])?
            .checked_add(self.working_peak_bytes)
    }

    /// True when the full session peak (occupied bytes counted once) fits.
    pub fn fits(&self, volume_bytes: [usize; 2]) -> bool {
        let Some(required) = self.required_for(volume_bytes) else {
            return false;
        };
        self.occupied_bytes
            .checked_add(required)
            .is_some_and(|peak| peak <= self.budget_bytes)
    }
}

/// Plan the controlled CPU peak of a linked pair of MPR dates before any
/// allocation or read. Returns `None` on checked-arithmetic overflow or
/// invalid zero-sized panes. The estimate is a lower bound that the pair
/// builder refines from actual per-slice compact storage.
pub fn plan_pair_budget(inputs: &PairBudgetInputs) -> Option<PairBudgetPlan> {
    let panel = pair_panel_peak(inputs.plane_pixels, inputs.retained_panel_bytes)?;
    let shared_temporary_bytes = inputs.temporary_bytes[0].max(inputs.temporary_bytes[1]);
    let build_working = shared_temporary_bytes.checked_add(inputs.retained_panel_bytes)?;
    let working_peak_bytes = build_working.max(panel.transition_bytes);
    let volume_total = inputs.volume_bytes[0].checked_add(inputs.volume_bytes[1])?;
    let required_bytes = volume_total.checked_add(working_peak_bytes)?;
    let peak_bytes = inputs.occupied_bytes.checked_add(required_bytes)?;
    let available_bytes = inputs.budget_bytes.saturating_sub(inputs.occupied_bytes);
    Some(PairBudgetPlan {
        budget_bytes: inputs.budget_bytes,
        occupied_bytes: inputs.occupied_bytes,
        available_bytes,
        volume_bytes: inputs.volume_bytes,
        panel,
        shared_temporary_bytes,
        retained_panel_bytes: inputs.retained_panel_bytes,
        working_peak_bytes,
        required_bytes,
        peak_bytes,
    })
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

    #[test]
    fn n16c_plane_storage_and_pair_panels_include_masks_and_transitions() {
        // 4 pixels: 4*8 HU + one 8-byte mask word = 40 bytes.
        assert_eq!(plane_storage_bytes(4), Some(40));
        // 5 pixels still use one 8-byte mask word: 40 + 8 = 48 bytes.
        assert_eq!(plane_storage_bytes(5), Some(48));
        assert_eq!(plane_storage_bytes(0), Some(0));
        assert_eq!(plane_storage_bytes(usize::MAX), None);

        let same = pair_panel_peak([[4, 4, 4], [4, 4, 4]], 0).expect("panel peak");
        assert_eq!(same.pair_bytes, 80);
        assert_eq!(same.triptych_bytes, 160);
        // Old pair view (80) is retained while the four-pane correction view
        // (160) is prepared; all masks are already inside storage bytes.
        assert_eq!(same.transition_bytes, 240);

        let asymmetric = pair_panel_peak([[5, 4, 4], [4, 4, 4]], 0).expect("panel peak");
        // Shared projection 0: 48 + 40 = 88.
        assert_eq!(asymmetric.pair_bytes, 88);
        // Three panes of the first date plus one pane of the second: 128+40.
        assert_eq!(asymmetric.triptych_bytes, 168);
        assert_eq!(asymmetric.transition_bytes, 88 + 168);

        let retained = pair_panel_peak([[4, 4, 4], [4, 4, 4]], 300).expect("panel peak");
        assert_eq!(retained.transition_bytes, 300 + 160);
        assert!(pair_panel_peak([[0, 4, 4], [4, 4, 4]], 0).is_none());
    }

    #[test]
    fn n16c_pair_budget_counts_occupied_shared_temp_and_retained_once() {
        let inputs = PairBudgetInputs {
            budget_bytes: 10_000,
            occupied_bytes: 5_000,
            volume_bytes: [1_000, 2_000],
            temporary_bytes: [300, 700],
            plane_pixels: [[4, 4, 4], [4, 4, 4]],
            retained_panel_bytes: 0,
        };
        let plan = plan_pair_budget(&inputs).expect("pair plan");
        assert_eq!(plan.available_bytes, 5_000);
        assert_eq!(plan.shared_temporary_bytes, 700);
        assert_eq!(plan.panel.pair_bytes, 80);
        assert_eq!(plan.panel.triptych_bytes, 160);
        assert_eq!(plan.panel.transition_bytes, 240);
        // max(shared temp 700, transition 240), not 700 twice.
        assert_eq!(plan.working_peak_bytes, 700);
        assert_eq!(plan.required_bytes, 3_000 + 700);
        assert_eq!(plan.peak_bytes, 5_000 + 3_700);
        assert!(plan.fits([1_000, 2_000]));
        assert!(plan.fits([1_000, 2_001]));
        assert!(!plan.fits([1_000, 4_301]));
        assert_eq!(plan.required_for([1_100, 2_200]), Some(4_000));
        assert_eq!(plan.required_for([usize::MAX, 1]), None);

        let tight = PairBudgetInputs {
            budget_bytes: 8_699,
            ..inputs
        };
        let tight = plan_pair_budget(&tight).expect("tight pair plan");
        assert!(!tight.fits([1_000, 2_000]));
        let exact = PairBudgetInputs {
            budget_bytes: 8_700,
            ..inputs
        };
        let exact = plan_pair_budget(&exact).expect("exact pair plan");
        assert!(exact.fits([1_000, 2_000]));

        let retained = PairBudgetInputs {
            retained_panel_bytes: 100,
            ..inputs
        };
        let retained = plan_pair_budget(&retained).expect("retained pair plan");
        assert_eq!(retained.panel.transition_bytes, 100 + 160);
        assert_eq!(retained.working_peak_bytes, 700 + 100);
        assert_eq!(retained.required_bytes, 3_000 + 800);

        let occupied_over = PairBudgetInputs {
            budget_bytes: 100,
            occupied_bytes: 5_000,
            ..inputs
        };
        let occupied_over = plan_pair_budget(&occupied_over).expect("over occupied");
        assert_eq!(occupied_over.available_bytes, 0);
        assert!(!occupied_over.fits([1_000, 2_000]));
        assert_eq!(occupied_over.peak_bytes, 5_000 + 3_700);
    }

    #[test]
    fn n16c_pair_budget_overflow_is_rejected() {
        let inputs = PairBudgetInputs {
            budget_bytes: usize::MAX,
            occupied_bytes: usize::MAX,
            volume_bytes: [usize::MAX, 1],
            temporary_bytes: [0, 0],
            plane_pixels: [[4, 4, 4], [4, 4, 4]],
            retained_panel_bytes: 0,
        };
        assert!(plan_pair_budget(&inputs).is_none());
        let retained_overflow = PairBudgetInputs {
            budget_bytes: usize::MAX,
            occupied_bytes: 0,
            volume_bytes: [0, 0],
            temporary_bytes: [0, 0],
            plane_pixels: [[4, 4, 4], [4, 4, 4]],
            retained_panel_bytes: usize::MAX,
        };
        assert!(plan_pair_budget(&retained_overflow).is_none());
    }
}

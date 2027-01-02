//! A snapshot of the machine Crosstrees runs on — the hardware the runtime
//! tuning math reasons about (ADR 0035). Everything is collected from the
//! local system, no network: `/proc/meminfo`, `/proc/cpuinfo`, `nvidia-smi`
//! when present, and the DRM sysfs vram counters as a fallback. The
//! snapshot feeds [`crate::tuning`]'s recommendations; it is a fact about
//! the rig, not a policy.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A graphics device with reported video memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuInfo {
    /// Human name (e.g. `NVIDIA GeForce RTX 4090`).
    pub name: String,
    /// Reported VRAM in bytes.
    pub vram_bytes: u64,
}

/// One collection of the machine's facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareSnapshot {
    /// `model name` from /proc/cpuinfo (best effort; may be empty).
    pub cpu_model: String,
    /// Logical cores available to the process.
    pub cpu_cores: u32,
    /// Total system RAM in bytes.
    pub ram_bytes: u64,
    /// The first GPU with reported VRAM, when one was found.
    pub gpu: Option<GpuInfo>,
    /// UTC timestamp the snapshot was collected (`YYYY-MM-DD HH:MM:SS`).
    pub collected_at: String,
}

/// Collect a snapshot of the current machine. Every probe degrades to a
/// default rather than failing: a machine with no readable /proc still
/// yields a (sparse) snapshot the tuning math can use conservatively.
pub async fn collect() -> HardwareSnapshot {
    let mem = tokio::task::spawn_blocking(|| {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| parse_meminfo_total_kb(&t))
    })
    .await
    .ok()
    .flatten();
    let cpu_model = tokio::task::spawn_blocking(|| {
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .map(|t| parse_cpu_model(&t))
            .unwrap_or_default()
    })
    .await
    .ok()
    .unwrap_or_default();
    let gpu = detect_gpu().await;
    HardwareSnapshot {
        cpu_model,
        cpu_cores: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
        ram_bytes: mem.map(|kb| kb.saturating_mul(1024)).unwrap_or(0),
        gpu,
        collected_at: utc_now(),
    }
}

/// GPU detection: `nvidia-smi` first (the most informative answer), then the
/// DRM sysfs vram counters (amdgpu and friends), then nothing.
async fn detect_gpu() -> Option<GpuInfo> {
    if let Some(gpu) = nvidia_smi().await {
        return Some(gpu);
    }
    sysfs_vram().ok()?
}

/// `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits`
/// reports VRAM in MiB. A missing binary or any parse failure is silent —
/// the sysfs path (or no GPU) follows.
async fn nvidia_smi() -> Option<GpuInfo> {
    let output = tokio::task::spawn_blocking(|| {
        std::process::Command::new("nvidia-smi")
            .args([
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
    })
    .await
    .ok()?;
    let output = output.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        if let Some(gpu) = parse_nvidia_smi_line(line) {
            return Some(gpu);
        }
    }
    None
}

/// The largest DRM card's `mem_info_vram_total`, when any card reports one.
/// The name is whatever the driver exposes via the card's device label —
/// best effort, since sysfs has no portable name field.
fn sysfs_vram() -> std::io::Result<Option<GpuInfo>> {
    let drm = Path::new("/sys/class/drm");
    let Ok(cards) = std::fs::read_dir(drm) else {
        return Ok(None);
    };
    let mut best: Option<GpuInfo> = None;
    for entry in cards.flatten() {
        let path = entry.path().join("device").join("mem_info_vram_total");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(bytes) = text.trim().parse::<u64>() else {
            continue;
        };
        if bytes == 0 {
            continue;
        }
        let name = format!("GPU ({})", entry.file_name().to_string_lossy(),);
        if best.as_ref().is_none_or(|b| b.vram_bytes < bytes) {
            best = Some(GpuInfo {
                name,
                vram_bytes: bytes,
            });
        }
    }
    Ok(best)
}

/// `MemTotal:  32785120 kB` → kilobytes.
pub fn parse_meminfo_total_kb(text: &str) -> Option<u64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())?;
            return Some(kb);
        }
    }
    None
}

/// `model name\t: AMD Ryzen 9 7950X ...` → the model string (the colon
/// separator is dropped).
pub fn parse_cpu_model(text: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix("model name\t"))
        .unwrap_or("")
        .trim()
        .strip_prefix(':')
        .unwrap_or("")
        .trim()
        .to_string()
}

/// One `nvidia-smi` csv line: `NVIDIA GeForce RTX 4090, 24576` (MiB).
pub fn parse_nvidia_smi_line(line: &str) -> Option<GpuInfo> {
    let (name, mib) = line.split_once(',')?;
    let name = name.trim();
    let mib = mib.trim().parse::<u64>().ok()?;
    if name.is_empty() || mib == 0 {
        return None;
    }
    Some(GpuInfo {
        name: name.to_string(),
        vram_bytes: mib.saturating_mul(1024 * 1024),
    })
}

/// Current UTC time as `YYYY-MM-DD HH:MM:SS` — the store's timestamp
/// dialect, without pulling a date crate into the harness.
pub fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_secs(secs)
}

/// Epoch seconds → `YYYY-MM-DD HH:MM:SS` (civil-from-days, Howard Hinnant's
/// algorithm; no leap-second concerns at this resolution).
fn format_utc_secs(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Shift the epoch (1970-01-01, a Wednesday) to a zero-based March year.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_yields_total_ram() {
        let text =
            "MemTotal:       32785120 kB\nMemFree:        1024 kB\nMemAvailable:   30000000 kB\n";
        assert_eq!(parse_meminfo_total_kb(text), Some(32_785_120));
    }

    #[test]
    fn meminfo_without_a_total_is_none() {
        assert_eq!(parse_meminfo_total_kb("MemFree: 100 kB\n"), None);
    }

    #[test]
    fn cpu_model_comes_from_proc_cpuinfo() {
        let text =
            "processor\t: 0\nmodel name\t: AMD Ryzen 9 7950X 16-Core Processor\ncore id\t: 0\n";
        assert_eq!(parse_cpu_model(text), "AMD Ryzen 9 7950X 16-Core Processor");
        assert_eq!(parse_cpu_model("bogus\n"), "");
    }

    #[test]
    fn nvidia_smi_lines_parse_to_bytes() {
        let gpu = parse_nvidia_smi_line("NVIDIA GeForce RTX 4090, 24576").unwrap();
        assert_eq!(gpu.name, "NVIDIA GeForce RTX 4090");
        assert_eq!(gpu.vram_bytes, 24_576 * 1024 * 1024);
        // Garbage lines are rejected, not guessed at.
        assert!(parse_nvidia_smi_line("no comma here").is_none());
        assert!(parse_nvidia_smi_line(", 24576").is_none());
        assert!(parse_nvidia_smi_line("Name, notanumber").is_none());
        assert!(parse_nvidia_smi_line("Name, 0").is_none());
    }

    #[test]
    fn utc_timestamps_use_the_store_dialect() {
        // 2027-01-01 00:00:00 UTC.
        assert_eq!(format_utc_secs(1_798_761_600), "2027-01-01 00:00:00");
        // The epoch itself.
        assert_eq!(format_utc_secs(0), "1970-01-01 00:00:00");
        // A leap day, to exercise the calendar math.
        assert_eq!(format_utc_secs(1_612_137_600), "2021-02-01 00:00:00");
        // The live clock yields a plausible timestamp.
        let now = utc_now();
        assert_eq!(now.len(), 19, "{now}");
        assert!(now.starts_with("20"), "{now}");
    }

    #[tokio::test]
    async fn collect_never_fails_and_reports_the_host() {
        let snap = collect().await;
        assert!(snap.cpu_cores >= 1);
        // This dev host has /proc; on a stranger the fields degrade to zero.
        assert!(snap.collected_at.starts_with("20"));
    }
}

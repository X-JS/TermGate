//! Remote host resource probes: CPU, memory, swap and disk usage.
//!
//! One POSIX shell command prints all sections separated by markers, so a
//! sample only needs a single SSH round trip. CPU usage needs two readings of
//! `/proc/stat`; the monitor task keeps the previous ticks between samples.

use std::collections::HashSet;
use std::time::Duration;

/// Default sampling interval used by the session info panel.
pub const DEFAULT_INTERVAL_SECS: u32 = 10;
/// Bounds accepted from user settings for the sampling interval.
pub const MIN_INTERVAL_SECS: u32 = 2;
pub const MAX_INTERVAL_SECS: u32 = 300;
/// Upper bound for a single probe command.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Convert a user-configured interval in seconds into a safe duration.
pub fn interval_from_secs(seconds: u32) -> Duration {
    Duration::from_secs(seconds.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS) as u64)
}

/// Error shown when the remote host cannot run the Linux probe command.
pub const UNSUPPORTED_ERROR: &str = "远端系统不支持资源监控（仅支持 Linux）";
/// Error shown when the probe output is missing expected data.
pub const PARSE_ERROR: &str = "无法解析远端监控输出";

const CPU_MARK: &str = "__TG_CPU__";
const MEM_MARK: &str = "__TG_MEM__";
const DF_MARK: &str = "__TG_DF__";

/// Single command that prints CPU, memory and disk sections separated by markers.
pub const PROBE_COMMAND: &str = "sh -c 'export LC_ALL=C; echo __TG_CPU__; head -n 1 /proc/stat 2>/dev/null; echo __TG_MEM__; grep -E \"^(MemTotal|MemAvailable|MemFree|SwapTotal|SwapFree):\" /proc/meminfo 2>/dev/null; echo __TG_DF__; df -Pk 2>/dev/null; true'";

/// Cumulative CPU jiffies read from `/proc/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuTicks {
    pub total: u64,
    pub idle: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiskUsage {
    pub filesystem: String,
    pub mount: String,
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub percent: f32,
}

/// Raw parsed probe result, before CPU delta computation.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeSnapshot {
    pub cpu: Option<CpuTicks>,
    pub mem_total: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub disks: Vec<DiskUsage>,
}

/// One monitor sample shown in the session info panel.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorSample {
    pub cpu_percent: Option<f32>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disks: Vec<DiskUsage>,
}

/// CPU usage percentage between two `/proc/stat` readings.
pub fn cpu_percent(previous: &CpuTicks, current: &CpuTicks) -> Option<f32> {
    let total = current.total.checked_sub(previous.total)?;
    if total == 0 {
        return None;
    }
    let idle = current.idle.saturating_sub(previous.idle).min(total);
    Some(((total - idle) as f32 / total as f32 * 100.0).clamp(0.0, 100.0))
}

/// Combine a parsed snapshot with its CPU percentage into a display sample.
pub fn build_sample(snapshot: ProbeSnapshot, cpu_percent: Option<f32>) -> MonitorSample {
    MonitorSample {
        cpu_percent: cpu_percent.map(|percent| percent.clamp(0.0, 100.0)),
        mem_total: snapshot.mem_total,
        mem_used: snapshot.mem_total.saturating_sub(snapshot.mem_available),
        swap_total: snapshot.swap_total,
        swap_used: snapshot.swap_total.saturating_sub(snapshot.swap_free),
        disks: snapshot.disks,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Cpu,
    Mem,
    Df,
}

/// Parse the combined probe output produced by [`PROBE_COMMAND`].
pub fn parse_probe(output: &str) -> Result<ProbeSnapshot, String> {
    let mut section = Section::None;
    let mut cpu = None;
    let mut mem_total = 0u64;
    let mut mem_available = None;
    let mut mem_free = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    let mut disks = Vec::new();

    for raw in output.lines() {
        let line = raw.trim();
        match line {
            CPU_MARK => {
                section = Section::Cpu;
                continue;
            }
            MEM_MARK => {
                section = Section::Mem;
                continue;
            }
            DF_MARK => {
                section = Section::Df;
                continue;
            }
            _ => {}
        }
        if line.is_empty() {
            continue;
        }
        match section {
            Section::None => {}
            Section::Cpu => {
                if cpu.is_none() && line.starts_with("cpu") {
                    cpu = parse_cpu_line(line);
                }
            }
            Section::Mem => {
                if let Some((key, bytes)) = parse_meminfo_line(line) {
                    match key {
                        "MemTotal" => mem_total = bytes,
                        "MemAvailable" => mem_available = Some(bytes),
                        "MemFree" => mem_free = bytes,
                        "SwapTotal" => swap_total = bytes,
                        "SwapFree" => swap_free = bytes,
                        _ => {}
                    }
                }
            }
            Section::Df => {
                if line.starts_with("Filesystem") {
                    continue;
                }
                let Some(disk) = parse_df_row(line) else {
                    continue;
                };
                if !disk_is_relevant(&disk) {
                    continue;
                }
                disks.push(disk);
            }
        }
    }

    if mem_total == 0 {
        return Err(if cpu.is_none() {
            UNSUPPORTED_ERROR
        } else {
            PARSE_ERROR
        }
        .into());
    }
    let mem_available = mem_available.unwrap_or(mem_free);
    // Bind mounts of the same filesystem repeat with the same device and
    // usage; keep the shortest mount path so `/` wins over container paths.
    disks.sort_by(|left, right| {
        left.mount
            .len()
            .cmp(&right.mount.len())
            .then_with(|| left.mount.cmp(&right.mount))
    });
    let mut seen = HashSet::new();
    disks.retain(|disk| seen.insert((disk.filesystem.clone(), disk.total, disk.used)));
    Ok(ProbeSnapshot {
        cpu,
        mem_total,
        mem_available,
        swap_total,
        swap_free,
        disks,
    })
}

fn parse_cpu_line(line: &str) -> Option<CpuTicks> {
    let mut values = Vec::with_capacity(8);
    for field in line.split_whitespace().skip(1) {
        if values.len() >= 8 {
            break;
        }
        values.push(field.parse::<u64>().ok()?);
    }
    if values.len() < 4 {
        return None;
    }
    let total: u64 = values.iter().sum();
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    Some(CpuTicks { total, idle })
}

fn parse_meminfo_line(line: &str) -> Option<(&str, u64)> {
    let (key, rest) = line.split_once(':')?;
    let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
    Some((key.trim(), kb.saturating_mul(1024)))
}

fn parse_df_row(line: &str) -> Option<DiskUsage> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.len() < 6 {
        return None;
    }
    let blocks_kb: u64 = tokens[1].parse().ok()?;
    let used_kb: u64 = tokens[2].parse().ok()?;
    let available_kb: u64 = tokens[3].parse().ok()?;
    let percent: f32 = tokens[4].trim_end_matches('%').parse().ok()?;
    let mount = tokens[5..].join(" ");
    Some(DiskUsage {
        filesystem: tokens[0].to_owned(),
        mount,
        total: blocks_kb.saturating_mul(1024),
        used: used_kb.saturating_mul(1024),
        available: available_kb.saturating_mul(1024),
        percent,
    })
}

fn disk_is_relevant(disk: &DiskUsage) -> bool {
    const SKIP_FILESYSTEMS: &[&str] = &[
        "tmpfs",
        "devtmpfs",
        "udev",
        "shm",
        "none",
        "ramfs",
        "nsfs",
        "squashfs",
        "proc",
        "sysfs",
        "cgroup",
        "cgroup2",
        "pstore",
        "tracefs",
        "debugfs",
        "securityfs",
        "mqueue",
        "hugetlbfs",
        "devpts",
        "autofs",
        "configfs",
        "fusectl",
    ];
    const SKIP_MOUNTS: &[&str] = &[
        "/proc",
        "/sys",
        "/dev",
        "/run",
        "/snap",
        "/var/lib/docker",
        "/var/lib/containerd",
    ];
    if disk.total == 0 || !disk.mount.starts_with('/') {
        return false;
    }
    if SKIP_FILESYSTEMS.contains(&disk.filesystem.as_str()) {
        return false;
    }
    !SKIP_MOUNTS.iter().any(|prefix| {
        disk.mount == *prefix
            || disk
                .mount
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_OUTPUT: &str = "\
__TG_CPU__
cpu  1000 0 500 8500 100 0 0 0 0 0
__TG_MEM__
MemTotal:        2048000 kB
MemAvailable:    1024000 kB
SwapTotal:       1024000 kB
SwapFree:         512000 kB
__TG_DF__
Filesystem     1024-blocks    Used Available Capacity Mounted on
/dev/sda1        104857600 20971520  78643200      22% /
tmpfs              1024000        0   1024000       0% /dev/shm
/dev/sda2         52428800 10485760  41943040      20% /data
";

    #[test]
    fn parses_probe_output() {
        let snapshot = parse_probe(SAMPLE_OUTPUT).expect("snapshot");
        let cpu = snapshot.cpu.expect("cpu ticks");
        assert_eq!(cpu.total, 10100);
        assert_eq!(cpu.idle, 8600);
        assert_eq!(snapshot.mem_total, 2048000 * 1024);
        assert_eq!(snapshot.mem_available, 1024000 * 1024);
        assert_eq!(snapshot.swap_total, 1024000 * 1024);
        assert_eq!(snapshot.swap_free, 512000 * 1024);
        let mounts: Vec<&str> = snapshot
            .disks
            .iter()
            .map(|disk| disk.mount.as_str())
            .collect();
        assert_eq!(mounts, ["/", "/data"]);
        let root = &snapshot.disks[0];
        assert_eq!(root.filesystem, "/dev/sda1");
        assert_eq!(root.total, 104857600 * 1024);
        assert_eq!(root.used, 20971520 * 1024);
        assert!((root.percent - 22.0).abs() < 0.01);
    }

    #[test]
    fn builds_sample_with_used_amounts() {
        let snapshot = parse_probe(SAMPLE_OUTPUT).expect("snapshot");
        let sample = build_sample(snapshot, Some(40.0));
        assert_eq!(sample.cpu_percent, Some(40.0));
        assert_eq!(sample.mem_used, 1024000 * 1024);
        assert_eq!(sample.swap_used, 512000 * 1024);
    }

    #[test]
    fn computes_cpu_delta() {
        let previous = CpuTicks {
            total: 100,
            idle: 80,
        };
        let current = CpuTicks {
            total: 200,
            idle: 140,
        };
        assert_eq!(cpu_percent(&previous, &current), Some(40.0));
        assert_eq!(cpu_percent(&previous, &previous), None);
    }

    #[test]
    fn clamps_monitor_interval() {
        assert_eq!(interval_from_secs(1), Duration::from_secs(MIN_INTERVAL_SECS as u64));
        assert_eq!(interval_from_secs(15), Duration::from_secs(15));
        assert_eq!(interval_from_secs(999), Duration::from_secs(MAX_INTERVAL_SECS as u64));
    }

    #[test]
    fn rejects_output_without_linux_data() {
        assert_eq!(parse_probe("").unwrap_err(), UNSUPPORTED_ERROR);
        let partial = "__TG_CPU__\ncpu  1 2 3 4\n__TG_MEM__\n";
        assert_eq!(parse_probe(partial).unwrap_err(), PARSE_ERROR);
    }

    #[test]
    fn collapses_duplicate_bind_mounts() {
        let output = "\
__TG_CPU__
cpu  1 0 0 1
__TG_MEM__
MemTotal: 1000 kB
MemAvailable: 500 kB
__TG_DF__
Filesystem 1024-blocks Used Available Capacity Mounted on
overlay 104857600 20971520 78643200 22% /
overlay 104857600 20971520 78643200 22% /var/lib/docker/rootfs/overlay2/abc/merged
overlay 104857600 20971520 78643200 22% /var/lib/docker/rootfs/overlay2/def/merged
";
        let snapshot = parse_probe(output).expect("snapshot");
        let mounts: Vec<&str> = snapshot
            .disks
            .iter()
            .map(|disk| disk.mount.as_str())
            .collect();
        assert_eq!(mounts, ["/"]);
    }

    #[test]
    fn falls_back_to_mem_free() {
        let output = "\
__TG_CPU__
cpu  1 0 0 1
__TG_MEM__
MemTotal: 1000 kB
MemFree: 400 kB
";
        let snapshot = parse_probe(output).expect("snapshot");
        assert_eq!(snapshot.mem_available, 400 * 1024);
    }
}

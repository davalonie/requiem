//! Local Linux metrics. Keep the 0.X host fields distinct from the optional cgroup v2 view.
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Default, Serialize)]
struct Usage {
    used: u64,
    total: u64,
}

#[derive(Serialize)]
struct Cgroup {
    current: u64,
    limit: Option<u64>,
    anon: Option<u64>,
    file: Option<u64>,
    kernel: Option<u64>,
    working_set: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct Stats {
    disk: Usage,
    ram: Usage,
    cpu_percent: f64,
    cgroup: Option<Cgroup>,
}

#[cfg(unix)]
fn disk(root: &Path) -> Usage {
    let Ok(s) = rustix::fs::statvfs(root) else {
        return Usage::default();
    };
    let bytes = |blocks: u64| blocks.saturating_mul(s.f_frsize);
    Usage {
        used: bytes(s.f_blocks.saturating_sub(s.f_bfree)),
        total: bytes(s.f_blocks),
    }
}
#[cfg(not(unix))]
fn disk(_: &Path) -> Usage {
    Usage::default()
}

fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        if parts.next()? != name {
            return None;
        }
        parts.next()?.parse().ok()
    })
}

fn host_ram(text: &str) -> Usage {
    let total = field(text, "MemTotal:").unwrap_or(0);
    let used = field(text, "MemAvailable:").map_or(0, |free| total.saturating_sub(free));
    Usage {
        total: total.saturating_mul(1024),
        used: used.saturating_mul(1024),
    }
}

fn group_path() -> Option<PathBuf> {
    let membership = fs::read_to_string("/proc/self/cgroup").ok()?;
    let relative = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))?;
    if Path::new(relative)
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(Path::new("/sys/fs/cgroup").join(relative))
}

fn group(root: &Path) -> Option<Cgroup> {
    let read = |file: &str| {
        fs::read_to_string(root.join(file))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let current = read("memory.current")?;
    let stat = fs::read_to_string(root.join("memory.stat")).unwrap_or_default();
    Some(Cgroup {
        current,
        limit: read("memory.max"),
        anon: field(&stat, "anon"),
        file: field(&stat, "file"),
        kernel: field(&stat, "kernel"),
        working_set: field(&stat, "inactive_file").map(|n| current.saturating_sub(n)),
    })
}

fn cpu() -> Option<(u64, u64)> {
    let data = fs::read_to_string("/proc/stat").ok()?;
    // The guest counters are included in user/nice already.
    let values: Vec<u64> = data
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    Some((values.iter().sum(), values.get(3)? + values.get(4)?))
}

pub(crate) fn sample(root: &Path) -> Stats {
    let before = cpu();
    let disk = disk(root);
    let ram = host_ram(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
    let cgroup = group_path().and_then(|path| group(&path));
    let cpu_percent = before
        .and_then(|(total, idle)| {
            std::thread::sleep(Duration::from_millis(200));
            let (end, free) = cpu()?;
            let elapsed = end.saturating_sub(total);
            (elapsed > 0).then(|| {
                100.0 * elapsed.saturating_sub(free.saturating_sub(idle)) as f64 / elapsed as f64
            })
        })
        .unwrap_or(0.);
    Stats {
        disk,
        ram,
        cpu_percent,
        cgroup,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_and_container_memory_are_separate() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        assert!(group(root).is_none());
        fs::write(root.join("memory.current"), "1000\n")?;
        fs::write(root.join("memory.max"), "max\n")?;
        fs::write(
            root.join("memory.stat"),
            "anon 300\nfile 600\nkernel 100\ninactive_file 480\n",
        )?;
        let cg = group(root).unwrap();
        assert_eq!(
            (cg.anon, cg.file, cg.kernel, cg.working_set, cg.limit),
            (Some(300), Some(600), Some(100), Some(520), None)
        );
        let ram = host_ram("MemTotal: 10000 kB\nMemAvailable: 6000 kB\n");
        assert_eq!((ram.used, ram.total), (4000 * 1024, 10000 * 1024));
        Ok(())
    }
}

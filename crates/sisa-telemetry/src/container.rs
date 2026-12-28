//! Container CPU and memory, read from the process's own cgroup v2 files. The names, units and
//! instruments are those of .NET's `Microsoft.Extensions.Diagnostics.ResourceMonitoring` on Linux
//! and of the OpenTelemetry container conventions, so one dashboard reads services in either
//! language. The request-based ones are left out: a request is a Kubernetes notion.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use opentelemetry::{KeyValue, metrics::Meter};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const SELF_CGROUP: &str = "/proc/self/cgroup";
const MEMINFO: &str = "/proc/meminfo";

// A cgroup's CPU time, in microseconds, from `cpu.stat`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CpuTimes {
    usage: u64,
    user: u64,
    system: u64,
}

// The value of `key` in a file of `key value` lines, such as `cpu.stat` or `memory.stat`.
fn stat(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(' ')?;
        (name == key).then(|| value.trim().parse().ok())?
    })
}

// A `memory.max` value: none for `max`, no limit.
fn bytes_limit(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

// The CPUs a `cpu.max` of `quota period` allows: none for `max`, no limit.
fn cpus_limit(text: &str) -> Option<f64> {
    let (quota, period) = text.trim().split_once(' ')?;
    let quota: f64 = quota.parse().ok()?;
    let period: f64 = period.parse().ok()?;
    (period > 0.0).then_some(quota / period)
}

// `MemTotal` in `/proc/meminfo`, which is in kibibytes.
fn mem_total(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kibibytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kibibytes * 1024)
}

// The process's cgroup v2 directory from `/proc/self/cgroup` (`0::/path`). In a private cgroup
// namespace, Docker's default, the path is `/` and the mount is the container's own cgroup.
fn cgroup_dir(root: &Path, self_cgroup: &str) -> Option<PathBuf> {
    let path = self_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?;
    let dir = root.join(path.trim().trim_start_matches('/'));
    Some(if dir.is_dir() { dir } else { root.to_owned() })
}

#[derive(Debug)]
struct Cgroup {
    dir: PathBuf,
    meminfo: PathBuf,
}

impl Cgroup {
    // The process's cgroup, when it has the CPU and memory files: none on macOS, under cgroup
    // v1, or in the host's root cgroup, which has no `memory.current`.
    fn find(root: &Path, self_cgroup: &Path, meminfo: &Path) -> Option<Self> {
        let dir = cgroup_dir(root, &fs::read_to_string(self_cgroup).ok()?)?;
        let cgroup = Self {
            dir,
            meminfo: meminfo.to_owned(),
        };
        (cgroup.cpu_times().is_some() && cgroup.memory_usage().is_some()).then_some(cgroup)
    }

    fn read(&self, file: &str) -> Option<String> {
        fs::read_to_string(self.dir.join(file)).ok()
    }

    fn cpu_times(&self) -> Option<CpuTimes> {
        let text = self.read("cpu.stat")?;
        Some(CpuTimes {
            usage: stat(&text, "usage_usec")?,
            user: stat(&text, "user_usec")?,
            system: stat(&text, "system_usec")?,
        })
    }

    // The CPUs the container may use: its `cpu.max`, or else every CPU the process can run on.
    fn cpu_limit(&self) -> Option<f64> {
        self.read("cpu.max")
            .and_then(|text| cpus_limit(&text))
            .or_else(|| {
                let cpus = std::thread::available_parallelism().ok()?.get();
                Some(cpus as f64)
            })
    }

    // What `docker stats` and the kubelet count: `memory.current` less the page cache the kernel
    // can take back first.
    fn memory_usage(&self) -> Option<u64> {
        let current: u64 = self.read("memory.current")?.trim().parse().ok()?;
        let inactive = self
            .read("memory.stat")
            .and_then(|text| stat(&text, "inactive_file"))
            .unwrap_or(0);
        Some(current.saturating_sub(inactive))
    }

    // The container's `memory.max`, or else the host's memory.
    fn memory_limit(&self) -> Option<u64> {
        self.read("memory.max")
            .and_then(|text| bytes_limit(&text))
            .or_else(|| mem_total(&fs::read_to_string(&self.meminfo).ok()?))
    }
}

// The CPU used since the last observation, over what the limit allowed in that time, in 0..1.
#[derive(Debug)]
struct CpuUtilization {
    last: Option<(u64, Instant)>,
}

impl CpuUtilization {
    fn observe(&mut self, usage: u64, now: Instant, cpus: f64) -> Option<f64> {
        if cpus <= 0.0 || self.last.is_some_and(|(_, time)| now <= time) {
            return None;
        }
        let (previous_usage, previous_time) = self.last.replace((usage, now))?;
        // After a counter reset the new sample is the baseline for the next interval.
        let used = usage.checked_sub(previous_usage)? as f64 / 1e6;
        let elapsed = now.duration_since(previous_time).as_secs_f64();
        Some((used / (elapsed * cpus)).clamp(0.0, 1.0))
    }
}

/// Registers the container metrics on `meter` when the process runs in a cgroup v2 container,
/// and nothing otherwise. Each export reads the files again; a file that can't be read then
/// skips its metric for that export.
pub(crate) fn register(meter: &Meter) {
    let Some(cgroup) = Cgroup::find(
        Path::new(CGROUP_ROOT),
        Path::new(SELF_CGROUP),
        Path::new(MEMINFO),
    ) else {
        return;
    };
    register_cgroup(meter, Arc::new(cgroup));
}

fn register_cgroup(meter: &Meter, cgroup: Arc<Cgroup>) {
    let cpu_time = Arc::clone(&cgroup);
    meter
        .f64_observable_counter("container.cpu.time")
        .with_unit("s")
        .with_description("CPU time used by the container")
        .with_callback(move |observer| {
            if let Some(times) = cpu_time.cpu_times() {
                observer.observe(
                    times.user as f64 / 1e6,
                    &[KeyValue::new("cpu.mode", "user")],
                );
                observer.observe(
                    times.system as f64 / 1e6,
                    &[KeyValue::new("cpu.mode", "system")],
                );
            }
        })
        .build();

    let cpu_utilization = Arc::clone(&cgroup);
    let utilization = Mutex::new(CpuUtilization {
        last: cpu_utilization
            .cpu_times()
            .map(|times| (times.usage, Instant::now())),
    });
    // OTLP and Prometheus share this callback. Read usage and time under the same
    // lock so a delayed reader cannot pair old usage with a newer timestamp.
    let sample = move || {
        let mut utilization = utilization.lock().ok()?;
        let cpus = cpu_utilization.cpu_limit()?;
        let times = cpu_utilization.cpu_times()?;
        utilization.observe(times.usage, Instant::now(), cpus)
    };
    meter
        .f64_observable_gauge("container.cpu.limit.utilization")
        .with_unit("1")
        .with_description("CPU used by the container relative to its limit")
        .with_callback(move |observer| {
            if let Some(value) = sample() {
                observer.observe(value, &[]);
            }
        })
        .build();

    let memory = Arc::clone(&cgroup);
    meter
        .i64_observable_up_down_counter("container.memory.usage")
        .with_unit("By")
        .with_description("Memory used by the container")
        .with_callback(move |observer| {
            if let Some(bytes) = memory
                .memory_usage()
                .and_then(|bytes| i64::try_from(bytes).ok())
            {
                observer.observe(bytes, &[]);
            }
        })
        .build();

    let memory_utilization = cgroup;
    meter
        .f64_observable_gauge("container.memory.limit.utilization")
        .with_unit("1")
        .with_description("Memory used by the container relative to its limit")
        .with_callback(move |observer| {
            let value = memory_utilization
                .memory_usage()
                .zip(memory_utilization.memory_limit())
                .filter(|(_, limit)| *limit > 0)
                .map(|(usage, limit)| usage as f64 / limit as f64);
            if let Some(value) = value {
                observer.observe(value, &[]);
            }
        })
        .build();
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const CPU_STAT: &str =
        "usage_usec 3000000\nuser_usec 2000000\nsystem_usec 1000000\nnr_periods 0\n";

    // A cgroup directory of fake files in the temp folder, removed on drop.
    struct FakeCgroup(PathBuf);

    impl FakeCgroup {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("sisa-telemetry-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in files {
                fs::write(dir.join(file), text).unwrap();
            }
            Self(dir)
        }

        fn cgroup(&self) -> Cgroup {
            Cgroup {
                dir: self.0.clone(),
                meminfo: self.0.join("meminfo"),
            }
        }
    }

    impl Drop for FakeCgroup {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_stat_file_is_read_by_key() {
        assert_eq!(stat(CPU_STAT, "user_usec"), Some(2_000_000));
        assert_eq!(stat(CPU_STAT, "usage"), None);
    }

    #[test]
    fn max_means_no_limit() {
        assert_eq!(cpus_limit("150000 100000\n"), Some(1.5));
        assert_eq!(cpus_limit("max 100000\n"), None);
        assert_eq!(bytes_limit("536870912\n"), Some(536_870_912));
        assert_eq!(bytes_limit("max\n"), None);
    }

    #[test]
    fn the_host_memory_is_read_from_meminfo() {
        assert_eq!(
            mem_total("MemTotal:  2048 kB\nMemFree: 1 kB\n"),
            Some(2048 * 1024)
        );
    }

    #[test]
    fn a_private_namespace_uses_the_mount_itself() {
        let root = FakeCgroup::new("namespace", &[]);

        assert_eq!(cgroup_dir(&root.0, "0::/\n"), Some(root.0.clone()));
        assert_eq!(
            cgroup_dir(&root.0, "0::/gone.scope\n"),
            Some(root.0.clone())
        );
        assert_eq!(cgroup_dir(&root.0, "12:memory:/docker/abc\n"), None);
    }

    #[test]
    fn memory_leaves_out_the_inactive_page_cache() {
        let fake = FakeCgroup::new(
            "memory",
            &[
                ("memory.current", "1000\n"),
                ("memory.stat", "anon 600\ninactive_file 300\n"),
                ("memory.max", "max\n"),
                ("meminfo", "MemTotal: 4 kB\n"),
            ],
        );
        let cgroup = fake.cgroup();

        assert_eq!(cgroup.memory_usage(), Some(700));
        assert_eq!(cgroup.memory_limit(), Some(4096));
    }

    #[test]
    fn the_cpu_limit_falls_back_to_the_cpus_available() {
        let fake = FakeCgroup::new(
            "cpu",
            &[("cpu.stat", CPU_STAT), ("cpu.max", "max 100000\n")],
        );
        let cgroup = fake.cgroup();

        assert_eq!(
            cgroup.cpu_times(),
            Some(CpuTimes {
                usage: 3_000_000,
                user: 2_000_000,
                system: 1_000_000
            })
        );
        assert!(cgroup.cpu_limit().is_some_and(|cpus| cpus >= 1.0));
    }

    #[cfg(feature = "testing")]
    #[test]
    fn a_container_exports_the_four_metrics() {
        use opentelemetry::metrics::MeterProvider;
        use opentelemetry_sdk::metrics::{
            InMemoryMetricExporter, PeriodicReader, SdkMeterProvider,
        };

        let fake = FakeCgroup::new(
            "export",
            &[
                ("cpu.stat", CPU_STAT),
                ("cpu.max", "200000 100000\n"),
                ("memory.current", "1000\n"),
                ("memory.stat", "inactive_file 200\n"),
                ("memory.max", "4000\n"),
            ],
        );
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();

        register_cgroup(&provider.meter("test"), Arc::new(fake.cgroup()));
        provider.force_flush().unwrap();

        let exported = exporter.get_finished_metrics().unwrap();
        let mut names: Vec<(String, String)> = exported
            .iter()
            .flat_map(|resource| resource.scope_metrics())
            .flat_map(|scope| scope.metrics())
            .map(|metric| (metric.name().to_owned(), metric.unit().to_owned()))
            .collect();
        names.sort();
        let expected = [
            ("container.cpu.limit.utilization", "1"),
            ("container.cpu.time", "s"),
            ("container.memory.limit.utilization", "1"),
            ("container.memory.usage", "By"),
        ];
        assert_eq!(
            names,
            expected.map(|(name, unit)| (name.to_owned(), unit.to_owned()))
        );
    }

    #[test]
    fn cpu_utilization_is_relative_to_the_limit() {
        let start = Instant::now();
        let mut utilization = CpuUtilization {
            last: Some((0, start)),
        };

        // Half a CPU for one second, against a limit of two CPUs.
        let value = utilization.observe(500_000, start + Duration::from_secs(1), 2.0);

        assert_eq!(value, Some(0.25));
    }

    #[test]
    fn stale_cpu_samples_leave_the_latest_baseline_in_place() {
        let start = Instant::now();
        let mut utilization = CpuUtilization {
            last: Some((0, start)),
        };
        let mut sample =
            |seconds, usage| utilization.observe(usage, start + Duration::from_secs(seconds), 1.0);

        assert_eq!(sample(2, 1_000_000), Some(0.5));
        assert_eq!(sample(1, 250_000), None);
        assert_eq!(sample(3, 1_000_000), Some(0.0));
        assert_eq!(sample(3, 1_500_000), None);
        assert_eq!(sample(4, 1_500_000), Some(0.5));
    }

    #[test]
    fn a_cpu_counter_reset_starts_a_new_interval() {
        let start = Instant::now();
        let mut utilization = CpuUtilization {
            last: Some((2_000_000, start)),
        };
        let mut sample =
            |seconds, usage| utilization.observe(usage, start + Duration::from_secs(seconds), 1.0);

        assert_eq!(sample(1, 100_000), None);
        assert_eq!(sample(2, 350_000), Some(0.25));
    }
}

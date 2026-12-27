//! Fixed read-only commands. Nothing from the terminal, host profile or server
//! response is ever interpolated into an exec request.
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

const BASE: &str = r#"
export LC_ALL=C
test -r /proc/stat && test -r /proc/uptime || exit 2
echo @system
uname -srmo 2>/dev/null || uname -srm
sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null
echo @time
cat /proc/uptime
echo @load
cat /proc/loadavg
echo @cpu
awk '$1=="cpu"{print} $1~/^cpu[0-9]+$/{n++} END{print n+0}' /proc/stat
echo @memory
awk '/^(MemTotal|MemAvailable|MemFree|Buffers|Cached):/{print $1,$2}' /proc/meminfo
echo @network
cat /proc/net/dev 2>/dev/null
echo @io
for d in /sys/block/*; do
    test -r "$d/stat" || continue
    case "$d" in */loop*|*/ram*|*/zram*|*/dm-*|*/md*|*/sr*) continue;; esac
    read -r a b rd c e f wr rest < "$d/stat" && echo "$d $rd $wr"
done
echo @mounts
df -Pkl 2>/dev/null
"#;
const PROCESSES: &str = r#"
echo @processes
ps -eo pid=,pcpu=,rss=,comm= 2>/dev/null
"#;
pub(super) fn command(processes: bool) -> String {
    let extra = if processes { PROCESSES } else { "" };
    let script = format!("{BASE}{extra}\necho @end\n").replace("\r\n", "\n");
    format!("sh -c '{}'", script.replace('\'', "'\\''"))
}

#[derive(Default)]
pub(super) struct Memory {
    pub total: u64,
    pub available: Option<u64>,
    free: Option<u64>,
    buffers: u64,
    cached: u64,
}
impl Memory {
    pub fn fraction(&self) -> Option<f32> {
        Some(1.0 - self.available? as f32 / self.total as f32)
    }
}

pub(super) struct Mount {
    pub device: String,
    pub path: String,
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub percent: u32,
}
pub(super) struct Process {
    pub pid: u32,
    pub cpu: f32,
    pub rss: u64,
    pub name: String,
}
type Counters = BTreeMap<String, [u64; 2]>;
#[derive(Default)]
pub(super) struct Sample {
    pub os: String,
    pub kernel: String,
    pub seconds: f64,
    pub load: Option<[f32; 3]>,
    pub cores: u32,
    pub memory: Memory,
    pub mounts: Vec<Mount>,
    pub processes: Vec<Process>,
    pub processes_requested: bool,
    pub truncated: bool,
    cpu: Option<[u64; 2]>,
    network: Counters,
    io: Counters,
}
#[derive(Default, Clone, Copy)]
pub(super) struct Point {
    pub cpu: Option<f32>,
    pub memory: Option<f32>,
    pub net: Option<[f32; 2]>,
    pub io: Option<[f32; 2]>,
}
fn rates(now: &Counters, old: &Counters, elapsed: f64, unit: f64) -> Option<[f32; 2]> {
    let mut sum = [0.0; 2];
    let mut valid = false;
    for (name, n) in now {
        if let Some(p) = old.get(name)
            && n[0] >= p[0]
            && n[1] >= p[1]
        {
            valid = true;
            for i in 0..2 {
                sum[i] += ((n[i] - p[i]) as f64 * unit / elapsed) as f32;
            }
        }
    }
    valid.then_some(sum)
}
impl Sample {
    pub fn point(&self, prev: Option<&Self>) -> Point {
        let mut v = Point {
            memory: self.memory.fraction(),
            ..Default::default()
        };
        let Some(p) = prev else { return v };
        let elapsed = self.seconds - p.seconds;
        if elapsed < 0.01 {
            return v;
        }
        if let (Some([busy, idle]), Some([b, i])) = (self.cpu, p.cpu)
            && self.cores == p.cores
            && busy >= b
            && idle >= i
        {
            let active = (busy - b) as f64;
            let total = active + (idle - i) as f64;
            if total > 0. {
                v.cpu = Some((active / total) as f32);
            }
        }
        v.net = rates(&self.network, &p.network, elapsed, 1.);
        v.io = rates(&self.io, &p.io, elapsed, 512.);
        v
    }
}
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(160).collect()
}
fn kib(s: &str) -> Option<u64> {
    s.parse::<u64>().ok()?.checked_mul(1024)
}
fn cpu(s: &str) -> Option<[u64; 2]> {
    // Guest time is already included in user and nice. Treat iowait as idle.
    let vals = s
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if vals.len() < 4 {
        return None;
    }
    let mut totals = [0u64; 2];
    for (i, v) in vals.into_iter().enumerate() {
        let j = usize::from(i == 3 || i == 4);
        totals[j] = totals[j].checked_add(v)?;
    }
    Some(totals)
}
fn mount(s: &str) -> Option<Mount> {
    let mut w = s.split_whitespace();
    let dev = w.next()?;
    let total = kib(w.next()?)?;
    let used = kib(w.next()?)?;
    let free = kib(w.next()?)?;
    let percent = w.next()?.strip_suffix('%')?.parse().ok()?;
    let path = w.collect::<Vec<_>>().join(" ");
    if !path.starts_with('/') || total == 0 || (path != "/" && !dev.starts_with("/dev/")) {
        return None;
    }
    Some(Mount {
        device: clean(dev),
        path: clean(&path),
        total,
        used,
        free,
        percent,
    })
}
fn process(s: &str) -> Option<Process> {
    let mut w = s.split_whitespace();
    let pid = w.next()?.parse().ok()?;
    let cpu: f32 = w.next()?.parse().ok()?;
    let rss = kib(w.next()?)?;
    if !cpu.is_finite() || cpu < 0. {
        return None;
    }
    let name = clean(&w.collect::<Vec<_>>().join(" "));
    (!name.is_empty()).then_some(Process {
        pid,
        cpu,
        rss,
        name,
    })
}
fn loads(s: &str) -> Option<[f32; 3]> {
    let mut w = s.split_whitespace();
    let mut out = [0f32; 3];
    for v in &mut out {
        *v = w.next()?.parse().ok()?;
        if !v.is_finite() || *v < 0. {
            return None;
        }
    }
    Some(out)
}
pub(super) fn parse(data: &[u8]) -> Result<Sample> {
    let mut sample = Sample::default();
    let mut section = "";
    let mut ended = false;
    let mut uptime = None;
    let text = String::from_utf8_lossy(data);
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if line == "@end" {
            ended = true;
            break;
        }
        if line.starts_with('@') {
            sample.processes_requested |= line == "@processes";
            section = line;
            continue;
        }
        if line.len() > 4096 {
            continue;
        }
        let mut words = line.split_whitespace();
        match section {
            "@system" if sample.kernel.is_empty() => sample.kernel = clean(line),
            "@system" => sample.os = clean(line.trim_matches('"')),
            "@time" => uptime = words.next().and_then(|s| s.parse::<f64>().ok()),
            "@load" => sample.load = loads(line),
            "@cpu" if line.starts_with("cpu ") || line.starts_with("cpu\t") => {
                sample.cpu = cpu(line)
            }
            "@cpu" => sample.cores = line.parse().unwrap_or(0),
            "@memory" => {
                let key = words.next();
                let Some(n) = words.next().and_then(kib) else {
                    continue;
                };
                let m = &mut sample.memory;
                match key {
                    Some("MemTotal:") => m.total = n,
                    Some("MemAvailable:") => m.available = Some(n),
                    Some("MemFree:") => m.free = Some(n),
                    Some("Buffers:") => m.buffers = n,
                    Some("Cached:") => m.cached = n,
                    _ => (),
                }
            }
            "@network" if sample.network.len() < 512 => {
                if let Some((dev, raw)) = line.rsplit_once(':')
                    && dev.trim() != "lo"
                {
                    let mut n = raw.split_whitespace();
                    if let (Some(rx), Some(tx)) = (n.next(), n.nth(7))
                        && let (Ok(rx), Ok(tx)) = (rx.parse(), tx.parse())
                    {
                        sample.network.insert(clean(dev.trim()), [rx, tx]);
                    }
                }
            }
            "@io" if sample.io.len() < 512 => {
                if let (Some(dev), Some(r), Some(w)) = (words.next(), words.next(), words.next())
                    && let (Ok(r), Ok(w)) = (r.parse(), w.parse())
                {
                    sample.io.insert(clean(dev), [r, w]);
                }
            }
            "@mounts" if sample.mounts.len() < 128 => {
                if let Some(m) = mount(line) {
                    sample.mounts.push(m)
                }
            }
            "@processes" => {
                if sample.processes.len() >= 4096 {
                    sample.truncated = true
                } else if let Some(p) = process(line) {
                    sample.processes.push(p)
                }
            }
            _ => (),
        }
    }
    ensure!(
        ended
            && uptime.is_some_and(|u| u.is_finite() && u >= 0.)
            && sample.cpu.is_some()
            && sample.cores > 0,
        "未获得完整的 Linux 统计信息，请检查 /proc 和 awk"
    );
    sample.seconds = uptime.unwrap();
    let m = &mut sample.memory;
    m.available = m
        .available
        .or_else(|| {
            m.free
                .map(|f| f.saturating_add(m.buffers).saturating_add(m.cached))
        })
        .filter(|_| m.total > 0)
        .map(|v| v.min(m.total));
    sample.mounts.sort_by_key(|m| m.path != "/");
    Ok(sample)
}

//! Real host system information, gathered through a chain of fallbacks.
//!
//! Windows XP's System Properties (`sysdm.cpl`) and System Information
//! (`msinfo32.exe`) report the machine's real hardware. This module fills those
//! fields from whatever the host exposes, trying, in order:
//!
//! 1. `fastfetch` (structured, richest single source)
//! 2. `neofetch`
//! 3. `/proc` + `/sys` (procfs/sysfs — always available on Linux)
//! 4. `lscpu`, `lspci`, `df`, `uname` as further fallbacks
//!
//! Each source only fills fields the previous ones left empty, so a bare
//! machine with no fetch tool still reports a complete picture from procfs.
//! Everything here is safe Rust: no shell strings are built from user input.
//!
//! The whole module is best-effort by design. Every probe can be missing,
//! unreadable, or hang; a missing field renders as "Not available" rather than
//! failing the System Properties page.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// How long a single probe command (fetch tool, `lscpu`, `df`, …) may run.
///
/// Two seconds is long enough for a cold `lspci` and short enough that a hung
/// probe cannot make System Properties look broken.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Upper bound on stdout captured from a probe, to keep a runaway tool from
/// allocating without limit. Fetch-tool output is a few hundred bytes.
const MAX_STDOUT_BYTES: u64 = 1024 * 1024;

/// Directory where the kernel exposes SMBIOS/DMI strings.
const DMI_ROOT: &str = "/sys/class/dmi/id";

/// Detection runs off the UI thread; callers keep rendering while it completes.
///
/// # Returns
///
/// A receiver that yields exactly one [`SystemInfo`]. The thread always sends,
/// even when every probe fails, so the receiver never blocks forever.
pub fn detect_async() -> Receiver<SystemInfo> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(SystemInfo::detect());
    });
    receiver
}

/// The detected host, with every field optional so partial data still renders.
#[derive(Clone, Default)]
pub struct SystemInfo {
    /// Which source produced the values ("fastfetch", "neofetch", "procfs").
    pub source: Option<String>,
    /// The machine's network name, from `uname -n` or the kernel.
    pub hostname: Option<String>,
    /// Marketing name of the distribution, e.g. `Fedora Linux 41`.
    pub os_name: Option<String>,
    /// Kernel release, e.g. `Linux 6.12.4-arch1-1`.
    pub kernel: Option<String>,
    /// The CPU's reported model name.
    pub cpu_name: Option<String>,
    /// Current clock speed in MHz, as reported by the kernel or a fetch tool.
    pub cpu_mhz: Option<f64>,
    /// Logical processors, not physical cores.
    pub cpu_cores: Option<u32>,
    /// Machine architecture, e.g. `x86_64`.
    pub architecture: Option<String>,
    /// CPU vendor string, e.g. `AuthenticAMD`.
    pub cpu_vendor: Option<String>,
    /// CPU family number, reported verbatim by the kernel.
    pub cpu_family: Option<String>,
    /// CPU model number, reported verbatim by the kernel.
    pub cpu_model: Option<String>,
    /// CPU stepping, reported verbatim by the kernel.
    pub cpu_stepping: Option<String>,
    /// Total swap in KiB.
    pub swap_total_kb: Option<u64>,
    /// Unused swap in KiB.
    pub swap_free_kb: Option<u64>,
    /// Display adapters, one human-readable string each.
    pub gpus: Vec<String>,
    /// Installed RAM in KiB.
    pub ram_total_kb: Option<u64>,
    /// RAM in use in KiB, derived from total minus available where the host
    /// exposes availability rather than usage.
    pub ram_used_kb: Option<u64>,
    /// Mainboard/system vendor from DMI.
    pub sys_vendor: Option<String>,
    /// Product or model name from DMI (the machine, not the CPU).
    pub product_name: Option<String>,
    /// BIOS version and date, joined for display.
    pub bios: Option<String>,
    /// Human-readable uptime string, only available from a fetch tool.
    pub uptime: Option<String>,
    /// Mounted local filesystems, formatted as `df -h` prints them.
    pub disks: Vec<String>,
}

impl SystemInfo {
    /// Detects the host using every available method, in priority order.
    ///
    /// Exists as the single entry point so callers never have to know which
    /// probe ran first; later probes only fill fields that are still empty.
    ///
    /// # Side effects
    ///
    /// Runs up to six short-lived host commands and reads a handful of `/proc`
    /// and `/sys` files. Blocking: call [`detect_async`] from UI code.
    pub fn detect() -> Self {
        let mut info = fetch_tool().unwrap_or_default();
        read_procfs(&mut info);
        read_dmi(&mut info);
        read_lscpu(&mut info);
        read_lspci(&mut info);
        fill_architecture(&mut info);
        fill_hostname(&mut info);
        fill_disks(&mut info);
        fill_default_source(&mut info);
        info
    }

    /// Converts installed RAM from KiB to GiB for display.
    pub fn ram_total_gb(&self) -> Option<f64> {
        self.ram_total_kb.map(kib_to_gib)
    }

    /// Free memory in GiB, derived from total minus used.
    ///
    /// # Returns
    ///
    /// `None` when either total or used memory is unknown, because a partial
    /// answer would be a wrong answer in a properties dialog.
    pub fn ram_available_gb(&self) -> Option<f64> {
        let total = self.ram_total_kb?;
        let used = self.ram_used_kb?;
        Some(kib_to_gib(total.saturating_sub(used)))
    }

    /// The "Computer:" line of System Properties, e.g.
    /// `"AMD Ryzen 7 5800H with Radeon Graphics    3.20 GHz"`.
    pub fn cpu_line(&self) -> String {
        let name = self.cpu_name_display();
        match self.cpu_mhz {
            Some(mhz) if mhz > 0.0 => format!("{name}    {:.2} GHz", mhz / 1000.0),
            _ => name,
        }
    }

    /// A CPU descriptor in msinfo32's `x86 Family ... ~NNNN Mhz` style.
    ///
    /// The order of the clauses mirrors the original msinfo32 wording, which
    /// users compare against real XP screenshots.
    pub fn cpu_descriptor(&self) -> String {
        let mut parts = vec![self.cpu_name_display()];
        push_cpu_label(&mut parts, "Family", &self.cpu_family);
        push_cpu_label(&mut parts, "Model", &self.cpu_model);
        push_cpu_label(&mut parts, "Stepping", &self.cpu_stepping);
        if let Some(vendor) = &self.cpu_vendor {
            parts.push(vendor.clone());
        }
        if let Some(mhz) = self.cpu_mhz {
            parts.push(format!("~{mhz:.0} Mhz"));
        }
        parts.join(" ")
    }

    /// The CPU name, or the placeholder XP shows when nothing was detected.
    fn cpu_name_display(&self) -> String {
        self.cpu_name
            .clone()
            .unwrap_or_else(|| "Not available".to_owned())
    }
}

/// Converts a KiB count to GiB, the unit System Properties displays.
fn kib_to_gib(kib: u64) -> f64 {
    kib as f64 / 1024.0 / 1024.0
}

/// Appends `"<label> <value>"` when the value was detected.
fn push_cpu_label(parts: &mut Vec<String>, label: &str, value: &Option<String>) {
    if let Some(value) = value {
        parts.push(format!("{label} {value}"));
    }
}

/// Tries `fastfetch` then `neofetch`; returns the first that reports anything.
fn fetch_tool() -> Option<SystemInfo> {
    for tool in ["fastfetch", "neofetch", "screenfetch"] {
        if let Some(mut info) = run_fetch(tool) {
            info.source = Some(tool.to_owned());
            return Some(info);
        }
    }
    None
}

/// Runs one fetch tool with the arguments that make it print plain key/values.
fn run_fetch(tool: &str) -> Option<SystemInfo> {
    let args = fetch_arguments(tool);
    let text = strip_ansi(&run(tool, args)?);
    parse_fetch(&text)
}

/// The quiet, logo-free argument set for a given fetch tool.
fn fetch_arguments(tool: &str) -> &'static [&'static str] {
    match tool {
        "neofetch" => &["--stdout"],
        "screenfetch" => &["-N"],
        _ => &["--logo", "none"],
    }
}

/// Parses a fetch tool's `Key: value` output into the fields it can supply.
///
/// # Returns
///
/// `None` when the tool printed only usage text or an error, which is how a
/// present-but-broken fetch tool is distinguished from a missing one.
fn parse_fetch(text: &str) -> Option<SystemInfo> {
    let map = parse_kv(text);

    let mut info = SystemInfo {
        os_name: map_get(&map, &["os"]).cloned(),
        kernel: map_get(&map, &["kernel"]).cloned(),
        uptime: map_get(&map, &["uptime"]).cloned(),
        ..SystemInfo::default()
    };
    apply_fetch_cpu(&map, &mut info);
    info.gpus = fetch_entries(&map, "gpu");
    apply_fetch_memory(&map, &mut info);
    if info.product_name.is_none() {
        info.product_name = map_get(&map, &["host", "model"]).cloned();
    }
    info.disks = fetch_entries(&map, "disk");

    if !has_usable_data(&info) {
        return None;
    }
    Some(info)
}

/// Applies the combined `CPU:` line, which packs cores and clock in one value.
fn apply_fetch_cpu(map: &[(String, String)], info: &mut SystemInfo) {
    let Some(cpu) = map_get(map, &["cpu"]) else {
        return;
    };
    info.cpu_mhz = parse_ghz(cpu);
    info.cpu_cores = parse_cores(cpu);
    info.cpu_name = Some(cpu.clone());
}

/// Applies the combined `Memory:` line (`used / total`).
fn apply_fetch_memory(map: &[(String, String)], info: &mut SystemInfo) {
    let Some(memory) = map_get(map, &["memory"]) else {
        return;
    };
    let (used, total) = parse_memory(memory);
    info.ram_used_kb = used;
    info.ram_total_kb = total;
}

/// Collects every value whose key starts with `prefix` (`gpu`, `gpu 1`, …).
fn fetch_entries(map: &[(String, String)], prefix: &str) -> Vec<String> {
    map.iter()
        .filter(|(key, _)| key.starts_with(prefix))
        .map(|(_, value)| value.clone())
        .collect()
}

/// Whether the parse produced anything a System Properties page could show.
fn has_usable_data(info: &SystemInfo) -> bool {
    info.os_name.is_some() || info.cpu_name.is_some() || info.product_name.is_some()
}

/// Reads `/proc/cpuinfo`, `/proc/meminfo`, `/proc/version`, `/etc/os-release`.
fn read_procfs(info: &mut SystemInfo) {
    read_proc_cpu(info);
    read_proc_memory(info);
    read_proc_identity(info);
}

/// Fills CPU fields from `/proc/cpuinfo`, which every Linux kernel provides.
fn read_proc_cpu(info: &mut SystemInfo) {
    let Ok(cpu) = std::fs::read_to_string("/proc/cpuinfo") else {
        return;
    };
    info.cpu_vendor = cpuinfo_field(&cpu, "vendor_id");
    info.cpu_family = cpuinfo_field(&cpu, "cpu family");
    info.cpu_model = cpuinfo_field(&cpu, "model");
    info.cpu_stepping = cpuinfo_field(&cpu, "stepping");
    fill_cpu_name_from_cpuinfo(info, &cpu);
    fill_cpu_clock_from_cpuinfo(info, &cpu);
    fill_cpu_cores_from_cpuinfo(info, &cpu);
}

/// Reads the first occurrence of `key` from a colon-separated cpuinfo file.
fn cpuinfo_field(cpu: &str, key: &str) -> Option<String> {
    cpu.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(candidate, _)| candidate.trim() == key)
        .map(|(_, value)| value.trim().to_owned())
}

/// Fills the model name, keeping a fetch tool's richer name when present.
fn fill_cpu_name_from_cpuinfo(info: &mut SystemInfo, cpu: &str) {
    if info.cpu_name.is_some() {
        return;
    }
    info.cpu_name = cpu
        .lines()
        .find_map(|line| line.strip_prefix("model name"))
        .and_then(|rest| rest.split(':').nth(1))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
}

/// Fills the clock speed from `cpu MHz`, when the kernel reports it.
fn fill_cpu_clock_from_cpuinfo(info: &mut SystemInfo, cpu: &str) {
    if info.cpu_mhz.is_some() {
        return;
    }
    info.cpu_mhz = cpu
        .lines()
        .find_map(|line| line.strip_prefix("cpu MHz"))
        .and_then(|rest| rest.split(':').nth(1))
        .and_then(|value| value.trim().parse::<f64>().ok());
}

/// Counts `processor` entries, which is the logical processor count.
fn fill_cpu_cores_from_cpuinfo(info: &mut SystemInfo, cpu: &str) {
    if info.cpu_cores.is_some() {
        return;
    }
    let count = cpu
        .lines()
        .filter(|line| line.trim_start().starts_with("processor"))
        .count();
    if count > 0 {
        info.cpu_cores = Some(count as u32);
    }
}

/// Fills RAM and swap from `/proc/meminfo`.
fn read_proc_memory(info: &mut SystemInfo) {
    let Ok(memory) = std::fs::read_to_string("/proc/meminfo") else {
        return;
    };
    if let Some(total) = meminfo_kb(&memory, "MemTotal:") {
        info.ram_total_kb = Some(total);
    }
    info.swap_total_kb = meminfo_kb(&memory, "SwapTotal:");
    info.swap_free_kb = meminfo_kb(&memory, "SwapFree:");
    if let (Some(total), Some(available)) =
        (info.ram_total_kb, meminfo_kb(&memory, "MemAvailable:"))
    {
        info.ram_used_kb = Some(total.saturating_sub(available));
    }
}

/// Reads one `Name:   <kib> kB` value from `/proc/meminfo`.
fn meminfo_kb(memory: &str, name: &str) -> Option<u64> {
    memory
        .lines()
        .find(|line| line.starts_with(name))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse::<u64>().ok())
}

/// Fills hostname, kernel and distribution name from procfs and os-release.
fn read_proc_identity(info: &mut SystemInfo) {
    if info.hostname.is_none() {
        info.hostname = read_trim("/proc/sys/kernel/hostname");
    }
    if info.kernel.is_none() {
        info.kernel = read_trim("/proc/version").map(|version| kernel_banner(&version));
    }
    if info.os_name.is_none() {
        info.os_name = read_os_release_name();
    }
}

/// Shortens `/proc/version` to `Linux <release> <build>`.
fn kernel_banner(version: &str) -> String {
    version
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads `PRETTY_NAME` from `/etc/os-release`; ignores the machine-readable rest.
fn read_os_release_name() -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map(|value| value.trim().trim_matches('"').to_owned())
}

/// DMI/SMBIOS ground truth from `/sys/class/dmi/id` (authoritative; overrides).
///
/// Values already supplied by a fetch tool are only replaced when DMI actually
/// reports something, so a container without DMI keeps the fetched names.
fn read_dmi(info: &mut SystemInfo) {
    if let Some(vendor) = read_dmi_field("sys_vendor") {
        info.sys_vendor = Some(vendor);
    }
    if let Some(product) = read_dmi_field("product_name") {
        info.product_name = Some(product);
    }
    if info.bios.is_none() {
        info.bios = bios_description();
    }
}

/// Reads one DMI string, e.g. `sys_vendor`.
fn read_dmi_field(name: &str) -> Option<String> {
    read_trim(&format!("{DMI_ROOT}/{name}"))
}

/// Joins the BIOS version and date the way XP's System Properties shows them.
fn bios_description() -> Option<String> {
    let version = read_dmi_field("bios_version");
    let date = read_dmi_field("bios_date");
    match (version, date) {
        (Some(version), Some(date)) => Some(format!("{version}, {date}")),
        (Some(version), None) => Some(version),
        _ => None,
    }
}

/// Fills CPU details from `lscpu`, which reports fields procfs does not.
fn read_lscpu(info: &mut SystemInfo) {
    let Some(text) = run("lscpu", &[]) else {
        return;
    };
    let map = parse_kv(&text);
    info.architecture = map_get(&map, &["architecture"]).cloned();
    fill_missing_cpu_fields(info, &map);
}

/// Copies the `lscpu` fields that are still unset, leaving richer values alone.
fn fill_missing_cpu_fields(info: &mut SystemInfo, map: &[(String, String)]) {
    fill_if_missing(&mut info.cpu_vendor, map, &["vendor id"]);
    fill_if_missing(&mut info.cpu_family, map, &["cpu family"]);
    fill_if_missing(&mut info.cpu_model, map, &["model"]);
    fill_if_missing(&mut info.cpu_stepping, map, &["stepping"]);
    fill_if_missing(&mut info.cpu_name, map, &["model name"]);
    if info.cpu_cores.is_none() {
        info.cpu_cores = map_get(map, &["cpu(s)"]).and_then(|value| parse_u32(value));
    }
    if info.cpu_mhz.is_none() {
        info.cpu_mhz = map_get(map, &["cpu mhz"]).and_then(|value| parse_f64(value));
    }
}

/// Copies the first matching key into `field`, only when the field is empty.
fn fill_if_missing(field: &mut Option<String>, map: &[(String, String)], keys: &[&str]) {
    if field.is_none() {
        *field = map_get(map, keys).cloned();
    }
}

/// Parses a trimmed `u32`, tolerating the whitespace `lscpu` emits.
fn parse_u32(value: &str) -> Option<u32> {
    value.trim().parse::<u32>().ok()
}

/// Parses a trimmed `f64`, tolerating the whitespace `lscpu` emits.
fn parse_f64(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok()
}

/// Fills GPU names from `lspci` when no fetch tool reported them.
fn read_lspci(info: &mut SystemInfo) {
    if !info.gpus.is_empty() {
        return;
    }
    let Some(text) = run("lspci", &[]) else {
        return;
    };
    for line in text.lines() {
        if is_display_controller(line) {
            if let Some(description) = pci_description(line) {
                info.gpus.push(description);
            }
        }
    }
}

/// Whether a `lspci` line describes a display adapter.
fn is_display_controller(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("vga compatible controller")
        || lower.contains("3d controller")
        || lower.contains("display controller")
}

/// The human-readable part of an `lspci` line, after the slot address.
fn pci_description(line: &str) -> Option<String> {
    line.split_once(": ")
        .map(|(_, description)| description.trim().to_owned())
}

/// Fills the architecture from `uname -m` when nothing else reported it.
fn fill_architecture(info: &mut SystemInfo) {
    if info.architecture.is_none() {
        info.architecture = run("uname", &["-m"]).map(|text| text.trim().to_owned());
    }
}

/// Fills the hostname from `uname -n` when procfs did not provide it.
fn fill_hostname(info: &mut SystemInfo) {
    if info.hostname.is_none() {
        info.hostname = run("uname", &["-n"]).map(|text| text.trim().to_owned());
    }
}

/// Fills the disk list from `df` when no fetch tool reported one.
fn fill_disks(info: &mut SystemInfo) {
    if !info.disks.is_empty() {
        return;
    }
    let Some(text) = run(
        "df",
        &["-h", "-l", "--output=source,size,used,avail,target"],
    ) else {
        return;
    };
    info.disks = parse_df_rows(&text);
}

/// Converts `df` output to one display row per mounted local filesystem.
fn parse_df_rows(text: &str) -> Vec<String> {
    text.lines()
        .skip(1)
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Labels procfs-only detection so the UI can say where the data came from.
fn fill_default_source(info: &mut SystemInfo) {
    if info.source.is_none() {
        info.source = Some("procfs".to_owned());
    }
}

/// Runs a program and returns its stdout, or `None` if it is missing / fails.
fn run(program: &str, args: &[&str]) -> Option<String> {
    run_with_timeout(program, args, PROBE_TIMEOUT)
}

/// Runs a program with a deadline and returns its stdout on success.
///
/// Exists because a probe must never hang the caller: a wedged `lspci`, a
/// missing binary, a non-zero exit and an over-long run all collapse to `None`.
///
/// # Arguments
///
/// * `program` - the executable name, resolved through `PATH`.
/// * `args` - arguments passed verbatim; no shell is involved.
/// * `timeout` - wall-clock deadline for the child process.
///
/// # Returns
///
/// Captured stdout, lossily decoded, up to [`MAX_STDOUT_BYTES`]. `None` on
/// spawn failure, exit failure, timeout, or a broken stdout pipe.
pub(crate) fn run_with_timeout(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = spawn_probe(program, args)?;
    let stdout = child.stdout.take()?;
    let receiver = read_stdout_in_background(stdout);
    let bytes = wait_with_deadline(&mut child, timeout, &receiver)?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Spawns a probe with a piped stdout and no way to consume the terminal.
fn spawn_probe(program: &str, args: &[&str]) -> Option<Child> {
    Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .ok()
}

/// Drains stdout on its own thread so a full pipe cannot deadlock the wait.
fn read_stdout_in_background(stdout: impl Read + Send + 'static) -> Receiver<io::Result<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(MAX_STDOUT_BYTES)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    receiver
}

/// Waits for a probe to exit, killing it once the deadline passes.
///
/// # Returns
///
/// The captured stdout when the process exited successfully and its reader
/// finished in time; `None` otherwise, including a kill-and-reap on timeout.
fn wait_with_deadline(
    child: &mut Child,
    timeout: Duration,
    receiver: &Receiver<io::Result<Vec<u8>>>,
) -> Option<Vec<u8>> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return finish_probe(status.success(), receiver, timeout, start),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                kill_and_reap(child);
                return None;
            }
        }
    }
}

/// Collects stdout from a probe that has already exited.
fn finish_probe(
    succeeded: bool,
    receiver: &Receiver<io::Result<Vec<u8>>>,
    timeout: Duration,
    start: Instant,
) -> Option<Vec<u8>> {
    if !succeeded {
        return None;
    }
    let remaining = timeout.saturating_sub(start.elapsed());
    receiver.recv_timeout(remaining).ok()?.ok()
}

/// Stops a probe that overran its deadline and reaps it so no zombie remains.
fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Reads a file and trims it, treating an empty file as absent.
fn read_trim(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

/// Collects `Key: value` pairs from fetch-tool output, lower-cased keys.
fn parse_kv(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(key_value_pair).collect()
}

/// Splits one `Key: value` line, rejecting keys that are really banner text.
fn key_value_pair(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    if !is_plausible_key(key) {
        return None;
    }
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    Some((key.to_ascii_lowercase(), value.to_owned()))
}

/// Whether a line prefix looks like a fetch-tool field name.
fn is_plausible_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && !key.contains('@')
}

/// Finds the first present key from `keys`, in the caller's priority order.
fn map_get<'a>(map: &'a [(String, String)], keys: &[&str]) -> Option<&'a String> {
    for &key in keys {
        if let Some((_, value)) = map.iter().find(|(candidate, _)| candidate == key) {
            return Some(value);
        }
    }
    None
}

/// `"AMD Ryzen 7 5800H (16) @ 3.20 GHz"` -> `3200.0`.
fn parse_ghz(cpu: &str) -> Option<f64> {
    let index = cpu.find('@')?;
    let mut parts = cpu[index + 1..].split_whitespace();
    let value = parts.next()?.parse::<f64>().ok()?;
    let unit = parts.next().unwrap_or("GHz");
    Some(value * clock_scale(unit))
}

/// Multiplier that converts a clock figure to MHz.
fn clock_scale(unit: &str) -> f64 {
    if unit.to_ascii_lowercase().starts_with("ghz") {
        1000.0
    } else {
        1.0
    }
}

/// `"AMD Ryzen 7 5800H (16) @ 3.20 GHz"` -> `16`.
fn parse_cores(cpu: &str) -> Option<u32> {
    let open = cpu.find('(')?;
    let close = cpu[open..].find(')')? + open;
    cpu[open + 1..close].trim().parse().ok()
}

/// `"7864MiB / 15872MiB"` -> `(used_kb, Some(total_kb))`.
fn parse_memory(memory: &str) -> (Option<u64>, Option<u64>) {
    match memory.split_once('/') {
        Some((used, total)) => (parse_memory_amount(used), parse_memory_amount(total)),
        None => (None, parse_memory_amount(memory)),
    }
}

/// Parses one memory figure (`"7864MiB"`, `"16 GiB"`) into KiB.
///
/// # Returns
///
/// `None` for a negative or non-finite number, so a garbage fetch-tool value
/// never becomes a plausible-looking memory size.
fn parse_memory_amount(text: &str) -> Option<u64> {
    let text = text.trim();
    let split_at = text.find(|c: char| c.is_alphabetic()).unwrap_or(text.len());
    let (number, unit) = text.split_at(split_at);
    let number: f64 = number.trim().parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some((number * memory_unit_kib(unit)) as u64)
}

/// The KiB multiplier for a memory unit suffix; bare numbers are treated as MiB.
fn memory_unit_kib(unit: &str) -> f64 {
    let unit = unit.to_ascii_lowercase();
    if unit.starts_with("gib") || unit.starts_with("gb") {
        1024.0 * 1024.0
    } else if unit.starts_with("kib") || unit.starts_with("kb") {
        1.0
    } else {
        1024.0
    }
}

/// Removes ANSI SGR colour sequences so fetch output can be parsed.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            skip_sgr(&mut chars);
        } else {
            out.push(c);
        }
    }
    out
}

/// Advances past one escape sequence, up to its terminating letter.
fn skip_sgr(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for c in chars.by_ref() {
        if c.is_ascii_alphabetic() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A well-formed fetch dump fills CPU, memory, GPU and disk fields.
    #[test]
    fn fetch_formats_and_disk_paths() {
        let info = parse_fetch("OS: Linux\nHost: Real PC\nCPU: AMD Ryzen (16) @ 3.20 GHz\nGPU 1: Radeon\nMemory: 2.5 GiB / 16 GiB\nDisk (/): 10 GiB / 100 GiB").unwrap();
        assert_eq!(info.cpu_cores, Some(16));
        assert_eq!(info.cpu_mhz, Some(3200.0));
        assert_eq!(info.ram_total_kb, Some(16 * 1024 * 1024));
        assert_eq!(info.gpus, ["Radeon"]);
        assert_eq!(info.disks.len(), 1);
        assert!(parse_fetch("usage: fastfetch [options]").is_none());
    }

    /// Memory units convert correctly and invalid amounts become `None`.
    #[test]
    fn memory_units_and_unknown_available() {
        assert_eq!(
            parse_memory("7864MiB / 15872MiB"),
            (Some(7864 * 1024), Some(15872 * 1024))
        );
        assert_eq!(parse_memory("-1 GiB / NaN GiB"), (None, None));
        let info = SystemInfo {
            ram_total_kb: Some(1024),
            ..Default::default()
        };
        assert_eq!(info.ram_available_gb(), None);
        assert_eq!(SystemInfo::default().cpu_descriptor(), "Not available");
    }

    /// A failing or over-running probe returns `None` without stalling.
    #[test]
    fn command_failure_and_timeout() {
        assert!(run("sh", &["-c", "printf 'OS: fake'; exit 1"]).is_none());
        let start = Instant::now();
        assert!(run_with_timeout("sleep", &["5"], Duration::from_millis(50)).is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    /// ANSI stripping, clock units and key/value splitting behave as documented.
    #[test]
    fn ansi_and_cpu_units() {
        assert_eq!(strip_ansi("\x1b[32mCPU\x1b[0m: Test"), "CPU: Test");
        assert_eq!(parse_ghz("CPU @ 2400 MHz"), Some(2400.0));
        assert_eq!(parse_kv("Architecture:   x86_64")[0].1, "x86_64");
    }
}

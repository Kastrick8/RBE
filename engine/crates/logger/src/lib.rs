//! Universal out-of-process Rich-style dynamic frame logger (`engine/crates/logger`).
//!
//! Designed to be shared by **every** RBE crate (`backend`, `container`, `service`,
//! `les`, `package/core/*`, and `/rpx/`):
//! - **Zero API blocking**: Producers push compact NDJSON [`LogFrame`] events into a
//!   bounded non-blocking channel feeding a separate sibling `rbe-logger` process (or
//!   dedicated writer thread fallback). Under extreme saturation, low-priority `Debug`
//!   frames drop instead of stalling API threads.
//! - **Machine Initialization Banner**: Emits host OS/arch, CPU cores, PID, role, and
//!   bind summary cleanly on startup.
//! - **Dynamic In-Place Frame Lines with Live Timestamp Refresh**: Updating an existing
//!   `frame_id` (e.g. `dl:advancenet@1.4.0`) moves the ANSI cursor back to that exact row
//!   (even if newer lines already printed below it), redraws the progress bar + rate, and
//!   automatically refreshes that row's wall-clock timestamp and boot delta.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::{self, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

/// Severity / category badge rendered in the Rich log stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Init,
    Info,
    Ok,
    Pkg,
    Warn,
    Err,
    Debug,
}

impl LogLevel {
    /// Fixed-width 5-character badge for clean columnar alignment.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Init => "INIT ",
            Self::Info => "INFO ",
            Self::Ok => "OK   ",
            Self::Pkg => "PKG  ",
            Self::Warn => "WARN ",
            Self::Err => "ERR  ",
            Self::Debug => "DEBUG",
        }
    }

    /// ANSI foreground color code for TTY rendering.
    pub const fn ansi_color(self) -> &'static str {
        match self {
            Self::Init => "\x1b[1;36m", // bright cyan
            Self::Info => "\x1b[37m",   // white
            Self::Ok => "\x1b[1;32m",   // bright green
            Self::Pkg => "\x1b[1;35m",  // bright magenta
            Self::Warn => "\x1b[1;33m", // bright yellow
            Self::Err => "\x1b[1;31m",  // bright red
            Self::Debug => "\x1b[90m",  // dim gray
        }
    }
}

/// Machine initialization summary printed once on process startup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineBanner {
    pub os: String,
    pub arch: String,
    pub cpu_cores: usize,
    pub ram_gib: Option<f64>,
    pub pid: u32,
    pub role: String,
    pub bind_summary: String,
}

impl MachineBanner {
    /// Captures the current host's OS, architecture, logical core count, and PID.
    pub fn capture(role: impl Into<String>, bind_summary: impl Into<String>) -> Self {
        let cpu_cores = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_cores,
            ram_gib: detect_total_ram_gib(),
            pid: std::process::id(),
            role: role.into(),
            bind_summary: bind_summary.into(),
        }
    }
}

/// Wire frame transmitted over NDJSON between the main server process and `rbe-logger`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogFrame {
    Banner {
        timestamp_ms: u64,
        boot_delta_us: u64,
        banner: MachineBanner,
    },
    Append {
        timestamp_ms: u64,
        boot_delta_us: u64,
        level: LogLevel,
        target: String,
        message: String,
    },
    /// Creates or updates a dynamic row in place, refreshing its live timestamp on every tick.
    UpsertFrame {
        frame_id: String,
        timestamp_ms: u64,
        boot_delta_us: u64,
        level: LogLevel,
        target: String,
        message: String,
        progress_pct: Option<u8>,
        rate_bps: Option<u64>,
    },
    /// Locks a dynamic frame row at its final timestamp and status.
    FinishFrame {
        frame_id: String,
        timestamp_ms: u64,
        boot_delta_us: u64,
        level: LogLevel,
        target: String,
        message: String,
    },
}

/// Stateful Rich-style terminal renderer supporting in-place dynamic frame updates.
#[derive(Debug, Default)]
pub struct FrameRenderer {
    tty: bool,
    total_lines: usize,
    /// Maps active `frame_id` -> 0-based line index where that frame was drawn.
    frame_rows: HashMap<String, usize>,
}

impl FrameRenderer {
    /// Creates a new renderer (`tty = true` enables ANSI colors + in-place cursor updates).
    pub fn new(tty: bool) -> Self {
        Self {
            tty,
            total_lines: 0,
            frame_rows: HashMap::new(),
        }
    }

    /// Renders one [`LogFrame`] into `out`, updating existing frame rows in place on TTYs.
    pub fn render<W: Write>(&mut self, frame: &LogFrame, out: &mut W) -> io::Result<()> {
        match frame {
            LogFrame::Banner {
                timestamp_ms,
                boot_delta_us,
                banner,
            } => {
                let ram_part = banner
                    .ram_gib
                    .map(|g| format!(" · {g:.1} GiB"))
                    .unwrap_or_default();
                let msg = format!(
                    "{}/{} · {} cores{ram_part} · pid {} · {} ({})",
                    banner.os,
                    banner.arch,
                    banner.cpu_cores,
                    banner.pid,
                    banner.role,
                    banner.bind_summary
                );
                let line = format_log_line(
                    *timestamp_ms,
                    *boot_delta_us,
                    LogLevel::Init,
                    "machine",
                    &msg,
                    self.tty,
                );
                writeln!(out, "{line}")?;
                self.total_lines += 1;
            }
            LogFrame::Append {
                timestamp_ms,
                boot_delta_us,
                level,
                target,
                message,
            } => {
                let line = format_log_line(
                    *timestamp_ms,
                    *boot_delta_us,
                    *level,
                    target,
                    message,
                    self.tty,
                );
                writeln!(out, "{line}")?;
                self.total_lines += 1;
            }
            LogFrame::UpsertFrame {
                frame_id,
                timestamp_ms,
                boot_delta_us,
                level,
                target,
                message,
                progress_pct,
                rate_bps,
            } => {
                let full_msg = format_frame_message(message, *progress_pct, *rate_bps);
                let line = format_log_line(
                    *timestamp_ms,
                    *boot_delta_us,
                    *level,
                    target,
                    &full_msg,
                    self.tty,
                );
                self.write_frame_row(frame_id, &line, false, out)?;
            }
            LogFrame::FinishFrame {
                frame_id,
                timestamp_ms,
                boot_delta_us,
                level,
                target,
                message,
            } => {
                let line = format_log_line(
                    *timestamp_ms,
                    *boot_delta_us,
                    *level,
                    target,
                    message,
                    self.tty,
                );
                self.write_frame_row(frame_id, &line, true, out)?;
            }
        }
        out.flush()
    }

    fn write_frame_row<W: Write>(
        &mut self,
        frame_id: &str,
        rendered_line: &str,
        finish: bool,
        out: &mut W,
    ) -> io::Result<()> {
        if self.tty {
            if let Some(&row_idx) = self.frame_rows.get(frame_id) {
                let lines_up = self.total_lines.saturating_sub(row_idx);
                if lines_up > 0 {
                    // Jump up to the exact row, clear it, redraw with refreshed timestamp, jump back down.
                    write!(
                        out,
                        "\x1b[{lines_up}A\r\x1b[2K{rendered_line}\x1b[{lines_up}B\r"
                    )?;
                    if finish {
                        self.frame_rows.remove(frame_id);
                    }
                    return Ok(());
                }
            }
        }

        // New frame row (or non-TTY fallback): append a fresh line and record its index.
        let row_idx = self.total_lines;
        writeln!(out, "{rendered_line}")?;
        self.total_lines += 1;
        if !finish {
            self.frame_rows.insert(frame_id.to_string(), row_idx);
        } else {
            self.frame_rows.remove(frame_id);
        }
        Ok(())
    }
}

/// Non-blocking logger handle used by `backend`, `container`, `package/*`, and `rpx`.
#[derive(Clone)]
pub struct LoggerClient {
    tx: SyncSender<LogFrame>,
    started_at: Instant,
}

impl LoggerClient {
    /// Spawns the separate sibling `rbe-logger` process (or a dedicated background thread if
    /// `daemon_bin` is `None`) with a bounded non-blocking queue of 4,096 frames.
    pub fn start(daemon_bin: Option<&std::path::Path>, tty: bool) -> Self {
        let (tx, rx) = mpsc::sync_channel::<LogFrame>(4096);
        let daemon_path = daemon_bin.map(|p| p.to_path_buf());

        thread::Builder::new()
            .name("rbe-logger-bridge".to_string())
            .spawn(move || {
                let mut child: Option<Child> = daemon_path.and_then(|bin| {
                    Command::new(bin)
                        .arg(if tty { "--tty" } else { "--plain" })
                        .stdin(Stdio::piped())
                        .stdout(Stdio::inherit())
                        .stderr(Stdio::inherit())
                        .spawn()
                        .ok()
                });

                let mut fallback_renderer = FrameRenderer::new(tty);
                while let Ok(frame) = rx.recv() {
                    if let Some(ref mut proc_child) = child {
                        if let Some(ref mut stdin) = proc_child.stdin {
                            if let Ok(json) = serde_json::to_string(&frame) {
                                if writeln!(stdin, "{json}").is_ok() && stdin.flush().is_ok() {
                                    continue;
                                }
                            }
                        }
                        child = None;
                    }
                    let mut stdout = io::stdout();
                    let _ = fallback_renderer.render(&frame, &mut stdout);
                }

                if let Some(mut proc_child) = child {
                    drop(proc_child.stdin.take());
                    let _ = proc_child.wait();
                }
            })
            .expect("spawn rbe-logger bridge");

        Self {
            tx,
            started_at: Instant::now(),
        }
    }

    /// Emits the startup machine initialization banner.
    pub fn banner(&self, banner: MachineBanner) {
        self.send_nonblocking(
            LogLevel::Init,
            LogFrame::Banner {
                timestamp_ms: now_unix_ms(),
                boot_delta_us: self.boot_delta_us(),
                banner,
            },
        );
    }

    /// Emits an immutable append log line.
    pub fn log(&self, level: LogLevel, target: impl Into<String>, message: impl Into<String>) {
        self.send_nonblocking(
            level,
            LogFrame::Append {
                timestamp_ms: now_unix_ms(),
                boot_delta_us: self.boot_delta_us(),
                level,
                target: target.into(),
                message: message.into(),
            },
        );
    }

    /// Creates or updates a dynamic frame row in place with a fresh live timestamp.
    pub fn upsert_frame(
        &self,
        frame_id: impl Into<String>,
        level: LogLevel,
        target: impl Into<String>,
        message: impl Into<String>,
        progress_pct: Option<u8>,
        rate_bps: Option<u64>,
    ) {
        self.send_nonblocking(
            level,
            LogFrame::UpsertFrame {
                frame_id: frame_id.into(),
                timestamp_ms: now_unix_ms(),
                boot_delta_us: self.boot_delta_us(),
                level,
                target: target.into(),
                message: message.into(),
                progress_pct,
                rate_bps,
            },
        );
    }

    /// Locks a dynamic frame row at its final state and timestamp.
    pub fn finish_frame(
        &self,
        frame_id: impl Into<String>,
        level: LogLevel,
        target: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.send_nonblocking(
            level,
            LogFrame::FinishFrame {
                frame_id: frame_id.into(),
                timestamp_ms: now_unix_ms(),
                boot_delta_us: self.boot_delta_us(),
                level,
                target: target.into(),
                message: message.into(),
            },
        );
    }

    fn boot_delta_us(&self) -> u64 {
        self.started_at.elapsed().as_micros() as u64
    }

    fn send_nonblocking(&self, level: LogLevel, frame: LogFrame) {
        match self.tx.try_send(frame) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) if level == LogLevel::Debug => {
                // Drop low-severity debug frames under pressure so APIs never block.
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

fn format_frame_message(message: &str, progress_pct: Option<u8>, rate_bps: Option<u64>) -> String {
    let mut out = message.to_string();
    if let Some(pct) = progress_pct {
        let clamped = pct.min(100) as usize;
        let filled = (clamped * 16) / 100;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(16 - filled));
        out.push_str(&format!("  [{bar}] {clamped:>3}%"));
    }
    if let Some(bps) = rate_bps {
        out.push_str(&format!("  {}", format_rate(bps)));
    }
    out
}

fn format_rate(bps: u64) -> String {
    if bps >= 1024 * 1024 {
        format!("{:.1} MiB/s", bps as f64 / (1024.0 * 1024.0))
    } else if bps >= 1024 {
        format!("{:.1} KiB/s", bps as f64 / 1024.0)
    } else {
        format!("{bps} B/s")
    }
}

fn format_log_line(
    timestamp_ms: u64,
    boot_delta_us: u64,
    level: LogLevel,
    target: &str,
    message: &str,
    tty: bool,
) -> String {
    let secs = (timestamp_ms / 1000) as i64;
    let nanos = ((timestamp_ms % 1000) * 1_000_000) as u32;
    let dt = DateTime::from_timestamp(secs, nanos)
        .map(|utc| utc.with_timezone(&Local))
        .map(|local| local.format("%H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| "00:00:00.000".to_string());

    let delta_ms = boot_delta_us as f64 / 1000.0;
    let delta = format!("[+{delta_ms:06.1}ms]");
    let badge = level.badge();

    if tty {
        format!(
            "\x1b[90m{dt} {delta}\x1b[0m {}{badge}\x1b[0m \x1b[36m{target:<9}\x1b[0m {message}",
            level.ansi_color()
        )
    } else {
        format!("{dt} {delta} {badge} {target:<9} {message}")
    }
}

fn detect_total_ram_gib() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb / (1024.0 * 1024.0));
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_frame_updates_existing_row_in_place_with_refreshed_timestamp() {
        let mut renderer = FrameRenderer::new(true);
        let mut buf = Vec::new();

        // Row 0: banner
        renderer
            .render(
                &LogFrame::Banner {
                    timestamp_ms: 1_764_500_000_000,
                    boot_delta_us: 400,
                    banner: MachineBanner::capture("pkg-server", "127.0.0.1:8080"),
                },
                &mut buf,
            )
            .unwrap();

        // Row 1: initial download frame
        renderer
            .render(
                &LogFrame::UpsertFrame {
                    frame_id: "dl:advancenet@1.4.0".to_string(),
                    timestamp_ms: 1_764_500_001_000,
                    boot_delta_us: 10_000,
                    level: LogLevel::Pkg,
                    target: "download".to_string(),
                    message: "advancenet@1.4.0".to_string(),
                    progress_pct: Some(25),
                    rate_bps: Some(1_048_576),
                },
                &mut buf,
            )
            .unwrap();

        // Row 2: another line prints below the download frame
        renderer
            .render(
                &LogFrame::Append {
                    timestamp_ms: 1_764_500_002_000,
                    boot_delta_us: 20_000,
                    level: LogLevel::Info,
                    target: "pkg.cli".to_string(),
                    message: "Resolving peer dependencies".to_string(),
                },
                &mut buf,
            )
            .unwrap();

        // Update Row 1 in place even though Row 2 is below it!
        buf.clear();
        renderer
            .render(
                &LogFrame::UpsertFrame {
                    frame_id: "dl:advancenet@1.4.0".to_string(),
                    timestamp_ms: 1_764_500_180_000, // 3 minutes later!
                    boot_delta_us: 180_000_000,
                    level: LogLevel::Pkg,
                    target: "download".to_string(),
                    message: "advancenet@1.4.0".to_string(),
                    progress_pct: Some(74),
                    rate_bps: Some(1_887_436),
                },
                &mut buf,
            )
            .unwrap();

        let output = String::from_utf8(buf).unwrap();
        assert!(output.contains("\x1b[2A\r\x1b[2K")); // jumped up 2 rows to Row 1
        assert!(output.contains(" 74%"));
        assert!(output.contains("1.8 MiB/s"));
        assert!(output.contains("\x1b[2B\r")); // jumped back down 2 rows
    }
}

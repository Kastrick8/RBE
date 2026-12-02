//! Standalone `rbe-logger` sibling daemon process (`engine/crates/logger`).
//!
//! Reads compact NDJSON [`LogFrame`] lines from `stdin` and renders Rich-style
//! dynamic terminal output (with in-place live timestamp updates) without burning
//! any CPU inside the main API/package server process.

#![forbid(unsafe_code)]

use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};

use rbe_logger::{FrameRenderer, LogFrame};

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let tty = !args.iter().any(|a| a == "--plain");
    let log_file_path = args
        .windows(2)
        .find(|w| w[0] == "--log-file")
        .map(|w| w[1].clone());

    let mut file_sink = log_file_path
        .map(|p| OpenOptions::new().create(true).append(true).open(p))
        .transpose()?;

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut renderer = FrameRenderer::new(tty);

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(ref mut sink) = file_sink {
            let _ = writeln!(sink, "{line}");
        }
        if let Ok(frame) = serde_json::from_str::<LogFrame>(&line) {
            let _ = renderer.render(&frame, &mut stdout);
        }
    }

    Ok(())
}

# Universal Out-of-Process Dynamic Frame Logger (`engine/crates/logger`)

RBE's `rbe-logger` crate (`engine/crates/logger`) is the shared logging system used across `backend`, `container`, `service`, `les`, `package/core/*`, and `/rpx/`.

## Architecture

- **Separate Sibling Process (`rbe-logger`)**: The main server or CLI spawns `rbe-logger` over a non-blocking `stdin` NDJSON pipe backed by a bounded 4,096-frame channel so API threads never block on ANSI formatting, terminal redraws, or file flushes. Under extreme load, low-severity `DEBUG` frames drop rather than slowing APIs.
- **Machine Initialization Banner**: Emits host OS/arch, logical CPU cores, PID, role, and bind summary on startup.
- **Dynamic In-Place Frame Rows + Live Timestamp Refresh**:
  - `LogFrame::Append` prints normal immutable lines (`INIT`, `INFO`, `OK`, `WARN`, `ERR`).
  - `LogFrame::UpsertFrame { frame_id, ... }` tracks the exact terminal row for `frame_id`. On every update, `rbe-logger` moves the ANSI cursor back up to that row (even if newer lines already printed below it), redraws the progress bar + rate, and refreshes its live wall-clock timestamp and boot delta.
  - `LogFrame::FinishFrame` locks the row at its final timestamp and status.
  - Passing `--plain` (or running in a non-TTY CI pipe) cleanly falls back to plain append lines, and `--log-file <path>` mirrors raw NDJSON to disk.

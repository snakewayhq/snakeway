//! Fault upstreams: raw socket behavior for reliability tests.

mod capture;
mod kill_idle;
mod response;

pub use capture::{CaptureUpstream, start_chunked_capture_upstream};
pub use kill_idle::{KillIdleUpstream, start_kill_idle_upstream};
pub use response::*;

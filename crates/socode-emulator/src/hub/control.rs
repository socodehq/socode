//! Who drives a device, the user or an agent (C7).
//!
//! The bookkeeping itself is SOCode's shared `ControlState`
//! (`socode-core/src/control_state.rs`, agent active for 20 s, the user
//! holds control for 16 s), which this crate cannot depend on. The app hands
//! the hub a factory of [`ControlTracker`]s, one per device session; without
//! one the hub tracks nothing and never answers `emulator_user_control`.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// One device session's control state.
pub trait ControlTracker: Send {
    /// An agent sent the device a command.
    fn agent_used(&mut self, now: Instant);
    /// Whether an agent counts as using the device (its badge shows).
    fn agent_active(&self, now: Instant) -> bool;
    /// The user clicked, dragged, scrolled or typed on the screen. On a
    /// device every one of these changes the app, so all count as a click.
    fn user_input(&mut self, now: Instant);
    /// The tab's "Give back control" button.
    fn give_back(&mut self);
    /// How long the user keeps control if they stop now; `None` when they
    /// do not hold it.
    fn user_control(&self, now: Instant) -> Option<Duration>;
}

/// Makes a tracker for every new device session.
pub type ControlFactory = Arc<dyn Fn() -> Box<dyn ControlTracker> + Send + Sync>;

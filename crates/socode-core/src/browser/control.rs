//! Who drives a page, the user or an agent: SOCode's shared
//! [`ControlState`](crate::control_state::ControlState), kept under this
//! path for the browser's callers.

pub use crate::control_state::{ControlState, UserControl, UserInput, AGENT_ACTIVE, USER_HOLD};

//! The scrcpy client: the server jar and its start line, the video and
//! audio sockets' framing, the control messages, and a live session.

pub mod audio;
pub mod control;
pub mod demux;
pub mod server;
pub mod session;

pub use session::ScrcpySession;

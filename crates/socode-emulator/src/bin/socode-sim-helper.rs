//! SOCode's iOS simulator helper: runs the private CoreSimulator and
//! SimulatorKit calls outside the app (decision 5 in task.md), one process
//! per device session. `socode-sim-helper probe` prints the Xcode version
//! and any missing private APIs; `serve` is started by SOCode.

use std::process::ExitCode;

#[cfg(target_os = "macos")]
fn main() -> ExitCode {
    socode_emulator::ios::serve::main()
}

#[cfg(not(target_os = "macos"))]
fn main() -> ExitCode {
    eprintln!("socode-sim-helper runs only on macOS.");
    ExitCode::from(2)
}

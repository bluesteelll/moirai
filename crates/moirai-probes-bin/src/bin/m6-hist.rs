//! The `m6-hist` comparison driver: resident HIST frame reads and source-extent writes on synthetic inputs.
//! The library owns the seven-quantity roster and measurement protocol ([MP §9.7]); this binary provides
//! the production profile, allocator, host snapshot, timer and per-quantity process spawner.

use std::ffi::OsString;
use std::process::ExitCode;

#[global_allocator]
static ALLOC: moirai_os::CountingAlloc = moirai_os::CountingAlloc;

/// Runs this executable again with `args` and returns its exit code (1 when it has none).
fn spawn(args: &[OsString]) -> Result<u8, String> {
    let exe = std::env::current_exe().map_err(|e| format!("the driver's own path: {e}"))?;
    let status = std::process::Command::new(exe)
        .args(args)
        .status()
        .map_err(|e| format!("starting a run: {e}"))?;
    Ok(status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut spawner = spawn;
    let code = moirai_probes::m6::hist_cli(
        &args,
        moirai_probes::m6::System {
            meter: &moirai_os::OsMeter::new(),
            ticker: moirai_probes::arm::MonoTicker::new(),
            runner: moirai_probes::host::SystemRunner::default(),
            spawn: &mut spawner,
            profile: moirai_probes::m6::Profile::Production,
            zstd: None,
            work: None,
            checkout: None,
        },
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    );
    ExitCode::from(code)
}

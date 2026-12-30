//! Windows composition wiring for the WP-52 child private-peak probe.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    ExitCode::from(moirai_probes::peak::cli(
        &args,
        &moirai_os::OsMeter::new(),
        &mut std::io::stderr().lock(),
    ))
}

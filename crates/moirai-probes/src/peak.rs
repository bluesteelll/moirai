//! Windows child private-peak probe (WP-52, [MP §4.6], [OS/proc §9]).

use moirai_vfs::{ChildPeak, Meter, MeterError, PeakKind};
use std::ffi::OsString;
use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::num::NonZeroU64;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

const USAGE: &str =
    "usage: peak --receipt <absolute unused file> -- <absolute child .exe> [arg ...]";

/// Runs the probe with the arguments after the program name. Returns 0 after publishing a receipt,
/// 2 for invalid usage, 3 for an unsuccessful child exit, and 1 for other failures.
pub fn cli(args: &[OsString], meter: &impl Meter, diagnostics: &mut impl Write) -> u8 {
    let Some(invocation) = Invocation::parse(args) else {
        let _ = writeln!(diagnostics, "{USAGE}");
        return 2;
    };

    let mut command = Command::new(invocation.child);
    command.args(invocation.child_args);
    match measure(command, invocation.receipt, meter) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(diagnostics, "peak: {error}");
            if matches!(error, ProbeError::Child(_)) {
                3
            } else {
                1
            }
        }
    }
}

struct Invocation<'a> {
    receipt: &'a Path,
    child: &'a Path,
    child_args: &'a [OsString],
}

impl<'a> Invocation<'a> {
    fn parse(args: &'a [OsString]) -> Option<Self> {
        let [flag, receipt, separator, child, child_args @ ..] = args else {
            return None;
        };
        let receipt = Path::new(receipt);
        let child = Path::new(child);
        if flag != "--receipt"
            || separator != "--"
            || !receipt.is_absolute()
            || !child.is_absolute()
            || !child
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return None;
        }
        Some(Self {
            receipt,
            child,
            child_args,
        })
    }
}

#[derive(Debug)]
enum ProbeError {
    Prepare(MeterError),
    Spawn(io::Error),
    Wait(io::Error),
    Child(ExitStatus),
    Read(MeterError),
    AtExit,
    Zero,
    Receipt(io::Error),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prepare(error) => write!(out, "prepare child: {error}"),
            Self::Spawn(error) => write!(out, "spawn child: {error}"),
            Self::Wait(error) => write!(out, "wait for child: {error}"),
            Self::Child(status) => write!(out, "child exited unsuccessfully ({status})"),
            Self::Read(error) => write!(out, "read child peak: {error}"),
            Self::AtExit => {
                out.write_str("read child peak: sensor reported only an at-exit reading")
            }
            Self::Zero => out.write_str("read child peak: sensor reported zero bytes"),
            Self::Receipt(error) => write!(out, "publish receipt: {error}"),
        }
    }
}

fn accept_peak(reading: Result<ChildPeak, MeterError>) -> Result<NonZeroU64, ProbeError> {
    let reading = reading.map_err(ProbeError::Read)?;
    if reading.kind != PeakKind::Peak {
        return Err(ProbeError::AtExit);
    }
    NonZeroU64::new(reading.private_peak_bytes).ok_or(ProbeError::Zero)
}

fn measure(mut command: Command, receipt: &Path, meter: &impl Meter) -> Result<(), ProbeError> {
    command.stdin(Stdio::null());
    let ticket = meter
        .prepare_child(&mut command)
        .map_err(ProbeError::Prepare)?;
    let mut child = command.spawn().map_err(ProbeError::Spawn)?;
    meter.bind_child(ticket, &child);
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ProbeError::Wait(error));
        }
    };
    if !status.success() {
        return Err(ProbeError::Child(status));
    }

    let pid = child.id();
    let bytes = accept_peak(meter.peak_of_child(&child))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(receipt)
        .map_err(ProbeError::Receipt)?;
    writeln!(
        file,
        "peak-v1\tchild_pid={pid}\tkind=peak\tprivate_peak_bytes={bytes}"
    )
    .map_err(ProbeError::Receipt)?;
    file.flush().map_err(ProbeError::Receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::scratch_dir;
    use moirai_vfs::{ChildTicket, CpuTimes, FreeSpace, HeapCounts, OsCode, VfsError};
    use std::path::PathBuf;
    use std::process::Child;
    use std::sync::Mutex;

    const CHILD_CASE: &str = "peak::tests::accepts_only_positive_true_peak";
    const WITNESS_ENV: &str = "MOIRAI_PEAK_TEST_WITNESS";
    const FAIL_ENV: &str = "MOIRAI_PEAK_TEST_FAIL_CHILD";
    const FIRST_TICKET: ChildTicket = ChildTicket(0x5211);
    const SECOND_TICKET: ChildTicket = ChildTicket(0x52E7);
    const BYTES: u64 = 123_456;

    #[test]
    fn invocation_preserves_native_child_arguments() {
        let base = std::env::current_dir().unwrap().join("paths with spaces");
        let receipt = base.join("new receipt.txt");
        let child = base.join("test child.ExE");
        let args = [
            OsString::from("--receipt"),
            receipt.clone().into_os_string(),
            OsString::from("--"),
            child.clone().into_os_string(),
            OsString::from("spaced value"),
            OsString::from(""),
            OsString::from("--receipt"),
            OsString::from("測定"),
        ];
        let invocation =
            Invocation::parse(&args).expect("absolute paths and a mixed-case executable suffix");
        assert_eq!(invocation.receipt, receipt);
        assert_eq!(invocation.child, child);
        assert_eq!(invocation.child_args, &args[4..]);
        assert!(Invocation::parse(&args[..4]).unwrap().child_args.is_empty());

        for end in 0..4 {
            assert!(Invocation::parse(&args[..end]).is_none());
        }
        let invalid = [
            (0, OsString::from("--output")),
            (1, OsString::from("")),
            (1, OsString::from("relative.txt")),
            (2, OsString::from("-")),
            (3, OsString::from("")),
            (3, OsString::from("relative.exe")),
            (3, base.join("test child.txt").into_os_string()),
        ];
        let meter = ScriptedMeter::new(Vec::new(), Ok(peak(BYTES, PeakKind::Peak)));
        for (index, replacement) in invalid {
            let mut bad = args.clone();
            bad[index] = replacement;
            assert!(
                Invocation::parse(&bad).is_none(),
                "invalid invocation accepted: {bad:?}"
            );
            let mut diagnostics = Vec::new();
            assert_eq!(cli(&bad, &meter, &mut diagnostics), 2, "{bad:?}");
        }
        assert!(meter.events().is_empty());
    }

    #[test]
    fn accepts_only_positive_true_peak() {
        assert_eq!(
            accept_peak(Ok(peak(BYTES, PeakKind::Peak))).unwrap().get(),
            BYTES
        );
        assert!(matches!(
            accept_peak(Ok(peak(0, PeakKind::Peak))),
            Err(ProbeError::Zero)
        ));
        assert!(matches!(
            accept_peak(Ok(peak(BYTES, PeakKind::AtExit))),
            Err(ProbeError::AtExit)
        ));
        let failure = meter_error("synthetic read failure");
        assert!(
            matches!(accept_peak(Err(failure.clone())), Err(ProbeError::Read(error)) if error == failure)
        );

        if let Some(path) = std::env::var_os(WITNESS_ENV) {
            std::fs::write(path, format!("{CHILD_CASE}\t{}\n", std::process::id())).unwrap();
            assert!(
                std::env::var_os(FAIL_ENV).is_none(),
                "intentional child failure"
            );
        }
    }

    #[test]
    fn binds_the_spawned_child_before_reading() {
        let dir = scratch_dir("peak-bind");
        let first = dir.join("first.witness");
        let second = dir.join("second.witness");
        let collision = dir.join("collision.witness");
        let meter = ScriptedMeter::new(
            vec![
                (first.clone(), Ok(FIRST_TICKET)),
                (second.clone(), Ok(SECOND_TICKET)),
                (collision, Ok(ChildTicket(0x52F0))),
            ],
            Ok(peak(BYTES, PeakKind::Peak)),
        );

        for (index, (witness, ticket)) in [(first, FIRST_TICKET), (second, SECOND_TICKET)]
            .into_iter()
            .enumerate()
        {
            let receipt = dir.join(format!("{index}.receipt"));
            measure(test_child(), &receipt, &meter).unwrap();

            let pid = witness_pid(&witness);
            let start = 3 * index;
            assert_eq!(
                &meter.events()[start..],
                &[
                    Event::Prepare(Ok(ticket)),
                    Event::Bind(ticket, pid),
                    Event::Read(pid)
                ],
                "prepare ticket must reach the sole bind for invocation {}",
                index + 1,
            );
            assert_eq!(
                std::fs::read_to_string(&receipt).unwrap(),
                format!("peak-v1\tchild_pid={pid}\tkind=peak\tprivate_peak_bytes={BYTES}\n"),
            );
        }

        let receipt = dir.join("0.receipt");
        let original = std::fs::read(&receipt).unwrap();
        assert!(matches!(
            measure(test_child(), &receipt, &meter),
            Err(ProbeError::Receipt(error)) if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(std::fs::read(&receipt).unwrap(), original);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_child_never_reads_or_publishes_peak() {
        let dir = scratch_dir("peak-failed-child");
        let witness = dir.join("child.witness");
        let receipt = dir.join("peak.receipt");
        let meter = ScriptedMeter::new(
            vec![(witness.clone(), Ok(FIRST_TICKET))],
            Ok(peak(BYTES, PeakKind::Peak)),
        );
        let mut command = test_child();
        command.env(FAIL_ENV, "1");
        assert!(
            matches!(measure(command, &receipt, &meter), Err(ProbeError::Child(status)) if !status.success())
        );
        assert_eq!(
            meter.events(),
            [
                Event::Prepare(Ok(FIRST_TICKET)),
                Event::Bind(FIRST_TICKET, witness_pid(&witness))
            ],
            "a failed child is never read",
        );
        assert!(!receipt.exists());

        let missing = dir.join("unstarted.witness");
        let meter = ScriptedMeter::new(
            vec![(missing.clone(), Ok(FIRST_TICKET))],
            Ok(peak(BYTES, PeakKind::Peak)),
        );
        let command = Command::new(dir.join("missing child.exe"));
        assert!(matches!(
            measure(command, &receipt, &meter),
            Err(ProbeError::Spawn(_))
        ));
        assert_eq!(meter.events(), [Event::Prepare(Ok(FIRST_TICKET))]);
        assert!(!missing.exists());
        assert!(!receipt.exists());

        let error = meter_error("synthetic prepare failure");
        let meter = ScriptedMeter::new(
            vec![(missing.clone(), Err(error.clone()))],
            Ok(peak(BYTES, PeakKind::Peak)),
        );
        assert!(
            matches!(measure(test_child(), &receipt, &meter), Err(ProbeError::Prepare(actual)) if actual == error)
        );
        assert_eq!(meter.events(), [Event::Prepare(Err(error))]);
        assert!(!missing.exists());
        assert!(!receipt.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn measurement_failure_never_publishes_receipt() {
        let dir = scratch_dir("peak-failed-reading");
        let rows = [
            ("sensor error", Err(meter_error("synthetic read failure"))),
            ("zero peak", Ok(peak(0, PeakKind::Peak))),
            ("at-exit reading", Ok(peak(BYTES, PeakKind::AtExit))),
        ];
        let mut published = Vec::new();
        for (row, reading) in rows {
            let witness = dir.join(format!("{row}.witness"));
            let receipt = dir.join(format!("{row}.receipt"));
            let meter = ScriptedMeter::new(vec![(witness.clone(), Ok(FIRST_TICKET))], reading);

            let result = measure(test_child(), &receipt, &meter);
            let pid = witness_pid(&witness);
            assert_eq!(
                meter.events(),
                [
                    Event::Prepare(Ok(FIRST_TICKET)),
                    Event::Bind(FIRST_TICKET, pid),
                    Event::Read(pid)
                ],
            );
            if result.is_ok() || receipt.exists() {
                published.push(row);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            published.is_empty(),
            "failed readings must produce an error and no receipt: {published:?}"
        );
    }

    fn peak(private_peak_bytes: u64, kind: PeakKind) -> ChildPeak {
        ChildPeak {
            private_peak_bytes,
            kind,
        }
    }

    fn meter_error(what: &'static str) -> MeterError {
        MeterError {
            os: OsCode(0),
            what,
        }
    }

    fn test_child() -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", CHILD_CASE])
            .env_remove(FAIL_ENV)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    fn witness_pid(path: &Path) -> u32 {
        let marker = std::fs::read_to_string(path).unwrap();
        let pid = marker
            .strip_prefix(CHILD_CASE)
            .unwrap()
            .strip_prefix('\t')
            .unwrap()
            .strip_suffix('\n')
            .unwrap();
        pid.parse().unwrap()
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    enum Event {
        Prepare(Result<ChildTicket, MeterError>),
        Bind(ChildTicket, u32),
        Read(u32),
    }

    struct ScriptedMeter {
        preparations: Vec<(PathBuf, Result<ChildTicket, MeterError>)>,
        reading: Result<ChildPeak, MeterError>,
        events: Mutex<Vec<Event>>,
    }

    impl ScriptedMeter {
        fn new(
            preparations: Vec<(PathBuf, Result<ChildTicket, MeterError>)>,
            reading: Result<ChildPeak, MeterError>,
        ) -> Self {
            Self {
                preparations,
                reading,
                events: Mutex::new(Vec::new()),
            }
        }

        fn events(&self) -> Vec<Event> {
            self.events.lock().unwrap().clone()
        }
    }

    impl Meter for ScriptedMeter {
        fn prepare_child(&self, command: &mut Command) -> Result<ChildTicket, MeterError> {
            let mut events = self.events.lock().unwrap();
            let index = events
                .iter()
                .filter(|event| matches!(event, Event::Prepare(_)))
                .count();
            let (witness, ticket) = &self.preparations[index];
            command.env(WITNESS_ENV, witness);
            events.push(Event::Prepare(ticket.clone()));
            ticket.clone()
        }

        fn bind_child(&self, ticket: ChildTicket, child: &Child) {
            self.events
                .lock()
                .unwrap()
                .push(Event::Bind(ticket, child.id()));
        }

        fn peak_of_child(&self, child: &Child) -> Result<ChildPeak, MeterError> {
            self.events.lock().unwrap().push(Event::Read(child.id()));
            self.reading.clone()
        }

        fn free_space(&self, _: &Path) -> Result<FreeSpace, VfsError> {
            unreachable!()
        }

        fn private_now(&self) -> Result<u64, MeterError> {
            unreachable!()
        }

        fn private_peak(&self) -> Result<u64, MeterError> {
            unreachable!()
        }

        fn available_physical(&self) -> Result<u64, MeterError> {
            unreachable!()
        }

        fn heap_counts(&self) -> Option<HeapCounts> {
            unreachable!()
        }

        fn reset_heap_high_water(&self) {
            unreachable!()
        }

        fn child_private_now(&self, _: &Child) -> Result<u64, MeterError> {
            unreachable!()
        }

        fn child_threads(&self, _: &Child) -> Result<u32, MeterError> {
            unreachable!()
        }

        fn cpu_times(&self, _: Option<&Child>) -> Result<CpuTimes, MeterError> {
            unreachable!()
        }
    }
}

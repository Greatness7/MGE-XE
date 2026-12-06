//! Logging initialization and trace-summary plumbing.

use std::error::Error;
use std::fmt;
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::prelude::*;

use crate::tracing_report::{TraceReportHandle, TraceReportLayer};

pub use tracing::{debug, error, info, trace, warn};

type BoxedError = Box<dyn Error + Send + Sync + 'static>;

/// Shares the in-memory trace summary collector across all callers.
static TRACE_REPORT: OnceLock<TraceReportHandle> = OnceLock::new();

/// Owns the non-blocking stderr worker guard for the logging lifetime.
///
/// Dropping the guard flushes queued records. Keep it alive until normal process shutdown;
/// aborting shutdowns remain best-effort because they bypass `Drop`.
///
/// Do not hide the guard in a process-global static: statics are not dropped on an ordinary
/// return, so final queued records can be lost. Bind the returned guard for the executable's
/// full logging lifetime.
#[must_use = "dropping the guard immediately flushes and stops logging; hold it for the executable's lifetime"]
pub struct LoggingGuard {
    _worker: WorkerGuard,
}

impl fmt::Debug for LoggingGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoggingGuard").finish_non_exhaustive()
    }
}

/// Initializes the global tracing subscriber and returns the guard that flushes its writer.
///
/// Succeeds once per process. Creating the shared [`TraceReportHandle`] does not install
/// logging.
///
/// # Errors
///
/// Returns an error if another subscriber, including one from an earlier call to this function,
/// already owns the process-global dispatcher, or if subscriber setup fails.
pub fn init_logger() -> Result<LoggingGuard, BoxedError> {
    let trace_report = trace_report_handle();
    let (writer, worker) = tracing_appender::non_blocking(std::io::stderr());

    let filter = tracing_subscriber::EnvFilter::builder()
        .with_default_directive("distantland=info".parse()?)
        .with_regex(false)
        .from_env_lossy();

    let fmt_layer = tracing_subscriber::fmt::layer()
        .pretty()
        .with_writer(writer)
        .with_target(false)
        .with_file(false)
        .with_line_number(false);

    let report_layer = TraceReportLayer::with_handle(trace_report);

    let subscriber = tracing_subscriber::Registry::default()
        .with(filter)
        .with(fmt_layer)
        .with(report_layer);

    #[cfg(feature = "trace_tracy")]
    let subscriber = subscriber.with(tracing_tracy::TracyLayer::default());

    subscriber.try_init()?;

    Ok(LoggingGuard { _worker: worker })
}

/// Returns the lazily-created process-global trace-report handle without initializing logging.
pub fn trace_report_handle() -> TraceReportHandle {
    TRACE_REPORT.get_or_init(TraceReportHandle::default).clone()
}

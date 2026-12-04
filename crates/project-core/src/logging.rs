//! One tracing setup for every binary.
//!
//! Filter with `PROJECT_LOG` (falls back to `RUST_LOG`), e.g.
//! `PROJECT_LOG=project_loader=trace,info`. Debug and trace output exist
//! only in builds with the `diagnostics` feature; a plain release build
//! logs info and above whatever the filter asks for.
//!
//! `PROJECT_LOG_FILE=<path>` writes the same lines to that file as well
//! (appended, without colour codes), whatever started the program: the
//! live monitor (`tools\monitor.ps1`) follows it.

use std::sync::Arc;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// The file `PROJECT_LOG_FILE` names, opened for appending (its folder made
/// if need be); `None` when unset or it cannot be opened (said on stderr).
fn log_file() -> Option<Arc<std::fs::File>> {
    let path = std::env::var_os("PROJECT_LOG_FILE").filter(|p| !p.is_empty())?;
    let path = std::path::PathBuf::from(path);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(file) => Some(Arc::new(file)),
        Err(e) => {
            eprintln!("PROJECT_LOG_FILE: cannot open {}: {e}", path.display());
            None
        }
    }
}

pub fn init(default_level: &str) {
    let filter = std::env::var("PROJECT_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default_level));
    let file = log_file().map(|file| {
        tracing_subscriber::fmt::layer()
            .with_target(true)
            .with_ansi(false)
            .with_writer(file)
    });
    let _ = tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(std::io::stderr),
        )
        .with(file)
        .try_init();
}

#[cfg(test)]
mod tests {
    /// A child process of this test binary logs with `PROJECT_LOG_FILE`
    /// set: the line is in the file, without colour codes.
    #[test]
    fn the_log_goes_to_the_file_too() {
        if std::env::var_os("PROJECT_LOG_FILE_CHILD").is_some() {
            super::init("info");
            tracing::info!(fps = 30.0, "frame");
            return;
        }
        let dir = std::env::temp_dir().join(format!("project-log-{}", std::process::id()));
        let path = dir.join("nested").join("run.log");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logging::tests::the_log_goes_to_the_file_too",
                "--nocapture",
            ])
            .env("PROJECT_LOG_FILE_CHILD", "1")
            .env("PROJECT_LOG_FILE", &path)
            .env_remove("PROJECT_LOG")
            .env_remove("RUST_LOG")
            .status()
            .unwrap();
        assert!(status.success());
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("frame fps=30.0"), "{text}");
        assert!(!text.contains('\u{1b}'), "{text}");
    }
}

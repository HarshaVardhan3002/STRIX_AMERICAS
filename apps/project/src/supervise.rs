//! `project run` started by another launcher instead of `run.ps1`: this
//! process takes the script's place. It runs the game as a child and starts
//! it again when the game asks. So the first start learns the title's
//! pipelines and presses Enter by itself. Then it restarts, prepares them and
//! opens again, as `run.ps1 play` does. The in-game menu's restart works too.

use anyhow::{Context, Result};
use std::ffi::OsString;

/// Whether this start needs a supervisor: a run of the game with no script
/// around it. `run.ps1` and `run.sh` set `PROJECT_MENU_STATE`. The game
/// this process starts has it as well, so it does not start another.
pub fn needed(execute: bool) -> bool {
    execute && project_core::menu::state_dir().is_none()
}

/// What the game asked for when it ended.
#[derive(Debug, PartialEq)]
enum Next {
    /// Nothing: its exit is ours.
    End,
    /// Start again with the same settings.
    Again,
    /// Start again as a benchmark: `rt` or `nort`, and the minutes.
    Bench(String, String),
}

/// Reads the restart flag's text (`None`: no flag).
fn next(flag: Option<&str>) -> Next {
    let Some(text) = flag else { return Next::End };
    match text.trim().split_once(':') {
        Some((kind, minutes))
            if matches!(kind, "rt" | "nort")
                && !minutes.is_empty()
                && minutes.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Next::Bench(kind.to_owned(), minutes.to_owned())
        }
        _ => Next::Again,
    }
}

/// Runs the game (this program with the same arguments) until it ends
/// without asking to start again. Returns its exit code.
pub fn run() -> Result<i32> {
    let state = project_core::Config::load()?.data_subdir("state")?;
    let flag = project_core::menu::restart_flag(&state);
    let exe = std::env::current_exe().context("finding this program")?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let family = family::Family::new();
    let mut bench: Option<(String, String)> = None;
    loop {
        let _ = std::fs::remove_file(&flag);
        let mut command = std::process::Command::new(&exe);
        command.args(&args).env("PROJECT_MENU_STATE", &state);
        match &bench {
            Some((kind, minutes)) => {
                command
                    .env("PROJECT_BENCH", kind)
                    .env("PROJECT_BENCH_MINUTES", minutes);
            }
            None => {
                command
                    .env_remove("PROJECT_BENCH")
                    .env_remove("PROJECT_BENCH_MINUTES");
            }
        }
        let status = command
            .status()
            .with_context(|| format!("starting {}", exe.display()))?;
        // A title that relaunched itself goes on in a process of its own:
        // its end is the game's end.
        family.wait_for_the_rest();
        let asked = std::fs::read_to_string(&flag).ok();
        bench = match next(asked.as_deref()) {
            Next::End => {
                family.let_go();
                return Ok(status.code().unwrap_or(1));
            }
            Next::Again => None,
            Next::Bench(kind, minutes) => Some((kind, minutes)),
        };
        let _ = std::fs::remove_file(&flag);
        println!("Restarting the game...");
        // The old run's memory has a moment to come back first.
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}

#[cfg(windows)]
mod family {
    //! Every process the game starts (pipeline workers, a relaunched title)
    //! is in one job with this one. When this process ends, the job ends
    //! them, so a launcher that stops `project.exe` stops the game.

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub struct Family(Option<HANDLE>);

    impl Family {
        /// Puts this process in a new job. Without one (refused by an outer
        /// job), the game still runs, but only the child is waited for.
        pub fn new() -> Self {
            // SAFETY: plain calls on a job handle this function owns; the
            // structure is plain data, zeroed then filled.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Self(None);
                }
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set == 0 || AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
                    eprintln!(
                        "Project: no job for the game's processes; a relaunched title is not waited for"
                    );
                    CloseHandle(job);
                    return Self(None);
                }
                Self(Some(job))
            }
        }

        /// Processes in the job besides this one.
        fn others(&self) -> u32 {
            let Some(job) = self.0 else { return 0 };
            // SAFETY: a query into plain data on an open job handle.
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                let ok = QueryInformationJobObject(
                    job,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    std::ptr::null_mut(),
                );
                if ok == 0 {
                    return 0;
                }
                info.ActiveProcesses.saturating_sub(1)
            }
        }

        /// Waits until the game's processes have all ended.
        pub fn wait_for_the_rest(&self) {
            while self.others() > 0 {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }

        /// With the game ended: the job no longer ends its processes when
        /// this one exits. With that rule on, the job would end this
        /// process too, and its exit code would be lost.
        pub fn let_go(&self) {
            let Some(job) = self.0 else { return };
            // SAFETY: plain data, zeroed, set on an open job handle.
            unsafe {
                let limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
        }
    }

    impl Drop for Family {
        fn drop(&mut self) {
            self.let_go();
            if let Some(job) = self.0.take() {
                // SAFETY: the handle is ours and closed once.
                unsafe { CloseHandle(job) };
            }
        }
    }
}

#[cfg(not(windows))]
mod family {
    pub struct Family;

    impl Family {
        pub fn new() -> Self {
            Self
        }

        pub fn wait_for_the_rest(&self) {}

        pub fn let_go(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_game_asked_for() {
        assert_eq!(next(None), Next::End);
        assert_eq!(next(Some("")), Next::Again);
        assert_eq!(next(Some("\n")), Next::Again);
        assert_eq!(next(Some("rt:5\n")), Next::Bench("rt".into(), "5".into()));
        assert_eq!(
            next(Some("nort:30")),
            Next::Bench("nort".into(), "30".into())
        );
        assert_eq!(next(Some("rt:")), Next::Again);
        assert_eq!(next(Some("other:5")), Next::Again);
    }
}

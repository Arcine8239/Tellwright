//! The child-process supervisor: every child goes into a Windows job object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so no child (the text model's `llama-server`) outlives the
//! app, even if the app crashes. Dropping the supervisor kills every child it started.

use std::process::{Child, Command};

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_SYNCHRONIZE,
};

pub struct Supervisor {
    job: HANDLE,
}

// SAFETY: a job object handle may be used and closed from any thread.
unsafe impl Send for Supervisor {}
unsafe impl Sync for Supervisor {}

impl Supervisor {
    pub fn new() -> anyhow::Result<Supervisor> {
        // SAFETY: plain Win32 calls; the handle is owned by the returned value and closed in Drop.
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Err(e) = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) {
                let _ = CloseHandle(job);
                return Err(e.into());
            }
            Ok(Supervisor { job })
        }
    }

    pub fn spawn(&self, mut cmd: Command) -> anyhow::Result<Child> {
        cmd.creation_flags(CREATE_NO_WINDOW.0);
        let mut child = cmd.spawn()?;
        // shortcut: the child runs for a moment before it joins the job, so a grandchild it starts
        // in that window escapes; fine for llama-server (no children). Upgrade: CREATE_SUSPENDED +
        // resume if a child that forks is ever supervised.
        // SAFETY: the child's process handle is valid while `child` lives.
        let joined = unsafe { AssignProcessToJobObject(self.job, HANDLE(child.as_raw_handle())) };
        if let Err(e) = joined {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow::anyhow!(
                "could not put the child in the job object: {e}"
            ));
        }
        Ok(child)
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        // Closing the last handle kills every process in the job.
        // SAFETY: `job` came from CreateJobObjectW and is closed once, here.
        unsafe {
            let _ = CloseHandle(self.job);
        }
    }
}

/// True while a process with this id is running.
pub fn is_running(pid: u32) -> bool {
    // SAFETY: the handle is closed before returning.
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let running = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
                let _ = CloseHandle(h);
                running
            }
            Err(_) => false,
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const HELPER_ENV: &str = "WHISPER_SUPERVISOR_HELPER";

    /// Not a test: the helper process `child_dies_with_parent` starts (this test binary, re-run with
    /// `HELPER_ENV` set). It starts `ping -t` through a supervisor, prints the child's pid, and waits
    /// to be killed.
    #[test]
    #[ignore]
    // The child is never waited on: the test kills this helper, and the job object kills the child.
    #[allow(clippy::zombie_processes)]
    fn helper_entry() {
        if std::env::var_os(HELPER_ENV).is_none() {
            return;
        }
        let sup = Supervisor::new().unwrap();
        let mut cmd = Command::new("ping");
        cmd.args(["-t", "127.0.0.1"]).stdout(Stdio::null());
        let child = sup.spawn(cmd).unwrap();
        println!("PID {}", child.id());
        std::thread::sleep(Duration::from_secs(60));
    }

    fn wait_gone(pid: u32, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if !is_running(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// The child's pid from one line of the helper's output: `PID n` anywhere in the line (d203).
    fn helper_pid(line: &str) -> Option<u32> {
        let at = line.find("PID ")?;
        line[at + 4..].split_whitespace().next()?.parse().ok()
    }

    /// d203: with one test thread the runner prints `test ...helper_entry ... ` with no newline,
    /// so the helper's `PID n` lands after it on the same line.
    #[test]
    fn the_helper_pid_is_found_after_the_runners_test_line() {
        assert_eq!(
            helper_pid("test supervisor::tests::helper_entry ... PID 1234"),
            Some(1234)
        );
        assert_eq!(helper_pid("PID 1234"), Some(1234));
        assert_eq!(helper_pid("running 1 test"), None);
    }

    #[test]
    fn child_dies_with_parent() {
        let mut helper = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::helper_entry",
                "--ignored",
                "--nocapture",
            ])
            .env(HELPER_ENV, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(helper.stdout.take().unwrap());
        let pid: u32 = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| helper_pid(&l))
            .expect("the helper printed no child pid");
        assert!(is_running(pid), "ping should be running");

        helper.kill().unwrap(); // a crash: no destructors run in the helper
        let _ = helper.wait();
        assert!(
            wait_gone(pid, Duration::from_secs(2)),
            "child {pid} outlived its parent"
        );
    }

    #[test]
    fn drop_kills_children() {
        let sup = Supervisor::new().unwrap();
        let mut cmd = Command::new("ping");
        cmd.args(["-t", "127.0.0.1"]).stdout(Stdio::null());
        let pid = sup.spawn(cmd).unwrap().id();
        assert!(is_running(pid));
        drop(sup);
        assert!(wait_gone(pid, Duration::from_secs(2)));
    }
}

//! `whisper_ai::llm::Spawner` over the core's supervisor: the text model's `llama-server` goes into
//! the job object, so it never outlives the app (t6 Review Focus 4).

use crate::supervisor::Supervisor;
use std::process::{Child, Command};
use std::sync::Arc;
use whisper_ai::llm::{ChildHandle, Spawner};

/// Starts children inside the supervisor's job object.
pub struct SupervisorSpawner(pub Arc<Supervisor>);

impl Spawner for SupervisorSpawner {
    fn spawn(&self, cmd: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        Ok(Box::new(Supervised(self.0.spawn(cmd)?)))
    }
}

/// A child started by the supervisor.
pub struct Supervised(pub Child);

impl ChildHandle for Supervised {
    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn kill(&mut self) -> anyhow::Result<()> {
        // A child that already ended is not an error.
        if self.0.try_wait()?.is_none() {
            self.0.kill()?;
        }
        self.0.wait()?;
        Ok(())
    }

    fn exited(&mut self) -> Option<i32> {
        match self.0.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            Ok(None) => None,
            Err(e) => {
                log::warn!("supervised child {}: {e}", self.0.id());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(args: &[&str]) -> Command {
        let mut c = Command::new("cmd");
        c.args(args);
        c
    }

    #[test]
    fn exited_reports_the_exit_code() {
        let sp = SupervisorSpawner(Arc::new(Supervisor::new().unwrap()));
        let mut child = sp.spawn(cmd(&["/c", "exit 3"])).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let code = loop {
            if let Some(c) = child.exited() {
                break c;
            }
            assert!(std::time::Instant::now() < deadline, "cmd did not exit");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(code, 3);
    }

    #[test]
    fn kill_stops_a_running_child() {
        let sp = SupervisorSpawner(Arc::new(Supervisor::new().unwrap()));
        // Waits about 30 s unless killed (ping to the loopback address only).
        let mut child = sp.spawn(cmd(&["/c", "ping -n 30 127.0.0.1 >nul"])).unwrap();
        assert_eq!(child.exited(), None);
        let pid = child.pid();
        child.kill().unwrap();
        assert!(child.exited().is_some());
        assert!(!crate::supervisor::is_running(pid));
    }
}

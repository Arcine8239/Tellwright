//! The two text models (planner decision 41): a small dictation model, resident in work mode, and
//! the meeting model, loaded only while meeting notes are made. `Models` starts and stops one
//! llama-server per model, each with its own queue, and shares one when both roles name the same
//! model (plan rule 9: until the pick, both are E4B). `Router` sends each job to its role's queue
//! and keeps the queue rules across both servers. When each role is loaded is the core's lifecycle
//! (`meeting::models`).

use super::{
    JobHandle, Llm, Outcome, Priority, Prompt, Queue, Recorded, Roles, Sampling, Server, Spawner,
};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Which text model a job or a load is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Dictation,
    Meeting,
}

/// A started model server.
pub trait Running: Send {
    fn url(&self) -> String;
    /// True once it answers.
    fn ready(&self) -> bool;
    /// Why it will never be ready; `None` while ready or loading.
    fn failed(&self) -> Option<String>;
    /// It loaded, then stopped (vc-hunt-L4): the next `ensure` launches it again.
    fn stopped(&self) -> bool {
        false
    }
    /// Its process id, when it is a process this app started (vc-hunt-L5).
    fn pid(&self) -> Option<u32> {
        None
    }
}

impl Running for Server {
    fn url(&self) -> String {
        Server::url(self)
    }
    fn ready(&self) -> bool {
        Server::ready(self)
    }
    fn failed(&self) -> Option<String> {
        Server::failed(self)
    }
    fn stopped(&self) -> bool {
        Server::stopped(self)
    }
    fn pid(&self) -> Option<u32> {
        Server::pid(self)
    }
}

/// Starts a model server for a launch setting: llama-server in the app (`ServerLauncher`), a fake in
/// tests (no real model is ever loaded by a unit test, rule 7).
pub trait Launcher: Send + Sync {
    fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>>;
}

/// The app's launcher: `Server::start` from the models folder through the core's supervisor.
pub struct ServerLauncher {
    pub models: PathBuf,
    pub spawner: Box<dyn Spawner>,
}

impl Launcher for ServerLauncher {
    fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
        Ok(Box::new(Server::start(
            r,
            &self.models,
            self.spawner.as_ref(),
        )?))
    }
}

/// One running server, its queue, and the roles it serves.
struct Slot {
    /// The model it runs (`Recorded::model`); a role naming the same model shares it.
    model: String,
    /// The memory it needs (`Recorded::need_bytes`), for the models page's budget.
    need_bytes: u64,
    roles: Vec<Role>,
    queue: Arc<Queue>,
    // Dropped after the queue (field order): the queue's worker stops first, then llama-server.
    server: Box<dyn Running>,
}

/// A model being launched (with the lock dropped).
struct Starting {
    model: String,
    /// The roles that asked for it meanwhile and haven't released it.
    roles: Vec<Role>,
    /// How the launch ended, for the `ensure`s that joined it: the address, or why it failed.
    ended: Arc<OnceLock<Result<String, String>>>,
}

/// The servers running, and the ones starting.
#[derive(Default)]
struct Slots {
    running: Vec<Slot>,
    starting: Vec<Starting>,
}

/// The text model servers: at most two, each on its own port with `--parallel 1`, or one when both
/// roles name the same model. Dropping a server stops its llama-server.
pub struct Models {
    dictation: Mutex<Recorded>,
    meeting: Mutex<Recorded>,
    launcher: Box<dyn Launcher>,
    slots: Mutex<Slots>,
    /// A launch ended (installed, dropped or failed): an `ensure` waiting for it looks again.
    launched: Condvar,
    /// A dictation session is open: every queue holds its Meeting and Rulesheet jobs, including a
    /// queue that starts meanwhile.
    dictation_open: AtomicBool,
}

impl Models {
    pub fn new(dictation: Recorded, meeting: Recorded, launcher: Box<dyn Launcher>) -> Models {
        Models {
            dictation: Mutex::new(dictation),
            meeting: Mutex::new(meeting),
            launcher,
            slots: Mutex::new(Slots::default()),
            launched: Condvar::new(),
            dictation_open: AtomicBool::new(false),
        }
    }

    /// From `recorded.toml`'s two roles.
    pub fn from_roles(roles: &Roles, launcher: Box<dyn Launcher>) -> Models {
        Models::new(roles.dictation.clone(), roles.meeting.clone(), launcher)
    }

    fn setting(&self, role: Role) -> MutexGuard<'_, Recorded> {
        let setting = match role {
            Role::Dictation => &self.dictation,
            Role::Meeting => &self.meeting,
        };
        setting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A role's launch setting.
    pub fn recorded(&self, role: Role) -> Recorded {
        self.setting(role).clone()
    }

    /// Gives `role` another launch setting (the user picked a model file, or went back). A server
    /// running the old one is let go; the next `ensure` starts the new one. True if it changed.
    pub fn set_recorded(&self, role: Role, r: Recorded) -> bool {
        {
            let mut setting = self.setting(role);
            if *setting == r {
                return false;
            }
            *setting = r;
        }
        self.release(role);
        true
    }

    /// Makes `role`'s model loaded (or loading), returning its server's address. A role whose model
    /// another role already runs shares that server: nothing reloads (rule 9).
    ///
    /// The launch runs with the lock dropped (VC-M-M1): `Server::start` runs `llama-server
    /// --list-devices` and the spawn, and an off (`release`), `loaded` or a dictation job's `queue`
    /// never waits for that. Only another `ensure` of the same model waits, then takes that launch's
    /// result: the server, or its error. It never launches again by itself (vc-t6-15-L4), and a role
    /// released meanwhile stays released.
    /// A model whose roles were all released while it started is dropped at once (D1-FLOW F-M3).
    /// A server that failed (it stopped after it loaded, vc-hunt-L4, or gave up loading,
    /// vc-llm-loadexit-L1) is dropped and launched again, for every role it served. The lifecycle
    /// calls this for a failed load only once per explicit ask, so it never loops.
    pub fn ensure(&self, role: Role) -> anyhow::Result<String> {
        let r = self.recorded(role);
        let model = r.model.clone();
        let mut slots = self.lock();
        let (roles, gone) = if let Some(i) = slots.running.iter().position(|s| s.model == model) {
            if slots.running[i].server.failed().is_some() {
                let slot = slots.running.remove(i);
                let mut roles = slot.roles.clone();
                if !roles.contains(&role) {
                    roles.push(role);
                }
                (roles, Some(slot))
            } else {
                let slot = &mut slots.running[i];
                if !slot.roles.contains(&role) {
                    slot.roles.push(role);
                }
                return Ok(slot.server.url());
            }
        } else if let Some(starting) = slots.starting.iter_mut().find(|s| s.model == model) {
            if !starting.roles.contains(&role) {
                starting.roles.push(role);
            }
            let ended = starting.ended.clone();
            // Another `ensure` is launching this model: wait for its result and take it.
            loop {
                match ended.get() {
                    Some(Ok(url)) => return Ok(url.clone()),
                    Some(Err(why)) => anyhow::bail!("{why}"),
                    None => {
                        slots = self.launched.wait(slots).unwrap_or_else(|e| e.into_inner());
                    }
                }
            }
        } else {
            (vec![role], None)
        };
        let ended = Arc::new(OnceLock::new());
        slots.starting.push(Starting {
            model: model.clone(),
            roles,
            ended: ended.clone(),
        });
        drop(slots);
        // The failed server's queue and process go outside the lock.
        drop(gone);
        let launched = (self.launcher.launch(&r))
            .map_err(|e| anyhow::anyhow!("{}", explain(&model, format!("{e:#}"))));
        let mut slots = self.lock();
        let i = slots
            .starting
            .iter()
            .position(|s| s.model == model)
            .expect("this launch's entry");
        let roles = slots.starting.remove(i).roles;
        // Set under the lock: a woken `ensure` reads it only once the slot below is in place.
        let _ = ended.set(match &launched {
            Ok(server) => Ok(server.url()),
            Err(e) => Err(format!("{e:#}")),
        });
        self.launched.notify_all();
        let server = launched?;
        let url = server.url();
        if roles.is_empty() {
            // Released while it started: it never serves. Stopped outside the lock.
            drop(slots);
            drop(server);
            return Ok(url);
        }
        let queue = Arc::new(Queue::from_recorded(url.clone(), &r));
        queue.set_dictation_open(
            self.dictation_open
                .load(std::sync::atomic::Ordering::SeqCst),
        );
        slots.running.push(Slot {
            model,
            need_bytes: r.need_bytes,
            roles,
            queue,
            server,
        });
        Ok(url)
    }

    /// `role` no longer needs its model. The server stops once no role uses it; one still starting
    /// is dropped when its launch returns.
    pub fn release(&self, role: Role) {
        let stopped: Vec<Slot> = {
            let mut slots = self.lock();
            for s in slots.starting.iter_mut() {
                s.roles.retain(|r| *r != role);
            }
            for s in slots.running.iter_mut() {
                s.roles.retain(|r| *r != role);
            }
            let (gone, kept) = slots.running.drain(..).partition(|s| s.roles.is_empty());
            slots.running = kept;
            gone
        };
        // Dropped outside the lock: stopping llama-server can take a moment.
        drop(stopped);
    }

    /// Whether `role`'s model is loaded or loading (its launch included). A server that stopped
    /// after it loaded isn't (vc-hunt-L4): the next `ensure` launches it again.
    pub fn loaded(&self, role: Role) -> bool {
        let slots = self.lock();
        slots
            .running
            .iter()
            .any(|s| s.roles.contains(&role) && !s.server.stopped())
            || slots.starting.iter().any(|s| s.roles.contains(&role))
    }

    /// `role`'s server address, once its model's launch has returned; none while it starts.
    pub fn url(&self, role: Role) -> Option<String> {
        self.lock()
            .running
            .iter()
            .find(|s| s.roles.contains(&role))
            .map(|s| s.server.url())
    }

    /// `role`'s queue, once its model's launch has returned; none while it starts.
    pub fn queue(&self, role: Role) -> Option<Arc<Queue>> {
        self.lock()
            .running
            .iter()
            .find(|s| s.roles.contains(&role))
            .map(|s| s.queue.clone())
    }

    /// Whether `role`'s model answers.
    pub fn ready(&self, role: Role) -> bool {
        self.lock()
            .running
            .iter()
            .find(|s| s.roles.contains(&role))
            .is_some_and(|s| s.server.ready())
    }

    /// A dictation session opened or closed: no Meeting or Rulesheet job starts on either server
    /// while it is open (the queue rule, across both servers).
    pub fn set_dictation_open(&self, open: bool) {
        self.dictation_open
            .store(open, std::sync::atomic::Ordering::SeqCst);
        for s in self.lock().running.iter() {
            s.queue.set_dictation_open(open);
        }
    }

    /// How long every running queue has been quiet (the least of them): zero while a dictation is
    /// open, unbounded with no server running. Rule 6: the meeting model loads for a rulesheet only
    /// after `RULESHEET_IDLE` of this (vc-t6-15w-L1).
    pub fn queue_idle(&self) -> Duration {
        if self
            .dictation_open
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Duration::ZERO;
        }
        self.lock()
            .running
            .iter()
            .map(|s| s.queue.idle_for())
            .min()
            .unwrap_or(Duration::MAX)
    }

    /// Why `role`'s model failed to load, if it did.
    pub fn failed(&self, role: Role) -> Option<String> {
        self.lock()
            .running
            .iter()
            .find(|s| s.roles.contains(&role))
            .and_then(|s| Some(explain(&s.model, s.server.failed()?)))
    }

    /// The process ids of the model servers running (vc-hunt-L5): the models page counts their
    /// memory as the writer's. A server that failed (stopped, or gave up loading) has none.
    pub fn pids(&self) -> Vec<u32> {
        self.lock()
            .running
            .iter()
            .filter(|s| s.server.failed().is_none())
            .filter_map(|s| s.server.pid())
            .collect()
    }

    /// The memory the model servers running need (each one's `need_bytes`; a server two roles
    /// share counts once): the models page's budget (vc-llm-budget-L1). A failed server needs none.
    pub fn budget_bytes(&self) -> u64 {
        self.lock()
            .running
            .iter()
            .filter(|s| s.server.failed().is_none())
            .map(|s| s.need_bytes)
            .sum()
    }

    /// How many model servers run.
    pub fn servers(&self) -> usize {
        self.lock().running.len()
    }

    /// Whether both roles name the same model, so one server serves both (rule 9).
    pub fn shared(&self) -> bool {
        self.recorded(Role::Dictation).model == self.recorded(Role::Meeting).model
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Why a model didn't load. For a file the user picked, its name and what to do come first.
fn explain(model: &str, why: String) -> String {
    if !super::gguf::is_file_model(model) {
        return why;
    }
    let path = std::path::Path::new(model);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{name} couldn't be loaded. Pick another GGUF file or use the built-in model ({why})")
}

/// Where a text feature's jobs go.
#[derive(Clone)]
pub enum Backend {
    /// The built-in model servers (`Models`).
    BuiltIn,
    /// The user's own server or online model.
    Remote(Arc<Queue>),
    /// It was set to run elsewhere but can't (no key, say): its jobs fail with this reason. They
    /// never go to the built-in model instead, nor the other way round.
    Unusable(String),
}

/// The text model as the rest of the code sees it with two servers: each job goes to its role's
/// queue (`Priority::Rulesheet` as `rulesheet_on` says), a Dictation job makes the other server's
/// running Meeting or Rulesheet job yield, and a job whose model isn't loaded fails at once. A
/// feature the user moved to another server (`set_backend`) goes there instead.
pub struct Router {
    models: Arc<Models>,
    rulesheet_on: Role,
    /// By priority: Dictation (writing), Meeting (summaries), Rulesheet.
    backends: Mutex<[Backend; 3]>,
}

impl Router {
    pub fn new(models: Arc<Models>, rulesheet_on: Role) -> Router {
        Router {
            models,
            rulesheet_on,
            backends: Mutex::new([Backend::BuiltIn, Backend::BuiltIn, Backend::BuiltIn]),
        }
    }

    /// Sends a feature's jobs to `backend` from now on. A job running on the old one ends as failed.
    pub fn set_backend(&self, prio: Priority, backend: Backend) {
        let mut backends = self.backends.lock().unwrap_or_else(|e| e.into_inner());
        let old = std::mem::replace(&mut backends[prio as usize], backend);
        drop(backends);
        drop(old);
    }

    pub fn backend(&self, prio: Priority) -> Backend {
        self.backends.lock().unwrap_or_else(|e| e.into_inner())[prio as usize].clone()
    }

    fn role(&self, prio: Priority) -> Role {
        match prio {
            Priority::Dictation => Role::Dictation,
            Priority::Meeting => Role::Meeting,
            Priority::Rulesheet => self.rulesheet_on,
        }
    }

    fn route(&self, prio: Priority, send: impl FnOnce(&Queue) -> JobHandle) -> JobHandle {
        match self.backend(prio) {
            Backend::BuiltIn => {}
            Backend::Remote(queue) => return send(&queue),
            Backend::Unusable(why) => return failed(why),
        }
        let role = self.role(prio);
        let Some(queue) = self.models.queue(role) else {
            return failed(format!("the {} model isn't loaded", name(role)));
        };
        if prio == Priority::Dictation {
            if let Some(other) = self.models.queue(Role::Meeting) {
                if !Arc::ptr_eq(&other, &queue) {
                    other.yield_to_dictation();
                }
            }
        }
        send(&queue)
    }
}

impl Llm for Router {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        self.route(prio, |q| q.submit(prompt, prio))
    }

    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        self.route(prio, |q| q.submit_keyed(prompt, prio, merge_key))
    }

    /// The reply cap goes to the user's own servers. The built-in model keeps the queue's
    /// `MAX_REPLY_TOKENS`, as it always has here (the trait's default drops the cap).
    fn submit_keyed_capped(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: &str,
        max_tokens: u32,
    ) -> JobHandle {
        match self.backend(prio) {
            Backend::Remote(q) => q.submit_keyed_capped(prompt, prio, merge_key, max_tokens),
            _ => self.submit_keyed(prompt, prio, merge_key),
        }
    }

    /// Routed with its sampling (decision 43); the default would lose it.
    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        self.route(prio, |q| q.submit_sampled(prompt, prio, sampling))
    }

    fn prefill(&self, prefix: &str) {
        if !matches!(self.backend(Priority::Dictation), Backend::BuiltIn) {
            return;
        }
        if let Some(q) = self.models.queue(Role::Dictation) {
            q.prefill(prefix);
        }
    }
}

fn name(role: Role) -> &'static str {
    match role {
        Role::Dictation => "dictation",
        Role::Meeting => "meeting",
    }
}

/// A handle that has already failed.
fn failed(why: String) -> JobHandle {
    let (_, tokens) = crossbeam_channel::bounded(0);
    let (tx, outcome) = crossbeam_channel::bounded(1);
    let _ = tx.send(Outcome::Failed(why));
    JobHandle {
        tokens,
        cancel: Arc::new(AtomicBool::new(false)),
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Fake servers: count starts and stops; never a real llama-server (rule 7).
    #[derive(Default, Clone)]
    struct Fake {
        started: Arc<Mutex<Vec<String>>>,
        running: Arc<AtomicUsize>,
        fail: Option<String>,
        /// Each launched server's "it stopped" switch, in launch order.
        stops: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
    }

    impl Fake {
        /// The `n`th launched server stops, as a llama-server crash after loading would.
        fn stop(&self, n: usize) {
            self.stops.lock().unwrap()[n].store(true, Ordering::SeqCst);
        }
    }

    struct FakeServer {
        url: String,
        pid: u32,
        running: Arc<AtomicUsize>,
        stopped: Arc<AtomicBool>,
    }

    impl Running for FakeServer {
        fn url(&self) -> String {
            self.url.clone()
        }
        fn ready(&self) -> bool {
            !self.stopped()
        }
        fn failed(&self) -> Option<String> {
            self.stopped()
                .then(|| "llama-server stopped (code 7)".to_string())
        }
        fn stopped(&self) -> bool {
            self.stopped.load(Ordering::SeqCst)
        }
        fn pid(&self) -> Option<u32> {
            Some(self.pid)
        }
    }

    impl Drop for FakeServer {
        fn drop(&mut self) {
            self.running.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Launcher for Fake {
        fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
            if let Some(why) = &self.fail {
                anyhow::bail!("{why}");
            }
            let mut started = self.started.lock().unwrap();
            started.push(r.model.clone());
            self.running.fetch_add(1, Ordering::SeqCst);
            let stopped = Arc::new(AtomicBool::new(false));
            self.stops.lock().unwrap().push(stopped.clone());
            Ok(Box::new(FakeServer {
                url: format!("http://127.0.0.1:{}", 9000 + started.len()),
                pid: 4000 + started.len() as u32,
                running: self.running.clone(),
                stopped,
            }))
        }
    }

    fn recorded(model: &str) -> Recorded {
        let mut r = Recorded::load().unwrap();
        r.model = model.into();
        r
    }

    /// vc-t6-15w-L1: the queues' quiet time, which rule 6 checks before a rulesheet loads E4B.
    #[test]
    fn queue_idle_counts_quiet_time_and_none_while_dictating() {
        let fake = Fake::default();
        let m = Models::new(recorded("small"), recorded("e4b"), Box::new(fake.clone()));
        assert_eq!(
            m.queue_idle(),
            Duration::MAX,
            "no server: nothing to wait for"
        );
        m.ensure(Role::Dictation).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert!(m.queue_idle() >= Duration::from_millis(60));
        m.set_dictation_open(true);
        assert_eq!(m.queue_idle(), Duration::ZERO, "a dictation is open");
        m.set_dictation_open(false);
        assert!(
            m.queue_idle() < Duration::from_millis(60),
            "closing a dictation is activity: the clock starts again"
        );
    }

    #[test]
    fn same_model_for_both_roles_runs_one_server() {
        let fake = Fake::default();
        let m = Models::new(recorded("e4b"), recorded("e4b"), Box::new(fake.clone()));
        assert!(m.shared());
        let a = m.ensure(Role::Dictation).unwrap();
        let b = m.ensure(Role::Meeting).unwrap();
        assert_eq!(a, b, "one server serves both roles");
        assert_eq!((m.servers(), fake.running.load(Ordering::SeqCst)), (1, 1));
        m.release(Role::Dictation);
        assert!(
            m.loaded(Role::Meeting),
            "nothing reloads; the meeting role keeps it"
        );
        assert_eq!(fake.started.lock().unwrap().len(), 1);
        m.release(Role::Meeting);
        assert_eq!((m.servers(), fake.running.load(Ordering::SeqCst)), (0, 0));
    }

    #[test]
    fn two_models_run_two_servers_and_stop_each_on_release() {
        let fake = Fake::default();
        let m = Models::new(recorded("small"), recorded("e4b"), Box::new(fake.clone()));
        assert!(!m.shared());
        let a = m.ensure(Role::Dictation).unwrap();
        let b = m.ensure(Role::Meeting).unwrap();
        assert_ne!(a, b, "each on its own port");
        assert_eq!(fake.running.load(Ordering::SeqCst), 2);
        m.ensure(Role::Meeting).unwrap();
        assert_eq!(
            fake.started.lock().unwrap().len(),
            2,
            "ensure twice loads once"
        );
        m.release(Role::Meeting);
        assert_eq!(fake.running.load(Ordering::SeqCst), 1);
        assert!(m.loaded(Role::Dictation) && !m.loaded(Role::Meeting));
        assert_eq!(m.url(Role::Dictation), Some(a));
    }

    #[test]
    fn a_job_whose_model_is_not_loaded_fails_at_once() {
        let m = Arc::new(Models::new(
            recorded("small"),
            recorded("e4b"),
            Box::new(Fake::default()),
        ));
        let router = Router::new(m.clone(), Role::Meeting);
        let h = router.submit(Prompt::default(), Priority::Meeting);
        assert!(h.tokens.recv().is_err(), "closed at once");
        assert_eq!(
            h.outcome(),
            Outcome::Failed("the meeting model isn't loaded".into())
        );
        m.ensure(Role::Dictation).unwrap();
        let h = router.submit(Prompt::default(), Priority::Rulesheet);
        assert_eq!(
            h.outcome(),
            Outcome::Failed("the meeting model isn't loaded".into()),
            "rulesheet_on = meeting"
        );
    }

    #[test]
    fn a_shared_model_has_one_queue_for_both_roles() {
        let m = Models::new(recorded("e4b"), recorded("e4b"), Box::new(Fake::default()));
        m.ensure(Role::Dictation).unwrap();
        m.ensure(Role::Meeting).unwrap();
        assert!(Arc::ptr_eq(
            &m.queue(Role::Dictation).unwrap(),
            &m.queue(Role::Meeting).unwrap()
        ));
    }

    /// A launcher whose launch waits for the test to let it finish.
    struct Slow {
        fake: Fake,
        started: crossbeam_channel::Sender<()>,
        go: crossbeam_channel::Receiver<()>,
    }

    impl Launcher for Slow {
        fn launch(&self, r: &Recorded) -> anyhow::Result<Box<dyn Running>> {
            let _ = self.started.send(());
            let _ = self.go.recv();
            self.fake.launch(r)
        }
    }

    /// VC-M-M1: a launch runs with the lock dropped. While the meeting model starts, `loaded`, the
    /// dictation queue and an off (`release`) answer at once, and the late server is dropped.
    #[test]
    fn a_launch_never_holds_the_lock() {
        let fake = Fake::default();
        let (started_tx, started) = crossbeam_channel::unbounded();
        let (go_tx, go) = crossbeam_channel::unbounded();
        let slow = Slow {
            fake: fake.clone(),
            started: started_tx,
            go,
        };
        let m = Arc::new(Models::new(
            recorded("small"),
            recorded("e4b"),
            Box::new(slow),
        ));
        go_tx.send(()).unwrap();
        m.ensure(Role::Dictation).unwrap();
        started.recv().unwrap();
        let m2 = m.clone();
        let meeting = std::thread::spawn(move || m2.ensure(Role::Meeting));
        started
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the launch began");
        let (done_tx, done) = crossbeam_channel::unbounded();
        let m3 = m.clone();
        let checks = std::thread::spawn(move || {
            let seen = (
                m3.loaded(Role::Meeting),
                m3.queue(Role::Dictation).is_some(),
            );
            m3.release(Role::Meeting);
            let _ = done_tx.send(seen);
        });
        let seen = done.recv_timeout(std::time::Duration::from_millis(500));
        go_tx.send(()).unwrap();
        checks.join().unwrap();
        meeting.join().unwrap().unwrap();
        assert_eq!(seen, Ok((true, true)), "answered while the launch ran");
        assert!(!m.loaded(Role::Meeting));
        assert_eq!(
            (m.servers(), fake.running.load(Ordering::SeqCst)),
            (1, 1),
            "the late meeting server is dropped"
        );
    }

    /// Two ensures of one shared model while it starts: one launch, both roles on it.
    #[test]
    fn a_shared_model_starting_is_joined_not_launched_twice() {
        let fake = Fake::default();
        let (started_tx, started) = crossbeam_channel::unbounded();
        let (go_tx, go) = crossbeam_channel::unbounded();
        let slow = Slow {
            fake: fake.clone(),
            started: started_tx,
            go,
        };
        let m = Arc::new(Models::new(
            recorded("e4b"),
            recorded("e4b"),
            Box::new(slow),
        ));
        let m2 = m.clone();
        let first = std::thread::spawn(move || m2.ensure(Role::Dictation));
        started
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the launch began");
        let m3 = m.clone();
        let second = std::thread::spawn(move || m3.ensure(Role::Meeting));
        while !m.loaded(Role::Meeting) {
            std::thread::yield_now();
        }
        go_tx.send(()).unwrap();
        let (a, b) = (
            first.join().unwrap().unwrap(),
            second.join().unwrap().unwrap(),
        );
        assert_eq!(a, b);
        assert_eq!(fake.started.lock().unwrap().len(), 1, "launched once");
        assert!(m.loaded(Role::Dictation) && m.loaded(Role::Meeting));
    }

    /// A shared model starting with two `ensure`s on it, held in its launch: the first for dictation,
    /// the second (joined) for meetings. `launches` gets one message per launch attempt.
    #[allow(clippy::type_complexity)]
    fn two_on_one_launch(
        fake: &Fake,
    ) -> (
        Arc<Models>,
        crossbeam_channel::Receiver<()>,
        crossbeam_channel::Sender<()>,
        [std::thread::JoinHandle<anyhow::Result<String>>; 2],
    ) {
        let (started_tx, launches) = crossbeam_channel::unbounded();
        let (go_tx, go) = crossbeam_channel::unbounded();
        let slow = Slow {
            fake: fake.clone(),
            started: started_tx,
            go,
        };
        let m = Arc::new(Models::new(
            recorded("e4b"),
            recorded("e4b"),
            Box::new(slow),
        ));
        let m2 = m.clone();
        let first = std::thread::spawn(move || m2.ensure(Role::Dictation));
        launches
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the launch began");
        let m3 = m.clone();
        let second = std::thread::spawn(move || m3.ensure(Role::Meeting));
        while !m.loaded(Role::Meeting) {
            std::thread::yield_now();
        }
        (m, launches, go_tx, [first, second])
    }

    /// vc-t6-15-L4: the `ensure` that joined a launch gets that launch's error; it doesn't try again.
    #[test]
    fn vc_t6_15_l4_a_joined_launch_that_failed_is_not_tried_again() {
        let fake = Fake {
            fail: Some("no memory".into()),
            ..Fake::default()
        };
        let (m, launches, go, ensures) = two_on_one_launch(&fake);
        // Two, so that a second launch would end and be counted rather than hang the test.
        go.send(()).unwrap();
        go.send(()).unwrap();
        for e in ensures {
            let why = e.join().unwrap().expect_err("the launch failed");
            assert_eq!(why.to_string(), "no memory");
        }
        assert!(launches.try_recv().is_err(), "one attempt");
        assert!(!m.loaded(Role::Dictation) && !m.loaded(Role::Meeting));
    }

    /// vc-t6-15-L4: both roles released while it starts: the joined `ensure` launches nothing.
    #[test]
    fn vc_t6_15_l4_a_joined_launch_released_meanwhile_is_not_launched_again() {
        let fake = Fake::default();
        let (m, launches, go, ensures) = two_on_one_launch(&fake);
        m.release(Role::Dictation);
        m.release(Role::Meeting);
        go.send(()).unwrap();
        go.send(()).unwrap();
        for e in ensures {
            e.join().unwrap().unwrap();
        }
        assert!(launches.try_recv().is_err(), "one launch");
        assert_eq!((m.servers(), fake.running.load(Ordering::SeqCst)), (0, 0));
    }

    /// vc-t6-15-L4: a role released while its `ensure` waited is not put back on the server.
    #[test]
    fn vc_t6_15_l4_a_role_released_while_joined_stays_released() {
        let fake = Fake::default();
        let (m, launches, go, ensures) = two_on_one_launch(&fake);
        m.release(Role::Meeting);
        go.send(()).unwrap();
        for e in ensures {
            e.join().unwrap().unwrap();
        }
        assert!(launches.try_recv().is_err(), "one launch");
        assert!(m.loaded(Role::Dictation));
        assert!(!m.loaded(Role::Meeting), "it was released");
    }

    /// vc-hunt-L4: a server that stops after it loaded isn't loaded any more, so the lifecycle's next
    /// settle asks for it, and `ensure` launches it again for every role it served.
    #[test]
    fn vc_hunt_l4_a_server_that_stopped_is_launched_again() {
        let fake = Fake::default();
        let m = Models::new(recorded("e4b"), recorded("e4b"), Box::new(fake.clone()));
        let first = m.ensure(Role::Dictation).unwrap();
        m.ensure(Role::Meeting).unwrap();
        // Control: one server, loaded and ready for both roles.
        assert!(
            m.loaded(Role::Dictation) && m.ready(Role::Dictation) && m.loaded(Role::Meeting),
            "control: the shared server loaded"
        );
        fake.stop(0);
        assert_eq!(
            m.failed(Role::Dictation).as_deref(),
            Some("llama-server stopped (code 7)"),
            "the stop is told until it loads again"
        );
        assert_eq!(
            (m.loaded(Role::Dictation), m.loaded(Role::Meeting)),
            (false, false),
            "a stopped server isn't loaded"
        );
        let again = m.ensure(Role::Dictation).unwrap();
        assert_eq!(fake.started.lock().unwrap().len(), 2, "launched again");
        assert_ne!(again, first);
        assert_eq!(
            (m.servers(), fake.running.load(Ordering::SeqCst)),
            (1, 1),
            "the stopped one is dropped"
        );
        assert!(
            m.loaded(Role::Meeting) && m.failed(Role::Meeting).is_none(),
            "the role sharing it moves to the new server"
        );
        assert_eq!(m.url(Role::Meeting), Some(again));
    }

    /// vc-hunt-L5: the running servers' process ids, for the models page's memory figure; a stopped
    /// one has none to count.
    #[test]
    fn vc_hunt_l5_pids_are_the_servers_running() {
        let fake = Fake::default();
        let m = Models::new(recorded("small"), recorded("e4b"), Box::new(fake.clone()));
        assert!(m.pids().is_empty(), "no server, no pid");
        m.ensure(Role::Dictation).unwrap();
        m.ensure(Role::Meeting).unwrap();
        // Control: both servers run.
        assert_eq!(m.servers(), 2, "control: two servers");
        assert_eq!(m.pids(), vec![4001, 4002], "both servers count");
        fake.stop(0);
        assert_eq!(m.pids(), vec![4002], "a stopped server doesn't");
        m.release(Role::Meeting);
        assert!(m.pids().is_empty());
    }

    /// vc-llm-budget-L1: the budget is what the servers running need: both roles' needs with two
    /// models, one need for a shared server, none for a failed one.
    #[test]
    fn vc_llm_budget_l1_the_budget_is_the_running_servers_needs() {
        let need = |model: &str, bytes: u64| {
            let mut r = recorded(model);
            r.need_bytes = bytes;
            r
        };
        let fake = Fake::default();
        let m = Models::new(
            need("small", 3_000_000_000),
            need("e4b", 9_000_000_000),
            Box::new(fake.clone()),
        );
        assert_eq!(m.budget_bytes(), 0, "nothing running, nothing needed");
        m.ensure(Role::Dictation).unwrap();
        m.ensure(Role::Meeting).unwrap();
        // Control: both servers run.
        assert_eq!(m.servers(), 2, "control: two servers");
        assert_eq!(m.budget_bytes(), 12_000_000_000, "the sum of the two needs");
        fake.stop(1);
        assert_eq!(
            m.budget_bytes(),
            3_000_000_000,
            "a stopped server needs none"
        );
        m.release(Role::Meeting);
        m.release(Role::Dictation);
        assert_eq!(m.budget_bytes(), 0);
        let shared = Models::new(
            need("e4b", 9_000_000_000),
            need("e4b", 9_000_000_000),
            Box::new(Fake::default()),
        );
        shared.ensure(Role::Dictation).unwrap();
        shared.ensure(Role::Meeting).unwrap();
        assert_eq!(
            shared.budget_bytes(),
            9_000_000_000,
            "one shared server, one need"
        );
    }

    #[test]
    fn a_load_that_fails_leaves_nothing_running() {
        let fake = Fake {
            fail: Some("not enough memory".into()),
            ..Fake::default()
        };
        let m = Models::new(recorded("small"), recorded("e4b"), Box::new(fake.clone()));
        assert!(m
            .ensure(Role::Meeting)
            .unwrap_err()
            .to_string()
            .contains("not enough memory"));
        assert!(!m.loaded(Role::Meeting));
        assert_eq!(m.servers(), 0);
    }
}

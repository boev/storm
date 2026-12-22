use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::ExitStatus;
use std::time::{Duration, SystemTime};

pub trait Files {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn replace(
        &self,
        path: &Path,
        previous: Option<&[u8]>,
        contents: &[u8],
        mode: u32,
    ) -> io::Result<()>;
    fn remove_matching(&self, path: &Path, previous: &[u8]) -> io::Result<()>;
    fn settings_lock(&self, profile: &Path) -> io::Result<Box<dyn SettingsLock>>;
    fn install_lock(&self, path: &Path) -> io::Result<Box<dyn SettingsLock>>;
}

pub const PRESERVE_MODE: u32 = 0;

pub trait SettingsLock {}

pub trait Editor {
    fn edit(&self, contents: &[u8]) -> io::Result<Vec<u8>>;
}

pub trait Procs {
    fn run(&self, program: &OsStr, arguments: &[&OsStr]) -> io::Result<ExitStatus>;
}

pub trait Clock {
    fn now(&self) -> SystemTime;
}

pub(crate) trait LaunchHost {
    type Target;

    fn check_update(&self, request: &crate::usecases::launch::Request);
    fn select(
        &self,
        request: &crate::usecases::launch::Request,
    ) -> io::Result<Option<Self::Target>>;
    fn start(
        &self,
        request: &crate::usecases::launch::Request,
        target: Self::Target,
    ) -> io::Result<crate::usecases::launch::Output>;
}

pub(crate) trait ReleaseHost {
    fn installed(&self) -> io::Result<Option<crate::core::release::Installed>>;
    fn acquire(
        &self,
        archive: Option<&crate::usecases::install::Archive>,
    ) -> io::Result<crate::core::release::Candidate>;
    fn acquire_changed(
        &self,
        old: &crate::core::release::Installed,
    ) -> io::Result<Option<crate::core::release::Candidate>>;
    fn advances(
        &self,
        old: &crate::core::release::Installed,
        candidate: &crate::core::release::Candidate,
    ) -> io::Result<bool>;
    fn confirm(&self, question: &str) -> io::Result<bool>;
    fn confirm_update(
        &self,
        old: &crate::core::release::Installed,
        candidate: &crate::core::release::Candidate,
    ) -> io::Result<bool>;
    fn activate(
        &self,
        candidate: crate::core::release::Candidate,
        old: Option<&crate::core::release::Installed>,
    ) -> io::Result<crate::core::release::Installed>;
    fn detach(&self, old: &crate::core::release::Installed) -> io::Result<()>;
    fn progress(&self, step: crate::usecases::install::Milestone) -> io::Result<()>;
}

pub(crate) trait SetupHost {
    fn catalog(&self) -> io::Result<crate::core::yaml::Value>;
    fn sign_in(&self, provider: &str, how: &str) -> io::Result<crate::core::yaml::Value>;
    fn board_audit(
        &self,
        settings: &crate::core::yaml::Value,
        step: &crate::core::yaml::Value,
    ) -> io::Result<crate::core::yaml::Value>;
    fn board(
        &self,
        settings: &crate::core::yaml::Value,
        step: &crate::core::yaml::Value,
    ) -> io::Result<crate::core::yaml::Value>;
}

pub(crate) trait SkillHost {
    fn stage(&self, source: &str) -> io::Result<crate::usecases::skills::Intake>;
    fn review(&self, review: &crate::usecases::skills::Review<'_>, yes: bool) -> io::Result<bool>;
    fn save(
        &self,
        intake: &crate::usecases::skills::Intake,
        replace: bool,
    ) -> io::Result<std::path::PathBuf>;
    fn remove(&self, name: &str) -> io::Result<()>;
}

pub(crate) trait GitHub {
    fn rest(
        &self,
        method: &str,
        endpoint: &str,
        body: Option<&crate::core::yaml::Value>,
        paginate: bool,
    ) -> io::Result<crate::core::yaml::Value>;
    fn graphql(
        &self,
        query: &str,
        variables: crate::core::yaml::Value,
    ) -> io::Result<crate::core::yaml::Value>;
}

pub(crate) type LandingNotice<'a> = dyn Fn(&str, &str, &str, &[String]) -> io::Result<()> + 'a;

pub(crate) struct PickupHolder {
    pub(crate) pid: u32,
    pub(crate) name: Option<String>,
    pub(crate) age: Option<PickupAge>,
}

#[derive(Clone)]
pub(crate) struct BoardTopic {
    pub(crate) number: u32,
    pub(crate) node: String,
}

#[derive(Clone, Copy)]
pub(crate) enum BoardProgress {
    RunningWorker,
    Checks,
    Publishing,
    Landed,
    Blocked,
    Review,
}

pub(crate) enum PickupAge {
    Held(Duration),
    Process(Duration),
}

pub(crate) trait BoardHost {
    fn lock(&self) -> io::Result<Box<dyn SettingsLock>>;
    fn hand_pickup_holder(&self) -> Option<PickupHolder>;
    /// Identifies the exclusion domain of `lock`, which other machines cannot see.
    fn machine(&self) -> u32;
    fn cancelled(&self) -> bool {
        false
    }
    fn progress(&self, _phase: BoardProgress, _number: u32) {}
    /// Minutes until automatic pickup tries its AI providers again.
    fn waiting(&self) -> Option<u64> {
        None
    }
    fn prepare(
        &self,
        card: &crate::core::board::Card,
        topic: Option<&BoardTopic>,
    ) -> io::Result<()>;
    fn run(
        &self,
        card: &crate::core::board::Card,
        milestone: Option<&str>,
        confirm: &dyn Fn() -> io::Result<()>,
        confirm_retention: &dyn Fn() -> io::Result<()>,
        announce: &LandingNotice<'_>,
    ) -> io::Result<crate::usecases::board::Outcome>;
    fn origin_tips(&self, branches: &[&str]) -> io::Result<Vec<Option<String>>>;
    fn scan_report(&self, report: &str) -> io::Result<()>;
}

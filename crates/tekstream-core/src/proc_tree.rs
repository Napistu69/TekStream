//! Starting FFmpeg so that stopping it really stops it, and everything it started.
//!
//! Why: on Windows, Chocolatey, Scoop and Winget install "ffmpeg.exe" as a small shim that starts
//! the real ffmpeg.exe as a child of its own. The child inherits our stdout/stderr/stdin pipes.
//! Killing only the shim (what std's Child::kill does) leaves the real FFmpeg running and holding
//! the pipes open, so a thread reading them never sees the end and joining it blocks forever.
//!
//! ManagedChild puts the process in a group that can be killed as a whole:
//! - Windows: a Job Object with KILL_ON_JOB_CLOSE. TerminateJobObject kills the shim and the real
//!   FFmpeg together, and every pipe closes at once. If the job cannot be set up (a restricted
//!   host), kill falls back to "taskkill /T /F", which walks the process tree from the shim.
//! - Unix: its own process group, killed with kill(-pgid, SIGKILL), so wrapper scripts cannot
//!   leak a grandchild either.
//!
//! The process is assigned right after spawn. A grandchild started in the few microseconds before
//! that would escape the job; a shim needs milliseconds to start one, so in practice none does.
use std::io;
use std::ops::{Deref, DerefMut};
use std::process::{Child, Command};

#[cfg(windows)]
mod job {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct Job(HANDLE);

    // A job handle is just a kernel object id; any thread may use it.
    unsafe impl Send for Job {}

    impl Job {
        pub fn new() -> Option<Job> {
            unsafe {
                let h = CreateJobObjectW(None, None).ok()?;
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const c_void, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
                if set.is_err() {
                    let _ = CloseHandle(h);
                    return None;
                }
                Some(Job(h))
            }
        }

        pub fn assign(&self, process: *mut c_void) -> bool {
            unsafe { AssignProcessToJobObject(self.0, HANDLE(process)).is_ok() }
        }

        pub fn terminate(&self) {
            unsafe {
                let _ = TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // Closing the last handle also kills anything still inside (KILL_ON_JOB_CLOSE).
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// "taskkill /PID n /T /F": kills a process and everything it started. Windows fallback only.
#[cfg(windows)]
fn taskkill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let _ = Command::new(root.join("System32").join("taskkill.exe"))
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// A child process that is killed together with everything it started.
/// It behaves like std's Child (stdin/stdout/stderr, id, try_wait, wait) except kill().
pub struct ManagedChild {
    child: Child,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl ManagedChild {
    pub fn spawn(cmd: &mut Command) -> io::Result<ManagedChild> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd.spawn()?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            let job = job::Job::new().filter(|j| j.assign(child.as_raw_handle()));
            Ok(ManagedChild { child, job })
        }
        #[cfg(not(windows))]
        {
            Ok(ManagedChild { child })
        }
    }

    /// True when kill() takes the whole tree down in one step (not the taskkill fallback).
    pub fn in_job(&self) -> bool {
        #[cfg(windows)]
        {
            self.job.is_some()
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    /// Kills the process and everything it started. Safe to call more than once.
    pub fn kill(&mut self) -> io::Result<()> {
        #[cfg(windows)]
        {
            match self.job.take() {
                Some(job) => {
                    job.terminate();
                    let r = self.child.kill();
                    drop(job);
                    r
                }
                None => {
                    taskkill_tree(self.child.id());
                    self.child.kill()
                }
            }
        }
        #[cfg(not(windows))]
        {
            // The group id is the child's pid (process_group(0) above).
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            self.child.kill()
        }
    }
}

impl Deref for ManagedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl DerefMut for ManagedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

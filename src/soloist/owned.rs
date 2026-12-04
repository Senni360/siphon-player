//! A Soloist that outlives Encore holds its data folder's lock, so the next
//! start fails until `reclaim` finds it. On Windows the child goes into a job
//! object that ends it when Encore's handle to the job closes, which happens
//! even when Encore is killed or crashes and no destructor runs.
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Keeps the child bound to this process. Hold it until the child has been
/// reaped; dropping it early on Windows ends the child at once.
pub struct Bond {
    #[cfg(windows)]
    _job: Option<std::os::windows::io::OwnedHandle>,
}
impl Bond {
    /// Called once the child has been killed and reaped, so the bond visibly
    /// lasts the child's whole life.
    pub(super) fn release(self) {}
}

/// Starts `command` bound to this process. A child that cannot join a job
/// still runs, as before, with `kill_on_drop` and `reclaim` to fall back on.
#[cfg(windows)]
pub(super) async fn spawn(
    mut command: tokio::process::Command,
) -> std::io::Result<(tokio::process::Child, Bond)> {
    let child = command.spawn()?;
    let job = child
        .raw_handle()
        .map(job::contain)
        .transpose()
        .inspect_err(|error| log::warn!("Soloist runs outside a job object: {error}"))
        .ok()
        .flatten();
    Ok((child, Bond { _job: job }))
}
#[cfg(not(windows))]
pub(super) async fn spawn(
    mut command: tokio::process::Command,
) -> std::io::Result<(tokio::process::Child, Bond)> {
    Ok((command.spawn()?, Bond {}))
}

/// Whether `pid` no longer names a running process.
pub(super) fn exited(system: &mut System, pid: Pid) -> bool {
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system.process(pid).is_none()
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// Puts `process` in a new job that ends everything in it when the last
    /// handle to the job closes. The handle is not inheritable, so only this
    /// process holds it.
    pub(super) fn contain(process: RawHandle) -> std::io::Result<OwnedHandle> {
        // SAFETY: no security attributes and no name are valid arguments.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new handle that nothing else owns or closes.
        let job = unsafe { OwnedHandle::from_raw_handle(handle) };
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `limits` is the structure this information class expects,
        // with its own size, and outlives the call.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if set == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `process` is the live handle of a child the caller holds.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{
        io::BufRead,
        process::Stdio,
        time::{Duration, Instant},
    };

    const ROLE: &str = "SIPHON_OWNED_TEST_ROLE";
    const STAND_IN: &str = "soloist::owned::tests::stand_in";
    const CHILD: &str = "owned-test-child ";

    fn stand_in_command(role: &str) -> std::process::Command {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", STAND_IN, "--nocapture"])
            .args(["--test-threads", "1"])
            .env(ROLE, role)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Encore killed outright runs no destructor, so only the job can end the
    /// Soloist it started.
    #[test]
    fn a_child_dies_with_its_killed_parent() {
        let mut parent = stand_in_command("parent")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = std::io::BufReader::new(parent.stdout.take().unwrap());
        let child = output
            .lines()
            .map_while(Result::ok)
            .find_map(|line| {
                let (_, rest) = line.split_once(CHILD)?;
                rest.trim().parse::<u32>().ok()
            })
            .map(Pid::from_u32);
        let Some(child) = child else {
            let _ = parent.kill();
            let _ = parent.wait();
            panic!("the stand-in did not start its child");
        };
        let mut system = System::new();
        assert!(!exited(&mut system, child), "the child should be running");
        parent.kill().unwrap();
        parent.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !exited(&mut system, child) {
            assert!(
                Instant::now() < deadline,
                "the child outlived its killed parent"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Plays Encore or Soloist for the test above. Does nothing on its own.
    #[test]
    #[ignore = "run by a_child_dies_with_its_killed_parent"]
    fn stand_in() {
        match std::env::var(ROLE).as_deref() {
            Ok("parent") => {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let mut command = tokio::process::Command::from(stand_in_command("child"));
                command.stdout(Stdio::null());
                let (child, bond) = runtime.block_on(spawn(command)).unwrap();
                println!("\n{CHILD}{}", child.id().unwrap());
                std::io::Write::flush(&mut std::io::stdout()).unwrap();
                // Killed by the test long before this ends.
                std::thread::sleep(Duration::from_secs(60));
                drop((child, bond));
            }
            // Bounded, so a failed test leaves nothing running for long.
            Ok("child") => std::thread::sleep(Duration::from_secs(60)),
            _ => {}
        }
    }
}

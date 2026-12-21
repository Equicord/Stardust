use std::io;
#[cfg(windows)]
use win_custody::{Job, JobLimits};

const MEMORY_LIMIT: usize = 256 << 20;
const CPU_SECONDS: u64 = 3600;

#[cfg(unix)]
pub(super) fn install() -> io::Result<()> {
    for (resource, cap) in [
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_AS, MEMORY_LIMIT as libc::rlim_t),
        (libc::RLIMIT_CPU, CPU_SECONDS as libc::rlim_t),
        (libc::RLIMIT_NOFILE, 32),
        (libc::RLIMIT_NPROC, 1),
    ] {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: limit is writable for the entire call and resource is
        // a platform-defined RLIMIT constant.
        if unsafe { libc::getrlimit(resource, &mut limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut bound = cap;
        loop {
            let requested = libc::rlimit {
                rlim_cur: limit.rlim_cur.min(bound),
                rlim_max: limit.rlim_max.min(bound),
            };
            // SAFETY: the initialized limit outlives this call; neither bound
            // increases and the soft limit never exceeds the hard limit.
            if unsafe { libc::setrlimit(resource, &requested) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            // Darwin reserves a large sparse virtual address range at
            // startup and rejects caps below it. Keep the lowest accepted
            // power of two, never raise inherited limits or accept infinity.
            if cfg!(target_vendor = "apple")
                && resource == libc::RLIMIT_AS
                && error.raw_os_error() == Some(libc::EINVAL)
                && u128::from(bound) < (1u128 << 40)
            {
                bound *= 2;
                continue;
            }
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn install() -> io::Result<()> {
    let cpu = std::time::Duration::from_secs(CPU_SECONDS);
    let limits = JobLimits::new()
        .process_user_time(cpu)
        .active_processes(1)
        .process_memory(MEMORY_LIMIT)
        .die_on_unhandled_exception(true);
    let job = Job::create(&limits)?;
    let applied = job.limits()?;
    if applied.process_memory_limit() != Some(MEMORY_LIMIT)
        || applied.process_user_time_limit() != Some(cpu)
        || applied.active_process_limit() != Some(1)
    {
        return Err(io::Error::other("worker process limits unavailable"));
    }
    job.assign_current_process()
}

#[cfg(windows)]
#[test]
fn process_limit_blocks_descendants() {
    use std::{os::windows::process::CommandExt, process::Command};
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.creation_flags(0x08000000);
    if std::env::var_os("STARDUST_JOB_TEST").is_some() {
        install().unwrap();
        assert!(Vec::<u8>::new().try_reserve_exact(MEMORY_LIMIT).is_err());
        assert!(command.arg("--list").status().is_err());
    } else {
        assert!(
            command
                .args(["--exact", "limits::process_limit_blocks_descendants"])
                .env("STARDUST_JOB_TEST", "1")
                .status()
                .unwrap()
                .success()
        );
    }
}

#[cfg(unix)]
#[test]
fn unix_limits_are_installed_in_child() {
    if std::env::var_os("STARDUST_LIMIT_TEST").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "limits::unix_limits_are_installed_in_child"])
            .env("STARDUST_LIMIT_TEST", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    install().unwrap();
    for (resource, cap) in [
        (libc::RLIMIT_CORE, 0),
        (
            libc::RLIMIT_AS,
            if cfg!(target_vendor = "apple") {
                1u64 << 40
            } else {
                MEMORY_LIMIT as u64
            },
        ),
        (libc::RLIMIT_CPU, CPU_SECONDS),
        (libc::RLIMIT_NOFILE, 32),
        (libc::RLIMIT_NPROC, 1),
    ] {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: limit is a writable rlimit for the duration of getrlimit.
        assert_eq!(unsafe { libc::getrlimit(resource, &mut limit) }, 0);
        assert!(limit.rlim_cur <= limit.rlim_max && u128::from(limit.rlim_max) <= u128::from(cap));
    }
}

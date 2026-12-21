use std::io;
use win_custody::{Job, JobLimits};

const MEMORY_LIMIT: usize = 256 << 20;

pub(super) fn install() -> io::Result<()> {
    let limits = JobLimits::new()
        .active_processes(1)
        .process_memory(MEMORY_LIMIT)
        .die_on_unhandled_exception(true);
    let job = Job::create(&limits)?;
    let applied = job.limits()?;
    if applied.process_memory_limit() != Some(MEMORY_LIMIT)
        || applied.active_process_limit() != Some(1)
    {
        return Err(io::Error::other("worker process limits unavailable"));
    }
    job.assign_current_process()
}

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

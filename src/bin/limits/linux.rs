use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule,
};
use std::{collections::BTreeMap, io};

const MEMORY_LIMIT: libc::rlim_t = 256 << 20;

pub(super) fn install() -> io::Result<()> {
    let argument = |index, operator, value| {
        SeccompCondition::new(index, SeccompCmpArgLen::Qword, operator, value)
            .and_then(|condition| SeccompRule::new(vec![condition]))
            .map_err(io::Error::other)
    };
    let threads = libc::CLONE_THREAD as u64;
    let mut allowed = BTreeMap::from(
        [
            libc::SYS_brk,
            libc::SYS_clock_gettime,
            libc::SYS_clock_nanosleep,
            libc::SYS_close,
            libc::SYS_exit,
            libc::SYS_exit_group,
            libc::SYS_fstat,
            libc::SYS_futex,
            libc::SYS_getpid,
            libc::SYS_getrandom,
            libc::SYS_gettid,
            libc::SYS_lseek,
            libc::SYS_madvise,
            libc::SYS_mmap,
            libc::SYS_mprotect,
            libc::SYS_mremap,
            libc::SYS_munmap,
            libc::SYS_nanosleep,
            libc::SYS_prctl,
            libc::SYS_read,
            libc::SYS_restart_syscall,
            libc::SYS_rseq,
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_rt_sigreturn,
            libc::SYS_sched_getaffinity,
            libc::SYS_sched_yield,
            libc::SYS_set_robust_list,
            libc::SYS_sigaltstack,
            libc::SYS_write,
            libc::SYS_writev,
        ]
        .map(|call| (call, vec![])),
    );
    allowed.insert(
        libc::SYS_clone,
        vec![argument(0, SeccompCmpOp::MaskedEq(threads), threads)?],
    );
    allowed.insert(libc::SYS_prlimit64, vec![argument(0, SeccompCmpOp::Eq, 0)?]);
    let filter: BpfProgram = SeccompFilter::new(
        allowed,
        SeccompAction::Errno(libc::ENOSYS as u32),
        SeccompAction::Allow,
        std::env::consts::ARCH
            .try_into()
            .map_err(io::Error::other)?,
    )
    .and_then(TryInto::try_into)
    .map_err(io::Error::other)?;
    seccompiler::apply_filter(&filter).map_err(io::Error::other)
}

pub(super) fn cap_memory() -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: MEMORY_LIMIT,
        rlim_max: MEMORY_LIMIT,
    };
    match unsafe { libc::setrlimit(libc::RLIMIT_DATA, &limit) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[test]
fn restrictions_block_files_network_processes_and_memory() {
    if std::env::var_os("STARDUST_LIMIT_TEST").is_some() {
        install().unwrap();
        cap_memory().unwrap();
        let exe = std::env::args_os().next().unwrap();
        assert!(std::fs::File::open(&exe).is_err());
        assert!(std::net::UdpSocket::bind("127.0.0.1:0").is_err());
        assert!(std::process::Command::new(&exe).status().is_err());
        assert!(
            Vec::<u8>::new()
                .try_reserve_exact(MEMORY_LIMIT as usize)
                .is_err()
        );
        std::thread::spawn(|| ()).join().unwrap();
    } else {
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "limits::restrictions_block_files_network_processes_and_memory",
                ])
                .env("STARDUST_LIMIT_TEST", "1")
                .status()
                .unwrap()
                .success()
        );
    }
}

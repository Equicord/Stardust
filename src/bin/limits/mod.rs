use std::{ffi::c_void, io, ptr::null_mut};
use win_custody::{Job, JobLimits};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{
        AdjustTokenPrivileges, CreateWellKnownSid, SID_AND_ATTRIBUTES, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES, TOKEN_MANDATORY_LABEL, TokenIntegrityLevel,
        WinUntrustedLabelSid,
    },
    System::{
        SystemServices::SE_GROUP_INTEGRITY,
        Threading::{
            GetCurrentProcess, OpenProcessToken, ProcessDynamicCodePolicy,
            ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, ProcessSignaturePolicy,
            ProcessSystemCallDisablePolicy, SetProcessMitigationPolicy,
        },
    },
};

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
    job.assign_current_process()?;
    drop_privileges()
}

fn drop_privileges() -> io::Result<()> {
    // black_box keeps both builds the same shape, or LLVM rejects the profile.
    if std::hint::black_box(cfg!(profiling)) {
        return Ok(());
    }
    let check = |ok| match ok {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    };
    for policy in [
        ProcessDynamicCodePolicy,
        ProcessExtensionPointDisablePolicy,
        ProcessImageLoadPolicy,
        ProcessSignaturePolicy,
        ProcessSystemCallDisablePolicy,
    ] {
        let flags = if policy == ProcessImageLoadPolicy {
            0b111u32
        } else {
            1
        };
        check(unsafe { SetProcessMitigationPolicy(policy, (&raw const flags).cast(), 4) })?;
    }
    let mut sid = [0u32; 17];
    let mut size = size_of_val(&sid) as u32;
    let mut token: HANDLE = null_mut();
    unsafe {
        check(CreateWellKnownSid(
            WinUntrustedLabelSid,
            null_mut(),
            sid.as_mut_ptr().cast(),
            &mut size,
        ))?;
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_PRIVILEGES,
            &mut token,
        ))?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid.as_mut_ptr().cast::<c_void>(),
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let result = check(AdjustTokenPrivileges(
            token,
            1,
            std::ptr::null(),
            0,
            null_mut(),
            null_mut(),
        ))
        .and_then(|_| {
            check(SetTokenInformation(
                token,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of_val(&label) as u32,
            ))
        });
        CloseHandle(token);
        result
    }
}

#[test]
fn limits_block_memory_processes_and_writes() {
    use std::{os::windows::process::CommandExt, process::Command};
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.creation_flags(0x08000000);
    if std::env::var_os("STARDUST_JOB_TEST").is_some() {
        install().unwrap();
        assert!(Vec::<u8>::new().try_reserve_exact(MEMORY_LIMIT).is_err());
        assert!(command.arg("--list").status().is_err());
        assert!(std::fs::write(std::env::temp_dir().join("stardust-limit-test"), "").is_err());
    } else {
        assert!(
            command
                .args([
                    "--exact",
                    "limits::limits_block_memory_processes_and_writes"
                ])
                .env("STARDUST_JOB_TEST", "1")
                .status()
                .unwrap()
                .success()
        );
    }
}

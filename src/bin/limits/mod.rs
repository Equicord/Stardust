use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use win_custody::{
    AppContainerAccess, AppContainerProfile, Job, JobLimits, current_user_sid_string,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    },
    Security::{
        AdjustTokenPrivileges,
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        CreateWellKnownSid, GetSecurityDescriptorDacl, GetTokenInformation,
        Isolation::DeriveAppContainerSidFromAppContainerName,
        SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES, TOKEN_DEFAULT_DACL, TOKEN_GROUPS,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenCapabilities, TokenDefaultDacl,
        TokenIntegrityLevel, TokenIsAppContainer, WinUntrustedLabelSid,
    },
    System::{
        Environment::GetCommandLineW,
        JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        },
        SystemServices::SE_GROUP_INTEGRITY,
        Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateMutexW, CreateProcessW,
            DETACHED_PROCESS, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess,
            GetProcessMitigationPolicy, INFINITE, InitializeProcThreadAttributeList,
            OpenProcessToken, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION,
            ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy,
            ProcessSignaturePolicy, ProcessSystemCallDisablePolicy, ReleaseMutex, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, SetProcessMitigationPolicy,
            UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

const MEMORY_LIMIT: usize = 256 << 20;
const CONTAINER: &str = "Stardust.Worker";

fn check(ok: i32) -> io::Result<()> {
    match ok {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) fn install() -> io::Result<()> {
    // black_box keeps both builds the same shape, or LLVM rejects the profile.
    if std::hint::black_box(cfg!(profiling)) {
        return Ok(());
    }
    if confined()? {
        return drop_privileges();
    }
    std::process::exit(run_confined()? as i32)
}

fn confined() -> io::Result<bool> {
    let mut token: HANDLE = null_mut();
    let mut contained = 0u32;
    let mut capabilities = TOKEN_GROUPS::default();
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let mut size = 0;
    unsafe {
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let _token = OwnedHandle::from_raw_handle(token);
        check(GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&raw mut contained).cast(),
            4,
            &mut size,
        ))?;
        if contained == 0 {
            return Ok(false);
        }
        check(GetTokenInformation(
            token,
            TokenCapabilities,
            (&raw mut capabilities).cast(),
            size_of_val(&capabilities) as u32,
            &mut size,
        ))?;
        check(QueryInformationJobObject(
            null_mut(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_of_val(&limits) as u32,
            null_mut(),
        ))?;
    }
    if capabilities.GroupCount != 0
        || limits.ProcessMemoryLimit != MEMORY_LIMIT
        || limits.BasicLimitInformation.ActiveProcessLimit != 1
    {
        return Err(io::Error::other("worker process limits unavailable"));
    }
    Ok(true)
}

fn run_confined() -> io::Result<u32> {
    let exe = std::env::current_exe()?;
    let job = Job::create(
        &JobLimits::new()
            .kill_on_close(true)
            .active_processes(1)
            .process_memory(MEMORY_LIMIT)
            .die_on_unhandled_exception(true),
    )?;
    let jobs = [job.as_raw_handle()];
    let stdio = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    let mut inherited = Vec::new();
    for handle in stdio {
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE && !inherited.contains(&handle) {
            check(unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            })?;
            inherited.push(handle);
        }
    }
    // Workers share one container, so only the user may open them, not each other.
    let access = wide(&format!("D:P(A;;GA;;;{})", current_user_sid_string()?));
    let mut security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let mut container = SECURITY_CAPABILITIES::default();
    let opt_out = 1u32;
    let mut attributes = [0usize; 64];
    let mut size = size_of_val(&attributes);
    let mut startup = STARTUPINFOEXW {
        lpAttributeList: attributes.as_mut_ptr().cast(),
        ..Default::default()
    };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = stdio;
    // CreateProcessW rejects a container without LOCALAPPDATA.
    let environment = wide("LOCALAPPDATA=x\0");
    let mut process = PROCESS_INFORMATION::default();
    let mut token: HANDLE = null_mut();
    let mut dacl = TOKEN_DEFAULT_DACL::default();
    let (mut present, mut defaulted, mut code) = (0, 0, 0);
    unsafe {
        if DeriveAppContainerSidFromAppContainerName(
            wide(CONTAINER).as_ptr(),
            &mut container.AppContainerSid,
        ) < 0
        {
            return Err(io::Error::other("Windows app containers unavailable"));
        }
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            access.as_ptr(),
            SDDL_REVISION_1,
            &mut security.lpSecurityDescriptor,
            null_mut(),
        ))?;
        check(GetSecurityDescriptorDacl(
            security.lpSecurityDescriptor,
            &mut present,
            &mut dacl.DefaultDacl,
            &mut defaulted,
        ))?;
        check(InitializeProcThreadAttributeList(
            startup.lpAttributeList,
            4,
            0,
            &mut size,
        ))?;
        for (attribute, value, size) in [
            (
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const container).cast::<c_void>(),
                size_of_val(&container),
            ),
            (
                PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
                (&raw const opt_out).cast(),
                size_of_val(&opt_out),
            ),
            (
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobs.as_ptr().cast(),
                size_of_val(&jobs),
            ),
            (
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                inherited.as_ptr().cast(),
                size_of_val(&*inherited),
            ),
        ] {
            check(UpdateProcThreadAttribute(
                startup.lpAttributeList,
                0,
                attribute as usize,
                value,
                size,
                null_mut(),
                null(),
            ))?;
        }
        let command = GetCommandLineW();
        let length = (0..).take_while(|i| *command.add(*i) != 0).count();
        let mut command = std::slice::from_raw_parts(command, length + 1).to_vec();
        let path = wide(exe.to_str().ok_or(io::ErrorKind::InvalidFilename)?);
        let mut launch = || {
            check(CreateProcessW(
                path.as_ptr(),
                command.as_mut_ptr(),
                &security,
                &security,
                1,
                CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | DETACHED_PROCESS
                    | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                null(),
                &startup.StartupInfo,
                &mut process,
            ))
        };
        if launch().is_err() {
            // Creating the profile makes launches in other workers fail while it runs.
            let mutex = CreateMutexW(null(), 0, wide(CONTAINER).as_ptr());
            check((!mutex.is_null()).into())?;
            let _mutex = OwnedHandle::from_raw_handle(mutex);
            WaitForSingleObject(mutex, INFINITE);
            if launch().is_err() {
                let profile = AppContainerProfile::create_or_open(CONTAINER, CONTAINER, CONTAINER)?;
                if launch().is_err() {
                    profile.ensure_path_access(&exe, AppContainerAccess::ReadExecute)?;
                    launch()?;
                }
            }
            check(ReleaseMutex(mutex))?;
        }
        check(OpenProcessToken(
            process.hProcess,
            TOKEN_ADJUST_DEFAULT,
            &mut token,
        ))?;
        check(SetTokenInformation(
            token,
            TokenDefaultDacl,
            (&raw const dacl).cast(),
            size_of_val(&dacl) as u32,
        ))?;
        if ResumeThread(process.hThread) == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        WaitForSingleObject(process.hProcess, INFINITE);
        check(GetExitCodeProcess(process.hProcess, &mut code))?;
    }
    Ok(code)
}

fn drop_privileges() -> io::Result<()> {
    for policy in [
        ProcessDynamicCodePolicy,
        ProcessExtensionPointDisablePolicy,
        ProcessImageLoadPolicy,
        ProcessSignaturePolicy,
        ProcessSystemCallDisablePolicy,
    ] {
        let mut flags = 0u32;
        unsafe {
            check(GetProcessMitigationPolicy(
                GetCurrentProcess(),
                policy,
                (&raw mut flags).cast(),
                4,
            ))?;
            flags |= if policy == ProcessImageLoadPolicy {
                0b111
            } else {
                1
            };
            check(SetProcessMitigationPolicy(
                policy,
                (&raw const flags).cast(),
                4,
            ))?;
        }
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
            null(),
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
fn confined_worker_cannot_reach_the_user_or_other_workers() {
    use std::{
        fs, net::TcpListener, net::TcpStream, os::windows::process::CommandExt, process::Command,
    };
    use win_custody::{Process, ProcessAccess};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_SET_CONTEXT,
    };
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.creation_flags(0x08000000);
    let args: Vec<_> = std::env::args()
        .skip_while(|arg| arg != "stardust-confined")
        .collect();
    if let [_, file, address] = &args[..] {
        install().unwrap();
        assert!(Vec::<u8>::new().try_reserve_exact(MEMORY_LIMIT).is_err());
        assert!(command.arg("--list").status().is_err());
        for result in [fs::read(file).map(drop), fs::write(file, "changed")] {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        assert!(Process::open(std::process::id(), ProcessAccess::Terminate).is_err());
        assert!(unsafe { OpenThread(THREAD_SET_CONTEXT, 0, GetCurrentThreadId()) }.is_null());
        // std panics when a confined process cannot start Winsock.
        let connected = std::panic::catch_unwind(|| TcpStream::connect(address).is_ok());
        assert!(!connected.unwrap_or(false));
    } else {
        let file = std::env::temp_dir().join(format!("stardust-limits-{}", std::process::id()));
        fs::write(&file, "private").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let status = command
            .args([
                "--exact",
                "limits::confined_worker_cannot_reach_the_user_or_other_workers",
                "stardust-confined",
            ])
            .arg(&file)
            .arg(listener.local_addr().unwrap().to_string())
            .status();
        let content = fs::read(&file);
        fs::remove_file(&file).unwrap();
        assert!(status.unwrap().success());
        assert_eq!(content.unwrap(), b"private");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}

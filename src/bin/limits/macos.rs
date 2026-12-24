use std::{
    ffi::{CStr, c_char, c_int},
    io,
    ptr::null_mut,
};

// Built with SDK 27 or later, a process is killed for using one of Apple's named profiles.
const PROFILE: &CStr = c"(version 1)
(deny default)
(deny distributed-notification-post iokit-get-properties nvram* process-info*)
(allow process-info-setcontrol (target self))";

unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
}

pub(super) fn install() -> io::Result<()> {
    let mut error = null_mut();
    if unsafe { sandbox_init(PROFILE.as_ptr(), 0, &mut error) } != 0 {
        if error.is_null() {
            return Err(io::Error::other("macOS sandbox unavailable"));
        }
        let reason = unsafe { CStr::from_ptr(error) }
            .to_string_lossy()
            .into_owned();
        unsafe { sandbox_free_error(error) };
        return Err(io::Error::other(format!(
            "macOS sandbox unavailable: {reason}"
        )));
    }
    let limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    for resource in [libc::RLIMIT_CORE, libc::RLIMIT_NOFILE, libc::RLIMIT_NPROC] {
        if unsafe { libc::setrlimit(resource, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[test]
fn restrictions_block_files_network_and_processes() {
    use std::{
        collections::HashMap,
        io::{ErrorKind::PermissionDenied, Write},
        net::{TcpListener, TcpStream, UdpSocket},
        os::unix::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant, SystemTime},
    };
    let exe = std::env::current_exe().unwrap();
    if std::env::var_os("STARDUST_LIMIT_TEST").is_some() {
        let directory =
            std::env::temp_dir().join(format!("stardust-limit-test-{}", std::process::id()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        std::fs::File::open(&exe).unwrap();
        TcpStream::connect(address).unwrap();
        install().unwrap();

        // These need no new descriptor, so only the sandbox can refuse them.
        for result in [
            std::fs::metadata(&exe).map(drop),
            std::fs::create_dir(directory),
            socket.connect(address),
            Err(Command::new("/usr/bin/false").exec()),
        ] {
            assert_eq!(result.unwrap_err().kind(), PermissionDenied);
        }
        assert!(std::fs::File::open(&exe).is_err());
        assert!(TcpStream::connect(address).is_err());
        assert!(UdpSocket::bind("127.0.0.1:0").is_err());
        assert!(Command::new("/usr/bin/true").status().is_err());

        let start = Instant::now();
        let thread = std::thread::Builder::new()
            .name("stardust-test".into())
            .stack_size(16 << 20)
            .spawn(|| {
                std::thread::sleep(Duration::from_millis(1));
                HashMap::from([(1, vec![1u8; 64 << 20])])[&1].len()
            })
            .unwrap();
        assert_eq!(thread.join().unwrap(), 64 << 20);
        assert!(start.elapsed() >= Duration::from_millis(1));
        assert!(SystemTime::now() > SystemTime::UNIX_EPOCH);
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        io::stdout().write_all(line.as_bytes()).unwrap();
    } else {
        let mut child = Command::new(exe)
            .args([
                "--exact",
                "limits::restrictions_block_files_network_and_processes",
            ])
            .env("STARDUST_LIMIT_TEST", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"still connected\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert!(text.contains("still connected"), "{text}");
    }
}

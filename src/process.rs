//! Process helpers: hidden console windows and Windows Job Objects so that every
//! server process (and its children) dies together with Nivora.

use std::ffi::OsStr;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A Job Object with KILL_ON_JOB_CLOSE: terminating or dropping it kills the whole
/// process tree (Apache spawns a worker child, for example).
pub struct Job(HANDLE);
unsafe impl Send for Job {}

impl Job {
    pub fn new() -> anyhow::Result<Job> {
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                anyhow::bail!("CreateJobObjectW failed: {}", std::io::Error::last_os_error());
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Ok(Job(h))
        }
    }

    pub fn assign(&self, child: &Child) -> bool {
        unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
    }

    pub fn terminate(&self) {
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// A command that never opens a console window.
pub fn hidden(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Run to completion, returning (success, stdout+stderr).
pub fn run_capture(cmd: &mut Command) -> anyhow::Result<(bool, String)> {
    let out = cmd.stdin(Stdio::null()).output()?;
    let mut s = String::from_utf8_lossy(&out.stdout).to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        if !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
        s.push_str(&err);
    }
    Ok((out.status.success(), s))
}

/// True when nothing listens on the TCP port.
pub fn port_free(port: u16) -> bool {
    !port_open(port)
        && TcpListener::bind(("127.0.0.1", port)).is_ok()
        && TcpListener::bind(("0.0.0.0", port)).is_ok()
}

/// True when something accepts connections on 127.0.0.1:port.
pub fn port_open(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(250),
    )
    .is_ok()
}

/// True when `127.0.0.1:port` is already bound (checks via `bind` without opening
/// and dropping an empty TCP connection into single-connection FastCGI workers).
pub fn port_bound_loopback(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// Last `max_bytes` of a text file (lossy UTF-8).
pub fn tail_file(path: &std::path::Path, max_bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len > max_bytes {
        let _ = f.seek(SeekFrom::Start(len - max_bytes));
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let s = String::from_utf8_lossy(&buf).to_string();
    if len > max_bytes {
        // drop the first, probably partial, line
        match s.find('\n') {
            Some(i) => s[i + 1..].to_string(),
            None => s,
        }
    } else {
        s
    }
}

/// Open a file (or folder / URL) with the default Windows handler.
pub fn open_path(p: impl AsRef<OsStr>) {
    let _ = open::that_detached(p);
}

/// Open a text file in Notepad.
pub fn edit_file(p: &std::path::Path) {
    let _ = Command::new("notepad.exe").arg(p).spawn();
}

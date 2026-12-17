use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::domain::Observation;
use crate::protocol::{self, DecodeError, WIRE_LEN};
use crate::settings;

// 2.4 GHz receiver, then the mouse itself on a cable (from the app's config.xml;
// the wired ID has not been tested on hardware).
const DEVICE_IDS: [&str; 2] = ["0003:089D:062F", "0003:088D:062E"];
const INTERFACE_MARKER: &str = ":1.2/";

#[derive(Debug)]
pub enum Error {
    NotFound,
    Ambiguous(Vec<PathBuf>),
    PermissionDenied(PathBuf),
    Io(io::Error),
    Timeout,
    Protocol(DecodeError),
}

impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<DecodeError> for Error {
    fn from(value: DecodeError) -> Self {
        Self::Protocol(value)
    }
}

pub fn discover(explicit: Option<&Path>) -> Result<PathBuf, Error> {
    if let Some(path) = explicit {
        return verify_path(path)
            .then(|| path.to_path_buf())
            .ok_or(Error::NotFound);
    }

    let mut matches = Vec::new();
    let entries = fs::read_dir("/sys/class/hidraw").map_err(Error::Io)?;
    for entry in entries.flatten() {
        let Ok(target) = fs::canonicalize(entry.path()) else {
            continue;
        };
        let text = target.to_string_lossy().to_ascii_uppercase();
        if is_vendor_interface(&text) {
            matches.push(PathBuf::from("/dev").join(entry.file_name()));
        }
    }

    match matches.len() {
        0 => Err(Error::NotFound),
        1 => Ok(matches.remove(0)),
        _ => Err(Error::Ambiguous(matches)),
    }
}

fn verify_path(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let Ok(target) = fs::canonicalize(Path::new("/sys/class/hidraw").join(name)) else {
        return false;
    };
    let text = target.to_string_lossy().to_ascii_uppercase();
    is_vendor_interface(&text)
}

fn is_vendor_interface(sysfs_path: &str) -> bool {
    DEVICE_IDS.iter().any(|id| sysfs_path.contains(id)) && sysfs_path.contains(INTERFACE_MARKER)
}

pub fn listen(path: &Path, timeout: Duration) -> Result<Observation, Error> {
    let mut file = open(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match read_until_status(&mut file, remaining)? {
            Observation::Dpi { .. } => continue,
            observation => return Ok(observation),
        }
    }
}

unsafe extern "C" {
    fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
}

/// Ends this process when its parent exits, so a restarted bar never leaves
/// an orphaned watcher behind.
fn exit_with_parent() {
    const PR_SET_PDEATHSIG: i32 = 1;
    const SIGTERM: u64 = 15;
    // SAFETY: prctl(PR_SET_PDEATHSIG) takes plain integers and touches no memory.
    unsafe { prctl(PR_SET_PDEATHSIG, SIGTERM, 0, 0, 0) };
}

pub fn watch(path: &Path, mut on_observation: impl FnMut(Observation)) -> Result<(), Error> {
    exit_with_parent();
    let mut file = open(path)?;
    loop {
        match read_until_status(&mut file, Duration::from_secs(24 * 60 * 60)) {
            Ok(observation) => on_observation(observation),
            Err(Error::Timeout) => continue,
            Err(error) => return Err(error),
        }
    }
}

fn open(path: &Path) -> Result<File, Error> {
    let result = OpenOptions::new().read(true).open(path);
    match result {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(Error::PermissionDenied(path.to_path_buf()))
        }
        Err(error) => Err(Error::Io(error)),
        Ok(file) => Ok(file),
    }
}

fn read_until_status(file: &mut File, timeout: Duration) -> Result<Observation, Error> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let debug = std::env::var_os("LEASH_DEBUG").is_some();
        if debug {
            eprintln!(
                "debug: waiting up to {} ms for input",
                remaining.as_millis()
            );
        }
        if remaining.is_zero() || !wait_readable(file, remaining)? {
            return Err(Error::Timeout);
        }

        let mut report = [0; WIRE_LEN];
        let received = match file.read(&mut report) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(Error::Io)?,
        };
        if received == 0 {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "receiver stopped sending reports",
            )));
        }
        if debug {
            eprintln!("debug: read {received} bytes: {:02x?}", &report[..received]);
        }
        match protocol::decode_wire_report(&report[..received]) {
            Ok(observation) => return Ok(observation),
            // Replies to another program's query; status 2 means the mouse is asleep.
            Err(DecodeError::UnknownReport | DecodeError::DeviceError(_)) => continue,
            Err(error) => return Err(Error::Protocol(error)),
        }
    }
}

/// Read-write handle for settings commands. Only `settings` frames go out.
pub struct Session {
    file: File,
}

impl Session {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let file = match OpenOptions::new().read(true).write(true).open(path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(Error::PermissionDenied(path.to_path_buf()));
            }
            result => result.map_err(Error::Io)?,
        };
        let mut session = Self { file };
        session.drain()?;
        Ok(session)
    }

    fn drain(&mut self) -> Result<(), Error> {
        let mut scratch = [0u8; 64];
        while wait_readable(&self.file, Duration::from_millis(1))? {
            let _ = self.file.read(&mut scratch)?;
        }
        Ok(())
    }

    /// Sends one frame and returns the reply carrying the same command byte.
    pub fn transact(&mut self, frame: &settings::Frame) -> Result<settings::Frame, Error> {
        let mut report = [0u8; settings::REPORT_LEN + 1];
        report[1..].copy_from_slice(frame);
        self.file.write_all(&report)?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || !wait_readable(&self.file, remaining)? {
                return Err(Error::Timeout);
            }
            let mut reply = [0u8; settings::REPORT_LEN];
            let received = self.file.read(&mut reply)?;
            if received == settings::REPORT_LEN && reply[0] == frame[0] {
                std::thread::sleep(Duration::from_millis(20));
                return Ok(reply);
            }
        }
    }
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
}

fn wait_readable(file: &File, timeout: Duration) -> Result<bool, Error> {
    const POLLIN: i16 = 0x0001;
    const POLLERR: i16 = 0x0008;
    const POLLHUP: i16 = 0x0010;
    const POLLNVAL: i16 = 0x0020;
    let deadline = Instant::now() + timeout;
    let mut descriptor = PollFd {
        fd: file.as_raw_fd(),
        events: POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as i32;
        descriptor.revents = 0;
        // SAFETY: descriptor points to one valid PollFd for the duration of poll.
        let result = unsafe { poll(&mut descriptor, 1, timeout_ms) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(Error::Io(error));
        }
        if result == 0 {
            return Ok(false);
        }
        if descriptor.revents & (POLLERR | POLLHUP | POLLNVAL) != 0 {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "receiver disconnected",
            )));
        }
        if descriptor.revents & POLLIN != 0 {
            return Ok(true);
        }
        return Err(Error::Io(io::Error::other(format!(
            "unexpected receiver poll events: 0x{:x}",
            descriptor.revents
        ))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn closed_stream_is_an_error_not_a_timeout() {
        let (reader, writer) = UnixStream::pair().unwrap();
        let mut file = File::from(OwnedFd::from(reader));
        drop(writer);

        let result = read_until_status(&mut file, Duration::from_secs(1));
        assert!(matches!(result, Err(Error::Io(_))));
    }

    #[test]
    fn non_zero_status_reply_is_skipped() {
        let (reader, writer) = std::os::unix::net::UnixDatagram::pair().unwrap();
        let mut asleep = [0u8; 32];
        asleep[0] = 0x30;
        asleep[1] = 0x02;
        let mut connect = [0u8; 32];
        connect[0] = 0xd1;
        connect[1] = 0x01;
        connect[2] = 55;
        writer.send(&asleep).unwrap();
        writer.send(&connect).unwrap();
        let mut file = File::from(OwnedFd::from(reader));

        let result = read_until_status(&mut file, Duration::from_secs(1));
        assert!(matches!(
            result,
            Ok(Observation::Battery(crate::domain::BatteryStatus { percentage: 55, .. }))
        ));
    }

    #[test]
    fn empty_read_is_an_error_not_a_battery_report() {
        let mut file = File::open("/dev/null").unwrap();
        let result = read_until_status(&mut file, Duration::from_secs(1));
        assert!(matches!(result, Err(Error::Io(_))));
    }
}

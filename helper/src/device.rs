use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::domain::Observation;
use crate::protocol::{self, DecodeError, WIRE_LEN};
use crate::settings;

// 2.4 GHz receiver, then the mouse itself on a cable (from the app's config.xml;
// the wired ID has not been tested on hardware).
const DEVICE_IDS: [&str; 2] = ["0003:089D:062F", "0003:088D:062E"];
const DEV_DIR: &str = "/dev";
const SYSFS_HIDRAW: &str = "/sys/class/hidraw";

#[derive(Debug)]
pub enum Error {
    NotFound,
    Ambiguous(Vec<PathBuf>),
    PermissionDenied(PathBuf),
    /// The path is not the receiver's vendor hidraw node, so nothing is sent to it.
    NotReceiver(PathBuf, &'static str),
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
        return resolve(path, Path::new(DEV_DIR), Path::new(SYSFS_HIDRAW)).map(|node| node.path);
    }

    let mut matches = Vec::new();
    let entries = fs::read_dir(SYSFS_HIDRAW).map_err(Error::Io)?;
    for entry in entries.flatten() {
        let Ok(target) = fs::canonicalize(entry.path()) else {
            continue;
        };
        if is_vendor_interface(&target.to_string_lossy()) {
            matches.push(PathBuf::from(DEV_DIR).join(entry.file_name()));
        }
    }

    match matches.len() {
        0 => Err(Error::NotFound),
        1 => Ok(matches.remove(0)),
        _ => Err(Error::Ambiguous(matches)),
    }
}

fn is_vendor_interface(sysfs_path: &str) -> bool {
    // Match the end of the canonical device path. An upstream hub can
    // have its own interface 2 unrelated to this hidraw node.
    let mut parts = sysfs_path.rsplit('/');
    let (Some(node), Some("hidraw"), Some(hid), Some(interface)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    is_hidraw_name(node)
        && interface.ends_with(":1.2")
        && hid.split_once('.').is_some_and(|(id, instance)| {
            DEVICE_IDS
                .iter()
                .any(|known| id.eq_ignore_ascii_case(known))
                && !instance.is_empty()
                && instance.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// A hidraw node that sysfs lists as the receiver's settings interface, with
/// the device number the kernel gave it.
#[derive(Debug)]
struct Node {
    path: PathBuf,
    major: u64,
    minor: u64,
}

/// Checks `path` against sysfs before anything opens it. Symlinks are
/// resolved first, so the name that gets checked is the node that would be
/// opened: it has to be `/dev/hidrawN`, and sysfs has to list `hidrawN` as
/// interface 2 of a supported receiver.
fn resolve(path: &Path, dev_dir: &Path, sysfs: &Path) -> Result<Node, Error> {
    let rejected = |reason| Error::NotReceiver(path.to_path_buf(), reason);
    let canonical = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Error::NotFound),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Err(Error::PermissionDenied(path.to_path_buf()));
        }
        result => result?,
    };
    if canonical.parent() != Some(fs::canonicalize(dev_dir)?.as_path()) {
        return Err(rejected("it is not a node in /dev"));
    }
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| is_hidraw_name(name))
        .ok_or_else(|| rejected("it is not a hidraw node"))?;

    let entry = sysfs.join(name);
    let target = fs::canonicalize(&entry).map_err(|_| rejected("sysfs does not list it"))?;
    if !is_vendor_interface(&target.to_string_lossy()) {
        return Err(rejected(
            "it is not the daWg Slay 50 receiver's settings interface",
        ));
    }
    let number = fs::read_to_string(entry.join("dev"))?;
    let (major, minor) =
        parse_dev_number(&number).ok_or_else(|| rejected("sysfs gave no device number for it"))?;
    Ok(Node {
        path: canonical,
        major,
        minor,
    })
}

fn is_hidraw_name(name: &str) -> bool {
    name.strip_prefix("hidraw")
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

/// Parses a sysfs `dev` attribute, `MAJOR:MINOR`.
fn parse_dev_number(text: &str) -> Option<(u64, u64)> {
    let (major, minor) = text.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

// glibc's encoding of dev_t, which Linux uses on every architecture.
fn dev_major(rdev: u64) -> u64 {
    ((rdev >> 8) & 0xfff) | ((rdev >> 32) & !0xfff)
}

fn dev_minor(rdev: u64) -> u64 {
    (rdev & 0xff) | ((rdev >> 12) & !0xff)
}

/// True only for a character device with exactly the node's device number.
fn is_node(metadata: &fs::Metadata, node: &Node) -> bool {
    metadata.file_type().is_char_device()
        && dev_major(metadata.rdev()) == node.major
        && dev_minor(metadata.rdev()) == node.minor
}

/// Opens the receiver's hidraw node, refusing anything else. The path is
/// checked against sysfs and stat'ed before the open, so a regular file, FIFO
/// or other device is never opened, and the open file is checked again with
/// fstat, so a node swapped in between the two checks is caught before any
/// read or write.
fn open_node(path: &Path, write: bool, dev_dir: &Path, sysfs: &Path) -> Result<File, Error> {
    let node = resolve(path, dev_dir, sysfs)?;
    if !is_node(&fs::symlink_metadata(&node.path)?, &node) {
        return Err(Error::NotReceiver(
            path.to_path_buf(),
            "it is not the character device sysfs lists for it",
        ));
    }
    let file = match OpenOptions::new().read(true).write(write).open(&node.path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Err(Error::PermissionDenied(path.to_path_buf()));
        }
        result => result?,
    };
    if !is_node(&file.metadata()?, &node) {
        return Err(Error::NotReceiver(
            path.to_path_buf(),
            "it changed into a different file while it was being opened",
        ));
    }
    Ok(file)
}

fn open_verified(path: &Path, write: bool) -> Result<File, Error> {
    open_node(path, write, Path::new(DEV_DIR), Path::new(SYSFS_HIDRAW))
}

pub fn listen(path: &Path, timeout: Duration) -> Result<Observation, Error> {
    let mut file = open_verified(path, false)?;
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
    let mut file = open_verified(path, false)?;
    loop {
        match read_until_status(&mut file, Duration::from_secs(24 * 60 * 60)) {
            Ok(observation) => on_observation(observation),
            Err(Error::Timeout) => continue,
            Err(error) => return Err(error),
        }
    }
}

fn read_report(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    match file.read(buffer)? {
        0 => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "receiver stopped sending reports",
        )),
        received => Ok(received),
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
        let received = match read_report(file, &mut report) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(Error::Io)?,
        };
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
        let file = open_verified(path, true)?;
        let mut session = Self { file };
        session.drain()?;
        Ok(session)
    }

    fn drain(&mut self) -> Result<(), Error> {
        let mut scratch = [0u8; 64];
        while wait_readable(&self.file, Duration::from_millis(1))? {
            read_report(&mut self.file, &mut scratch)?;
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
            let received = read_report(&mut self.file, &mut reply)?;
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
            Ok(Observation::Battery(crate::domain::BatteryStatus {
                percentage: 55,
                ..
            }))
        ));
    }

    /// A scratch directory with a fake `/dev` and `/sys/class/hidraw`, where
    /// `hidraw7` is listed as the receiver's interface 2 with device 1:3.
    struct Fixture {
        root: PathBuf,
        dev: PathBuf,
        sysfs: PathBuf,
    }

    impl Fixture {
        fn new(name: &str, vendor: &str) -> Self {
            let root = std::env::temp_dir().join(format!("leash-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let dev = root.join("dev");
            let sysfs = root.join("sys/class/hidraw");
            let device = root.join(format!(
                "sys/devices/pci0000:00/usb1/1-1/1-1:1.2/{vendor}.0003/hidraw/hidraw7"
            ));
            fs::create_dir_all(&dev).unwrap();
            fs::create_dir_all(&sysfs).unwrap();
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("dev"), "1:3\n").unwrap();
            std::os::unix::fs::symlink(&device, sysfs.join("hidraw7")).unwrap();
            Self { root, dev, sysfs }
        }

        fn open(&self, path: &Path) -> Result<File, Error> {
            open_node(path, true, &self.dev, &self.sysfs)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn refused(result: Result<File, Error>) -> bool {
        matches!(result, Err(Error::NotReceiver(..)))
    }

    #[test]
    fn regular_file_with_a_listed_name_is_refused() {
        let fixture = Fixture::new("regular", "0003:089D:062F");
        let node = fixture.dev.join("hidraw7");
        fs::write(&node, "keep").unwrap();

        assert!(refused(fixture.open(&node)));
        assert_eq!(fs::read_to_string(&node).unwrap(), "keep");
    }

    #[test]
    fn symlink_to_an_unrelated_file_is_refused() {
        let fixture = Fixture::new("symlink", "0003:089D:062F");
        let notes = fixture.root.join("notes.txt");
        fs::write(&notes, "keep").unwrap();
        let link = fixture.dev.join("hidraw7");
        std::os::unix::fs::symlink(&notes, &link).unwrap();

        assert!(refused(fixture.open(&link)));
        assert_eq!(fs::read_to_string(&notes).unwrap(), "keep");
    }

    #[test]
    fn hidraw_name_outside_dev_is_refused() {
        let fixture = Fixture::new("outside", "0003:089D:062F");
        let elsewhere = fixture.root.join("hidraw7");
        fs::write(&elsewhere, "keep").unwrap();

        assert!(refused(fixture.open(&elsewhere)));
    }

    #[test]
    fn other_vendor_in_sysfs_is_refused() {
        let fixture = Fixture::new("vendor", "0003:046D:C52B");
        let node = fixture.dev.join("hidraw7");
        fs::write(&node, "keep").unwrap();

        assert!(matches!(
            resolve(&node, &fixture.dev, &fixture.sysfs),
            Err(Error::NotReceiver(..))
        ));
    }

    #[test]
    fn missing_path_is_not_found() {
        let fixture = Fixture::new("missing", "0003:089D:062F");
        assert!(matches!(
            fixture.open(&fixture.dev.join("hidraw7")),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn device_number_check_matches_only_the_listed_node() {
        // /dev/null is character device 1:3 on every Linux system.
        let metadata = fs::metadata("/dev/null").unwrap();
        let node = |major, minor| Node {
            path: PathBuf::from("/dev/null"),
            major,
            minor,
        };
        assert!(is_node(&metadata, &node(1, 3)));
        assert!(!is_node(&metadata, &node(1, 5)));
        assert!(!is_node(&fs::metadata("/").unwrap(), &node(1, 3)));
    }

    #[test]
    fn sysfs_device_numbers_parse() {
        assert_eq!(parse_dev_number("243:0\n"), Some((243, 0)));
        assert_eq!(parse_dev_number("nope"), None);
        assert!(is_hidraw_name("hidraw12"));
        assert!(!is_hidraw_name("hidraw"));
        assert!(!is_hidraw_name("hidraw1x"));
        assert!(!is_hidraw_name("null"));
    }

    #[test]
    fn empty_read_is_an_error_not_a_battery_report() {
        let mut file = File::open("/dev/null").unwrap();
        let result = read_until_status(&mut file, Duration::from_secs(1));
        assert!(matches!(result, Err(Error::Io(_))));
    }

    #[test]
    fn settings_interface_must_belong_to_the_matching_hid_device() {
        for wrong in [
            "/usb1/1-1:1.2/1-1.1:1.0/0003:089D:062F.0003/hidraw/hidraw7",
            "/usb1/1-1:1.2/0003:089D:062F0.0003/hidraw/hidraw7",
        ] {
            assert!(!is_vendor_interface(wrong), "{wrong}");
        }
    }

    #[test]
    fn matches_receiver_and_wired_interface_two() {
        for id in ["0003:089d:062f", "0003:088D:062E"] {
            assert!(is_vendor_interface(&format!(
                "/usb1/1-1:1.2/{id}.000A/hidraw/hidraw11"
            )));
        }
    }

    fn receiver_pair() -> (Session, std::os::unix::net::UnixDatagram) {
        let (helper, peer) = std::os::unix::net::UnixDatagram::pair().unwrap();
        (
            Session {
                file: File::from(OwnedFd::from(helper)),
            },
            peer,
        )
    }

    #[test]
    fn settings_eof_during_drain_is_an_error() {
        let (mut session, peer) = receiver_pair();
        peer.send(&[]).unwrap();
        assert!(
            matches!(session.drain(), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
    }

    #[test]
    fn settings_eof_cannot_be_skipped_to_accept_a_later_reply() {
        let (mut session, peer) = receiver_pair();
        let query = settings::read_frame(settings::CMD_STATUS);
        peer.send(&[]).unwrap();
        peer.send(&query).unwrap();
        assert!(
            matches!(session.transact(&query), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
    }
}

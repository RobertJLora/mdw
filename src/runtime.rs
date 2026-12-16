//! Single owner for terminal I/O. Both file events and worker completions wake
//! the foreground loop through a nonblocking socket. No polling thread or
//! pending input reader competes with the editor when it owns the terminal.
use crate::watch::Watch;
use crossterm::{event, terminal};
use signal_hook::{consts::signal::*, flag, low_level::pipe};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub fn number(name: &str, default: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
pub fn enabled(name: &str, default: bool) -> bool {
    env::var(name)
        .map(|s| !matches!(s.as_str(), "0" | "off" | "false" | ""))
        .unwrap_or(default)
}

pub struct ScrollStep {
    rows: f64,
    remainder: f64,
}

impl ScrollStep {
    pub fn new(default: f64) -> Self {
        let rows = std::env::var("MDW_SCROLL_STEP")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(default)
            .min(1000.);
        Self {
            rows,
            remainder: 0.,
        }
    }

    pub fn delta(&mut self, down: bool) -> isize {
        self.remainder += if down { self.rows } else { -self.rows };
        let delta = self.remainder.trunc() as isize;
        self.remainder -= delta as f64;
        delta
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
    pub width: usize,
    pub x: usize,
    pub image_width: usize,
}
impl Size {
    pub fn from(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(1, 4096);
        let rows = rows.clamp(1, 2048);
        let margin = number("MDW_MARGIN", 0).min(cols.saturating_sub(12));
        let room = cols.saturating_sub(margin + 1).max(1);
        let pad = match room {
            0..=31 => 0,
            32..=50 => 1,
            51..=84 => 2,
            _ => 3,
        };
        let explicit = number("MDW_COLS", 0);
        let width = if explicit > 0 {
            explicit.saturating_sub(margin).clamp(1, room)
        } else {
            (room - 2 * pad).min(number("MDW_MAX_COLS", 88).max(1))
        };
        Self {
            cols,
            rows,
            width,
            x: (room - width).div_ceil(2),
            image_width: if explicit > 0 { width } else { room },
        }
    }
    pub fn tty() -> Self {
        let (w, h) = terminal::size().unwrap_or((82, 30));
        Self::from(
            if w == 0 { 82 } else { w as usize },
            if h == 0 { 30 } else { h as usize },
        )
    }
}
pub fn read(path: &Path) -> io::Result<(String, bool)> {
    let cap = number("MDW_MAX_BYTES", 1_048_576).clamp(1, 128 * 1024 * 1024);
    let mut bytes = Vec::new();
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    file.take(cap as u64 + 1).read_to_end(&mut bytes)?;
    let clipped = bytes.len() > cap;
    bytes.truncate(cap);
    if clipped
        && let Err(e) = std::str::from_utf8(&bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to())
    }
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok((text, clipped))
}
pub fn dark() -> bool {
    for name in ["MDW_THEME", "TERM_APPEARANCE"] {
        match env::var(name).as_deref() {
            Ok("dark") => return true,
            Ok("light") => return false,
            _ => {}
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME") {
            for path in [
                "Library/Application Support/com.mitchellh.ghostty/config",
                ".config/ghostty/config",
            ] {
                let Ok(text) = fs::read_to_string(Path::new(&home).join(path)) else {
                    continue;
                };
                if let Some(theme) = text
                    .lines()
                    .rev()
                    .filter_map(|s| s.split_once('='))
                    .find(|(k, _)| k.trim() == "theme")
                    .map(|(_, v)| v.trim().to_ascii_lowercase())
                {
                    if theme.contains("light:") || theme.contains("dark:") {
                        break;
                    }
                    return !["light", "day", "dawn"].iter().any(|t| theme.contains(t));
                }
            }
        }
        mac_dark()
    }
    #[cfg(not(target_os = "macos"))]
    {
        !matches!(
            env::var("COLORFGBG")
                .ok()
                .and_then(|s| s.rsplit(';').next()?.parse::<u8>().ok()),
            Some(7 | 15)
        )
    }
}
#[cfg(target_os = "macos")]
fn mac_dark() -> bool {
    // Same preference as defaults read -g AppleInterfaceStyle, without
    // launching a shell and three utility processes on every rebuild.
    use std::ffi::{c_char, c_void};
    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: Ref, ptr: *const c_char, encoding: u32) -> Ref;
        fn CFPreferencesCopyAppValue(key: Ref, app: Ref) -> Ref;
        fn CFEqual(a: Ref, b: Ref) -> u8;
        fn CFRelease(obj: Ref);
        static kCFPreferencesCurrentApplication: Ref;
    }
    // SAFETY: C literals are static UTF-8. Release only create/copy results.
    unsafe {
        let key = CFStringCreateWithCString(
            std::ptr::null(),
            c"AppleInterfaceStyle".as_ptr(),
            0x08000100,
        );
        let dark = CFStringCreateWithCString(std::ptr::null(), c"Dark".as_ptr(), 0x08000100);
        if key.is_null() || dark.is_null() {
            return false;
        }
        let value = CFPreferencesCopyAppValue(key, kCFPreferencesCurrentApplication);
        let is_dark = !value.is_null() && CFEqual(value, dark) != 0;
        if !value.is_null() {
            CFRelease(value)
        }
        CFRelease(key);
        CFRelease(dark);
        is_dark
    }
}

#[derive(Default)]
pub struct Terminal {
    active: bool,
}
impl Terminal {
    pub fn enter() -> io::Result<Self> {
        let mut t = Self::default();
        t.resume()?;
        Ok(t)
    }
    pub fn resume(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        self.active = true;
        write_screen(
            "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1049h\x1b[?25l\x1b[?1007h\x1b[?1004h\x1b[?2004h\x1b[2J\x1b[H",
        )
    }
    pub fn drain(&mut self) {
        while let Ok(true) = event::poll(Duration::ZERO) {
            if event::read().is_err() {
                break;
            }
        }
        // SAFETY: flush input only on our own terminal at an editor boundary.
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
        }
    }
    pub fn leave(&mut self) {
        if self.active {
            self.active = false;
            let _ = write_screen(
                "\x1b[?2026l\x1b[0m\x1b[?1000l\x1b[?1003l\x1b[?1002l\x1b[?1006l\x1b[?2004l\x1b[?1004l\x1b[?1007l\x1b[?25h\x1b[?1049l\x1b]0;\x07",
            );
            let _ = terminal::disable_raw_mode();
        }
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.leave()
    }
}
pub fn write_screen(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[derive(Clone)]
pub struct Wake(Arc<UnixStream>);
impl Wake {
    pub fn ring(&self) {
        let _ = (&*self.0).write(&[1]);
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stamp(u64, u64, i64, i64);
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(path).ok()?;
    Some(Stamp(m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}
struct WatchedFile {
    watch: Option<Watch>,
    path: PathBuf,
    last: Option<Stamp>,
}
impl WatchedFile {
    fn new(path: &Path, wake: &Wake) -> Self {
        Self {
            watch: Watch::new(path, wake.clone()).ok(),
            last: stamp(path),
            path: path.to_owned(),
        }
    }
    fn drain(&mut self) -> (bool, bool) {
        self.watch.as_mut().map_or((false, false), Watch::drain)
    }
    fn update(&mut self, wake: &Wake) -> bool {
        let current = stamp(&self.path);
        let changed = current != self.last;
        if current.as_ref().map(|s| s.0) != self.last.as_ref().map(|s| s.0) {
            if let Some(w) = &mut self.watch {
                w.rearm(&self.path)
            } else if current.is_some() {
                self.watch = Watch::new(&self.path, wake.clone()).ok()
            }
        }
        self.last = current;
        changed
    }
    fn fd(&self) -> i32 {
        self.watch.as_ref().map_or(-1, Watch::fd)
    }
}
pub struct Events {
    socket: UnixStream,
    pub wake: Wake,
    file: WatchedFile,
    exit: Arc<AtomicBool>,
    next_stat: Instant,
    pub interactive: bool,
    signals: Vec<signal_hook::SigId>,
}
impl Events {
    pub fn new(path: &Path, interactive: bool) -> io::Result<Self> {
        let (socket, sender) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        sender.set_nonblocking(true)?;
        let exit = Arc::new(AtomicBool::new(false));
        let mut signals = Vec::new();
        for sig in [SIGTERM, SIGHUP, SIGINT] {
            if sig == SIGINT && interactive {
                signals.push(flag::register(sig, Arc::new(AtomicBool::new(false)))?);
                continue;
            }
            signals.push(flag::register(sig, exit.clone())?);
            signals.push(pipe::register(sig, sender.try_clone()?)?);
        }
        if interactive {
            signals.push(pipe::register(SIGWINCH, sender.try_clone()?)?)
        }
        let wake = Wake(Arc::new(sender));
        let file = WatchedFile::new(path, &wake);
        Ok(Self {
            socket,
            wake,
            file,
            exit,
            next_stat: Instant::now() + Duration::from_secs(1),
            interactive,
            signals,
        })
    }
    pub fn changed(&mut self) -> bool {
        let (event, direct) = self.file.drain();
        if !event && Instant::now() < self.next_stat {
            return false;
        }
        let changed = self.file.update(&self.wake);
        self.next_stat = Instant::now()
            + if self.file.watch.is_some() && self.file.last.is_some() {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(350)
            };
        changed || direct
    }
    pub fn quit(&self) -> bool {
        self.exit.load(Ordering::Relaxed)
    }
    pub fn wait(&mut self, due: Instant) -> io::Result<()> {
        if self.interactive && event::poll(Duration::ZERO)? {
            return Ok(());
        }
        let ms = due
            .min(self.next_stat)
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(3000) as i32;
        let mut fds = [
            libc::pollfd {
                fd: self.socket.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if self.interactive {
                    libc::STDIN_FILENO
                } else {
                    -1
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.file.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: all descriptors remain alive and the length matches the array.
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms.max(1)) };
        if result < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
        if fds[1].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            self.exit.store(true, Ordering::Relaxed)
        }
        if fds[0].revents != 0 {
            let _ = self.socket.read(&mut [0u8; 256]);
        }
        Ok(())
    }
}
impl Drop for Events {
    fn drop(&mut self) {
        for id in self.signals.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

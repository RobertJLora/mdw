//! Watch both the file and its containing directory. Some editors rename a
//! new inode over the original. Reattach to the new inode before reading it.
#[cfg(target_os = "macos")]
mod mac {
    use crate::runtime::Wake;
    use std::{
        ffi::CString,
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::Path,
        ptr,
    };

    pub struct Watch {
        queue: OwnedFd,
        _directory: OwnedFd,
        file: Option<OwnedFd>,
    }
    impl Watch {
        fn add(queue: &OwnedFd, path: &Path) -> io::Result<OwnedFd> {
            let path = CString::new(path.as_os_str().as_bytes())?;
            // SAFETY: NUL-terminated storage lives through open. A successful
            // open returns a new descriptor transferred to OwnedFd exactly once.
            let file = unsafe {
                let fd = libc::open(path.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                OwnedFd::from_raw_fd(fd)
            };
            let change = libc::kevent {
                ident: file.as_raw_fd() as _,
                filter: libc::EVFILT_VNODE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: libc::NOTE_WRITE
                    | libc::NOTE_RENAME
                    | libc::NOTE_DELETE
                    | libc::NOTE_EXTEND
                    | libc::NOTE_ATTRIB
                    | libc::NOTE_REVOKE,
                data: 0,
                udata: ptr::null_mut(),
            };
            // SAFETY: one change, no event buffer, both fds remain owned.
            if unsafe {
                libc::kevent(
                    queue.as_raw_fd(),
                    &change,
                    1,
                    ptr::null_mut(),
                    0,
                    ptr::null(),
                )
            } < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(file)
        }
        pub fn new(path: &Path, _wake: Wake) -> io::Result<Self> {
            // SAFETY: kqueue returns a new fd, never inherited by a child.
            let queue = unsafe {
                let fd = libc::kqueue();
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let owned = OwnedFd::from_raw_fd(fd);
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                owned
            };
            let directory = Self::add(&queue, path.parent().unwrap_or(Path::new(".")))?;
            let file = Some(Self::add(&queue, path)?);
            Ok(Self {
                queue,
                _directory: directory,
                file,
            })
        }
        pub fn fd(&self) -> i32 {
            self.queue.as_raw_fd()
        }
        pub fn rearm(&mut self, path: &Path) {
            self.file = Self::add(&self.queue, path).ok()
        }
        pub fn drain(&mut self) -> (bool, bool) {
            let mut events = [std::mem::MaybeUninit::<libc::kevent>::uninit(); 4];
            let timeout = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: read only the entries initialized by kevent, never more
            // than the capacity. No user-data pointers are dereferenced.
            let n = unsafe {
                libc::kevent(
                    self.fd(),
                    ptr::null(),
                    0,
                    events.as_mut_ptr().cast(),
                    events.len() as _,
                    &timeout,
                )
            };
            let mut file_event = false;
            for ev in events.iter().take(n.max(0) as usize) {
                let event = unsafe { ev.assume_init() };
                file_event |= self
                    .file
                    .as_ref()
                    .is_some_and(|f| f.as_raw_fd() == event.ident as i32);
            }
            (n > 0, file_event)
        }
    }
}
#[cfg(target_os = "macos")]
pub use mac::Watch;

#[cfg(not(target_os = "macos"))]
mod other {
    use crate::runtime::Wake;
    use notify::{RecommendedWatcher, RecursiveMode, Watcher};
    use std::{
        io,
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    pub struct Watch {
        _watch: RecommendedWatcher,
        touched: Arc<AtomicBool>,
    }
    impl Watch {
        pub fn new(path: &Path, bell: Wake) -> io::Result<Self> {
            let touched = Arc::new(AtomicBool::new(false));
            let flag = touched.clone();
            let file = path.to_owned();
            let mut watch =
                notify::recommended_watcher(move |msg: notify::Result<notify::Event>| {
                    if let Ok(e) = msg
                        && (e.kind.is_access() || !e.paths.iter().any(|p| p == &file))
                    {
                        return;
                    }
                    if !flag.swap(true, Ordering::Relaxed) {
                        bell.ring()
                    }
                })
                .map_err(io::Error::other)?;
            watch
                .watch(
                    path.parent().unwrap_or(Path::new(".")),
                    RecursiveMode::NonRecursive,
                )
                .map_err(io::Error::other)?;
            Ok(Self {
                _watch: watch,
                touched,
            })
        }
        pub fn fd(&self) -> i32 {
            -1
        }
        pub fn rearm(&mut self, _: &Path) {}
        pub fn drain(&mut self) -> (bool, bool) {
            let b = self.touched.swap(false, Ordering::Relaxed);
            (b, b)
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub use other::Watch;

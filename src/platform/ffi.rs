//! Calls into libc, each behind a safe wrapper. std links libc, so these
//! symbols resolve without a link attribute; only the calls the app makes are
//! declared.
//!
//! - fd passing on the Wayland socket: sendmsg and recvmsg with SCM_RIGHTS
//!   ancillary data, which carries a keymap or a clipboard pipe in and a shm
//!   pool or a pipe out.
//! - Waiting: poll over several fds (PollSet), and an eventfd a worker thread
//!   signals to wake the event loop.
//! - Pipes and plain reads and writes, for clipboard transfers.
//! - Memory: a memfd for a shm buffer and its shared mapping, and a read-only
//!   copy of a file the compositor sends (the keymap).
//! - Local wall-clock time.
//!
//! The struct mirrors (msghdr, iovec, cmsghdr, pollfd, tm) follow the Linux
//! LP64 ABI, which is the only target.

use core::ffi::{c_char, c_int, c_long, c_short, c_uint, c_ulong, c_void};
use core::mem;
use core::ptr::NonNull;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant, SystemTime};

use crate::platform::error::{Error, Result};

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
compile_error!("the libc mirrors in platform::ffi follow the 64-bit Linux ABI");

const PROT_READ: c_int = 0x1;
const PROT_WRITE: c_int = 0x2;
const MAP_SHARED: c_int = 0x1;
const MAP_PRIVATE: c_int = 0x2;
/// mmap's failure value, (void *) -1.
const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

/// lseek whence: from the end of the file, so seeking 0 yields its size.
const SEEK_END: c_int = 2;

const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;
const MSG_NOSIGNAL: c_int = 0x4000;
/// Send without waiting for room.
const MSG_DONTWAIT: c_int = 0x40;
const MSG_CMSG_CLOEXEC: c_int = 0x4000_0000;
/// Set by recvmsg when the control buffer could not hold all the ancillary
/// data, so some passed fds were dropped.
const MSG_CTRUNC: c_int = 0x8;

const O_CLOEXEC: c_int = 0x8_0000;
const O_NONBLOCK: c_int = 0x800;
/// eventfd's flags are the same bits as O_CLOEXEC and O_NONBLOCK.
const EFD_CLOEXEC: c_int = O_CLOEXEC;
const EFD_NONBLOCK: c_int = O_NONBLOCK;
const MFD_CLOEXEC: c_uint = 0x1;
const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;

const EINTR: c_int = 4;
/// Would block; EWOULDBLOCK is the same value on Linux.
const EAGAIN: c_int = 11;

#[repr(C)]
struct IoVec {
    iov_base: *mut c_void,
    iov_len: usize,
}

#[repr(C)]
struct MsgHdr {
    msg_name: *mut c_void,
    msg_namelen: c_uint,
    // repr(C) pads 4 bytes here to align the pointer below, as C does.
    msg_iov: *mut IoVec,
    msg_iovlen: usize,
    msg_control: *mut c_void,
    msg_controllen: usize,
    msg_flags: c_int,
}

#[repr(C)]
struct CmsgHdr {
    cmsg_len: usize,
    cmsg_level: c_int,
    cmsg_type: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

/// struct tm in the glibc layout. Only the date and time fields are read; the
/// rest size the struct, since localtime_r writes all of it.
#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

unsafe extern "C" {
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn sendmsg(sockfd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
    fn recvmsg(sockfd: c_int, msg: *mut MsgHdr, flags: c_int) -> isize;
    #[link_name = "eventfd"]
    fn eventfd_raw(initval: c_uint, flags: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
}

/// The calling thread's errno from the last failed call.
fn errno() -> c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn failed(what: &str) -> Error {
    Error::msg(format!("{what} failed: errno {}", errno()))
}

// Data to read, room to write, and the error and hang-up conditions. The last
// two make the following read or write return at once with the error or end of
// file, so a waiter treats them as ready.
const POLLIN: c_short = 0x0001;
const POLLOUT: c_short = 0x0004;
const POLLERR: c_short = 0x0008;
const POLLHUP: c_short = 0x0010;

/// A set of fds to wait on together. The event loop rebuilds it each pass
/// (clear keeps the capacity, so an idle wait allocates nothing) and asks
/// afterwards which slots woke it. Polling an fd does no I/O on it, so the set
/// holds plain fd numbers.
#[derive(Default)]
pub struct PollSet {
    fds: Vec<PollFd>,
}

impl PollSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop every registered fd, keeping the capacity.
    pub fn clear(&mut self) {
        self.fds.clear();
    }

    /// Register fd for reading, returning the slot readable answers for.
    pub fn add(&mut self, fd: RawFd) -> usize {
        self.push(fd, POLLIN)
    }

    /// Register fd for reading and for room to write, returning the slot
    /// readable and writable answer for.
    pub fn add_writable(&mut self, fd: RawFd) -> usize {
        self.push(fd, POLLIN | POLLOUT)
    }

    fn push(&mut self, fd: RawFd, events: c_short) -> usize {
        self.fds.push(PollFd {
            fd,
            events,
            revents: 0,
        });
        self.fds.len() - 1
    }

    /// Wait until a registered fd is ready or timeout passes. None, or a
    /// timeout past what the clock can hold, waits indefinitely. A signal
    /// resumes the wait for what is left of the timeout.
    pub fn wait(&mut self, timeout: Option<Duration>) -> Result<()> {
        let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
        for slot in &mut self.fds {
            slot.revents = 0;
        }
        loop {
            let ms = match deadline {
                None => -1,
                Some(deadline) => poll_ms(deadline.saturating_duration_since(Instant::now())),
            };
            // SAFETY: fds holds len initialized entries and is exclusively
            // borrowed for the call, which writes only their revents.
            let n = unsafe { poll(self.fds.as_mut_ptr(), self.fds.len() as c_ulong, ms) };
            if n >= 0 {
                return Ok(());
            }
            if errno() != EINTR {
                return Err(failed("poll"));
            }
        }
    }

    /// Whether slot woke the last wait with something to read. A hang-up or an
    /// error counts: the read that follows reports it.
    pub fn readable(&self, slot: usize) -> bool {
        self.fds
            .get(slot)
            .is_some_and(|p| p.revents & (POLLIN | POLLHUP | POLLERR) != 0)
    }

    /// Whether slot, registered with add_writable, woke the last wait with
    /// room to write.
    pub fn writable(&self, slot: usize) -> bool {
        self.fds.get(slot).is_some_and(|p| p.revents & POLLOUT != 0)
    }
}

/// A poll timeout in milliseconds, rounded up so the wait never ends early,
/// and clamped so a long duration cannot wrap the c_int.
fn poll_ms(timeout: Duration) -> c_int {
    timeout
        .as_nanos()
        .div_ceil(1_000_000)
        .min(c_int::MAX as u128) as c_int
}

/// Wait until fd is ready for events or deadline passes (None waits
/// indefinitely); whether it is. A hang-up or an error counts as ready, so the
/// caller's next read or write sees it. A signal restarts the poll with the
/// time that is left.
fn wait_for(fd: BorrowedFd<'_>, events: c_short, deadline: Option<Instant>) -> bool {
    loop {
        let ms = match deadline {
            None => -1,
            Some(deadline) => poll_ms(deadline.saturating_duration_since(Instant::now())),
        };
        let mut pfd = PollFd {
            fd: fd.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: one live PollFd; poll reads events and writes revents only.
        let n = unsafe { poll(&mut pfd, 1, ms) };
        if n > 0 {
            return pfd.revents & (events | POLLERR | POLLHUP) != 0;
        }
        if n == 0 || errno() != EINTR {
            return false;
        }
    }
}

/// Create a close-on-exec, non-blocking eventfd: a counter another thread
/// bumps with event_signal, which makes a poll on it fire.
pub fn eventfd() -> Result<OwnedFd> {
    // SAFETY: the call takes no pointers; a negative return is checked below.
    let fd = unsafe { eventfd_raw(0, EFD_CLOEXEC | EFD_NONBLOCK) };
    if fd < 0 {
        return Err(failed("eventfd"));
    }
    // SAFETY: the fd is fresh and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Bump an eventfd's counter, waking whoever polls it. Safe from any thread.
/// A full counter (2^64 - 1 signals with no drain) is the only failure, and the
/// poll fires anyway then.
pub fn event_signal(fd: BorrowedFd<'_>) {
    let one: u64 = 1;
    // SAFETY: an 8-byte write from a live local, the width an eventfd takes.
    unsafe {
        write(fd.as_raw_fd(), (&raw const one).cast::<c_void>(), 8);
    }
}

/// Reset an eventfd's counter, so a poll on it does not fire again for
/// signals already handled. A zero counter answers EAGAIN, which is not an
/// error here.
pub fn event_drain(fd: BorrowedFd<'_>) {
    let mut count = 0u64;
    // SAFETY: an 8-byte read into a live local, the eventfd's own width.
    unsafe {
        read(fd.as_raw_fd(), (&raw mut count).cast::<c_void>(), 8);
    }
}

/// Make reads and writes on fd return at once when they would block. The flag
/// belongs to the open file, so every fd sharing it is affected.
pub fn set_nonblocking(fd: BorrowedFd<'_>) -> Result<()> {
    // SAFETY: F_GETFL takes no third argument and only reads the fd's flags.
    let flags = unsafe { fcntl(fd.as_raw_fd(), F_GETFL) };
    if flags < 0 {
        return Err(failed("fcntl(F_GETFL)"));
    }
    // SAFETY: F_SETFL takes the new flag word as an int.
    if unsafe { fcntl(fd.as_raw_fd(), F_SETFL, flags | O_NONBLOCK) } < 0 {
        return Err(failed("fcntl(F_SETFL)"));
    }
    Ok(())
}

/// One read of fd into buf, restarted when a signal interrupts it: the byte
/// count, 0 at end of file, or None when fd is non-blocking and has nothing
/// queued.
pub fn read_once(fd: BorrowedFd<'_>, buf: &mut [u8]) -> Result<Option<usize>> {
    loop {
        // SAFETY: buf is a live writable slice of buf.len() bytes.
        let n = unsafe { read(fd.as_raw_fd(), buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
        if let Ok(n) = usize::try_from(n) {
            return Ok(Some(n));
        }
        match errno() {
            EINTR => continue,
            EAGAIN => return Ok(None),
            e => return Err(Error::msg(format!("read failed: errno {e}"))),
        }
    }
}

/// Write what fd takes right now, returning how many bytes it took: 0 when a
/// non-blocking fd is full. A signal interrupting the write retries it.
pub fn write_some(fd: BorrowedFd<'_>, bytes: &[u8]) -> Result<usize> {
    loop {
        // SAFETY: bytes is a live slice; write reads at most its len.
        let n = unsafe { write(fd.as_raw_fd(), bytes.as_ptr().cast::<c_void>(), bytes.len()) };
        if let Ok(n) = usize::try_from(n) {
            return Ok(n);
        }
        match errno() {
            EINTR => continue,
            EAGAIN => return Ok(0),
            e => return Err(Error::msg(format!("write failed: errno {e}"))),
        }
    }
}

/// Write every byte to fd, waiting as long as it takes. Short writes and
/// signals are retried, and a non-blocking fd that is full is waited on, since
/// the flag belongs to whoever created the pipe. A reader that closed its end
/// ends the write with an error (EPIPE: Rust ignores SIGPIPE).
pub fn write_all(fd: BorrowedFd<'_>, bytes: &[u8]) -> Result<()> {
    let mut rest = bytes;
    while !rest.is_empty() {
        let n = write_some(fd, rest)?;
        if n == 0 {
            wait_for(fd, POLLOUT, None);
            continue;
        }
        rest = rest.get(n..).unwrap_or_default();
    }
    Ok(())
}

/// A local date and time as written: a full year, and months and days counted
/// from 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LocalTime {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// 0 to 23.
    pub hour: u32,
    /// 0 to 59.
    pub minute: u32,
    /// 0 to 60, where 60 is a leap second.
    pub second: u32,
}

/// The local wall-clock time now, for naming files. The zone and its
/// daylight rules come from the system (TZ, else /etc/localtime).
pub fn local_now() -> Result<LocalTime> {
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| Error::msg("the clock is before 1970"))?;
    let seconds =
        i64::try_from(since.as_secs()).map_err(|_| Error::msg("the clock is out of range"))?;
    local_time(seconds).ok_or_else(|| Error::msg("the local time is out of range"))
}

/// The local wall-clock time of a Unix timestamp. None when the conversion
/// fails, which it does not for a plausible timestamp.
fn local_time(unix_seconds: i64) -> Option<LocalTime> {
    let mut tm = mem::MaybeUninit::<Tm>::uninit();
    // SAFETY: localtime_r reads the timestamp and fills the caller's struct
    // tm, returning null on failure. On success the struct is initialized, so
    // reading it is defined.
    let tm = unsafe {
        if localtime_r(&unix_seconds, tm.as_mut_ptr()).is_null() {
            return None;
        }
        tm.assume_init()
    };
    // C counts years from 1900 and months from 0.
    Some(LocalTime {
        year: tm.tm_year.checked_add(1900)?,
        month: u32::try_from(tm.tm_mon.checked_add(1)?).ok()?,
        day: u32::try_from(tm.tm_mday).ok()?,
        hour: u32::try_from(tm.tm_hour).ok()?,
        minute: u32::try_from(tm.tm_min).ok()?,
        second: u32::try_from(tm.tm_sec).ok()?,
    })
}

/// Create an anonymous, close-on-exec memory file of len bytes, for a shm
/// buffer the compositor maps too.
pub fn memfd(len: usize) -> Result<OwnedFd> {
    let size = i64::try_from(len).map_err(|_| Error::msg("memfd size out of range"))?;
    // SAFETY: the name is a NUL-terminated literal the call only reads.
    let raw = unsafe { memfd_create(c"bnkscreenshot".as_ptr(), MFD_CLOEXEC) };
    if raw < 0 {
        return Err(failed("memfd_create"));
    }
    // SAFETY: raw is fresh from memfd_create and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: fd is open; ftruncate only sizes the file.
    if unsafe { ftruncate(fd.as_raw_fd(), size) } < 0 {
        return Err(failed("ftruncate"));
    }
    Ok(fd)
}

/// A shared, writable mapping of the start of a file, seen as 32-bit words and
/// unmapped on drop. The mapping holds its own reference to the file, so it
/// stays valid after every fd to the file is closed.
///
/// Another process mapping the same file (the compositor) sees every write and
/// may write too. The protocol decides who touches the pixels when: the
/// compositor writes a capture buffer only until it reports ready, and reads an
/// overlay buffer only until it releases it.
pub struct SharedMapping {
    ptr: NonNull<u32>,
    /// The mapped length in bytes, a nonzero multiple of 4.
    len: usize,
}

impl SharedMapping {
    /// Map the first len bytes of fd. len must be a nonzero multiple of 4 that
    /// the file holds: mapping past the end of a file succeeds, and touching a
    /// page beyond it raises SIGBUS.
    pub fn new(fd: BorrowedFd<'_>, len: usize) -> Result<Self> {
        if len == 0 || !len.is_multiple_of(4) {
            return Err(Error::msg(format!(
                "a shared mapping of {len} bytes is not whole 32-bit words"
            )));
        }
        let size = file_size(fd)?;
        if len as u64 > size {
            return Err(Error::msg(format!(
                "a shared mapping of {len} bytes over a file of {size}"
            )));
        }
        // SAFETY: a fresh mapping at an address the kernel picks, of bytes the
        // file holds (checked above); failure is checked below.
        let p = unsafe {
            mmap(
                core::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if p == MAP_FAILED {
            return Err(failed("mmap"));
        }
        // A mapping is page-aligned, so it is aligned for u32.
        let ptr = NonNull::new(p.cast::<u32>()).ok_or_else(|| Error::msg("mmap returned null"))?;
        Ok(Self { ptr, len })
    }

    pub fn words(&self) -> &[u32] {
        // SAFETY: ptr maps len bytes, len / 4 aligned words, readable for the
        // life of self; the shared borrow of self bounds the slice.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len / 4) }
    }

    pub fn words_mut(&mut self) -> &mut [u32] {
        // SAFETY: as words, and writable; the exclusive borrow of self makes
        // this the only slice over the mapping in this process.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len / 4) }
    }
}

impl Drop for SharedMapping {
    fn drop(&mut self) {
        // SAFETY: ptr and len describe this mapping, which no borrow outlives
        // and nothing uses after this.
        unsafe {
            munmap(self.ptr.as_ptr().cast::<c_void>(), self.len);
        }
    }
}

/// Copy the first len bytes of a file the compositor sent (the keymap) into an
/// owned Vec, through a private read-only mapping released before returning.
///
/// len is the sender's claim about a file this process did not create. A claim
/// past the end would map fine and raise SIGBUS on the first read beyond the
/// file, so it is checked against the file first.
pub fn read_mapped(fd: BorrowedFd<'_>, len: usize) -> Result<Vec<u8>> {
    let size = file_size(fd)?;
    if len as u64 > size {
        return Err(Error::msg(format!(
            "sender claimed {len} bytes over an fd holding {size}"
        )));
    }
    if len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: a fresh private read-only mapping at an address the kernel
    // picks, of bytes the file holds; failure is checked below.
    let p = unsafe {
        mmap(
            core::ptr::null_mut(),
            len,
            PROT_READ,
            MAP_PRIVATE,
            fd.as_raw_fd(),
            0,
        )
    };
    if p == MAP_FAILED {
        return Err(failed("mmap"));
    }
    // SAFETY: p maps len readable bytes; the slice is copied out before the
    // mapping is released, and the pointer is not used after.
    let bytes = unsafe { core::slice::from_raw_parts(p.cast::<u8>(), len) }.to_vec();
    // SAFETY: p and len describe the mapping made above.
    unsafe {
        munmap(p, len);
    }
    Ok(bytes)
}

/// The size of the file behind fd, by seeking to its end. The files this
/// reads (memfds, a keymap) are seekable, and every mapping names its offset,
/// so the moved file offset is never used.
fn file_size(fd: BorrowedFd<'_>) -> Result<u64> {
    // SAFETY: lseek takes ints and touches no memory.
    let end = unsafe { lseek(fd.as_raw_fd(), 0, SEEK_END) };
    u64::try_from(end).map_err(|_| failed("lseek"))
}

/// Room for the ancillary data of one message: far more than the one or two
/// fds a Wayland message carries.
const CMSG_CAP: usize = 256;

/// A control-message buffer, aligned so a cmsghdr can be written at its start.
#[repr(C, align(8))]
struct CmsgBuf([u8; CMSG_CAP]);

const fn cmsg_align(len: usize) -> usize {
    let a = mem::size_of::<usize>();
    (len + a - 1) & !(a - 1)
}

const fn cmsg_space(data_len: usize) -> usize {
    cmsg_align(mem::size_of::<CmsgHdr>()) + cmsg_align(data_len)
}

const fn cmsg_len(data_len: usize) -> usize {
    cmsg_align(mem::size_of::<CmsgHdr>()) + data_len
}

/// Send as much of bytes on sock as it takes without waiting, attaching fds as
/// SCM_RIGHTS ancillary data to the first byte: the count sent, or None when
/// the socket has no room. Fds need at least one byte to ride on.
pub fn send_some(
    sock: BorrowedFd<'_>,
    bytes: &[u8],
    fds: &[BorrowedFd<'_>],
) -> Result<Option<usize>> {
    if bytes.is_empty() && !fds.is_empty() {
        return Err(Error::msg("fds to send with no bytes to carry them"));
    }
    let data_len = mem::size_of_val(fds);
    if cmsg_space(data_len) > CMSG_CAP {
        return Err(Error::msg("too many fds for one control message"));
    }
    let iov = IoVec {
        iov_base: bytes.as_ptr().cast_mut().cast::<c_void>(),
        iov_len: bytes.len(),
    };
    let mut cbuf = CmsgBuf([0; CMSG_CAP]);
    let (control, controllen) = if fds.is_empty() {
        (core::ptr::null_mut(), 0)
    } else {
        let hdr = CmsgHdr {
            cmsg_len: cmsg_len(data_len),
            cmsg_level: SOL_SOCKET,
            cmsg_type: SCM_RIGHTS,
        };
        let base = cbuf.0.as_mut_ptr();
        // SAFETY: cbuf is 8-aligned and holds the header plus every fd
        // (checked against CMSG_CAP above); each write lands inside it.
        unsafe {
            core::ptr::write(base.cast::<CmsgHdr>(), hdr);
            let data = base.add(cmsg_align(mem::size_of::<CmsgHdr>()));
            for (i, fd) in fds.iter().enumerate() {
                core::ptr::write_unaligned(
                    data.add(i * mem::size_of::<RawFd>()).cast::<RawFd>(),
                    fd.as_raw_fd(),
                );
            }
        }
        (base.cast::<c_void>(), cmsg_space(data_len))
    };
    let msg = MsgHdr {
        msg_name: core::ptr::null_mut(),
        msg_namelen: 0,
        msg_iov: (&raw const iov).cast_mut(),
        msg_iovlen: 1,
        msg_control: control,
        msg_controllen: controllen,
        msg_flags: 0,
    };
    loop {
        // SAFETY: msg is fully initialized, and its iov and control buffers
        // outlive the call, which only reads them.
        let n = unsafe { sendmsg(sock.as_raw_fd(), &msg, MSG_NOSIGNAL | MSG_DONTWAIT) };
        if let Ok(n) = usize::try_from(n) {
            return Ok(Some(n));
        }
        match errno() {
            EINTR => continue,
            EAGAIN => return Ok(None),
            e => return Err(Error::msg(format!("sendmsg failed: errno {e}"))),
        }
    }
}

/// Receive into buf, appending any fds carried as SCM_RIGHTS ancillary data to
/// out. Some(n) data bytes (0 means the peer closed), or None when the
/// socket's read timeout passed with nothing to read.
pub fn recv_with_fds(
    sock: BorrowedFd<'_>,
    buf: &mut [u8],
    out: &mut Vec<OwnedFd>,
) -> Result<Option<usize>> {
    loop {
        let iov = IoVec {
            iov_base: buf.as_mut_ptr().cast::<c_void>(),
            iov_len: buf.len(),
        };
        let mut cbuf = CmsgBuf([0; CMSG_CAP]);
        let mut msg = MsgHdr {
            msg_name: core::ptr::null_mut(),
            msg_namelen: 0,
            msg_iov: (&raw const iov).cast_mut(),
            msg_iovlen: 1,
            msg_control: cbuf.0.as_mut_ptr().cast::<c_void>(),
            msg_controllen: CMSG_CAP,
            msg_flags: 0,
        };
        // SAFETY: msg is initialized with live iov and control buffers;
        // recvmsg fills them and updates msg_controllen and msg_flags.
        let n = unsafe { recvmsg(sock.as_raw_fd(), &mut msg, MSG_CMSG_CLOEXEC) };
        let Ok(n) = usize::try_from(n) else {
            match errno() {
                EINTR => continue,
                EAGAIN => return Ok(None),
                e => return Err(Error::msg(format!("recvmsg failed: errno {e}"))),
            }
        };
        // Owned before anything is checked, so a refused message still closes
        // the fds that did arrive.
        parse_cmsgs(&cbuf, msg.msg_controllen.min(CMSG_CAP), out);
        if msg.msg_flags & MSG_CTRUNC != 0 {
            return Err(Error::msg(
                "recvmsg truncated ancillary data (too many fds)",
            ));
        }
        return Ok(Some(n));
    }
}

/// Collect every fd from the SCM_RIGHTS messages in the first controllen
/// bytes of cbuf.
fn parse_cmsgs(cbuf: &CmsgBuf, controllen: usize, out: &mut Vec<OwnedFd>) {
    let hdr_size = mem::size_of::<CmsgHdr>();
    let base = cbuf.0.as_ptr();
    let mut off = 0usize;
    while off + hdr_size <= controllen {
        // SAFETY: off + hdr_size is within the control buffer (controllen is
        // at most CMSG_CAP); the read is unaligned-safe.
        let hdr: CmsgHdr = unsafe { core::ptr::read_unaligned(base.add(off).cast::<CmsgHdr>()) };
        let len = hdr.cmsg_len;
        if len < hdr_size || len > controllen - off {
            break;
        }
        if hdr.cmsg_level == SOL_SOCKET && hdr.cmsg_type == SCM_RIGHTS {
            let data_off = off + cmsg_align(hdr_size);
            let count = len.saturating_sub(cmsg_align(hdr_size)) / mem::size_of::<RawFd>();
            for i in 0..count {
                // SAFETY: the fd lies within this message's data, which lies
                // within controllen (checked above).
                let fd = unsafe {
                    core::ptr::read_unaligned(
                        base.add(data_off + i * mem::size_of::<RawFd>())
                            .cast::<RawFd>(),
                    )
                };
                // SAFETY: the kernel installed this fd for this process with
                // SCM_RIGHTS, and nothing else owns it.
                out.push(unsafe { OwnedFd::from_raw_fd(fd) });
            }
        }
        let advance = cmsg_align(len);
        if advance == 0 {
            break;
        }
        off += advance;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, Write};
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    use crate::platform::ffi::*;

    /// A pipe as (read end, write end).
    fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
        let (read, write) = std::io::pipe()?;
        Ok((read.into(), write.into()))
    }

    #[test]
    fn struct_mirrors_match_the_c_abi() {
        // sizeof on x86_64 and aarch64 Linux, from a C compiler.
        assert_eq!(mem::size_of::<IoVec>(), 16);
        assert_eq!(mem::size_of::<MsgHdr>(), 56);
        assert_eq!(mem::offset_of!(MsgHdr, msg_iov), 16);
        assert_eq!(mem::offset_of!(MsgHdr, msg_flags), 48);
        assert_eq!(mem::size_of::<CmsgHdr>(), 16);
        assert_eq!(mem::size_of::<PollFd>(), 8);
        assert_eq!(mem::size_of::<Tm>(), 56);
        assert_eq!(mem::offset_of!(Tm, tm_gmtoff), 40);
        assert_eq!(mem::size_of::<CmsgBuf>(), CMSG_CAP);
        assert_eq!(mem::align_of::<CmsgBuf>(), 8);
    }

    #[test]
    fn cmsg_math_matches_one_fd() {
        // CMSG_LEN(4) and CMSG_SPACE(4) on a 64-bit ABI.
        assert_eq!(cmsg_align(mem::size_of::<CmsgHdr>()), 16);
        assert_eq!(cmsg_len(4), 20);
        assert_eq!(cmsg_space(4), 24);
    }

    #[test]
    fn an_fd_crosses_a_socket_with_its_bytes() {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let (read_end, write_end) = pipe().expect("a pipe");
        let sent = send_some(ours.as_fd(), b"hello", &[write_end.as_fd()]).expect("send");
        assert_eq!(sent, Some(5));
        drop(write_end);

        let mut buf = [0u8; 16];
        let mut fds = Vec::new();
        let n = recv_with_fds(theirs.as_fd(), &mut buf, &mut fds).expect("recv");
        assert_eq!(n, Some(5));
        assert_eq!(&buf[..5], b"hello");
        let [fd] = <[_; 1]>::try_from(fds).expect("one fd arrived");
        write_all(fd.as_fd(), b"through").expect("write through the received end");
        drop(fd);
        let mut text = String::new();
        std::fs::File::from(read_end)
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "through");
    }

    #[test]
    fn fds_without_bytes_are_refused() {
        let (ours, _theirs) = UnixStream::pair().expect("a socket pair");
        let (_read_end, write_end) = pipe().expect("a pipe");
        assert!(send_some(ours.as_fd(), b"", &[write_end.as_fd()]).is_err());
    }

    #[test]
    fn a_recv_with_a_timeout_and_nothing_sent_is_none() {
        let (ours, _theirs) = UnixStream::pair().expect("a socket pair");
        ours.set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let mut fds = Vec::new();
        assert_eq!(
            recv_with_fds(ours.as_fd(), &mut [0u8; 8], &mut fds).unwrap(),
            None
        );
    }

    #[test]
    fn a_socket_with_no_room_wakes_the_poll_once_its_peer_reads() {
        let (ours, mut theirs) = UnixStream::pair().expect("a socket pair");
        let chunk = [0u8; 4096];
        while send_some(ours.as_fd(), &chunk, &[])
            .expect("send")
            .is_some()
        {}
        let mut set = PollSet::new();
        let slot = set.add_writable(ours.as_raw_fd());
        set.wait(Some(Duration::from_millis(10))).expect("poll");
        assert!(!set.readable(slot) && !set.writable(slot), "no room yet");
        theirs.set_nonblocking(true).expect("non-blocking peer");
        let mut buf = [0u8; 65536];
        while theirs.read(&mut buf).is_ok_and(|n| n > 0) {}
        set.wait(Some(Duration::from_secs(5))).expect("poll");
        assert!(set.writable(slot), "room again once the peer read");
    }

    #[test]
    fn a_signal_makes_the_poll_return_and_a_drain_quiets_it() {
        let wake = eventfd().expect("eventfd");
        let signal = wake.try_clone().expect("a duplicate");
        let mut poll = PollSet::new();
        let slot = poll.add(wake.as_raw_fd());
        event_signal(signal.as_fd());
        event_signal(signal.as_fd());
        poll.wait(Some(Duration::from_secs(10))).expect("poll");
        assert!(poll.readable(slot), "a signal wakes the poll");
        event_drain(wake.as_fd());
        poll.wait(Some(Duration::ZERO)).expect("poll");
        assert!(!poll.readable(slot), "one drain clears every signal");
        event_drain(wake.as_fd());
        poll.wait(Some(Duration::ZERO)).expect("poll");
        assert!(!poll.readable(slot), "draining an empty count is harmless");
    }

    #[test]
    fn a_signal_from_another_thread_wakes_a_waiting_poll() {
        let wake = eventfd().expect("eventfd");
        let signal = wake.try_clone().expect("a duplicate");
        let mut poll = PollSet::new();
        let slot = poll.add(wake.as_raw_fd());
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            event_signal(signal.as_fd());
        });
        poll.wait(Some(Duration::from_secs(10))).expect("poll");
        assert!(poll.readable(slot));
        worker.join().unwrap();
    }

    #[test]
    fn poll_set_reports_write_readiness_only_when_asked() {
        let (ours, _theirs) = UnixStream::pair().expect("a socket pair");
        let mut poll = PollSet::new();
        let slot = poll.add(ours.as_raw_fd());
        poll.wait(Some(Duration::ZERO)).expect("poll");
        assert!(!poll.writable(slot), "room to write is not asked for");
        assert!(!poll.readable(slot));
        poll.clear();
        let slot = poll.add_writable(ours.as_raw_fd());
        poll.wait(Some(Duration::ZERO)).expect("poll");
        assert!(poll.writable(slot), "an empty socket has room");
    }

    #[test]
    fn a_timeout_past_the_clock_waits_for_the_fd() {
        let wake = eventfd().expect("eventfd");
        event_signal(wake.as_fd());
        let mut poll = PollSet::new();
        let slot = poll.add(wake.as_raw_fd());
        poll.wait(Some(Duration::MAX)).expect("poll");
        assert!(poll.readable(slot));
    }

    #[test]
    fn a_poll_does_not_wake_before_its_timeout() {
        let (read_end, _write_end) = pipe().expect("pipe");
        // Between two whole milliseconds, where a truncating conversion wakes
        // early.
        let timeout = Duration::from_micros(1500);
        let started = Instant::now();
        let mut set = PollSet::new();
        let slot = set.add(read_end.as_raw_fd());
        set.wait(Some(timeout)).expect("poll");
        assert!(!set.readable(slot), "nothing to read");
        assert!(
            started.elapsed() >= timeout,
            "woke after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_closed_writer_reads_as_end_of_file_and_wakes_the_poll() {
        let (read_end, write_end) = pipe().expect("pipe");
        set_nonblocking(read_end.as_fd()).expect("non-blocking");
        let mut buf = [0u8; 8];
        assert_eq!(read_once(read_end.as_fd(), &mut buf).unwrap(), None);
        write_all(write_end.as_fd(), b"abc").unwrap();
        assert_eq!(read_once(read_end.as_fd(), &mut buf).unwrap(), Some(3));
        drop(write_end);
        let mut set = PollSet::new();
        let slot = set.add(read_end.as_raw_fd());
        set.wait(Some(Duration::from_secs(5))).unwrap();
        assert!(set.readable(slot), "a hang-up counts as readable");
        assert_eq!(read_once(read_end.as_fd(), &mut buf).unwrap(), Some(0));
    }

    #[test]
    fn write_some_stops_at_a_full_pipe_and_write_all_waits_for_the_reader() {
        let (read_end, write_end) = pipe().expect("pipe");
        set_nonblocking(write_end.as_fd()).expect("non-blocking");
        let chunk = [7u8; 4096];
        let mut queued = 0;
        loop {
            let n = write_some(write_end.as_fd(), &chunk).unwrap();
            if n == 0 {
                break;
            }
            queued += n;
        }
        assert!(queued > 0, "an empty pipe takes something");

        // More than the pipe holds, through the non-blocking end: write_all
        // waits for the reader to make room.
        let payload: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            std::fs::File::from(read_end).read_to_end(&mut all).unwrap();
            all
        });
        write_all(write_end.as_fd(), &payload).expect("waits for room");
        drop(write_end);
        let all = reader.join().unwrap();
        assert_eq!(all.len(), queued + payload.len());
        assert!(all[queued..] == payload[..], "every byte, in order");
    }

    #[test]
    fn write_all_to_a_closed_reader_is_an_error() {
        let (read_end, write_end) = pipe().expect("pipe");
        drop(read_end);
        let err = write_all(write_end.as_fd(), b"lost").expect_err("EPIPE");
        assert!(err.to_string().contains("errno 32"), "{err}");
    }

    #[test]
    fn local_time_of_a_timestamp_has_fields_in_range() {
        // 2023-11-14 22:13:20 UTC, a day away from any month's end in any zone.
        let t = local_time(1_700_000_000).expect("a local time");
        assert_eq!((t.year, t.month), (2023, 11));
        assert!((13..=15).contains(&t.day), "{t:?}");
        assert!(t.hour < 24 && t.minute < 60 && t.second <= 60, "{t:?}");
    }

    fn seconds_of_day(t: &LocalTime) -> u32 {
        t.hour * 3600 + t.minute * 60 + t.second
    }

    #[test]
    fn now_has_every_field_in_range_and_agrees_with_a_second_call() {
        let first = local_now().expect("the local time");
        let second = local_now().expect("the local time");
        for t in [first, second] {
            assert!((2024..10_000).contains(&t.year), "{t:?}");
            assert!((1..=12).contains(&t.month), "{t:?}");
            assert!((1..=31).contains(&t.day), "{t:?}");
            assert!(t.hour < 24 && t.minute < 60 && t.second <= 60, "{t:?}");
        }
        // Within a second of each other: the same date and a second apart at
        // most, unless the first call was the last second of the day.
        let apart = seconds_of_day(&second).wrapping_sub(seconds_of_day(&first));
        let next_day =
            (second.year, second.month, second.day) != (first.year, first.month, first.day);
        assert!(
            (apart <= 1 && !next_day) || (next_day && seconds_of_day(&second) <= 1),
            "{first:?} then {second:?}"
        );
    }

    #[test]
    fn a_memfd_maps_shared_and_writes_reach_the_file() {
        let fd = memfd(4096).expect("memfd");
        let mut map = SharedMapping::new(fd.as_fd(), 4096).expect("map");
        assert_eq!(map.words().len(), 1024);
        assert!(map.words().iter().all(|&w| w == 0), "a new file is zeroed");
        map.words_mut()[0] = 0x0102_0304;
        map.words_mut()[1023] = 0xdead_beef;
        let mut file = std::fs::File::from(fd);
        let mut bytes = Vec::new();
        file.rewind().unwrap();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len(), 4096);
        assert_eq!(bytes[..4], 0x0102_0304u32.to_ne_bytes());
        assert_eq!(bytes[4092..], 0xdead_beefu32.to_ne_bytes());
    }

    #[test]
    fn a_mapping_outlives_its_fd() {
        let fd = memfd(64).expect("memfd");
        let mut map = SharedMapping::new(fd.as_fd(), 64).expect("map");
        drop(fd);
        map.words_mut()[15] = 42;
        assert_eq!(map.words()[15], 42);
    }

    #[test]
    fn a_mapping_refuses_lengths_the_file_cannot_back() {
        let fd = memfd(64).expect("memfd");
        assert!(SharedMapping::new(fd.as_fd(), 0).is_err(), "empty");
        assert!(
            SharedMapping::new(fd.as_fd(), 6).is_err(),
            "not whole words"
        );
        assert!(
            SharedMapping::new(fd.as_fd(), 4096).is_err(),
            "past the end of the file"
        );
    }

    /// The length handed to read_mapped is the compositor's claim about a file
    /// it owns. A claim past the end must be refused: mapping it succeeds, and
    /// reading past the end raises SIGBUS, which kills the process.
    #[test]
    fn read_mapped_refuses_a_length_past_the_end_of_the_file() {
        let fd = memfd(0).expect("memfd");
        let mut file = std::fs::File::from(fd);
        file.write_all(b"keymap").unwrap();
        assert_eq!(read_mapped(file.as_fd(), 6).expect("exact"), b"keymap");
        assert_eq!(read_mapped(file.as_fd(), 3).expect("short"), b"key");
        assert_eq!(read_mapped(file.as_fd(), 0).expect("empty"), b"");
        let err = read_mapped(file.as_fd(), 4096).expect_err("past the end");
        assert!(err.to_string().contains("holding 6"), "{err}");
    }
}

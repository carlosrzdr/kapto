// SPDX-License-Identifier: Apache-2.0

//! The system calls the UDP receiver makes itself, because neither the
//! standard library nor `socket2` offers them: waiting on several sockets at
//! once, and receiving many datagrams in one call (`recvmmsg`).
//!
//! On Linux the wait is `epoll`, through rustix's safe functions: the
//! sockets are registered once, and each wait costs the same however many
//! there are, where `poll` looks at every one each time (about 0.07 µs a
//! socket, which adds up at 64 streams and more). Elsewhere it is `poll`.

#![allow(
    unsafe_code,
    reason = "recvmmsg, and poll outside Linux, are only reachable through libc's unsafe functions"
)]

#[cfg(not(target_os = "linux"))]
use std::fmt;
use std::io;
use std::net::{IpAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::time::Duration;

/// The most datagrams read by one call.
pub(super) const CHUNK: usize = 64;

/// What was received into one slot.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Datagram {
    pub(super) len: usize,
    /// The datagram was longer than the slot and its end was cut off.
    pub(super) truncated: bool,
    pub(super) source: Option<IpAddr>,
}

/// The most sockets one wait reports as readable; any others are reported
/// by the next, since a socket stays readable until it is read.
#[cfg(target_os = "linux")]
const EVENTS: usize = 64;

/// The sockets to wait on, and which were readable after the last wait.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(super) struct Readiness {
    epoll: rustix::fd::OwnedFd,
    /// Each socket, in order: whether the last wait found it readable.
    readable: Vec<bool>,
}

#[cfg(target_os = "linux")]
impl Readiness {
    /// Registers `sockets` to be waited on, each under its position.
    pub(super) fn new<'a>(sockets: impl Iterator<Item = &'a UdpSocket>) -> io::Result<Self> {
        use rustix::event::epoll::{self, CreateFlags, EventData, EventFlags};

        let epoll = epoll::create(CreateFlags::CLOEXEC)?;
        let mut readable = Vec::new();
        for (index, socket) in (0_u64..).zip(sockets) {
            epoll::add(&epoll, socket, EventData::new_u64(index), EventFlags::IN)?;
            readable.push(false);
        }
        Ok(Self { epoll, readable })
    }

    /// Waits until a socket is readable or `timeout` passes. Returns how many
    /// sockets are readable.
    pub(super) fn wait(&mut self, timeout: Duration) -> io::Result<usize> {
        use std::mem::MaybeUninit;

        use rustix::event::{Timespec, epoll};

        self.readable.fill(false);
        let timeout = Timespec {
            tv_sec: timeout.as_secs().try_into().unwrap_or(i64::MAX),
            tv_nsec: timeout.subsec_nanos().into(),
        };
        // On the stack: waiting allocates nothing.
        let mut events = [const { MaybeUninit::<epoll::Event>::uninit() }; EVENTS];
        let (ready, _) = match epoll::wait(&self.epoll, &mut events[..], Some(&timeout)) {
            Ok(waited) => waited,
            Err(error) => return interrupted_is_nothing(error.into()),
        };
        // An error on a socket is reported as an event too: it counts as
        // readable, and the next read returns the error.
        for event in ready.iter() {
            let index = usize::try_from(event.data.u64()).unwrap_or(usize::MAX);
            if let Some(readable) = self.readable.get_mut(index) {
                *readable = true;
            }
        }
        Ok(ready.len())
    }

    /// Whether the socket at `index` has something to read (or an error to
    /// report, which the next read returns) after the last wait.
    pub(super) fn is_readable(&self, index: usize) -> bool {
        self.readable.get(index).copied().unwrap_or(false)
    }
}

/// The sockets to wait on, and which were readable after the last wait.
#[cfg(not(target_os = "linux"))]
pub(super) struct Readiness(Vec<libc::pollfd>);

#[cfg(not(target_os = "linux"))]
impl Readiness {
    /// Lists `sockets` to be waited on, in order.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "as the Linux one, whose epoll can fail to be made"
    )]
    pub(super) fn new<'a>(sockets: impl Iterator<Item = &'a UdpSocket>) -> io::Result<Self> {
        Ok(Self(
            sockets
                .map(|socket| libc::pollfd {
                    fd: socket.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect(),
        ))
    }

    /// Waits until a socket is readable or `timeout` passes. Returns how many
    /// sockets are readable.
    pub(super) fn wait(&mut self, timeout: Duration) -> io::Result<usize> {
        let millis = timeout.as_micros().div_ceil(1_000);
        let millis = libc::c_int::try_from(millis).unwrap_or(libc::c_int::MAX);
        let count = libc::nfds_t::try_from(self.0.len()).unwrap_or(libc::nfds_t::MAX);
        // SAFETY: the pointer and count describe `self.0`, which is
        // exclusively borrowed for the call; poll only writes `revents`.
        let ready = unsafe { libc::poll(self.0.as_mut_ptr(), count, millis) };
        match usize::try_from(ready) {
            Ok(ready) => Ok(ready),
            Err(_) => interrupted_is_nothing(io::Error::last_os_error()),
        }
    }

    /// Whether the socket at `index` has something to read (or an error to
    /// report, which the next read returns) after the last wait.
    pub(super) fn is_readable(&self, index: usize) -> bool {
        self.0.get(index).is_some_and(|fd| fd.revents != 0)
    }
}

#[cfg(not(target_os = "linux"))]
impl fmt::Debug for Readiness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Readiness")
            .field("sockets", &self.0.len())
            .finish()
    }
}

/// Room for the control message the kernel adds to each datagram: how many
/// it has dropped on the socket so far, a `u32` with its header (`CMSG_SPACE`
/// of 4 bytes is 16 or 24, whatever the platform).
#[cfg(target_os = "linux")]
const CONTROL_LEN: usize = 32;

/// One datagram's control message, aligned as the kernel writes it.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
#[repr(C, align(8))]
struct Control([u8; CONTROL_LEN]);

/// Asks the kernel to say, with each datagram, how many it has dropped on
/// `socket` for want of room in its receive buffer. Without it (an old
/// kernel) those drops can't be counted.
#[cfg(target_os = "linux")]
pub(super) fn report_overflow(socket: &impl AsRawFd) -> io::Result<()> {
    let on: libc::c_int = 1;
    #[allow(clippy::cast_possible_truncation, reason = "the size is 4 bytes")]
    let len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: the option's value is a valid c_int of the length given,
    // living for the call.
    let set = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RXQ_OVFL,
            std::ptr::from_ref(&on).cast(),
            len,
        )
    };
    if set == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Elsewhere, drops can't be counted.
#[cfg(not(target_os = "linux"))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "as the Linux one, whose setsockopt can fail"
)]
pub(super) fn report_overflow(_socket: &impl AsRawFd) -> io::Result<()> {
    Ok(())
}

/// Reads the datagrams waiting on `socket`, without waiting, into
/// consecutive `slot_len`-byte slots of `slots`, describing each in `out`.
/// Returns how many were read, and how many the kernel has dropped on the
/// socket so far, as of the last one, if it said.
#[cfg(target_os = "linux")]
pub(super) fn receive(
    socket: &UdpSocket,
    slots: &mut [u8],
    slot_len: usize,
    out: &mut [Datagram; CHUNK],
) -> io::Result<(usize, Option<u32>)> {
    use std::mem::MaybeUninit;

    #[allow(clippy::cast_possible_truncation, reason = "the size is 128 bytes")]
    const ADDRESS_LEN: libc::socklen_t = size_of::<libc::sockaddr_storage>() as libc::socklen_t;

    let count = slots.len().checked_div(slot_len).unwrap_or(0).min(CHUNK);
    if count == 0 {
        return Ok((0, None));
    }
    // Only the `count` entries the call is given are set up: at a light
    // load a wake brings one datagram or two, and setting up all of them,
    // some 15 KB, would cost more than reading those.
    let mut controls = [const { MaybeUninit::<Control>::uninit() }; CHUNK];
    let mut addresses = [const { MaybeUninit::<libc::sockaddr_storage>::uninit() }; CHUNK];
    let mut iovecs = [const { MaybeUninit::<libc::iovec>::uninit() }; CHUNK];
    let mut headers = [const { MaybeUninit::<libc::mmsghdr>::uninit() }; CHUNK];
    let entries = headers
        .iter_mut()
        .zip(&mut iovecs)
        .zip(&mut addresses)
        .zip(&mut controls)
        .zip(slots.chunks_exact_mut(slot_len))
        .take(count);
    for ((((header, iovec), address), control), slot) in entries {
        let control = control.write(Control([0; CONTROL_LEN]));
        // SAFETY: a C struct of integers, for which all zero bytes is a
        // valid value.
        let address = address.write(unsafe { std::mem::zeroed() });
        let iovec = iovec.write(libc::iovec {
            iov_base: slot.as_mut_ptr().cast(),
            iov_len: slot_len,
        });
        // SAFETY: as for the address: integers and pointers, all zero a
        // valid value, the ones that matter set below.
        let mut filled: libc::mmsghdr = unsafe { std::mem::zeroed() };
        filled.msg_hdr.msg_name = std::ptr::from_mut(address).cast();
        filled.msg_hdr.msg_namelen = ADDRESS_LEN;
        filled.msg_hdr.msg_iov = iovec;
        filled.msg_hdr.msg_iovlen = 1;
        filled.msg_hdr.msg_control = control.0.as_mut_ptr().cast();
        filled.msg_hdr.msg_controllen = CONTROL_LEN as _;
        header.write(filled);
    }
    let vlen = libc::c_uint::try_from(count).unwrap_or(0);
    // SAFETY: the first `count` headers each point to one address buffer of
    // the length given and one iovec covering a distinct `slot_len`-byte slot
    // inside `slots` (`count` slots fit in it). All of them outlive the call
    // and nothing else touches them during it. MSG_DONTWAIT makes the call
    // return at once, and a null timeout is allowed.
    let received = unsafe {
        libc::recvmmsg(
            socket.as_raw_fd(),
            headers.as_mut_ptr().cast::<libc::mmsghdr>(),
            vlen,
            libc::MSG_DONTWAIT,
            std::ptr::null_mut(),
        )
    };
    let Ok(received) = usize::try_from(received) else {
        return interrupted_is_nothing(io::Error::last_os_error()).map(|none| (none, None));
    };
    let received = received.min(count);
    // SAFETY: the first `count` headers and addresses were written above,
    // and recvmmsg fills in at most as many as it was given.
    let (headers, addresses) = unsafe {
        (
            std::slice::from_raw_parts(headers.as_ptr().cast::<libc::mmsghdr>(), received),
            std::slice::from_raw_parts(
                addresses.as_ptr().cast::<libc::sockaddr_storage>(),
                received,
            ),
        )
    };
    for ((datagram, header), address) in out.iter_mut().zip(headers).zip(addresses) {
        *datagram = Datagram {
            len: header.msg_len as usize,
            truncated: header.msg_hdr.msg_flags & libc::MSG_TRUNC != 0,
            source: source_ip(address),
        };
    }
    let dropped = headers
        .last()
        .and_then(|last| dropped_so_far(&last.msg_hdr));
    Ok((received, dropped))
}

/// The kernel's count of datagrams dropped on the socket so far, from the
/// control messages of the datagram `header` describes, if it holds one.
#[cfg(target_os = "linux")]
fn dropped_so_far(header: &libc::msghdr) -> Option<u32> {
    // SAFETY: `header` was filled in by recvmmsg, its control buffer and
    // length describing control messages the kernel wrote; CMSG_FIRSTHDR
    // and CMSG_NXTHDR walk them within that length, returning null past it.
    let mut message = unsafe { libc::CMSG_FIRSTHDR(header) };
    while !message.is_null() {
        // SAFETY: not null, so a header within the control buffer.
        let control = unsafe { &*message };
        if control.cmsg_level == libc::SOL_SOCKET && control.cmsg_type == libc::SO_RXQ_OVFL {
            // SAFETY: SO_RXQ_OVFL's data is one u32, within the control
            // message; it may not be aligned for a u32.
            return Some(unsafe {
                std::ptr::read_unaligned(libc::CMSG_DATA(message).cast::<u32>())
            });
        }
        // SAFETY: as for the first, within the length the kernel gave.
        message = unsafe { libc::CMSG_NXTHDR(header, message) };
    }
    None
}

/// Reads the datagrams waiting on `socket`, without waiting, into
/// consecutive `slot_len`-byte slots of `slots`, describing each in `out`,
/// one cut to fit its slot marked so, as the system's `MSG_TRUNC` says.
/// Returns how many were read, and never how many the kernel dropped,
/// which it doesn't say here.
#[cfg(not(target_os = "linux"))]
pub(super) fn receive(
    socket: &UdpSocket,
    slots: &mut [u8],
    slot_len: usize,
    out: &mut [Datagram; CHUNK],
) -> io::Result<(usize, Option<u32>)> {
    let socket = socket2::SockRef::from(socket);
    let mut received = 0;
    for (slot, datagram) in slots.chunks_exact_mut(slot_len.max(1)).zip(out) {
        // SAFETY: a `u8` and a `MaybeUninit<u8>` have the same layout, and
        // the system only writes bytes into the slot, never uninitialised ones.
        let slot = unsafe { &mut *(std::ptr::from_mut(slot) as *mut [std::mem::MaybeUninit<u8>]) };
        match socket.recv_from_vectored(&mut [socket2::MaybeUninitSlice::new(slot)]) {
            Ok((len, flags, source)) => {
                *datagram = Datagram {
                    len,
                    truncated: flags.is_truncated(),
                    source: source.as_socket().map(|source| source.ip()),
                };
                received += 1;
            }
            Err(error) => return interrupted_is_nothing(error).map(|_| (received, None)),
        }
    }
    Ok((received, None))
}

/// Having nothing to read, or being interrupted by a signal, means "nothing
/// yet"; anything else is a real failure.
fn interrupted_is_nothing(error: io::Error) -> io::Result<usize> {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(0),
        _ => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn source_ip(address: &libc::sockaddr_storage) -> Option<IpAddr> {
    match libc::c_int::from(address.ss_family) {
        libc::AF_INET => {
            // SAFETY: the family says the kernel wrote a sockaddr_in, which
            // fits in a sockaddr_storage and needs no stricter alignment.
            let address = unsafe { &*std::ptr::from_ref(address).cast::<libc::sockaddr_in>() };
            // `s_addr` holds the address in network byte order, as in memory.
            Some(IpAddr::from(address.sin_addr.s_addr.to_ne_bytes()))
        }
        libc::AF_INET6 => {
            // SAFETY: as above, for a sockaddr_in6.
            let address = unsafe { &*std::ptr::from_ref(address).cast::<libc::sockaddr_in6>() };
            Some(IpAddr::from(address.sin6_addr.s6_addr))
        }
        _ => None,
    }
}

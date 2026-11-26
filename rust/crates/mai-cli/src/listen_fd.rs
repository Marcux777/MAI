//! N16.3 (spec rev. 13, REQ16): `mai-api --listen-fd <n>` adopts the listening socket created and
//! held by the managing parent (Qt `ManagedBackend`: `127.0.0.1:0`, no `SO_REUSE*`, passed by
//! `pass_fds`). There is NO bind of our own in this mode. The descriptor is validated before
//! anything is served: `n >= 3`, a socket, TCP stream, listening, local address on loopback
//! (`127.0.0.0/8` or `::1`). It is then made close-on-exec (helpers never inherit it, N16.5) and
//! non-blocking. Adopt it at the very start of `main`, before the runtime opens descriptors, so
//! `n` can only be an inherited one.

use std::net::{SocketAddr, TcpListener};
use std::os::fd::FromRawFd;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenFdError {
    /// `--listen-fd` together with `--host`/`--port`.
    Conflict,
    /// Not an adoptable loopback TCP listener.
    Invalid,
}

impl ListenFdError {
    /// Sanitized log event (no fd number, no address).
    pub fn event(self) -> &'static str {
        match self {
            ListenFdError::Conflict => "listen_fd_conflict",
            ListenFdError::Invalid => "listen_fd_invalid",
        }
    }
}

/// What the kernel says about the descriptor (gathered by [`probe`], judged by [`check_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SocketFacts {
    pub is_socket: bool,
    pub domain: i32,
    pub sock_type: i32,
    pub protocol: i32,
    pub accepting: bool,
}

/// Pure decision on the descriptor kind: an IPv4/IPv6 TCP stream socket in `listen` state.
pub fn check_kind(f: &SocketFacts) -> Result<(), ListenFdError> {
    let inet = f.domain == libc::AF_INET || f.domain == libc::AF_INET6;
    if f.is_socket
        && inet
        && f.sock_type == libc::SOCK_STREAM
        && f.protocol == libc::IPPROTO_TCP
        && f.accepting
    {
        Ok(())
    } else {
        Err(ListenFdError::Invalid)
    }
}

/// Pure decision on the local address: loopback only (`127.0.0.0/8` or `::1`; no wildcard, no
/// IPv4-mapped address).
pub fn check_addr(addr: &SocketAddr) -> Result<(), ListenFdError> {
    if addr.ip().is_loopback() {
        Ok(())
    } else {
        Err(ListenFdError::Invalid)
    }
}

fn sockopt(fd: i32, opt: libc::c_int) -> Option<i32> {
    let mut value: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `value`/`len` are valid, writable and sized for an `int` option; the kernel writes at
    // most `len` bytes. An invalid `fd` only makes the call fail.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            opt,
            (&mut value as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(value)
}

/// Reads the facts of `fd` without taking ownership of it.
pub fn probe(fd: i32) -> Option<SocketFacts> {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `st` is a writable buffer of the right type; `fstat` fills it on success and an
    // invalid `fd` only makes the call fail (EBADF).
    if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: `fstat` returned 0, so `st` is initialized.
    let st = unsafe { st.assume_init() };
    let is_socket = st.st_mode & libc::S_IFMT == libc::S_IFSOCK;
    if !is_socket {
        return Some(SocketFacts {
            is_socket,
            domain: -1,
            sock_type: -1,
            protocol: -1,
            accepting: false,
        });
    }
    Some(SocketFacts {
        is_socket,
        domain: sockopt(fd, libc::SO_DOMAIN)?,
        sock_type: sockopt(fd, libc::SO_TYPE)?,
        protocol: sockopt(fd, libc::SO_PROTOCOL)?,
        accepting: sockopt(fd, libc::SO_ACCEPTCONN)? == 1,
    })
}

fn set_cloexec(fd: i32) -> Option<()> {
    // SAFETY: `fcntl(F_GETFD/F_SETFD)` only takes integers; it changes the descriptor flags of
    // `fd`, which this process is adopting.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        (flags >= 0 && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) == 0).then_some(())
    }
}

/// Validates and adopts the inherited listener. `host_or_port`: `--host` or `--port` was given.
pub fn adopt(fd: i32, host_or_port: bool) -> Result<TcpListener, ListenFdError> {
    if host_or_port {
        return Err(ListenFdError::Conflict);
    }
    if fd < 3 {
        return Err(ListenFdError::Invalid);
    }
    check_kind(&probe(fd).ok_or(ListenFdError::Invalid)?)?;
    set_cloexec(fd).ok_or(ListenFdError::Invalid)?;
    // SAFETY: `fd` (>= 3) is an open IPv4/IPv6 TCP listening socket (checked above) inherited
    // from the parent; nothing else in this process owns it (adopted before the runtime or any
    // file is opened), so the `TcpListener` becomes its single owner and closes it on drop.
    let listener = unsafe { TcpListener::from_raw_fd(fd) };
    let addr = listener.local_addr().map_err(|_| ListenFdError::Invalid)?;
    check_addr(&addr)?;
    listener
        .set_nonblocking(true)
        .map_err(|_| ListenFdError::Invalid)?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP_LISTENER: SocketFacts = SocketFacts {
        is_socket: true,
        domain: libc::AF_INET,
        sock_type: libc::SOCK_STREAM,
        protocol: libc::IPPROTO_TCP,
        accepting: true,
    };

    #[test]
    fn only_a_listening_tcp_stream_socket_is_accepted() {
        assert_eq!(check_kind(&TCP_LISTENER), Ok(()));
        let v6 = SocketFacts {
            domain: libc::AF_INET6,
            ..TCP_LISTENER
        };
        assert_eq!(check_kind(&v6), Ok(()));
        for bad in [
            SocketFacts {
                is_socket: false,
                ..TCP_LISTENER
            },
            SocketFacts {
                domain: libc::AF_UNIX,
                ..TCP_LISTENER
            },
            SocketFacts {
                sock_type: libc::SOCK_DGRAM,
                ..TCP_LISTENER
            },
            SocketFacts {
                sock_type: libc::SOCK_SEQPACKET,
                ..TCP_LISTENER
            },
            SocketFacts {
                protocol: libc::IPPROTO_SCTP,
                ..TCP_LISTENER
            },
            SocketFacts {
                accepting: false,
                ..TCP_LISTENER
            },
        ] {
            assert_eq!(check_kind(&bad), Err(ListenFdError::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn only_loopback_addresses_are_accepted() {
        for ok in ["127.0.0.1:5000", "127.9.8.7:1", "[::1]:5000"] {
            assert_eq!(check_addr(&ok.parse().unwrap()), Ok(()), "{ok}");
        }
        for bad in [
            "0.0.0.0:5000",
            "192.168.1.2:5000",
            "[::]:5000",
            "[::ffff:127.0.0.1]:5000",
            "[fe80::1]:5000",
        ] {
            assert_eq!(
                check_addr(&bad.parse().unwrap()),
                Err(ListenFdError::Invalid),
                "{bad}"
            );
        }
    }

    #[test]
    fn conflict_and_stdio_numbers_are_refused_before_any_probe() {
        assert_eq!(adopt(3, true).unwrap_err(), ListenFdError::Conflict);
        for fd in [-1, 0, 1, 2] {
            assert_eq!(adopt(fd, false).unwrap_err(), ListenFdError::Invalid);
        }
        assert_eq!(ListenFdError::Conflict.event(), "listen_fd_conflict");
        assert_eq!(ListenFdError::Invalid.event(), "listen_fd_invalid");
    }
}

//! Connecting to a server that has several addresses. One that is silent (IPv6 that leads nowhere, most
//! often) must not hold up those that answer: the next is begun a quarter of a second later, beside it,
//! and the first connection there is wins (*happy eyeballs*, RFC 8305). The HTTP library does the same by
//! itself; this is for what doesn't go through it.

use futures_util::stream::{FuturesUnordered, StreamExt};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;

/// How long an address has to itself.
const HEAD_START: Duration = Duration::from_millis(250);

/// The first of `addresses` to answer, tried in their order. When none does, the first one's reason.
pub(crate) async fn race(addresses: &[SocketAddr]) -> std::io::Result<TcpStream> {
    let mut waiting = addresses.iter().copied();
    let mut under_way = FuturesUnordered::new();
    let mut why = None;
    loop {
        let more = match waiting.next() {
            Some(a) => {
                under_way.push(TcpStream::connect(a));
                true
            }
            None => false,
        };
        let head_start = tokio::time::sleep(HEAD_START);
        tokio::pin!(head_start);
        loop {
            tokio::select! {
                r = under_way.next() => match r {
                    Some(Ok(s)) => return Ok(s),
                    Some(Err(e)) => {
                        why.get_or_insert(e);
                        // Refused: the next at once.
                        if more {
                            break;
                        }
                    }
                    None => return Err(why.unwrap_or_else(|| std::io::ErrorKind::AddrNotAvailable.into())),
                },
                _ = &mut head_start, if more => break,
            }
        }
    }
}

/// Connect to `host`, whichever of its addresses answers.
pub(crate) async fn connect(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let all: Vec<_> = tokio::net::lookup_host((host.trim_matches(['[', ']']), port)).await?.collect();
    // Each kind in turn, so that many dead ones of one kind don't come before the first of the other.
    race(&in_turn(all)).await
}

fn in_turn(all: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_v6 = all.first().is_some_and(|a| a.is_ipv6());
    let (one, other): (Vec<_>, Vec<_>) = all.into_iter().partition(|a| a.is_ipv6() == first_v6);
    let (mut one, mut other) = (one.into_iter(), other.into_iter());
    let mut out = Vec::new();
    loop {
        match (one.next(), other.next()) {
            (None, None) => return out,
            (a, b) => out.extend(a.into_iter().chain(b)),
        }
    }
}

/// For the tests: an address that never answers, as a router that drops everything makes one. It is a
/// listener whose queue is full; only Linux keeps further callers waiting then.
#[cfg(all(test, target_os = "linux"))]
pub(crate) struct Silent {
    pub at: SocketAddr,
    _socket: std::os::fd::OwnedFd,
    _queue: Vec<std::net::TcpStream>,
}

#[cfg(all(test, target_os = "linux"))]
impl Silent {
    /// On this address, at `port` (0 for any); none where the computer doesn't have the address, or can't be
    /// brought to be silent.
    pub fn at(ip: std::net::IpAddr, port: u16) -> Option<Silent> {
        use std::os::fd::{AsRawFd, OwnedFd};
        let l = std::net::TcpListener::bind((ip, port)).ok()?;
        let at = l.local_addr().ok()?;
        let fd = OwnedFd::from(l);
        // SAFETY: the socket is open, and `listen` again on it only makes its queue shorter.
        if unsafe { libc::listen(fd.as_raw_fd(), 0) } != 0 {
            return None;
        }
        let mut queue = Vec::new();
        for _ in 0..8 {
            match std::net::TcpStream::connect_timeout(&at, Duration::from_millis(300)) {
                Ok(s) => queue.push(s),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Some(Silent { at, _socket: fd, _queue: queue }),
                Err(_) => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_kinds_of_address_take_turns() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let (x, y, z, v) = (a("[::1]:1"), a("[::2]:1"), a("[::3]:1"), a("127.0.0.1:1"));
        assert_eq!(in_turn(vec![x, y, z, v]), [x, v, y, z]);
        assert_eq!(in_turn(vec![v, x]), [v, x]);
        assert_eq!(in_turn(vec![]), []);
    }

    #[tokio::test]
    async fn an_address_that_refuses_gives_way_to_the_next() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let shut = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let s = race(&[shut, l.local_addr().unwrap()]).await.unwrap();
        assert_eq!(s.peer_addr().unwrap(), l.local_addr().unwrap());
        assert_eq!(race(&[shut]).await.unwrap_err().kind(), std::io::ErrorKind::ConnectionRefused);
        assert!(race(&[]).await.is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_address_that_is_silent_holds_nobody_up() {
        let Some(dead) = Silent::at([127, 0, 0, 1].into(), 0) else {
            eprintln!("SKIPPED: no address here can be made silent");
            return;
        };
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // The system gives up on a silent one after two minutes; there is room for a busy computer below that.
        let s = tokio::time::timeout(Duration::from_secs(30), race(&[dead.at, l.local_addr().unwrap()])).await.expect("it waited for the silent one").unwrap();
        assert_eq!(s.peer_addr().unwrap(), l.local_addr().unwrap());
    }
}

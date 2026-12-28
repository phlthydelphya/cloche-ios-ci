//! Name lookups with a deadline, and the REST agent that uses them. The standard library's
//! lookup (and so ureq's default resolver) has none: on a network that drops DNS answers,
//! Windows' `getaddrinfo` held a worker for minutes while the shell still showed "Setting the
//! table". Here a lookup that outlasts `RESOLVE` is abandoned (its thread finishes on its own
//! and its answer is dropped), and the caller sees `NetError::Connection`.
//!
//! A good answer is kept for `REMEMBER`, so the several calls that open a room or a visit pay
//! for one slow lookup, not one each.
//!
//! IPv4 and IPv6 are looked up side by side. A network whose IPv6 DNS drops answers can hold an
//! ordinary lookup (which waits for both) for 12 s or more while the IPv4 answer came in at once;
//! here IPv6 gets `IPV6_GRACE` after IPv4 answers, and is left behind if it hasn't come.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use dns_lookup::{AddrFamily, AddrInfoHints, SockType};

/// Longest wait for a name lookup.
const RESOLVE: Duration = Duration::from_secs(15);
/// How long IPv6 may trail IPv4 before the lookup goes on without it.
const IPV6_GRACE: Duration = Duration::from_millis(250);
/// Longest wait for a whole REST call, from lookup to the last byte.
const REQUEST: Duration = Duration::from_secs(30);
/// How long a good answer is reused.
const REMEMBER: Duration = Duration::from_secs(120);
/// Addresses tried per connection, so a long answer can't multiply the connect deadline.
pub(crate) const TRIES: usize = 4;

type Answers = HashMap<String, (Instant, Vec<SocketAddr>)>;

fn remembered() -> &'static Mutex<Answers> {
    static ANSWERS: OnceLock<Mutex<Answers>> = OnceLock::new();
    ANSWERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The addresses of `target` (`host:port`, IPv6 hosts in brackets), within `RESOLVE`.
pub(crate) fn resolve(target: &str) -> io::Result<Vec<SocketAddr>> {
    if let Some((at, addrs)) = remembered()
        .lock()
        .ok()
        .and_then(|m| m.get(target).cloned())
    {
        if at.elapsed() < REMEMBER {
            return Ok(addrs);
        }
    }
    let addrs = resolve_within(target, RESOLVE, lookup_both)?;
    if let Ok(mut m) = remembered().lock() {
        m.insert(target.to_owned(), (Instant::now(), addrs.clone()));
    }
    Ok(addrs)
}

/// The addresses of `target`, IPv6 first as the system orders them: IPv4 and IPv6 looked up at
/// once, each family on its own thread, returning `IPV6_GRACE` after IPv4 answers. When IPv4
/// fails, IPv6 is waited for (`resolve_within` bounds the whole lookup).
fn lookup_both(target: &str) -> io::Result<Vec<SocketAddr>> {
    // An address needs no lookup.
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    let (host, port) = target
        .rsplit_once(':')
        .and_then(|(h, p)| Some((h.to_owned(), p.parse::<u16>().ok()?)))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no port"))?;
    let (tx, rx) = mpsc::channel();
    for family in [AddrFamily::Inet, AddrFamily::Inet6] {
        let (tx, host) = (tx.clone(), host.clone());
        thread::Builder::new()
            .name("cloche-resolve".into())
            .spawn(move || {
                let _ = tx.send((family, lookup_family(&host, port, family)));
            })?;
    }
    drop(tx);

    let (mut v4, mut v6): (Option<Vec<SocketAddr>>, Option<Vec<SocketAddr>>) = (None, None);
    let mut last: Option<io::Error> = None;
    let mut grace_ends: Option<Instant> = None;
    loop {
        let got = match grace_ends {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok((AddrFamily::Inet, Ok(a))) => {
                v4 = Some(a);
                grace_ends = Some(Instant::now() + IPV6_GRACE);
            }
            Ok((_, Ok(a))) => v6 = Some(a),
            Ok((_, Err(e))) => last = Some(e),
            // Both answered, or IPv6 is left behind.
            Err(_) => break,
        }
        if v4.is_some() && v6.is_some() {
            break;
        }
    }
    let addrs: Vec<SocketAddr> = v6.into_iter().chain(v4).flatten().collect();
    match (addrs.is_empty(), last) {
        (true, Some(e)) => Err(e),
        _ => Ok(addrs),
    }
}

/// One family's addresses for `host`, through the system's resolver (so the platform's own DNS
/// settings still apply).
fn lookup_family(host: &str, port: u16, family: AddrFamily) -> io::Result<Vec<SocketAddr>> {
    let hints = AddrInfoHints {
        flags: 0,
        address: family.into(),
        socktype: SockType::Stream.into(),
        protocol: 0,
    };
    let mut addrs: Vec<SocketAddr> = dns_lookup::getaddrinfo(Some(host), None, Some(hints))?
        .map(|ai| ai.map(|ai| ai.sockaddr))
        .collect::<io::Result<_>>()?;
    for a in &mut addrs {
        a.set_port(port);
    }
    Ok(addrs)
}

/// `lookup(target)` on its own thread, given up after `within`.
fn resolve_within(
    target: &str,
    within: Duration,
    lookup: fn(&str) -> io::Result<Vec<SocketAddr>>,
) -> io::Result<Vec<SocketAddr>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let name = target.to_owned();
    thread::Builder::new()
        .name("cloche-resolve".into())
        .spawn(move || {
            let _ = tx.send(lookup(&name));
        })?;
    match rx.recv_timeout(within) {
        Ok(Ok(addrs)) if !addrs.is_empty() => Ok(addrs),
        Ok(Ok(_)) => Err(io::Error::new(io::ErrorKind::NotFound, "no addresses")),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "name lookup timed out",
        )),
    }
}

/// `host:port` for a lookup, with an IPv6 host in brackets.
pub(crate) fn target(host: &str, port: u16) -> String {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// ureq's lookup, through `resolve`.
struct Resolver;

impl ureq::Resolver for Resolver {
    fn resolve(&self, netloc: &str) -> io::Result<Vec<SocketAddr>> {
        resolve(netloc)
    }
}

/// An agent for REST calls with the same lookup and deadlines.
pub(crate) fn agent_builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new()
        .resolver(Resolver)
        .timeout_connect(crate::DIAL)
        .timeout(REQUEST)
}

/// The shared agent for REST calls.
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| agent_builder().build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::ToSocketAddrs;

    #[test]
    fn a_lookup_that_hangs_is_given_up() {
        fn hangs(_: &str) -> io::Result<Vec<SocketAddr>> {
            thread::sleep(Duration::from_secs(5));
            Ok(vec![SocketAddr::from(([127, 0, 0, 1], 1))])
        }
        let start = Instant::now();
        let err =
            resolve_within("example.invalid:443", Duration::from_millis(100), hangs).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_quick_lookup_comes_back() {
        let addrs = resolve_within("127.0.0.1:443", RESOLVE, |t| {
            t.to_socket_addrs().map(Iterator::collect)
        })
        .unwrap();
        assert_eq!(addrs, vec![SocketAddr::from(([127, 0, 0, 1], 443))]);
    }

    #[test]
    fn both_families_are_looked_up() {
        assert_eq!(
            lookup_both("127.0.0.1:443").unwrap(),
            vec![SocketAddr::from(([127, 0, 0, 1], 443))]
        );
        let local = lookup_both("localhost:8443").unwrap();
        assert!(!local.is_empty());
        assert!(local
            .iter()
            .all(|a| a.port() == 8443 && a.ip().is_loopback()));
    }

    #[test]
    fn an_empty_answer_is_no_address() {
        let err = resolve_within("x:1", RESOLVE, |_| Ok(Vec::new())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn ipv6_hosts_are_bracketed_once() {
        assert_eq!(target("::1", 443), "[::1]:443");
        assert_eq!(target("[::1]", 443), "[::1]:443");
        assert_eq!(target("getcloche.app", 443), "getcloche.app:443");
    }
}

/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! Looks a host name up by asking the computer's DNS servers for it over UDP
//! (RFC 1035). It needs no thread, and reads no hosts file and adds no search
//! domain.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use ring::rand::{SecureRandom, SystemRandom};
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout_at, Instant};

/// The record types asked for, being A and AAAA.
const TYPES: [u16; 2] = [1, 28];
const CNAME: u16 = 5;
/// The class of every record read, being IN.
const INTERNET: u16 = 1;
/// How long one server has before the next one is asked.
const SERVER_TIME: Duration = Duration::from_secs(1);
/// How long the other address family has once one has addresses, and how long
/// passes after an error.
const OTHER_TIME: Duration = Duration::from_millis(100);
/// How many errors one server gives before it isn't asked again.
const MOST_ERRORS: usize = 2;
const LONGEST_MESSAGE: usize = 4096;
const LONGEST_NAME: usize = 253;
const LONGEST_LABEL: usize = 63;
const HEADER: usize = 12;

/// The DNS servers the computer is set to use, in order, or none where they
/// can't be had.
pub(crate) fn system_servers() -> Vec<SocketAddr> {
    std::fs::read_to_string("/etc/resolv.conf")
        .map(|text| servers_in(&text))
        .unwrap_or_default()
}

/// The servers the text of a `resolv.conf` file names.
fn servers_in(text: &str) -> Vec<SocketAddr> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let address = (words.next()? == "nameserver").then(|| words.next())??;
            Some(SocketAddr::new(address.parse().ok()?, 53))
        })
        .collect()
}

/// Look `host` up with `servers`, giving its addresses, with IPv4 ones first,
/// or none where the name has none. It gives an error where every server did.
/// The caller's time limit ends it.
pub(crate) async fn resolve(host: &str, servers: &[SocketAddr]) -> std::io::Result<Vec<IpAddr>> {
    let Some(name) = encode(host) else {
        return Ok(Vec::new());
    };
    let mut to_ask: VecDeque<(SocketAddr, usize)> =
        servers.iter().map(|server| (*server, 0)).collect();
    while let Some((server, errors)) = to_ask.pop_front() {
        match ask(server, &name).await {
            Ok(Some(found)) => return Ok(found),
            // It has another turn after the others, as a message can be lost.
            Ok(None) => to_ask.push_back((server, errors)),
            Err(error) => {
                if errors + 1 < MOST_ERRORS {
                    to_ask.push_back((server, errors + 1));
                }
                if to_ask.is_empty() {
                    return Err(error);
                }
                sleep(OTHER_TIME).await;
            }
        }
    }
    Ok(Vec::new())
}

/// Ask one server. Gives `None` where it had no answer in its time, and an
/// error where it had one or can't be reached.
async fn ask(server: SocketAddr, name: &[u8]) -> std::io::Result<Option<Vec<IpAddr>>> {
    let mut random = [0; 4];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| std::io::Error::other("no random number can be had"))?;
    let first = u16::from_be_bytes([random[0], random[1]]);
    let ids = [
        first,
        first ^ u16::from_be_bytes([random[2], random[3]]).max(1),
    ];
    // The port is chosen by the operating system for each lookup, and the
    // socket takes messages only from the server it is connected to.
    let own: SocketAddr = if server.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let socket = UdpSocket::bind(own).await?;
    socket.connect(server).await?;
    for (id, kind) in ids.into_iter().zip(TYPES) {
        socket.send(&query(id, name, kind)).await?;
    }
    let mut end = Instant::now() + SERVER_TIME;
    let mut found: [Option<Vec<IpAddr>>; 2] = [None, None];
    let mut refused = false;
    let mut buffer = vec![0; LONGEST_MESSAGE];
    while found.iter().any(Option::is_none) {
        let length = match timeout_at(end, socket.recv(&mut buffer)).await {
            Ok(Ok(length)) => length,
            Ok(Err(error)) if found.iter().flatten().all(Vec::is_empty) => return Err(error),
            Ok(Err(_)) | Err(_) => break,
        };
        let message = Message(&buffer[..length]);
        for index in 0..TYPES.len() {
            if found[index].is_some() || !message.answers(ids[index], name, TYPES[index]) {
                continue;
            }
            let addresses = message.addresses(HEADER + name.len() + 4, TYPES[index]);
            refused |= addresses.is_none();
            let addresses = addresses.unwrap_or_default();
            if !addresses.is_empty() {
                end = end.min(Instant::now() + OTHER_TIME);
            }
            found[index] = Some(addresses);
        }
    }
    let answered = found.iter().all(Option::is_some);
    let both: Vec<IpAddr> = found.into_iter().flatten().flatten().collect();
    if refused && both.is_empty() {
        return Err(std::io::Error::other("the DNS server gave an error"));
    }
    Ok((answered || !both.is_empty()).then_some(both))
}

/// The name as a DNS message has it, in lower case, or `None` where it isn't a
/// full name that DNS can hold.
fn encode(host: &str) -> Option<Vec<u8>> {
    let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if name.len() > LONGEST_NAME || !name.contains('.') || !name.is_ascii() {
        return None;
    }
    let mut encoded = Vec::with_capacity(name.len() + 2);
    for label in name.split('.') {
        if label.is_empty() || label.len() > LONGEST_LABEL {
            return None;
        }
        encoded.push(u8::try_from(label.len()).ok()?);
        encoded.extend_from_slice(label.as_bytes());
    }
    encoded.push(0);
    Some(encoded)
}

/// One question, with recursion asked for.
fn query(id: u16, name: &[u8], kind: u16) -> Vec<u8> {
    let mut query = Vec::with_capacity(HEADER + name.len() + 4);
    query.extend_from_slice(&id.to_be_bytes());
    query.extend_from_slice(&[1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    query.extend_from_slice(name);
    query.extend_from_slice(&kind.to_be_bytes());
    query.extend_from_slice(&INTERNET.to_be_bytes());
    query
}

/// A message a server sent, which can hold anything.
struct Message<'a>(&'a [u8]);

impl Message<'_> {
    fn number(&self, at: usize) -> Option<u16> {
        let bytes = self.0.get(at..at + 2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// Whether it answers the question that was asked.
    fn answers(&self, id: u16, name: &[u8], kind: u16) -> bool {
        let end = HEADER + name.len();
        self.number(0) == Some(id)
            && self.0.get(2).is_some_and(|flags| flags & 0x80 != 0)
            && self.number(4) == Some(1)
            && self.number(end) == Some(kind)
            && self.number(end + 2) == Some(INTERNET)
            && self.0[HEADER..end].eq_ignore_ascii_case(name)
    }

    /// The first addresses of the name asked for, or of the name it is an alias
    /// of, from the records that start at `at`. Gives `None` where the server gave
    /// an error other than that there is no such name.
    fn addresses(&self, mut at: usize, kind: u16) -> Option<Vec<IpAddr>> {
        match self.0.get(3)? & 0x0F {
            0 => {}
            3 => return Some(Vec::new()),
            _ => return None,
        }
        let mut found = Vec::new();
        let mut names = vec![self.name_at(HEADER)?.0];
        for _ in 0..self.number(6)? {
            let Some((owner, record)) = self.name_at(at) else {
                break;
            };
            let (Some(record_kind), Some(class), Some(length)) = (
                self.number(record),
                self.number(record + 2),
                self.number(record + 8),
            ) else {
                break;
            };
            let data = record + 10;
            at = data + usize::from(length);
            let Some(bytes) = self.0.get(data..at) else {
                break;
            };
            if class != INTERNET || !names.contains(&owner) {
                continue;
            }
            if record_kind == CNAME {
                names.extend(self.name_at(data).map(|(name, _)| name));
            } else if record_kind == kind {
                let v4 = <[u8; 4]>::try_from(bytes).map(IpAddr::from);
                let v6 = <[u8; 16]>::try_from(bytes).map(IpAddr::from);
                found.extend(if kind == TYPES[0] { v4 } else { v6 });
            }
        }
        // One cut short gives no answer unless it holds an address.
        let cut_short = self.0[2] & 2 != 0;
        (!found.is_empty() || !cut_short).then_some(found)
    }

    /// The name at `at` in lower case, and where what follows it starts, or
    /// `None` where it can't be read.
    fn name_at(&self, mut at: usize) -> Option<(Vec<u8>, usize)> {
        let mut name = Vec::new();
        let mut after = None;
        // A name is at most 255 bytes, so more steps than that go round in a
        // circle.
        for _ in 0..256 {
            let size = usize::from(*self.0.get(at)?);
            if size == 0 {
                return Some((name, after.unwrap_or(at + 1)));
            }
            if size >= 0xC0 {
                after = after.or(Some(at + 2));
                at = usize::from(self.number(at)? & 0x3FFF);
            } else if size > LONGEST_LABEL || name.len() > LONGEST_NAME {
                return None;
            } else {
                name.extend(self.0.get(at + 1..=at + size)?.to_ascii_lowercase());
                name.push(b'.');
                at += size + 1;
            }
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::UdpSocket as StdSocket;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    /// A record of the name asked for.
    fn record(kind: u16, data: &[u8]) -> Vec<u8> {
        record_of(&[0xC0, 12], kind, data)
    }

    fn record_of(name: &[u8], kind: u16, data: &[u8]) -> Vec<u8> {
        let mut record = name.to_vec();
        record.extend(kind.to_be_bytes());
        record.extend([0, 1, 0, 0, 0, 60]);
        record.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
        record.extend(data);
        record
    }

    /// The answer to `query` with `code` and `records`.
    fn answer(query: &[u8], code: u8, records: &[Vec<u8>]) -> Vec<u8> {
        let mut sent = query.to_vec();
        sent[2] |= 0x80;
        sent[3] = code;
        sent[7] = u8::try_from(records.len()).unwrap();
        sent.extend(records.concat());
        sent
    }

    /// Starts a DNS server that answers each question, given its name, type
    /// and bytes, with what `answers` gives, and counts them.
    fn server_with(
        answers: impl Fn(&str, u16, &[u8]) -> Option<Vec<u8>> + Send + 'static,
    ) -> (SocketAddr, Arc<AtomicUsize>) {
        let socket = StdSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        std::thread::spawn(move || {
            let mut buffer = [0; 1024];
            while let Ok((length, from)) = socket.recv_from(&mut buffer) {
                count.fetch_add(1, Ordering::SeqCst);
                let query = &buffer[..length];
                let (name, end) = Message(query).name_at(HEADER).unwrap();
                let name = String::from_utf8(name).unwrap();
                let kind = Message(query).number(end).unwrap();
                if let Some(sent) = answers(name.trim_end_matches('.'), kind, query) {
                    let _ = socket.send_to(&sent, from);
                }
            }
        });
        (address, asked)
    }

    /// Starts a DNS server that gives one address for each name it has.
    pub(crate) fn server(
        address: impl Fn(&str, u16) -> Option<Vec<u8>> + Send + 'static,
    ) -> (SocketAddr, Arc<AtomicUsize>) {
        server_with(move |name, kind, query| {
            Some(match address(name, kind) {
                Some(address) => answer(query, 0, &[record(kind, &address)]),
                None => answer(query, 3, &[]),
            })
        })
    }

    const IPV4: [u8; 4] = [192, 0, 2, 1];
    const IPV6: [u8; 16] = [0x20, 1, 0x0D, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

    fn address_of(kind: u16) -> Vec<u8> {
        if kind == TYPES[0] {
            IPV4.to_vec()
        } else {
            IPV6.to_vec()
        }
    }

    /// The addresses found within `time`, or `None` where the lookup was still
    /// going on.
    fn found(host: &str, time: Duration, servers: &[SocketAddr]) -> Option<Vec<IpAddr>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime
            .block_on(async { tokio::time::timeout(time, resolve(host, servers)).await })
            .ok()
            .map(|found| found.unwrap_or_else(|error| panic!("{error}")))
    }

    const LONG: Duration = Duration::from_secs(60);
    const HOST: &str = "agent.example.com";

    #[test]
    fn addresses_of_both_families_are_given_ipv4_first() {
        let (dns, _) = server(|name, kind| (name == HOST).then(|| address_of(kind)));
        assert_eq!(
            found("Agent.Example.com.", LONG, &[dns]),
            Some(vec![IPV4.into(), IPV6.into()])
        );
    }

    #[test]
    fn a_family_with_no_address_or_no_answer_is_left_out() {
        let (none, _) = server_with(|_, kind, query| {
            let records = [record(kind, &IPV6)];
            Some(answer(query, 0, if kind == 1 { &[] } else { &records }))
        });
        assert_eq!(found(HOST, LONG, &[none]), Some(vec![IPV6.into()]));
        let (silent, _) = server_with(|_, kind, query| {
            (kind == 1).then(|| answer(query, 0, &[record(kind, &IPV4)]))
        });
        assert_eq!(found(HOST, LONG, &[silent]), Some(vec![IPV4.into()]));
    }

    #[test]
    fn an_alias_is_followed_and_other_names_are_not() {
        let (dns, _) = server_with(|_, kind, query| {
            let alias = encode("keys.example.net").unwrap();
            let other = encode("other.example.net").unwrap();
            let records = [
                record(CNAME, &alias),
                record_of(&other, 1, &[10, 0, 0, 1]),
                record_of(&alias, 1, &IPV4),
            ];
            Some(answer(query, 0, if kind == 1 { &records } else { &[] }))
        });
        assert_eq!(found(HOST, LONG, &[dns]), Some(vec![IPV4.into()]));
    }

    #[test]
    fn a_missing_name_has_no_address() {
        let (dns, asked) = server(|_, _| None);
        assert_eq!(found(HOST, LONG, &[dns]), Some(Vec::new()));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_next_server_is_asked_after_an_error_and_after_no_answer() {
        let (silent, silent_asked) = server_with(|_, _, _| None);
        let (error, error_asked) = server_with(|_, _, query| Some(answer(query, 2, &[])));
        let (good, _) = server(|_, kind| Some(address_of(kind)));
        assert_eq!(
            found(HOST, LONG, &[silent, error, good]),
            Some(vec![IPV4.into(), IPV6.into()])
        );
        assert_eq!(silent_asked.load(Ordering::SeqCst), 2);
        assert_eq!(error_asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_server_is_asked_again_once_after_an_error() {
        let (error, error_asked) = server_with(|_, _, query| Some(answer(query, 2, &[])));
        let (cut_short, cut_short_asked) = server_with(|_, _, query| {
            let mut sent = answer(query, 0, &[]);
            sent[2] |= 2;
            Some(sent)
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let servers = [error, cut_short];
        assert!(runtime.block_on(resolve(HOST, &servers)).is_err());
        assert_eq!(error_asked.load(Ordering::SeqCst), 4);
        assert_eq!(cut_short_asked.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn an_answer_to_another_question_is_not_read() {
        let (dns, _) = server_with(|_, kind, query| {
            let mut sent = answer(query, 0, &[record(kind, &address_of(kind))]);
            // Another id, and then another name.
            sent[if kind == 1 { 0 } else { 13 }] ^= 1;
            Some(sent)
        });
        assert_eq!(found(HOST, Duration::from_millis(200), &[dns]), None);
    }

    /// Damaged answers don't panic, whatever is in them.
    #[test]
    fn damaged_answers_are_read_without_a_panic() {
        let name = encode(HOST).unwrap();
        let mut random = 51_u64;
        let mut next = |below: usize| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            usize::try_from(random >> 33).unwrap() % below
        };
        for _ in 0..100_000 {
            let asked = query(1, &name, 1);
            let good = answer(&asked, 0, &[record(CNAME, &[0xC0, 12]), record(1, &IPV4)]);
            let mut sent = good.clone();
            for _ in 0..4 {
                let at = next(sent.len());
                sent[at] = u8::try_from(next(256)).unwrap();
            }
            sent.truncate(next(sent.len() + 1));
            let message = Message(&sent);
            if message.answers(1, &name, 1) {
                message.addresses(asked.len(), 1);
            }
            let read = Message(&good).addresses(asked.len(), 1);
            assert_eq!(read, Some(vec![IPV4.into()]));
        }
    }

    #[test]
    fn a_name_that_dns_cannot_hold_is_not_asked_for() {
        let long = format!("{}.com", "a".repeat(64));
        for name in ["localhost", "", ".", "a..example.com", &long] {
            assert_eq!(encode(name), None, "{name}");
        }
        assert_eq!(encode("A.de."), Some(vec![1, b'a', 2, b'd', b'e', 0]));
        assert_eq!(found("localhost", LONG, &[]), Some(Vec::new()));
        assert_eq!(found(HOST, LONG, &[]), Some(Vec::new()));
    }

    #[test]
    fn servers_are_read_from_the_settings() {
        let text = "# nameserver 192.0.2.9\nsearch example.com\nnameserver 192.0.2.1\n\
                    nameserver\t2001:db8::1 \nnameserver name\nnameserver\n";
        assert_eq!(
            servers_in(text),
            ["192.0.2.1:53", "[2001:db8::1]:53"].map(|server| server.parse().unwrap())
        );
    }
}

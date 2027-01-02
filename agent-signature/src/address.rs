/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2027 51 Degrees Mobile Experts Limited, Davidson House,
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

//! Which addresses the element connects to when it fetches a key directory,
//! an agent card or a registry.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The reason the built-in client reports where its address is not connected
/// to.
#[cfg(feature = "reqwest-client")]
pub(crate) const REFUSED_ADDRESS: &str = "the address may not be fetched";

/// Every block the IANA IPv4 and IPv6 Special-Purpose Address Registries mark
/// False in the Globally Reachable column, with the blocks marked N/A, or left
/// blank, read as False too. RFC 6890 sections 2.2.2 and 2.2.3 hold the two
/// registries' entries, and RFC 8190 section 2.1 defines globally reachable.
/// The versions used are the IPv4 registry updated 2026-12-08 and the IPv6
/// registry updated 2025-10-09.
/// See <https://www.iana.org/assignments/iana-ipv4-special-registry/>
/// and <https://www.iana.org/assignments/iana-ipv6-special-registry/>
const NOT_GLOBALLY_REACHABLE: &[&str] = &[
    "0.0.0.0/8",
    "0.0.0.0/32",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.0.0/29",
    "192.0.0.8/32",
    "192.0.0.170/32",
    "192.0.0.171/32",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.88.99.2/32",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "240.0.0.0/4",
    "255.255.255.255/32",
    "::1/128",
    "::/128",
    "::ffff:0:0/96",
    "64:ff9b:1::/48",
    "100::/64",
    "100:0:0:1::/64",
    "2001::/23",
    "2001::/32",
    "2001:2::/48",
    "2001:10::/28",
    "2001:db8::/32",
    "2002::/16",
    "3fff::/20",
    "5f00::/16",
    "fc00::/7",
    "fe80::/10",
];

/// The blocks the same registries mark True that lie inside a block above.
/// The registries say those larger blocks hold no usable address except by a
/// more specific entry, so these stay reachable.
const GLOBALLY_REACHABLE_WITHIN: &[&str] = &[
    "192.0.0.9/32",
    "192.0.0.10/32",
    "2001:1::1/128",
    "2001:1::2/128",
    "2001:1::3/128",
    "2001:3::/32",
    "2001:4:112::/48",
    "2001:20::/28",
    "2001:30::/28",
];

/// The IPv4 and IPv6 multicast blocks.
const MULTICAST: &[&str] = &["224.0.0.0/4", "ff00::/8"];

/// The IPv6 site-local block, which RFC 3879 section 4 deprecates and the
/// registries don't list.
const SITE_LOCAL: &[&str] = &["fec0::/10"];

/// Whether the element doesn't connect to `address`. That is a multicast
/// or site-local address, or one the registries mark as not globally
/// reachable. An IPv6 address that carries an IPv4 address is refused where
/// the IPv4 address it carries is refused as well.
pub(crate) fn is_refused(address: IpAddr) -> bool {
    if in_any(MULTICAST, address)
        || in_any(SITE_LOCAL, address)
        || (in_any(NOT_GLOBALLY_REACHABLE, address) && !in_any(GLOBALLY_REACHABLE_WITHIN, address))
    {
        return true;
    }
    match address {
        IpAddr::V6(v6) => carried_ipv4(v6).is_some_and(|v4| is_refused(IpAddr::V4(v4))),
        IpAddr::V4(_) => false,
    }
}

/// The IPv4 address an IPv6 address carries, being an IPv4-mapped or
/// IPv4-compatible address (RFC 4291 section 2.5.5), a NAT64 address (RFC
/// 6052 section 2.2) or a 6to4 address (RFC 3056 section 2).
pub(crate) fn carried_ipv4(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let b = address.octets();
    let v4 = |octets: [u8; 4]| Some(Ipv4Addr::from(octets));
    let v6 = IpAddr::V6(address);
    if address.to_ipv4_mapped().is_some() || in_block("::/96", v6) || in_block("64:ff9b::/96", v6) {
        v4([b[12], b[13], b[14], b[15]])
    } else if in_block("64:ff9b:1::/48", v6) {
        // A /48 prefix puts the first two octets in bits 48 to 63, and the
        // last two after the eight reserved bits 64 to 71.
        v4([b[6], b[7], b[9], b[10]])
    } else if in_block("2002::/16", v6) {
        v4([b[2], b[3], b[4], b[5]])
    } else {
        None
    }
}

fn in_any(blocks: &[&str], address: IpAddr) -> bool {
    blocks.iter().any(|block| in_block(block, address))
}

/// Whether `address` lies in `block`, written as an address, a '/' and the
/// prefix length. An IPv4 address is never in an IPv6 block, nor the other
/// way round.
fn in_block(block: &str, address: IpAddr) -> bool {
    let Some((base, length)) = block.split_once('/') else {
        return false;
    };
    let (Ok(base), Ok(length)) = (base.parse::<IpAddr>(), length.parse::<u32>()) else {
        return false;
    };
    match (base, address) {
        (IpAddr::V4(base), IpAddr::V4(address)) => {
            let mask = u32::MAX.checked_shl(32 - length).unwrap_or(0);
            u32::from(base) & mask == u32::from(address) & mask
        }
        (IpAddr::V6(base), IpAddr::V6(address)) => {
            let mask = u128::MAX.checked_shl(128 - length).unwrap_or(0);
            u128::from(base) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(address: &str) -> bool {
        is_refused(address.parse().unwrap())
    }

    #[test]
    fn every_table_entry_reads() {
        for block in NOT_GLOBALLY_REACHABLE
            .iter()
            .chain(GLOBALLY_REACHABLE_WITHIN)
            .chain(MULTICAST)
            .chain(SITE_LOCAL)
        {
            let (base, _) = block.split_once('/').unwrap();
            assert!(
                in_block(block, base.parse().unwrap()),
                "{block} does not hold its own address"
            );
        }
    }

    #[test]
    fn an_address_the_registries_mark_not_globally_reachable_is_refused() {
        for address in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "240.0.0.1",
            "255.255.255.255",
            "224.0.0.1",
            "239.255.255.250",
            "::1",
            "::",
            "100::1",
            "2001::1",
            "2001:2::1",
            "2001:db8::1",
            "3fff::1",
            "5f00::1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(refused(address), "{address}");
        }
    }

    #[test]
    fn a_site_local_address_is_refused() {
        for address in ["fec0::1", "feff::1"] {
            assert!(refused(address), "{address}");
        }
    }

    #[test]
    fn an_address_carrying_a_refused_ipv4_address_is_refused() {
        for address in [
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::127.0.0.1",
            "::169.254.169.254",
            "64:ff9b::7f00:1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "2002:c0a8:101::",
        ] {
            assert!(refused(address), "{address}");
        }
        assert_eq!(
            carried_ipv4("64:ff9b:1:7f00:0:100::".parse().unwrap()),
            Some(Ipv4Addr::new(127, 0, 0, 1))
        );
    }

    #[test]
    fn a_globally_reachable_address_is_not_refused() {
        for address in [
            "8.8.8.8",
            "1.1.1.1",
            "192.0.0.9",
            "192.0.0.10",
            "2001:4860:4860::8888",
            "2001:3::1",
            "2001:1::1",
            "64:ff9b::808:808",
        ] {
            assert!(!refused(address), "{address}");
        }
    }
}

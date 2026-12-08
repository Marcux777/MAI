//! Classificação de endereços para o download aberto (SPEC-DB DB-5d). Puro: lista branca de endereços
//! públicos; o resto (rede local, loopback, reservados, túneis) é recusado.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn in_v4(ip: Ipv4Addr, net: [u8; 4], bits: u32) -> bool {
    let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
}

/// IPv4 unicast global.
pub fn public_v4(ip: Ipv4Addr) -> bool {
    const BLOCKED: [([u8; 4], u32); 14] = [
        ([0, 0, 0, 0], 8),
        ([10, 0, 0, 0], 8),
        ([100, 64, 0, 0], 10),
        ([127, 0, 0, 0], 8),
        ([169, 254, 0, 0], 16),
        ([172, 16, 0, 0], 12),
        ([192, 0, 0, 0], 24),
        ([192, 0, 2, 0], 24),
        ([192, 168, 0, 0], 16),
        ([198, 18, 0, 0], 15),
        ([198, 51, 100, 0], 24),
        ([203, 0, 113, 0], 24),
        ([224, 0, 0, 0], 4),
        ([240, 0, 0, 0], 4),
    ];
    !BLOCKED.iter().any(|(net, bits)| in_v4(ip, *net, *bits))
}

fn in_v6(ip: Ipv6Addr, net: [u16; 8], bits: u32) -> bool {
    let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
    (u128::from(ip) & mask) == (u128::from(Ipv6Addr::from(net)) & mask)
}

/// IPv6 em `2000::/3`, fora de documentação, Teredo e 6to4. Mapeado (`::ffff:a.b.c.d`) e NAT64
/// (`64:ff9b::/96`) valem pelo IPv4 embutido.
pub fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_v4(v4);
    }
    if in_v6(ip, [0x64, 0xff9b, 0, 0, 0, 0, 0, 0], 96) {
        let low = u128::from(ip) as u32;
        return public_v4(Ipv4Addr::from(low));
    }
    in_v6(ip, [0x2000, 0, 0, 0, 0, 0, 0, 0], 3)
        && !in_v6(ip, [0x2001, 0xdb8, 0, 0, 0, 0, 0, 0], 32)
        && !in_v6(ip, [0x2001, 0, 0, 0, 0, 0, 0, 0], 32)
        && !in_v6(ip, [0x2002, 0, 0, 0, 0, 0, 0, 0], 16)
}

pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => public_v6(v6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn db5d_blocked_ranges() {
        for s in [
            "0.0.0.0", "0.1.2.3", "10.0.0.1", "100.64.0.1", "100.127.255.255", "127.0.0.1", "169.254.169.254", "172.16.0.1",
            "172.31.255.255", "192.0.0.8", "192.0.2.1", "192.168.1.1", "198.18.0.1", "198.19.255.255", "198.51.100.7",
            "203.0.113.9", "224.0.0.1", "239.255.255.250", "240.0.0.1", "255.255.255.255", "::", "::1", "fe80::1", "fc00::1",
            "fd12:3456::1", "fec0::1", "ff02::1", "2001:db8::1", "2001:0:4136:e378::1", "2002:c0a8:0101::1", "::ffff:127.0.0.1",
            "::ffff:10.1.2.3", "64:ff9b::a9fe:a9fe", "64:ff9b::7f00:1", "::127.0.0.1",
        ] {
            assert!(!public_ip(ip(s)), "{s} devia ser recusado");
        }
    }

    #[test]
    fn db5d_public_addresses_pass() {
        for s in ["1.1.1.1", "8.8.8.8", "100.63.255.255", "100.128.0.1", "172.32.0.1", "151.101.1.1", "2606:4700::1111", "2a00:1450::1", "::ffff:8.8.8.8", "64:ff9b::808:808"] {
            assert!(public_ip(ip(s)), "{s} devia passar");
        }
    }

    /// Cada /16 do IPv4, com pontas e meio: o mapeado em IPv6 tem o mesmo veredito.
    #[test]
    fn db5d_mapped_v6_matches_v4() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                for (c, d) in [(0, 0), (0, 1), (127, 128), (255, 255)] {
                    let v4 = Ipv4Addr::new(a, b, c, d);
                    assert_eq!(public_v6(v4.to_ipv6_mapped()), public_v4(v4), "{v4}");
                }
            }
        }
    }
}

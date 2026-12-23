//! What this computer is doing, for the PBX's call handoff: whether the
//! screen is locked, how long the person has been idle, and a hash that says
//! which network this is.
//!
//! No raw identifiers leave the machine. The network is reduced to a SHA-256
//! of the user's extension id, its gateway and its subnet (the contract's
//! `aria-net-v1` formula); the same user on the same network gets the same
//! hash on every device, which is all the PBX needs to call two devices "near".

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopContext {
    pub locked: bool,
    pub idle_secs: u64,
}

/// The network address of `ip` under `mask`.
fn subnet(ip: Ipv4Addr, mask: Ipv4Addr) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) & u32::from(mask))
}

/// The call-move contract's `network_hash`, identical on every platform:
/// `lowercase_hex(sha256("aria-net-v1|" + extension_id + "|" + gateway + "|" + network/prefix))`.
/// The extension id (a lowercase UUID) salts it per user.
pub fn network_hash(extension_id: &str, ip: Ipv4Addr, mask: Ipv4Addr, gateway: Ipv4Addr) -> String {
    let input = format!(
        "aria-net-v1|{}|{gateway}|{}/{}",
        extension_id.to_ascii_lowercase(),
        subnet(ip, mask),
        mask.octets().iter().map(|b| b.count_ones()).sum::<u32>()
    );
    let digest = Sha256::digest(input.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

const ROUTE_PROBE: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 1);

/// The address the OS would use to reach the internet (no packet is sent).
fn local_ipv4() -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect((ROUTE_PROBE, 9)).ok()?;
    match sock.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

/// A `0xffffff00`-style (macOS ifconfig) or dotted netmask.
#[cfg(any(target_os = "macos", test))]
fn parse_mask(s: &str) -> Option<Ipv4Addr> {
    if let Some(hex) = s.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok().map(Ipv4Addr::from);
    }
    s.parse().ok()
}

/// Gateway and netmask for `ip`, from the OS's own tools.
#[cfg(target_os = "macos")]
fn gateway_and_mask(ip: Ipv4Addr) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let route = run("/sbin/route", &["-n", "get", "default"])?;
    let value = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim().to_string()))
    };
    let gateway: Ipv4Addr = value(&route, "gateway:")?.parse().ok()?;
    let iface = value(&route, "interface:")?;
    let cfg = run("/sbin/ifconfig", &[&iface])?;
    let mask = cfg.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        (w.next() == Some("inet") && w.next() == Some(&ip.to_string()))
            .then(|| {
                l.split_whitespace()
                    .skip_while(|w| *w != "netmask")
                    .nth(1)
                    .and_then(parse_mask)
            })
            .flatten()
    })?;
    Some((gateway, mask))
}

// Handoff polls run on focus and in the background. A console process here
// can steal focus, which asks for yet another report when Aria gets it back.
#[cfg(windows)]
fn gateway_and_mask(ip: Ipv4Addr) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let route = windows_route(ip, ROUTE_PROBE)?;
    let gateway = windows_default_gateway(route.dwForwardMask, route.dwForwardNextHop)?;
    let mask = windows_adapter_mask(ip, route.dwForwardIfIndex)?;
    Some((gateway, mask))
}

/// A more specific route (e.g. a VPN) or an on-link route with no next hop
/// cannot provide the default gateway shared with the phone.
#[cfg(any(windows, test))]
fn windows_default_gateway(mask: u32, next_hop: u32) -> Option<Ipv4Addr> {
    (mask == 0 && next_hop != 0).then(|| Ipv4Addr::from(u32::from_be(next_hop)))
}

#[cfg(windows)]
fn windows_route(
    ip: Ipv4Addr,
    destination: Ipv4Addr,
) -> Option<windows::Win32::NetworkManagement::IpHelper::MIB_IPFORWARDROW> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};

    let mut route = MIB_IPFORWARDROW::default();
    // SAFETY: GetBestRoute writes one owned row. Both IPv4 addresses are in network byte order.
    let status = unsafe {
        GetBestRoute(
            u32::from(destination).to_be(),
            Some(u32::from(ip).to_be()),
            &mut route,
        )
    };
    (status == 0).then_some(route)
}

#[cfg(windows)]
fn windows_adapter_mask(ip: Ipv4Addr, index: u32) -> Option<Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetUnicastIpAddressEntry, MIB_UNICASTIPADDRESS_ROW,
    };

    if index == 0 {
        return None;
    }
    // Query the exact address on this interface. If it changed during the
    // lookup, skip this report instead of mixing two adapters' information.
    let mut row = MIB_UNICASTIPADDRESS_ROW {
        InterfaceIndex: index,
        Address: std::net::SocketAddrV4::new(ip, 0).into(),
        ..Default::default()
    };
    // SAFETY: the address and interface identify the input. The API fills the same owned row.
    if unsafe { GetUnicastIpAddressEntry(&mut row) } != windows::Win32::Foundation::NO_ERROR {
        return None;
    }
    mask_from_prefix(u32::from(row.OnLinkPrefixLength))
}

#[cfg(target_os = "linux")]
fn gateway_and_mask(ip: Ipv4Addr) -> Option<(Ipv4Addr, Ipv4Addr)> {
    // The default route's gateway and interface, then that interface's
    // prefix for `ip` (the route's interface, so a second interface's
    // address cannot be mixed with the first one's gateway).
    let route = run("ip", &["-4", "route", "show", "default"])?;
    let mut words = route.split_whitespace();
    let mut gateway: Option<Ipv4Addr> = None;
    let mut dev: Option<String> = None;
    while let Some(w) = words.next() {
        match w {
            "via" => gateway = words.next().and_then(|g| g.parse().ok()),
            "dev" => dev = words.next().map(str::to_string),
            _ => {}
        }
    }
    let gateway = gateway?;
    let addrs = match dev {
        Some(dev) => run("ip", &["-4", "-o", "addr", "show", "dev", &dev])?,
        None => run("ip", &["-4", "-o", "addr", "show"])?,
    };
    let mask = parse_ip_addr_mask(&addrs, ip)?;
    Some((gateway, mask))
}

/// The mask of `ip` in `ip -4 -o addr show` output (`inet 10.1.4.20/22 ...`).
#[cfg(any(target_os = "linux", test))]
fn parse_ip_addr_mask(out: &str, ip: Ipv4Addr) -> Option<Ipv4Addr> {
    out.lines().find_map(|l| {
        let mut w = l.split_whitespace();
        while let Some(word) = w.next() {
            if word == "inet" {
                let (addr, prefix) = w.next()?.split_once('/')?;
                if addr.parse::<Ipv4Addr>().ok() == Some(ip) {
                    return mask_from_prefix(prefix.parse().ok()?);
                }
            }
        }
        None
    })
}

#[cfg(any(target_os = "linux", windows, test))]
fn mask_from_prefix(prefix: u32) -> Option<Ipv4Addr> {
    match prefix {
        0 => Some(Ipv4Addr::new(0, 0, 0, 0)),
        1..=32 => Some(Ipv4Addr::from(u32::MAX << (32 - prefix))),
        _ => None,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(
    not(windows),
    expect(
        clippy::disallowed_methods,
        reason = "Only macOS and Linux use platform command-line tools."
    )
)]
fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The hash of this network, or `None` with no IPv4 default route.
pub fn network_fingerprint(extension_id: &str) -> Option<String> {
    let ip = local_ipv4()?;
    let (gateway, mask) = gateway_and_mask(ip)?;
    Some(network_hash(extension_id, ip, mask, gateway))
}

/// `HIDIdleTime` (nanoseconds) in `ioreg -c IOHIDSystem` output.
#[cfg(any(target_os = "macos", test))]
pub fn parse_hid_idle_secs(ioreg: &str) -> Option<u64> {
    let line = ioreg.lines().find(|l| l.contains("\"HIDIdleTime\""))?;
    let ns: u64 = line.rsplit('=').next()?.trim().parse().ok()?;
    Some(ns / 1_000_000_000)
}

/// Whether `ioreg -n Root -d1` says the session's screen is locked.
#[cfg(any(target_os = "macos", test))]
pub fn parse_screen_locked(ioreg: &str) -> bool {
    ioreg
        .lines()
        .any(|l| l.contains("CGSSessionScreenIsLocked") && l.contains("Yes"))
        || ioreg.contains("\"CGSSessionScreenIsLocked\"=Yes")
}

#[cfg(target_os = "macos")]
pub fn context() -> DesktopContext {
    let idle = run("/usr/sbin/ioreg", &["-c", "IOHIDSystem", "-d", "4"])
        .and_then(|t| parse_hid_idle_secs(&t))
        .unwrap_or(0);
    let locked = run("/usr/sbin/ioreg", &["-n", "Root", "-d1", "-w0"])
        .is_some_and(|t| parse_screen_locked(&t));
    DesktopContext {
        locked,
        idle_secs: idle,
    }
}

#[cfg(target_os = "windows")]
pub fn context() -> DesktopContext {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
        fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> isize;
        fn CloseDesktop(desktop: isize) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount() -> u32;
    }
    const DESKTOP_SWITCHDESKTOP: u32 = 0x0100;
    // SAFETY: plain Win32 calls with a correctly sized, owned struct.
    unsafe {
        let mut info = LastInputInfo {
            size: std::mem::size_of::<LastInputInfo>() as u32,
            time: 0,
        };
        let idle = if GetLastInputInfo(&mut info) != 0 {
            u64::from(GetTickCount().wrapping_sub(info.time)) / 1000
        } else {
            0
        };
        // While the workstation is locked the input desktop is the secure one
        // and cannot be opened by this process.
        let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        let locked = desktop == 0;
        if !locked {
            CloseDesktop(desktop);
        }
        DesktopContext {
            locked,
            idle_secs: idle,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn context() -> DesktopContext {
    DesktopContext {
        locked: false,
        idle_secs: 0,
    }
}

#[cfg(all(windows, test))]
mod windows_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const EXT: &str = "ce0284f1-9c1e-420e-8bff-3b7b1f33cc25";

    /// The vector every app asserts: extension, gateway 192.168.1.1, network 192.168.1.0/24.
    #[test]
    fn the_hash_matches_the_shared_vector() {
        let h = network_hash(
            EXT,
            Ipv4Addr::new(192, 168, 1, 20),
            Ipv4Addr::new(255, 255, 255, 0),
            Ipv4Addr::new(192, 168, 1, 1),
        );
        assert_eq!(
            h,
            "c220200c4e27272ef046b841eba83e316a8c004fd8c5a91289d6df1936ba90a3"
        );
    }

    #[test]
    fn the_hash_is_of_the_subnet_and_gateway_not_the_host() {
        let gw = Ipv4Addr::new(192, 168, 1, 1);
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        let a = network_hash(EXT, Ipv4Addr::new(192, 168, 1, 20), mask, gw);
        let b = network_hash(
            &EXT.to_uppercase(),
            Ipv4Addr::new(192, 168, 1, 99),
            mask,
            gw,
        );
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert!(!a.contains("192"), "no raw address in the hash text");
    }

    #[test]
    fn another_network_or_user_is_another_hash() {
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        let a = network_hash(
            EXT,
            Ipv4Addr::new(192, 168, 1, 20),
            mask,
            Ipv4Addr::new(192, 168, 1, 1),
        );
        let b = network_hash(
            EXT,
            Ipv4Addr::new(10, 0, 0, 20),
            mask,
            Ipv4Addr::new(10, 0, 0, 1),
        );
        let c = network_hash(
            "someone-else",
            Ipv4Addr::new(192, 168, 1, 20),
            mask,
            Ipv4Addr::new(192, 168, 1, 1),
        );
        assert_ne!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn masks_parse_in_both_spellings() {
        assert_eq!(
            parse_mask("0xffffff00"),
            Some(Ipv4Addr::new(255, 255, 255, 0))
        );
        assert_eq!(
            parse_mask("255.255.0.0"),
            Some(Ipv4Addr::new(255, 255, 0, 0))
        );
        assert_eq!(parse_mask("nope"), None);
    }

    #[test]
    fn reads_macos_idle_time_and_lock() {
        assert_eq!(
            parse_hid_idle_secs("    | |   \"HIDIdleTime\" = 185000000000\n"),
            Some(185)
        );
        assert_eq!(parse_hid_idle_secs("nothing"), None);
        assert!(parse_screen_locked(
            "\"IOConsoleUsers\" = ({\"CGSSessionScreenIsLocked\"=Yes,\"x\"=1})"
        ));
        assert!(!parse_screen_locked("\"IOConsoleUsers\" = ({\"x\"=1})"));
    }

    #[test]
    fn windows_gateway_is_in_network_byte_order_and_requires_a_default_route() {
        let next_hop = u32::from_ne_bytes([10, 1, 4, 1]);
        let gateway = windows_default_gateway(0, next_hop).unwrap();
        assert_eq!(gateway, Ipv4Addr::new(10, 1, 4, 1));
        // The /0 route selects the interface. The adapter's /22 determines the network.
        assert_eq!(
            subnet(Ipv4Addr::new(10, 1, 7, 20), mask_from_prefix(22).unwrap()),
            Ipv4Addr::new(10, 1, 4, 0)
        );
        assert_eq!(windows_default_gateway(0, 0), None);
        assert_eq!(windows_default_gateway(u32::MAX, next_hop), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_reads_the_loopback_prefix_from_the_address_row() {
        // No physical adapter, internet access or assumption about interface numbers.
        let ip = Ipv4Addr::LOCALHOST;
        let route = windows_route(ip, ip).expect("local IPv4 route");
        assert!(windows_adapter_mask(ip, route.dwForwardIfIndex).is_some());
        assert_eq!(windows_adapter_mask(ip, 0), None);
    }

    #[test]
    fn reads_the_linux_prefix_of_the_address_from_ip_addr() {
        let out = "2: eth0    inet 10.1.4.20/22 brd 10.1.7.255 scope global dynamic eth0\\       valid_lft 3000sec\n3: wlan0    inet 192.168.1.20/24 brd 192.168.1.255 scope global wlan0\\       valid_lft forever\n";
        assert_eq!(
            parse_ip_addr_mask(out, Ipv4Addr::new(10, 1, 4, 20)),
            Some(Ipv4Addr::new(255, 255, 252, 0))
        );
        assert_eq!(
            parse_ip_addr_mask(out, Ipv4Addr::new(192, 168, 1, 20)),
            Some(Ipv4Addr::new(255, 255, 255, 0))
        );
        assert_eq!(parse_ip_addr_mask(out, Ipv4Addr::new(10, 9, 9, 9)), None);
    }

    #[test]
    fn a_prefix_length_becomes_a_mask() {
        assert_eq!(mask_from_prefix(24), Some(Ipv4Addr::new(255, 255, 255, 0)));
        assert_eq!(mask_from_prefix(22), Some(Ipv4Addr::new(255, 255, 252, 0)));
        assert_eq!(mask_from_prefix(0), Some(Ipv4Addr::new(0, 0, 0, 0)));
        assert_eq!(
            mask_from_prefix(32),
            Some(Ipv4Addr::new(255, 255, 255, 255))
        );
        assert_eq!(mask_from_prefix(33), None);
    }
}

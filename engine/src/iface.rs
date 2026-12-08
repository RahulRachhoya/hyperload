//! Network adapter discovery.

use netdev::interface::types::InterfaceType;
use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct NetIf {
    /// OS adapter name (a GUID on Windows): survives reconnects and address changes.
    pub id: String,
    /// Display name, e.g. "Ethernet" or "Wi-Fi".
    pub name: String,
    pub kind: &'static str,
    /// Address workers bind to: IPv4 preferred, else a global IPv6.
    pub ip: Option<IpAddr>,
    pub up: bool,
    /// Has a gateway, so it can reach the internet on its own.
    pub gateway: bool,
    /// Carries the system default route.
    pub default_route: bool,
    pub physical: bool,
    pub link_bps: Option<u64>,
    /// User preference, or the default (usable physical adapters are on).
    pub enabled: bool,
}

impl NetIf {
    pub fn usable(&self) -> bool {
        self.up && self.gateway && self.ip.is_some()
    }
}

/// All non-loopback adapters with at least one address, with `enabled` set to the default.
pub fn discover() -> Vec<NetIf> {
    netdev::get_interfaces()
        .into_iter()
        .filter(|i| !i.is_loopback() && (!i.ipv4.is_empty() || !i.ipv6.is_empty()))
        .map(|i| {
            let ip = i
                .ipv4
                .iter()
                .map(|n| n.addr())
                .find(|a| !a.is_link_local() && !a.is_unspecified())
                .map(IpAddr::V4)
                .or_else(|| i.global_ipv6_addrs().first().copied().map(IpAddr::V6));
            let kind = match i.if_type {
                InterfaceType::Wireless80211 => "wifi",
                InterfaceType::Wwan | InterfaceType::Wwanpp | InterfaceType::Wwanpp2 => "cellular",
                InterfaceType::Ethernet
                | InterfaceType::FastEthernetT
                | InterfaceType::FastEthernetFx
                | InterfaceType::GigabitEthernet => "ethernet",
                _ => "other",
            };
            let mut n = NetIf {
                name: i.friendly_name.clone().unwrap_or_else(|| i.name.clone()),
                id: i.name.clone(),
                kind,
                ip,
                up: i.is_oper_up(),
                gateway: i.gateway.as_ref().is_some_and(|g| !g.ipv4.is_empty() || !g.ipv6.is_empty()),
                default_route: i.default,
                physical: i.is_physical(),
                link_bps: i.receive_speed,
                enabled: false,
            };
            n.enabled = n.usable() && n.physical;
            n
        })
        .collect()
}

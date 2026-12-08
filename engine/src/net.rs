//! HTTP client construction and destination safety checks.

use anyhow::{Result, bail};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, Url, redirect};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

/// Cloud metadata and other never-useful destinations. LAN and loopback are allowed on purpose.
pub fn blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local() // 169.254.0.0/16: AWS/GCP/Azure/OCI metadata
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4 == Ipv4Addr::new(100, 100, 100, 200) // Alibaba metadata
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => blocked(IpAddr::V4(v4)),
            None => v6.is_unspecified() || v6 == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254),
        },
    }
}

/// Scheme and IP-literal checks. Hostnames are checked at connect time by `SafeResolver`,
/// which also covers DNS rebinding and redirects to other hosts.
pub fn check_url(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https") {
        bail!("unsupported URL scheme '{}': only http and https are allowed", url.scheme());
    }
    let Some(host) = url.host_str() else { bail!("URL has no host") };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>()
        && blocked(ip)
    {
        bail!("destination {ip} is blocked (cloud metadata / unusable address)");
    }
    Ok(())
}

/// Loopback, private-range or link-local destinations (by IP literal or `localhost`).
// ponytail: LAN hostnames (nas.local) resolving to private IPs are not detected; failover covers them.
pub fn is_local(url: &Url) -> bool {
    let Some(host) = url.host_str() else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        Ok(IpAddr::V6(v6)) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        Err(_) => false,
    }
}

/// URL with the query string and credentials removed, safe for logs and UI.
pub fn redact(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut u) => {
            let _ = u.set_password(None);
            let _ = u.set_username("");
            if u.query().is_some() {
                u.set_query(Some("redacted"));
            }
            u.to_string()
        }
        Err(_) => "<invalid url>".into(),
    }
}

/// Drops blocked addresses, and addresses of the other IP family when sockets are bound:
/// an IPv4-bound client handed an IPv6 address would silently connect unbound.
struct SafeResolver {
    family: Option<bool>, // Some(true) = IPv4 only, Some(false) = IPv6 only
}

impl Resolve for SafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let family = self.family;
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| !blocked(a.ip()) && family.is_none_or(|v4| a.is_ipv4() == v4))
                .collect();
            if addrs.is_empty() {
                let fam = match family {
                    Some(true) => " IPv4",
                    Some(false) => " IPv6",
                    None => "",
                };
                return Err(format!("{host} has no usable{fam} address").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// Client used for all downloads. `local` binds outgoing sockets to one local address.
pub fn client(local: Option<IpAddr>) -> Result<Client> {
    let policy = redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        match check_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(e.to_string()),
        }
    });
    let mut b = Client::builder()
        // HTTP/2 would multiplex every worker onto one TCP connection; parallel downloading
        // needs one TCP connection per worker.
        .http1_only()
        .dns_resolver(SafeResolver { family: local.map(|ip| ip.is_ipv4()) })
        .redirect(policy)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .user_agent(concat!("HyperLoad/", env!("CARGO_PKG_VERSION")));
    if let Some(ip) = local {
        // A proxy would carry the traffic over its own route, defeating the binding.
        b = b.local_address(ip).no_proxy();
    }
    Ok(b.build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_rules() {
        let ok = |s: &str| check_url(&Url::parse(s).unwrap()).is_ok();
        assert!(ok("https://example.com/a"));
        assert!(ok("http://192.168.1.10/nas.iso"));
        assert!(ok("http://127.0.0.1:8080/x"));
        assert!(!ok("http://169.254.169.254/latest/meta-data"));
        assert!(!ok("http://[::ffff:169.254.169.254]/"));
        assert!(!ok("http://[fd00:ec2::254]/"));
        assert!(!ok("ftp://example.com/a"));
        assert!(!ok("file:///C:/Windows/win.ini"));
        let local = |s: &str| is_local(&Url::parse(s).unwrap());
        assert!(local("http://127.0.0.1:9/x") && local("http://localhost/x") && local("http://192.168.1.5/a"));
        assert!(local("http://[::1]/x") && !local("https://example.com/a") && !local("http://8.8.8.8/"));
        assert_eq!(redact("https://u:p@h.com/f.zip?sig=secret"), "https://h.com/f.zip?redacted");
    }
}

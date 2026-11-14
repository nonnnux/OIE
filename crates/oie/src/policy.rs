use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use url::Url;

#[async_trait]
pub trait DnsResolver: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>>;
}

pub struct SystemDns;

#[async_trait]
impl DnsResolver for SystemDns {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }
}

pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0)
                && !(a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && s[1] < 0x0200)
                && !(s[0] == 0x2001 && s[1] == 0x0db8)
                && s[0] != 0x2002
        }
    }
}

pub async fn resolve_public(
    url: &Url,
    resolver: &Arc<dyn DnsResolver>,
    allow_fixtures: bool,
    timeout: Duration,
) -> Result<Vec<SocketAddr>, &'static str> {
    let host = url
        .host_str()
        .ok_or("ssrf_blocked")?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or("ssrf_blocked")?;
    let addresses = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        tokio::time::timeout(timeout, resolver.resolve(host, port))
            .await
            .map_err(|_| "timeout")?
            .map_err(|_| "dns_error")?
    };
    let fixture_host = matches!(host, "127.0.0.1" | "::1" | "localhost");
    if addresses.is_empty()
        || addresses.len() > 64
        || addresses.iter().any(|a| {
            !(public_address(a.ip()) || (allow_fixtures && fixture_host && a.ip().is_loopback()))
        })
    {
        return Err("ssrf_blocked");
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn rejects_special_use_ipv4_ipv6_and_mapped_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.1.1",
            "192.168.1.2",
            "169.254.169.254",
            "100.64.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "240.0.0.1",
            "0.1.2.3",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_address("1.1.1.1".parse().unwrap()));
        assert!(public_address("2606:4700:4700::1111".parse().unwrap()));
    }

    struct RebindingDns(AtomicUsize);
    #[async_trait]
    impl DnsResolver for RebindingDns {
        async fn resolve(&self, _: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
            let ip = if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                "1.1.1.1"
            } else {
                "127.0.0.1"
            };
            Ok(vec![SocketAddr::new(ip.parse().unwrap(), port)])
        }
    }

    struct FailedDns;
    #[async_trait]
    impl DnsResolver for FailedDns {
        async fn resolve(&self, _: &str, _: u16) -> std::io::Result<Vec<SocketAddr>> {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "controlled DNS failure",
            ))
        }
    }

    #[tokio::test]
    async fn dns_failures_have_a_distinct_safe_category() {
        let resolver: Arc<dyn DnsResolver> = Arc::new(FailedDns);
        assert_eq!(
            resolve_public(
                &Url::parse("https://example.org/feed").unwrap(),
                &resolver,
                false,
                Duration::from_secs(1)
            )
            .await
            .unwrap_err(),
            "dns_error"
        );
    }

    #[tokio::test]
    async fn every_resolution_is_checked_and_fixture_mode_cannot_allow_rebinding() {
        let resolver: Arc<dyn DnsResolver> = Arc::new(RebindingDns(AtomicUsize::new(0)));
        let url = Url::parse("https://example.org/feed").unwrap();
        assert_eq!(
            resolve_public(&url, &resolver, true, Duration::from_secs(1))
                .await
                .unwrap()[0]
                .ip(),
            "1.1.1.1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            resolve_public(&url, &resolver, true, Duration::from_secs(1))
                .await
                .unwrap_err(),
            "ssrf_blocked"
        );
        assert!(
            resolve_public(
                &Url::parse("http://127.0.0.1/").unwrap(),
                &resolver,
                false,
                Duration::from_secs(1)
            )
            .await
            .is_err()
        );
    }
}

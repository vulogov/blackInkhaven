//! 3.23 (audit S5) — refuse to fetch non-public addresses.
//!
//! Two research paths fetch URLs the user did not type: the SearXNG result
//! pages (`/web` with `fetch: true`) and the dead-source sweep over every
//! `web` provenance URL. A result or a provenance entry naming `127.0.0.1`,
//! `169.254.169.254`, `10.0.0.5` or `localhost` would have made Inkhaven a
//! proxy into the writer's own machine or network (SSRF-lite). Every such
//! URL now passes [`check_public_url`] first — scheme, literal-host and
//! DNS-resolved address — and the redirect policy applies the host rules to
//! every hop, so a public page cannot bounce the client inward either.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether `ip` is a globally routable unicast address. Loopback, private,
/// link-local, CGNAT, documentation, benchmarking, reserved, multicast,
/// broadcast and unspecified ranges are all "not public".
pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || ip.is_documentation()
        || a == 0 // "this" network
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT
        || (a == 192 && b == 0 && ip.octets()[2] == 0) // 192.0.0.0/24 IETF protocol assignments
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking
        || a >= 240) // 240.0.0.0/4 reserved (incl. broadcast)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (seg[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local (deprecated)
        || seg[0] == 0x2001 && seg[1] == 0x0db8 // 2001:db8::/32 documentation
        || seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 // 100::/64 discard
        || seg[0] == 0x2002 && !is_public_v4(Ipv4Addr::new((seg[1] >> 8) as u8, seg[1] as u8, (seg[2] >> 8) as u8, seg[2] as u8))) // 6to4 of a non-public v4
}

/// Host names that are never public, whatever DNS says.
pub(crate) fn host_name_is_blocked(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".home.arpa")
        || h == "metadata.google.internal"
}

/// The synchronous half of the check: scheme and literal host. `Err(why)`
/// when the URL must not be fetched; `Ok(host)` with the host to resolve.
pub(crate) fn check_url_syntax(url: &reqwest::Url) -> Result<String, String> {
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(format!("scheme `{other}` is not fetched")),
    }
    let host = url.host_str().ok_or_else(|| "no host".to_string())?;
    // `host_str` keeps the brackets of an IPv6 literal.
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return if is_public_ip(ip) { Ok(ip.to_string()) } else { Err(format!("{ip} is not a public address")) };
    }
    let host = host.to_string();
    if host_name_is_blocked(&host) {
        return Err(format!("`{host}` is not a public host"));
    }
    Ok(host)
}

/// Full check: syntax, literal host, then every address the name resolves to.
/// Resolution runs on the blocking pool so a slow resolver never stalls the
/// research event loop.
pub(crate) async fn check_public_url(raw: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|e| format!("not a URL: {e}"))?;
    let host = check_url_syntax(&url)?;
    if host.parse::<IpAddr>().is_ok() {
        return Ok(()); // literal, already judged
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = tokio::task::spawn_blocking(move || {
        use std::net::ToSocketAddrs;
        (host.as_str(), port).to_socket_addrs().map(|it| it.map(|a| a.ip()).collect::<Vec<_>>())
    })
    .await
    .map_err(|e| format!("resolver task: {e}"))?
    .map_err(|e| format!("DNS: {e}"))?;
    if addrs.is_empty() {
        return Err("DNS returned no address".to_string());
    }
    if let Some(bad) = addrs.iter().find(|ip| !is_public_ip(**ip)) {
        return Err(format!("resolves to {bad}, which is not a public address"));
    }
    Ok(())
}

/// 3.26 (audit S12) — a DNS resolver for clients that fetch untrusted URLs:
/// every connection — the first request, every redirect hop, a re-resolution
/// after DNS rebinding — gets only the public addresses a name resolves to,
/// and a name with none fails to connect.  [`check_public_url`] alone checked
/// one lookup, which the connector's own later lookup could contradict.
pub(crate) struct PublicOnlyResolver;

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || {
                use std::net::ToSocketAddrs;
                (host.as_str(), 0u16).to_socket_addrs().map(|it| it.collect::<Vec<_>>())
            })
            .await
            .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })??;
            let public: Vec<std::net::SocketAddr> = addrs.into_iter().filter(|a| is_public_ip(a.ip())).collect();
            if public.is_empty() {
                return Err::<reqwest::dns::Addrs, _>(Box::<dyn std::error::Error + Send + Sync>::from(
                    "resolves to no public address (refused)",
                ));
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// [`PublicOnlyResolver`] for a `ClientBuilder`.
pub(crate) fn public_resolver() -> std::sync::Arc<PublicOnlyResolver> {
    std::sync::Arc::new(PublicOnlyResolver)
}

/// A redirect policy for clients that fetch untrusted URLs: at most `max`
/// hops, and every hop must pass the syntax / literal-host check.  A *name*
/// that resolves inward is refused at connect time by [`PublicOnlyResolver`]
/// (3.26 audit S12), which every such client installs.
pub(crate) fn redirect_policy(max: usize) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > max {
            return attempt.error("too many redirects");
        }
        match check_url_syntax(attempt.url()) {
            Ok(_) => attempt.follow(),
            Err(why) => attempt.error(format!("redirect refused: {why}")),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resolver_refuses_a_name_that_points_inward() {
        // 3.26 (audit S12) — `localhost` resolves to loopback only.
        use reqwest::dns::Resolve;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let name: reqwest::dns::Name = "localhost".parse().unwrap();
        let r = rt.block_on(PublicOnlyResolver.resolve(name));
        assert!(r.is_err());
    }

    fn v4(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn public_and_non_public_v4() {
        for pub_ip in ["8.8.8.8", "93.184.216.34", "1.1.1.1", "151.101.1.69"] {
            assert!(is_public_ip(v4(pub_ip)), "{pub_ip}");
        }
        for bad in [
            "127.0.0.1", "127.255.255.254", "10.0.0.5", "172.16.0.1", "172.31.255.1", "192.168.1.1",
            "169.254.169.254", "0.0.0.0", "100.64.0.1", "100.127.255.255", "192.0.0.1", "198.18.0.1",
            "198.19.255.255", "192.0.2.1", "203.0.113.9", "224.0.0.1", "240.0.0.1", "255.255.255.255",
        ] {
            assert!(!is_public_ip(v4(bad)), "{bad} must not be public");
        }
    }

    #[test]
    fn public_and_non_public_v6() {
        assert!(is_public_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(is_public_ip("2a00:1450:4001:80b::200e".parse().unwrap()));
        for bad in [
            "::1", "::", "fc00::1", "fd12:3456::1", "fe80::1", "fec0::1", "ff02::1", "2001:db8::1",
            "::ffff:127.0.0.1", "::ffff:10.1.2.3", "::ffff:169.254.169.254", "2002:7f00:0001::1", "100::1",
        ] {
            assert!(!is_public_ip(bad.parse().unwrap()), "{bad} must not be public");
        }
        assert!(is_public_ip("::ffff:8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn host_names() {
        for bad in ["localhost", "LOCALHOST.", "db.localhost", "printer.local", "vault.internal", "nas.home.arpa", "metadata.google.internal", ""] {
            assert!(host_name_is_blocked(bad), "{bad:?}");
        }
        for ok in ["example.org", "api.tavily.com", "local.example.com", "internal-tools.example.net"] {
            assert!(!host_name_is_blocked(ok), "{ok}");
        }
    }

    #[test]
    fn url_syntax_check() {
        let ok = |u: &str| check_url_syntax(&reqwest::Url::parse(u).unwrap());
        assert!(ok("https://example.org/page").is_ok());
        assert!(ok("http://93.184.216.34/").is_ok());
        assert!(ok("ftp://example.org/x").is_err());
        assert!(ok("file:///etc/passwd").is_err());
        assert!(ok("http://127.0.0.1:8080/admin").is_err());
        assert!(ok("http://[::1]/").is_err());
        assert!(ok("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(ok("http://localhost/").is_err());
        assert!(ok("http://router.local/").is_err());
        assert!(ok("http://10.0.0.1/").is_err());
    }

    #[tokio::test]
    async fn full_check_refuses_literals_and_loopback_names_without_network() {
        assert!(check_public_url("http://127.0.0.1/").await.is_err());
        assert!(check_public_url("http://[::1]:9/").await.is_err());
        assert!(check_public_url("http://localhost:8000/").await.is_err());
        assert!(check_public_url("gopher://example.org/").await.is_err());
        assert!(check_public_url("not a url").await.is_err());
        // A literal public address passes with no resolver involved.
        assert!(check_public_url("https://93.184.216.34/").await.is_ok());
    }
}

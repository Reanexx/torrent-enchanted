//! Torrent Enchanted addition: a torrent's trackers and web seeds are addresses from a
//! stranger. They must not make the app send requests into the home network, for example to
//! the router's settings page.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, atomic::Ordering::Relaxed},
};

use anyhow::{Context, bail};
use bytes::{Bytes, BytesMut};
use reqwest::{ClientBuilder, dns, redirect};
use url::{Host, Url};

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || a == 0
                || (a == 100 && b & 0xc0 == 64))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // Addresses that carry an IPv4 one: mapped, compatible, NAT64 and 6to4.
            let v4 = |hi: u16, lo: u16| Ipv4Addr::from((hi as u32) << 16 | lo as u32);
            let inner = match s {
                [0, 0, 0, 0, 0, 0 | 0xffff, hi, lo] | [0x64, 0xff9b, _, _, _, _, hi, lo] => Some(v4(hi, lo)),
                [0x2002, hi, lo, ..] => Some(v4(hi, lo)),
                _ => None,
            };
            let local = ip.is_loopback() || ip.is_multicast() || s[0] & 0xffc0 == 0xfe80 || s[0] & 0xfe00 == 0xfc00;
            !local && inner.is_none_or(|ip| is_public(ip.into()))
        }
    }
}

fn allowed(ip: IpAddr) -> bool {
    is_public(ip) || crate::tuning::LOCAL_ADDRESSES.load(Relaxed)
}

/// Whether a torrent may send the app to this address. Names are checked again once looked up.
pub fn may_ask(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(Host::Domain(_)) => true,
            Some(Host::Ipv4(ip)) => allowed(ip.into()),
            Some(Host::Ipv6(ip)) => allowed(ip.into()),
            None => false,
        }
}

struct PublicOnly;

impl dns::Resolve for PublicOnly {
    fn resolve(&self, name: dns::Name) -> dns::Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| allowed(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("this name leads into the home network".into());
            }
            Ok(Box::new(found.into_iter()) as dns::Addrs)
        })
    }
}

/// Reaches the internet only, also after a redirect.
pub(crate) fn public_only(builder: ClientBuilder) -> ClientBuilder {
    builder
        .dns_resolver(Arc::new(PublicOnly))
        .redirect(redirect::Policy::custom(|a| {
            if a.previous().len() > 5 {
                a.error("too many redirects")
            } else if may_ask(a.url()) {
                a.follow()
            } else {
                a.error("a redirect into the home network")
            }
        }))
}

/// For trackers, which may be at home: only tracker_comms::is_announce addresses get here, and
/// a redirect can't lead anywhere else.
pub(crate) fn announce_only(builder: ClientBuilder) -> ClientBuilder {
    builder.redirect(redirect::Policy::custom(|a| {
        if a.previous().len() <= 5 && tracker_comms::is_announce(a.url()) {
            a.follow()
        } else {
            a.error("a tracker redirected to something else")
        }
    }))
}

/// The answer's body, unless it's bigger than `max`.
pub(crate) async fn read_up_to(mut r: reqwest::Response, max: usize) -> anyhow::Result<Bytes> {
    let mut body = BytesMut::new();
    while let Some(part) = r.chunk().await.context("error reading the answer")? {
        if body.len() + part.len() > max {
            bail!("the answer is too big");
        }
        body.extend_from_slice(&part);
    }
    Ok(body.freeze())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_addresses_are_refused() {
        let ask = |s: &str| may_ask(&Url::parse(s).unwrap());
        for bad in [
            "http://192.168.1.1/", "http://127.1/", "http://2130706433/", "http://10.0.0.1/", "http://169.254.169.254/",
            "http://0.0.0.0/", "http://100.64.0.1/", "http://[::1]/", "http://[fe80::1]/", "http://[fd00::1]/",
            "http://[::ffff:192.168.1.1]/", "http://[::127.0.0.1]/", "http://[64:ff9b::a00:1]/", "http://[2002:c0a8:101::1]/",
            "ftp://example.com/", "file:///etc/passwd",
        ] {
            assert!(!ask(bad), "{bad}");
        }
        for good in ["http://1.1.1.1/", "https://example.com/a", "http://[2606:4700::1111]/"] {
            assert!(ask(good), "{good}");
        }
    }

    #[tokio::test]
    async fn names_are_checked_when_looked_up() {
        let client = public_only(reqwest::Client::builder()).build().unwrap();
        let e = client.get("http://localhost:1/").send().await.unwrap_err();
        assert!(format!("{:?}", e).contains("home network"), "{e:?}");
    }
}

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::Url;
use serde::Deserialize;

const RESOLVER: &str = "cloudflare-dns.com";
const MAX_REPLY_BYTES: usize = 16_384;

pub(super) fn fallback_host<'a>(url: &'a Url, ips: &[IpAddr], enabled: bool) -> Option<&'a str> {
    if !enabled
        || url.scheme() != "https"
        || ips.is_empty()
        || !ips.iter().all(|ip| match ip {
            IpAddr::V4(ip) => ip.octets()[0] == 198 && (ip.octets()[1] & 0xfe) == 18,
            IpAddr::V6(_) => false,
        })
    {
        return None;
    }
    let name = url.domain()?.trim_end_matches('.');
    const LOCAL_SUFFIXES: &[&str] = &[
        ".local",
        ".localhost",
        ".internal",
        ".home.arpa",
        ".test",
        ".invalid",
        ".onion",
    ];
    (name.contains('.') && !LOCAL_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
        .then_some(name)
}

pub(super) async fn resolve(host: &str) -> Result<Vec<SocketAddr>> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve(RESOLVER, SocketAddr::from(([1, 1, 1, 1], 443)))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(6))
        .build()?;
    let mut response = client
        .get(format!("https://{RESOLVER}/dns-query"))
        .query(&[("name", host), ("type", "A")])
        .header(reqwest::header::ACCEPT, "application/dns-json")
        .send()
        .await
        .context("the public DNS service could not be reached")?;
    ensure!(
        response.status().is_success(),
        "public DNS returned HTTP {}",
        response.status()
    );
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .context("reading public DNS response")?
    {
        ensure!(
            body.len() + chunk.len() <= MAX_REPLY_BYTES,
            "public DNS response is too large"
        );
        body.extend_from_slice(&chunk);
    }
    public_addresses(&body)
}

#[derive(Deserialize)]
struct DnsResponse {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "TC")]
    truncated: bool,
    #[serde(rename = "Answer", default)]
    answers: Vec<DnsAnswer>,
}

#[derive(Deserialize)]
struct DnsAnswer {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

fn public_addresses(body: &[u8]) -> Result<Vec<SocketAddr>> {
    let response: DnsResponse =
        serde_json::from_slice(body).context("invalid public DNS response")?;
    ensure!(
        response.status == 0 && !response.truncated,
        "public DNS lookup failed"
    );
    let mut addresses = Vec::new();
    for answer in response.answers {
        if answer.kind == 5 {
            continue;
        }
        ensure!(answer.kind == 1, "unexpected public DNS answer type");
        let ip = IpAddr::V4(
            answer
                .data
                .parse::<Ipv4Addr>()
                .context("invalid DNS address")?,
        );
        ensure!(
            !super::is_disallowed_ip(ip),
            "public DNS returned an internal or reserved address"
        );
        addresses.push(SocketAddr::new(ip, 0));
    }
    ensure!(!addresses.is_empty(), "public DNS returned no address");
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_requires_opt_in_https_dns_name_and_only_synthetic_addresses() {
        let url = Url::parse("https://docs.example.org/page?do-not-send=this").unwrap();
        let fake = [
            "198.18.1.31".parse().unwrap(),
            "198.19.40.1".parse().unwrap(),
        ];
        assert_eq!(fallback_host(&url, &fake, true), Some("docs.example.org"));
        assert_eq!(fallback_host(&url, &fake, false), None);
        for address in ["1.1.1.1", "10.1.2.3", "127.0.0.1", "fd00::1"] {
            let mixed = [fake[0], address.parse().unwrap()];
            assert_eq!(fallback_host(&url, &mixed, true), None);
        }
        for url in [
            "http://docs.example.org/page",
            "https://198.18.1.31/",
            "https://service/",
            "https://service.local./",
            "https://service.home.arpa/",
        ] {
            assert_eq!(fallback_host(&Url::parse(url).unwrap(), &fake, true), None);
        }
    }

    #[test]
    fn only_complete_public_answers_can_be_pinned() {
        let response = br#"{"Status":0,"TC":false,"Answer":[{"type":5,"data":"cname.example.org."},{"type":1,"data":"8.8.8.8"}]}"#;
        assert_eq!(
            public_addresses(response).unwrap(),
            ["8.8.8.8:0".parse().unwrap()]
        );
        for address in [
            "127.0.0.1",
            "198.18.0.4",
            "169.254.169.254",
            "10.1.2.3",
            "invalid",
        ] {
            let body = format!(
                r#"{{"Status":0,"TC":false,"Answer":[{{"type":1,"data":"8.8.8.8"}},{{"type":1,"data":"{address}"}}]}}"#
            );
            assert!(public_addresses(body.as_bytes()).is_err());
        }
        assert!(public_addresses(br#"{"Status":0,"TC":true,"Answer":[]}"#).is_err());
        assert!(public_addresses(br#"{"Status":0,"TC":false,"Answer":[]}"#).is_err());
    }
}

//! Public HTTP reads through the workbench's existing bash action.
use reqwest::header::{CONTENT_TYPE, LOCATION};
use reqwest::{Client, Response, StatusCode, Url};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Content,
    Empty,
    AccessRestricted,
    Unavailable,
    TransientFailure,
    UnsupportedContent,
    Refused,
}

#[derive(Debug, Serialize)]
struct PublicRead {
    outcome: Outcome,
    url: String,
    http_status: Option<u16>,
    content_type: Option<String>,
    detail: Option<&'static str>,
    body: String,
    truncated: bool,
}

impl PublicRead {
    fn new(url: &Url, outcome: Outcome, detail: Option<&'static str>) -> Self {
        Self {
            outcome,
            url: url.to_string(),
            http_status: None,
            content_type: None,
            detail,
            body: String::new(),
            truncated: false,
        }
    }

    fn status(mut self, status: StatusCode) -> Self {
        self.http_status = Some(status.as_u16());
        self
    }
}

fn allowed_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.port().is_none()
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn public_ip(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
                && (1..224).contains(&a)
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !matches!(a, 0x2002 | 0x3fff)
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
        }
    }
}

#[cfg(target_os = "macos")]
fn tunnel_route(output: &str) -> bool {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("interface:"))
        .and_then(|interface| interface.trim().strip_prefix("utun"))
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit()))
}

async fn system_tunnel_alias(addr: IpAddr) -> bool {
    #[cfg(target_os = "macos")]
    if let IpAddr::V4(ip) = addr
        && matches!(ip.octets(), [198, 18..=19, _, _])
    {
        // The macOS proxy tunnel can use benchmark-network addresses as DNS
        // aliases. Accept them only on an existing utun route and only for hostnames.
        return tokio::process::Command::new("/sbin/route")
            .args(["-n", "get"])
            .arg(ip.to_string())
            .kill_on_drop(true)
            .output()
            .await
            .is_ok_and(|result| {
                result.status.success() && tunnel_route(&String::from_utf8_lossy(&result.stdout))
            });
    }
    let _ = addr;
    false
}

fn status_outcome(status: StatusCode) -> Outcome {
    match status.as_u16() {
        401 | 403 | 407 | 429 => Outcome::AccessRestricted,
        408 | 425 | 500..=599 => Outcome::TransientFailure,
        200..=299 => Outcome::Content,
        _ => Outcome::Unavailable,
    }
}

fn challenged(response: &Response) -> bool {
    response
        .headers()
        .get("cf-mitigated")
        .is_some_and(|value| value == "challenge")
}

// Recognize an HTML shell without interpreting or running page scripts.
// Keep its body because it may contain useful embedded data.
fn visible_html(mut html: &str) -> bool {
    loop {
        let (text, next) = html.split_once('<').unwrap_or((html, ""));
        if !text.replace("&nbsp;", " ").trim().is_empty() {
            return true;
        }
        if let Some(comment) = next.strip_prefix("!--") {
            html = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let Some((tag, rest)) = next.split_once('>') else {
            return false;
        };
        let name = tag.split_ascii_whitespace().next().unwrap_or("");
        html = if matches!(
            name,
            "head" | "script" | "style" | "title" | "template" | "noscript"
        ) {
            rest.split_once(format!("</{name}>").as_str())
                .map_or("", |(_, rest)| rest)
        } else {
            rest
        };
    }
}

fn classify(content_type: &str, body: &str) -> Outcome {
    if body.trim().is_empty() {
        return Outcome::Empty;
    }
    if content_type.contains("html") {
        let lower = body.to_ascii_lowercase();
        let title = lower
            .split_once("<title")
            .and_then(|(_, tail)| tail.split_once('>'))
            .and_then(|(_, tail)| tail.split_once("</title>"))
            .map_or("", |(title, _)| title.trim());
        if matches!(
            title,
            "access denied"
                | "request blocked"
                | "just a moment..."
                | "verify you are human"
                | "sign in"
                | "登录"
                | "安全验证"
                | "访问受限"
        ) {
            return Outcome::AccessRestricted;
        }
        if !visible_html(&lower) {
            return Outcome::Empty;
        }
    }
    Outcome::Content
}

async fn read_response(url: &Url, mut response: Response) -> Result<PublicRead, reqwest::Error> {
    let status = response.status();
    let mut result = PublicRead::new(url, status_outcome(status), None).status(status);
    result.content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if challenged(&response) {
        result.outcome = Outcome::AccessRestricted;
    }
    if result.outcome != Outcome::Content {
        return Ok(result);
    }
    let media_type = result
        .content_type
        .as_deref()
        .unwrap_or("text/plain")
        .to_ascii_lowercase();
    if !media_type.starts_with("text/")
        && !media_type.contains("json")
        && !media_type.contains("xml")
    {
        result.outcome = Outcome::UnsupportedContent;
        return Ok(result);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let remaining = MAX_BODY_BYTES - body.len();
        body.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
        if chunk.len() > remaining {
            result.truncated = true;
            break;
        }
    }
    let body = String::from_utf8_lossy(&body);
    result.outcome = classify(&media_type, &body);
    if result.outcome == Outcome::Empty && !body.trim().is_empty() {
        result.detail =
            Some("The captured HTML has no visible text. Inspect embedded data if relevant.");
    }
    if result.outcome != Outcome::AccessRestricted {
        result.body = body.into_owned();
    }
    Ok(result)
}

async fn fetch(mut url: Url) -> PublicRead {
    for hop in 0..=MAX_REDIRECTS {
        let host = url
            .host_str()
            .expect("validated URL")
            .trim_matches(['[', ']']);
        let port = url.port_or_known_default().expect("HTTP(S) port");
        let addresses: Vec<SocketAddr> = match tokio::net::lookup_host((host, port)).await {
            Ok(addresses) => addresses.collect(),
            Err(_) => {
                return PublicRead::new(
                    &url,
                    Outcome::TransientFailure,
                    Some("DNS lookup failed."),
                );
            }
        };
        let mut approved = !addresses.is_empty();
        for address in &addresses {
            if !public_ip(address.ip())
                && !(host.parse::<IpAddr>().is_err() && system_tunnel_alias(address.ip()).await)
            {
                approved = false;
                break;
            }
        }
        if !approved {
            return PublicRead::new(
                &url,
                Outcome::Refused,
                Some("The host must resolve to public addresses."),
            );
        }
        // Pin the checked addresses so DNS cannot change between validation and connect.
        let response = async {
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .resolve_to_addrs(host, &addresses)
                .build()?
                .get(url.clone())
                .send()
                .await
        }
        .await;
        let Ok(response) = response else {
            return PublicRead::new(&url, Outcome::TransientFailure, Some("Connection failed."));
        };
        let status = response.status();
        if !challenged(&response)
            && matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
            && let Some(mut next) = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| url.join(location).ok())
        {
            if hop == MAX_REDIRECTS
                || !allowed_url(&next)
                || (url.scheme() == "https" && next.scheme() != "https")
            {
                return PublicRead::new(
                    &url,
                    Outcome::Refused,
                    Some(
                        "Redirect was outside public-read policy or exceeded the navigation limit.",
                    ),
                )
                .status(status);
            }
            next.set_fragment(None);
            url = next;
            continue;
        }
        return read_response(&url, response).await.unwrap_or_else(|_| {
            PublicRead::new(
                &url,
                Outcome::TransientFailure,
                Some("Response body could not be read."),
            )
            .status(status)
        });
    }
    unreachable!("redirect exhaustion returns from the loop")
}

pub async fn read_public(args: &[String]) -> Result<i32, String> {
    let [address] = args else {
        return Err("usage: jeeves read-public URL".into());
    };
    if matches!(address.as_str(), "-h" | "--help") {
        println!(
            "Usage: jeeves read-public URL\nRead public HTTP(S) content and report its outcome as JSON."
        );
        return Ok(0);
    }
    let mut url = Url::parse(address).map_err(|_| "Invalid public URL.")?;
    if !allowed_url(&url) {
        return Err("Use a public HTTP(S) URL without credentials or a custom port.".into());
    }
    url.set_fragment(None);
    let result = tokio::time::timeout(TIMEOUT, fetch(url.clone()))
        .await
        .unwrap_or_else(|_| {
            PublicRead::new(&url, Outcome::TransientFailure, Some("Read timed out."))
        });
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|err| err.to_string())?
    );
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[cfg(target_os = "macos")]
    #[test]
    fn tunnel_route_requires_the_system_interface_field() {
        assert!(tunnel_route(
            "    route to: 198.18.0.2\n    interface: utun6\n"
        ));
        assert!(!tunnel_route("    interface: en0\n    gateway: utun6\n"));
        assert!(!tunnel_route("    interface: utun-spoof\n"));
    }

    #[tokio::test]
    async fn loopback_fixtures_report_content_empty_and_blocked_separately() {
        // The loopback client here exercises response decoding only. The
        // public entry point rejects loopback before making a connection.
        for (status, header, body, expected) in [
            (
                "200 OK",
                "",
                "<body>Public listing</body>",
                Outcome::Content,
            ),
            (
                "200 OK",
                "",
                "<body><script>window.initial = {}</script></body>",
                Outcome::Empty,
            ),
            (
                "200 OK",
                "cf-mitigated: challenge\r\n",
                "Challenge page",
                Outcome::AccessRestricted,
            ),
            (
                "429 Too Many Requests",
                "",
                "Please wait",
                Outcome::AccessRestricted,
            ),
            (
                "503 Service Unavailable",
                "",
                "Temporary issue",
                Outcome::TransientFailure,
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                let message = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(message.as_bytes()).await.unwrap();
            });
            let response = Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(url.clone())
                .send()
                .await
                .unwrap();
            let result = read_response(&url, response).await.unwrap();
            server.await.unwrap();
            assert_eq!(result.outcome, expected);
            if matches!(expected, Outcome::Content | Outcome::Empty) {
                assert_eq!(result.body, body);
            } else {
                assert!(result.body.is_empty());
            }
        }
    }

    #[test]
    fn separates_empty_content_and_an_access_challenge() {
        for (media_type, body, expected) in [
            (
                "text/html",
                "<html><body><!-- stuff --><script>window.load()</script></body></html>",
                Outcome::Empty,
            ),
            (
                "text/html",
                "<title>Just a moment...</title><p>Wait</p>",
                Outcome::AccessRestricted,
            ),
            (
                "text/html",
                "<head><title>Flights</title></head><body><p>Fare ¥500</p></body>",
                Outcome::Content,
            ),
            (
                "application/json",
                "{\"available\":false}",
                Outcome::Content,
            ),
            ("application/json", "", Outcome::Empty),
        ] {
            assert_eq!(classify(media_type, body), expected);
        }
        for (code, expected) in [
            (404, Outcome::Unavailable),
            (403, Outcome::AccessRestricted),
            (429, Outcome::AccessRestricted),
            (503, Outcome::TransientFailure),
        ] {
            assert_eq!(
                status_outcome(StatusCode::from_u16(code).unwrap()),
                expected
            );
        }
    }

    #[test]
    fn allows_only_public_http_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.3.4.5",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_ip("93.184.215.14".parse().unwrap()));
        assert!(public_ip("2606:4700::1".parse().unwrap()));
        for text in [
            "file:///etc/hosts",
            "https://name:pass@example.com",
            "https://example.com:8443",
        ] {
            assert!(!allowed_url(&Url::parse(text).unwrap()), "{text}");
        }
    }
}

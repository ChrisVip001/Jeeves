//! Pure URL and query rules shared by the built-in web tools and MCP search: page identity,
//! duplicate-lead keys, `site:` scopes and the RFC 3986 escaping both sides use.

pub fn parse_source_url(text: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()).then_some(url)
}

/// Normalize the URL used for page identity without ignoring its query.
pub fn canonical_source_url(text: &str) -> Option<String> {
    let mut url = parse_source_url(text)?;
    url.set_fragment(None);
    Some(url.to_string())
}

/// Compare search leads without spending separate result slots on known campaign tags.
/// The key is not a navigable URL; results retain their original source URL.
pub fn search_source_key(text: &str) -> Option<String> {
    parse_source_url(text).map(search_url_key)
}

pub fn search_url_key(mut url: reqwest::Url) -> String {
    url.set_fragment(None);
    if let Some(query) = url.query() {
        let kept = query
            .split('&')
            .filter(|pair| {
                let key = pair.split_once('=').map_or(*pair, |(key, _)| key);
                !matches!(
                    key,
                    "utm_source"
                        | "utm_medium"
                        | "utm_campaign"
                        | "utm_term"
                        | "utm_content"
                        | "utm_id"
                )
            })
            .collect::<Vec<_>>();
        let filtered = kept.join("&");
        if filtered.len() != query.len() {
            url.set_query((!kept.is_empty()).then_some(filtered.as_str()));
        }
    }
    url.to_string()
}

/// URL encoding (everything outside RFC 3986 unreserved chars gets escaped). Public for
/// jeeves-mcp — OAuth's authorize URL and search jumps share the rule;
/// hand-copying it twice only drifts apart.
pub fn urlencode(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// URL decode: `%XX` and `+` (space). Paired with [`urlencode`].
pub fn urldecode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy_owned(out)
}

/// A repeated identical site scope must not turn a scoped query into a broad one.
pub fn single_site_scope(query: &str) -> Option<reqwest::Url> {
    let mut sites = query.split_whitespace().filter_map(|term| {
        let prefix = term.get(..5)?;
        prefix.eq_ignore_ascii_case("site:").then(|| &term[5..])
    });
    let parse = |site| reqwest::Url::parse(&format!("https://{site}")).ok();
    let scope = parse(sites.next()?)?;
    for site in sites {
        let other = parse(site)?;
        if other.host_str() != scope.host_str()
            || other.path().trim_end_matches('/') != scope.path().trim_end_matches('/')
        {
            return None;
        }
    }
    Some(scope)
}

pub fn matches_site(query: &str, link: &str) -> bool {
    single_site_scope(query).is_none_or(|scope| matches_scope(&scope, link))
}

pub fn matches_scope(scope: &reqwest::Url, link: &str) -> bool {
    let Some(domain) = scope.host_str() else {
        return true;
    };
    let Ok(url) = reqwest::Url::parse(link) else {
        return false;
    };
    let path = scope.path().trim_end_matches('/');
    url.host_str()
        .is_some_and(|host| host == domain || host.ends_with(&format!(".{domain}")))
        && (url.path() == path
            || url
                .path()
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/')))
}

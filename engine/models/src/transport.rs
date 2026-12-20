use std::{error::Error as _, io};

/// Only fixed diagnostics leave the adapter. HTTP error chains can include
/// endpoint URLs, proxy credentials, or arbitrary peer-provided text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransportFailure {
    #[error("request timed out")]
    Timeout,
    #[error("DNS lookup failed")]
    Dns,
    #[error("the server refused the connection")]
    Refused,
    #[error("the server or network is unreachable")]
    Unreachable,
    #[error("the connection was reset or closed unexpectedly")]
    Disconnected,
    #[error("TLS handshake or certificate verification failed")]
    Tls,
    #[error("the proxy requires authentication")]
    ProxyAuth,
    #[error("the proxy could not establish a tunnel")]
    Proxy,
    #[error("could not connect to the server; check the endpoint, network or proxy")]
    Connect,
    #[error("the network request failed; check the connection or provider status")]
    Other,
}

impl TransportFailure {
    pub(crate) fn from_reqwest(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::Timeout;
        }
        let mut cause = error.source();
        while let Some(err) = cause {
            if err.is::<rustls::Error>() {
                return Self::Tls;
            }
            if let Some(io) = err.downcast_ref::<io::Error>() {
                if io
                    .get_ref()
                    .is_some_and(|inner| inner.is::<rustls::Error>())
                {
                    return Self::Tls;
                }
                use io::ErrorKind::*;
                match io.kind() {
                    ConnectionRefused => return Self::Refused,
                    HostUnreachable | NetworkUnreachable | NetworkDown => return Self::Unreachable,
                    ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => {
                        return Self::Disconnected;
                    }
                    _ => {}
                }
            }
            // The DNS wrapper is not exposed as a distinct error type. Match
            // fixed labels, never copy the dependency's error text to the UI.
            match err.to_string().as_str() {
                "dns error" => return Self::Dns,
                "tunnel error: proxy authorization required" => return Self::ProxyAuth,
                "tunnel error: unsuccessful" | "tunnel error: proxy response headers too long" => {
                    return Self::Proxy;
                }
                _ => {}
            }
            cause = err.source();
        }
        if error.is_connect() {
            Self::Connect
        } else {
            Self::Other
        }
    }
}

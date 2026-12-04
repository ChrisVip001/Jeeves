//! The one interface for connectors that a person authorizes in the browser.
//!
//! A connector declares `auth: oauth` in its manifest and registers an [`Authorizer`] here.
//! Hosts look it up by connector id; they never name a concrete connector.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;

/// Receives the HTTPS authorization URL once the provider has prepared it.
pub type Ready<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// A sign-in that passed its configuration checks and is ready to open the browser flow.
pub trait SignIn: Send {
    /// Run the browser authorization. Returns whether credentials were stored.
    fn run<'a>(
        self: Box<Self>,
        home: &'a Path,
        ready: Ready<'a>,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

pub trait Authorizer: Send + Sync {
    /// Connector id without the `connector:` prefix, matching the manifest id.
    fn id(&self) -> &'static str;

    /// Check that the local configuration allows browser sign-in and return the sign-in to run.
    /// The error is shown to the person who pressed Authorize, so it must not carry secrets.
    fn prepare(&self, home: &Path) -> Result<Box<dyn SignIn>, String>;
}

struct Feishu;

struct FeishuSignIn(crate::FeishuConfig);

impl SignIn for FeishuSignIn {
    fn run<'a>(
        self: Box<Self>,
        home: &'a Path,
        ready: Ready<'a>,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            crate::feishu_oauth::login_with(&self.0, home, ready)
                .await
                .is_ok()
        })
    }
}

impl Authorizer for Feishu {
    fn id(&self) -> &'static str {
        "feishu"
    }

    fn prepare(&self, home: &Path) -> Result<Box<dyn SignIn>, String> {
        let config = crate::config::load(home)
            .map_err(|_| "invalid connector configuration")?
            .feishu
            .ok_or("Feishu is not configured")?;
        if config.identity() != Ok("user") || !https(&config.base_url) {
            return Err("configure Feishu as a user with an HTTPS service URL first".into());
        }
        Ok(Box::new(FeishuSignIn(config)))
    }
}

/// Mail and calendar sign in through the generic OAuth2 + PKCE flow against the provider app
/// registered in `connectors.json`.
struct Provider {
    id: &'static str,
    usage: crate::oauth2::Use,
}

struct ProviderSignIn {
    id: &'static str,
    usage: crate::oauth2::Use,
    app: crate::oauth2::OAuthApp,
}

impl SignIn for ProviderSignIn {
    fn run<'a>(
        self: Box<Self>,
        home: &'a Path,
        ready: Ready<'a>,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            crate::oauth2::login(&self.app, self.usage, home, self.id, ready)
                .await
                .is_ok()
        })
    }
}

impl Authorizer for Provider {
    fn id(&self) -> &'static str {
        self.id
    }

    fn prepare(&self, home: &Path) -> Result<Box<dyn SignIn>, String> {
        let config = crate::config::load(home).map_err(|_| "invalid connector configuration")?;
        let app = match self.usage {
            crate::oauth2::Use::Mail => config.email.map(|c| c.oauth),
            crate::oauth2::Use::Calendar => config.calendar.and_then(|c| c.oauth),
        }
        .ok_or("configure the OAuth app for this connector first")?;
        Ok(Box::new(ProviderSignIn {
            id: self.id,
            usage: self.usage,
            app,
        }))
    }
}

fn https(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

static REGISTERED: &[&dyn Authorizer] = &[
    &Feishu,
    &Provider {
        id: "email",
        usage: crate::oauth2::Use::Mail,
    },
    &Provider {
        id: "calendar",
        usage: crate::oauth2::Use::Calendar,
    },
];

/// The authorizer registered for a connector id, if the connector supports browser sign-in.
pub fn authorizer(id: &str) -> Option<&'static dyn Authorizer> {
    REGISTERED.iter().copied().find(|a| a.id() == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_connectors_have_an_authorizer() {
        assert!(authorizer("feishu").is_some());
        assert!(authorizer("email").is_some());
        assert!(authorizer("calendar").is_some());
        assert!(authorizer("notion").is_none());
    }

    #[test]
    fn an_unconfigured_connector_refuses_to_prepare() {
        let home = tempfile::tempdir().unwrap();
        let error = authorizer("feishu").unwrap().prepare(home.path()).err();
        assert_eq!(error.as_deref(), Some("Feishu is not configured"));
    }
}

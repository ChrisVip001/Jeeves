use super::PushHost;
use crate::rpc_error::internal;
use anyhow::{Result, anyhow, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use jeeves_protocol::*;
use jeeves_state::approval_push as push;
use ring::{
    rand::SystemRandom,
    signature::{self, EcdsaKeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};

const SIGNER: &str = "webpush:vapid";
pub(super) fn slot(grant: &str, sequence: i32) -> String {
    format!("webpush:sub:{grant}:{sequence}")
}

impl PushHost {
    pub(super) fn signer(&self, create: bool) -> Result<EcdsaKeyPair> {
        let home = &self.home;
        let mut store = self
            .secrets
            .lock()
            .map_err(|_| anyhow!("Credential store unavailable"))?;
        let rng = SystemRandom::new();
        let algorithm = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let der = match store.get(home, SIGNER) {
            Some(value) => B64
                .decode(value)
                .map_err(|_| anyhow!("Invalid stored VAPID key"))?,
            None if create => {
                let der = EcdsaKeyPair::generate_pkcs8(algorithm, &rng)
                    .map_err(|_| anyhow!("Cannot create VAPID key"))?;
                store
                    .put(home, SIGNER, &B64.encode(der.as_ref()))
                    .map_err(|_| anyhow!("Cannot save VAPID key"))?;
                der.as_ref().to_vec()
            }
            None => anyhow::bail!("VAPID key unavailable"),
        };
        EcdsaKeyPair::from_pkcs8(algorithm, &der, &rng).map_err(|_| anyhow!("Invalid VAPID key"))
    }

    pub(crate) fn public_key(&self) -> Result<ApprovalPushKeyResponse, ErrorObject> {
        let Some(contact) = self.contact.as_deref() else {
            return Ok(ApprovalPushKeyResponse { public_key: None });
        };
        let url = reqwest::Url::parse(contact)
            .map_err(|_| internal("Expected a mailto or HTTPS Web Push contact"))?;
        if !(url.scheme() == "mailto" && url.path().contains('@')
            || url.scheme() == "https" && url.host().is_some())
        {
            return Err(internal("Expected a mailto or HTTPS Web Push contact"));
        }
        let key = self.signer(true).map_err(internal)?;
        Ok(ApprovalPushKeyResponse {
            public_key: Some(B64.encode(key.public_key().as_ref())),
        })
    }

    pub(crate) async fn subscribe(
        &self,
        p: ApprovalPushSubscribeParams,
    ) -> Result<DeviceReportResponse, ErrorObject> {
        let denied = || ErrorObject {
            code: codes::INVALID_PARAMS,
            message: "Push subscription denied".into(),
            data: None,
        };
        if self.contact.is_none()
            || p.endpoint.len() > 4096
            || p.p256dh.len() != 87
            || p.auth.len() != 22
            || p.signature.len() != 88
            || p.device_id.len() != 44
        {
            return Err(denied());
        }
        let payload = serde_json::to_vec(&(
            "jeeves.approval.push.v1",
            &p.device_id,
            &p.grant_id,
            p.generation,
            p.sequence,
            &p.endpoint,
            &p.p256dh,
            &p.auth,
        ))
        .map_err(internal)?;
        signature::UnparsedPublicKey::new(
            &signature::ED25519,
            STANDARD.decode(&p.device_id).map_err(|_| denied())?,
        )
        .verify(
            &payload,
            &STANDARD.decode(&p.signature).map_err(|_| denied())?,
        )
        .map_err(|_| denied())?;
        let sub = Subscription {
            endpoint: p.endpoint,
            p256dh: p.p256dh,
            auth: p.auth,
        };
        sub.endpoint().map_err(internal)?;
        let (key, auth) = sub.keys().map_err(internal)?;
        super::wire::encrypt(&key, &auth, Vec::new()).map_err(internal)?;
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(internal)?;
        let old = push::replaceable_subscription(
            &mut tx,
            &p.device_id,
            &p.grant_id,
            p.generation,
            p.sequence,
        )
        .await
        .map_err(internal)?
        .ok_or_else(denied)?;
        let secret = serde_json::to_string(&sub).map_err(internal)?;
        self.secrets
            .lock()
            .map_err(|_| internal("Credential store unavailable"))?
            .put(&self.home, &slot(&p.grant_id, p.sequence), &secret)
            .map_err(|_| internal("Could not save push subscription"))?;
        push::record_subscription(&mut tx, &p.device_id, p.sequence)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        if let Some(seq) = old {
            self.forget(&p.grant_id, seq);
        }
        Ok(DeviceReportResponse {
            sequence: p.sequence,
        })
    }

    pub(crate) fn forget(&self, grant: &str, seq: i32) {
        if !self
            .secrets
            .lock()
            .is_ok_and(|mut store| store.remove(&self.home, &slot(grant, seq)).is_ok())
        {
            eprintln!(
                "(jeeves) could not remove inactive push subscription from the credential store"
            );
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Subscription {
    pub(super) endpoint: String,
    pub(super) p256dh: String,
    pub(super) auth: String,
}
impl Subscription {
    pub(super) fn endpoint(&self) -> Result<reqwest::Url> {
        let url =
            reqwest::Url::parse(&self.endpoint).map_err(|_| anyhow!("Invalid push endpoint"))?;
        ensure!(
            url.scheme() == "https"
                && url
                    .host_str()
                    .is_some_and(|host| host.ends_with(".push.apple.com"))
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && url.path() != "/",
            "Expected an Apple Web Push subscription"
        );
        Ok(url)
    }
    pub(super) fn keys(&self) -> Result<(Vec<u8>, Vec<u8>)> {
        let decode = |text: &str| {
            B64.decode(text)
                .map_err(|_| anyhow!("Invalid push subscription keys"))
        };
        let key = decode(&self.p256dh)?;
        let auth = decode(&self.auth)?;
        ensure!(
            key.len() == 65 && key[0] == 4 && auth.len() == 16,
            "Invalid push subscription keys"
        );
        Ok((key, auth))
    }
}

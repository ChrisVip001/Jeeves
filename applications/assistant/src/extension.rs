//! The contract the JSON-RPC host mounts at boot.
use crate::completion_delivery;
use crate::error::{internal, invalid};
use crate::host::AssistantHost;
use crate::responsibility;
use crate::scheduler;
use chrono::Utc;
use jeeves_protocol::{
    ErrorObject, ResponsibilityAmendParams, ResponsibilityContract, ResponsibilityDecision,
    ResponsibilityEvent, ResponsibilityReportsParams, ResponsibilitySetPausedParams, codes,
    methods,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;

pub trait AssistantExtension<H: AssistantHost> {
    fn start_completion_delivery(&self, host: &H);
    fn flush_completions<'a>(
        &'a self,
        host: &'a H,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
    fn attach_scheduler(&self, host: Box<dyn AssistantHost>);
    fn responsibility<'a>(
        &'a self,
        host: &'a H,
        method: &'a str,
        params: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Value>, ErrorObject>> + Send + 'a>>;
}

pub struct DefaultAssistant;

fn parse<T: DeserializeOwned>(params: Option<&Value>, method: &str) -> Result<T, ErrorObject> {
    let value = params.cloned().unwrap_or_else(|| serde_json::json!({}));
    serde_json::from_value(value).map_err(|error| ErrorObject {
        code: codes::INVALID_PARAMS,
        message: format!("{method} got bad parameters: {error}"),
        data: None,
    })
}

fn value<T: Serialize>(result: T) -> Result<Option<Value>, ErrorObject> {
    serde_json::to_value(result).map(Some).map_err(internal)
}

impl<H: AssistantHost> AssistantExtension<H> for DefaultAssistant {
    fn start_completion_delivery(&self, host: &H) {
        completion_delivery::start(
            host.completions(),
            host.notifier().as_ref(),
            host.completion_lock(),
            host.settings().home,
        );
    }

    fn flush_completions<'a>(
        &'a self,
        host: &'a H,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(completion_delivery::flush(host))
    }

    fn attach_scheduler(&self, host: Box<dyn AssistantHost>) {
        scheduler::attach_scheduler(host);
    }

    fn responsibility<'a>(
        &'a self,
        host: &'a H,
        method: &'a str,
        params: Option<&'a Value>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Value>, ErrorObject>> + Send + 'a>> {
        Box::pin(async move {
            let now = Utc::now();
            match method {
                methods::RESPONSIBILITY_REPORTS => value(
                    responsibility::worker::reports(
                        host,
                        &parse::<ResponsibilityReportsParams>(params, method)?.id,
                    )
                    .await
                    .map_err(internal)?,
                ),
                methods::RESPONSIBILITY_PREPARE => value(responsibility::prepare(
                    parse::<ResponsibilityContract>(params, method)?,
                    now,
                )?),
                methods::RESPONSIBILITY_REVIEWS => {
                    value(responsibility::reviews::list(host).await?)
                }
                methods::RESPONSIBILITY_EVENT => value(
                    responsibility::events::admit(
                        host,
                        parse::<ResponsibilityEvent>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_DECIDE => value(
                    responsibility::reviews::decide(
                        host,
                        parse::<ResponsibilityDecision>(params, method)?,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_SAMPLE => value(
                    responsibility::sample(
                        host,
                        parse::<ResponsibilityContract>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_AMEND => value(
                    responsibility::amend(
                        host,
                        parse::<ResponsibilityAmendParams>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_REGISTER => value(
                    responsibility::register(
                        host,
                        parse::<ResponsibilityContract>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_SET_PAUSED => value(
                    responsibility::set_paused(
                        host,
                        parse::<ResponsibilitySetPausedParams>(params, method)?,
                        now,
                    )
                    .await?,
                ),
                methods::RESPONSIBILITY_LIST => {
                    if params.is_some_and(|p| {
                        !(p.is_null() || p.as_object().is_some_and(|obj| obj.is_empty()))
                    }) {
                        return Err(invalid(format!("{method} takes no parameters")));
                    }
                    value(responsibility::list(host, now).await?)
                }
                _ => Ok(None),
            }
        })
    }
}

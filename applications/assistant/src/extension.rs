//! The contract the JSON-RPC host mounts at boot.
use crate::completion_delivery;
use crate::host::AssistantHost;
use std::future::Future;
use std::pin::Pin;

pub trait AssistantExtension<H: AssistantHost> {
    fn start_completion_delivery(&self, host: &H);
    fn flush_completions<'a>(
        &'a self,
        host: &'a H,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

pub struct DefaultAssistant;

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
}

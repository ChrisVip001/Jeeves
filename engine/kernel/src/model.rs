use crate::{Action, Call, Observation};
/// A reported zero and unavailable usage are distinct. Subcounts are not additive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
pub struct Usage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached: Option<u64>,
    pub reasoning: Option<u64>,
}

/// The opaque continuation belongs to one model and one run. Never log replies.
#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone)]
pub struct Reply<S> {
    pub text: String,
    pub calls: Vec<Call>,
    pub state: S,
    pub usage: Usage,
}

#[cfg_attr(feature = "snapshot", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone)]
pub struct Exchange<S> {
    pub reply: Reply<S>,
    pub observations: Vec<Observation>,
}

pub struct Request<'a, S> {
    pub prompt: &'a str,
    pub action: Option<&'a Action>,
    pub history: &'a [Exchange<S>],
    /// Data URLs (`data:image/...;base64,...`) attached to the initial prompt.
    pub images: &'a [String],
}

pub trait Model {
    type State;
    type Error;

    /// Optional host input at a complete exchange boundary.
    fn take_input(&mut self) -> Option<Self::State> {
        None
    }

    /// Return a complete decision. A partial stream is an error, even after a complete call.
    fn complete(
        &mut self,
        request: Request<'_, Self::State>,
    ) -> impl Future<Output = Result<Reply<Self::State>, Self::Error>> + Send;
}

impl<M: Model + Send + ?Sized> Model for &mut M
where
    M::State: Send + Sync,
{
    type State = M::State;
    type Error = M::Error;

    fn take_input(&mut self) -> Option<Self::State> {
        (**self).take_input()
    }

    async fn complete(
        &mut self,
        request: Request<'_, Self::State>,
    ) -> Result<Reply<Self::State>, Self::Error> {
        (**self).complete(request).await
    }
}

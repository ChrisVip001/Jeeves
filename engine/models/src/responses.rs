//! A single Responses lane. Ordinary decisions use fresh, stateless inputs.
//! Only an interrupted generation may acquire a steering continuation.
use super::{Client, Error, Provider, Reply, Request, RequestEvent, TransportFailure, gpt};
use futures_util::{SinkExt, StreamExt};
use reqwest::{StatusCode, Url, header};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::{task::JoinSet, time::timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::Role,
    },
};

type Socket = WebSocketStream<reqwest::Upgraded>;

#[cfg(test)]
mod tests;

struct Lane {
    socket: Socket,
    model: String,
    url: Url,
    headers: header::HeaderMap,
    active: Option<String>,
    idle_since: Instant,
}

/// Owned by one interactive host session. Never shared across clients.
#[derive(Default)]
pub struct ResponsesSession {
    lane: Option<Lane>,
    opening: JoinSet<Option<Lane>>,
    allow_upgrade: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    http_only: bool,
    created: Option<Box<dyn Fn(bool) + Send + Sync>>,
    first_delta: Option<Duration>,
}

const TIMEOUT: Error = Error::Interrupted(TransportFailure::Timeout);
const CLOSED: Error = Error::Interrupted(TransportFailure::Disconnected);

fn connection_headers(request: &reqwest::Request) -> header::HeaderMap {
    let mut headers = request.headers().clone();
    headers.remove(header::CONTENT_TYPE);
    headers.remove(header::CONTENT_LENGTH);
    headers
}

async fn upgrade(client: &Client, request: &reqwest::Request) -> Option<Lane> {
    // Use the same HTTP client, destination, TLS, proxy and identity as SSE.
    // The handshake never contains the input or initiates a generation.
    let url = request.url().clone();
    let headers = connection_headers(request);
    let key = generate_key();
    let response = client
        .http
        .get(url.clone())
        .headers(headers.clone())
        .version(reqwest::Version::HTTP_11)
        .header(header::UPGRADE, "websocket")
        .header(header::CONNECTION, "Upgrade")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, &key)
        .send()
        .await
        .ok()?;
    let h = response.headers();
    if response.status() != StatusCode::SWITCHING_PROTOCOLS
        || !h
            .get(header::UPGRADE)?
            .as_bytes()
            .eq_ignore_ascii_case(b"websocket")
        || !h
            .get(header::CONNECTION)?
            .as_bytes()
            .eq_ignore_ascii_case(b"upgrade")
        || h.get(header::SEC_WEBSOCKET_ACCEPT)? != derive_accept_key(key.as_bytes()).as_str()
        || h.contains_key(header::SEC_WEBSOCKET_EXTENSIONS)
        || h.contains_key(header::SEC_WEBSOCKET_PROTOCOL)
    {
        return None;
    }
    let stream = response.upgrade().await.ok()?;
    let socket = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
    Some(Lane {
        socket,
        model: client.model.clone(),
        url,
        headers,
        active: None,
        idle_since: Instant::now(),
    })
}

type Admission<'a> = &'a (dyn Fn(usize) -> bool + Sync);

fn reserve(client: &Client, allow: Admission<'_>, bytes: usize) -> Result<(), Error> {
    if !allow(bytes) {
        return Err(Error::NotSent);
    }
    if let Some(observer) = &client.requests {
        observer(RequestEvent::Started { retry: false });
    }
    Ok(())
}

// A desktop view may expire while a request is in flight. Do not replay
// its pixels through the ordinary retry policy on a dropped stream.
async fn http_once(
    client: &Client,
    request: reqwest::Request,
    allow: Admission<'_>,
) -> Result<Reply<Value>, Error> {
    reserve(
        client,
        allow,
        request
            .body()
            .and_then(|b| b.as_bytes())
            .ok_or(Error::Configuration)?
            .len(),
    )?;
    let response = client
        .http
        .execute(request)
        .await
        .map_err(|e| Error::Transport(TransportFailure::from_reqwest(&e)))?;
    client.receive(response).await
}

async fn send(
    socket: &mut Socket,
    body: &Value,
    allow: Admission<'_>,
    start: Option<&Client>,
) -> Result<(), Error> {
    let message = body.to_string();
    if let Some(client) = start {
        reserve(client, allow, message.len())?;
    } else if !allow(message.len()) {
        return Err(Error::NotSent);
    }
    timeout(
        Duration::from_secs(15),
        socket.send(Message::Text(message.into())),
    )
    .await
    .map_err(|_| TIMEOUT)?
    .map_err(|_| CLOSED)
}

async fn event(socket: &mut Socket) -> Result<Value, Error> {
    loop {
        match socket.next().await.ok_or(CLOSED)?.map_err(|_| CLOSED)? {
            Message::Text(s) => {
                let item: Value = serde_json::from_str(&s).map_err(|_| Error::InvalidResponse)?;
                // The login gateway may send metadata before response.created.
                if matches!(
                    item["type"].as_str(),
                    Some(
                        "codex.rate_limits"
                            | "codex.response.metadata"
                            | "rate_limits.updated"
                            | "response.metadata"
                            | "responsesapi.websocket_timing"
                    )
                ) {
                    continue;
                }
                return Ok(item);
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => return Err(CLOSED),
        }
    }
}

fn id(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidResponse)
}

fn reported(client: &Client, response: &Value) {
    if let Some(observer) = &client.requests {
        observer(RequestEvent::Reported(gpt::reported_usage(
            &response["usage"],
        )));
    }
}

impl ResponsesSession {
    /// Use the same request contract on connections without a WebSocket upgrade.
    pub fn http_only() -> Self {
        Self {
            http_only: true,
            ..Self::default()
        }
    }

    /// Report only confirmed WebSocket response starts. True means the
    /// server has started the successor of an accepted correction.
    pub fn on_created(&mut self, notify: impl Fn(bool) + Send + Sync + 'static) {
        self.created = Some(Box::new(notify));
    }

    /// Discard all pending steering and connection-local state on takeover.
    pub fn reset(&mut self) {
        self.lane = None;
        self.first_delta = None;
        // Dropping the set aborts the optional handshake as well. Never
        // leave a detached connection job after a grant has been withdrawn.
        self.opening = JoinSet::new();
    }

    pub fn connected(&self) -> bool {
        self.lane.is_some()
    }

    /// First non-empty text or function argument fragment in the last
    /// WebSocket call. Timing only. No partial tool input is published.
    pub fn first_delta(&self) -> Option<Duration> {
        self.first_delta
    }

    /// A host may also count transport setup against an external wire
    /// attempt limit. Upgrade requests never count as generations.
    pub fn allow_upgrade(&mut self, admit: impl Fn() -> bool + Send + Sync + 'static) {
        self.allow_upgrade = Some(Box::new(admit));
    }

    /// Overlap an authorized session's handshake with audio, capture,
    /// and the first observation. A stalled GET must never block input
    /// monitoring or cancellation. Never send a prompt or pixels here.
    pub fn start_preconnect(&mut self, client: &Client) -> Result<(), Error> {
        // The first words can arrive long after the grant. Collect a
        // completed upgrade without blocking so a now-idle connection may
        // be replaced while the microphone is still receiving speech.
        if let Some(attempt) = self.opening.try_join_next() {
            self.lane = attempt.ok().flatten();
            self.http_only = self.lane.is_none();
        }
        if self.http_only || !self.opening.is_empty() {
            return Ok(());
        }
        if client.provider != Provider::Gpt {
            return Err(Error::Configuration);
        }
        let request = client
            .request_builder(&client.responses_endpoint())?
            .build()
            .map_err(|_| Error::Configuration)?;
        if self
            .lane
            .as_ref()
            .is_some_and(|l| l.reusable(client, &request))
        {
            return Ok(());
        }
        self.lane = None;
        if self.allow_upgrade.as_ref().is_some_and(|allow| !allow()) {
            return Err(Error::NotSent);
        }
        let client = client.clone();
        self.opening.spawn(async move {
            timeout(Duration::from_secs(4), upgrade(&client, &request))
                .await
                .ok()
                .flatten()
        });
        Ok(())
    }

    pub async fn preconnect(&mut self, client: &Client) -> Result<(), Error> {
        self.start_preconnect(client)?;
        if let Some(attempt) = self.opening.join_next().await {
            self.lane = attempt.ok().flatten();
            self.http_only = self.lane.is_none();
        }
        Ok(())
    }

    /// The host drops this future to revoke a decision. A replacement request
    /// can steer only after response.created and before its terminal event.
    pub async fn complete_if(
        &mut self,
        client: &mut Client,
        req: Request<'_, Value>,
        allow: &(dyn Fn(usize) -> bool + Sync),
    ) -> Result<Reply<Value>, Error> {
        let started_at = Instant::now();
        self.first_delta = None;
        if client.provider != Provider::Gpt {
            return Err(Error::Configuration);
        }
        let request = client.prepare(&req)?;
        self.preconnect(client).await?;
        // A prepared socket may predate a token rotation, long pause or
        // route change. Check the actual outgoing request before use.
        if self
            .lane
            .as_ref()
            .is_some_and(|l| !l.reusable(client, &request))
        {
            self.lane = None;
            self.preconnect(client).await?;
        }
        let Some(mut lane) = self.lane.take() else {
            return http_once(client, request, allow).await;
        };
        let bytes = request
            .body()
            .and_then(|b| b.as_bytes())
            .ok_or(Error::Configuration)?;
        let mut body: Value = serde_json::from_slice(bytes).map_err(|_| Error::Configuration)?;
        body.as_object_mut()
            .ok_or(Error::Configuration)?
            .remove("stream");
        body["type"] = "response.create".into();
        // Take the socket out during all writes and unfinished handshakes.
        // Cancellation there drops the lane rather than reusing a half-write.
        let steering = lane.active.is_some();
        let started = timeout(Duration::from_secs(60), lane.start(client, body, allow))
            .await
            .unwrap_or(Err(TIMEOUT));
        match started {
            Ok(Some(response)) => {
                lane.active = Some(response);
                if let Some(notify) = &self.created {
                    notify(steering);
                }
            }
            Ok(None) => {
                // Explicit rejection of the correction. No queued input or
                // dispatched tool is retried. Rebuild from the host's facts.
                self.http_only = true;
                return http_once(client, request, allow).await;
            }
            Err(error) => {
                self.http_only = true;
                return Err(error);
            }
        }
        self.lane = Some(lane);
        let result = timeout(
            Duration::from_secs(120),
            self.lane
                .as_mut()
                .unwrap()
                .finish(client, started_at, &mut self.first_delta),
        )
        .await
        .unwrap_or(Err(TIMEOUT));
        if result.is_err() {
            self.lane = None;
            self.http_only = true;
        }
        result
    }
}

impl Lane {
    fn reusable(&self, client: &Client, request: &reqwest::Request) -> bool {
        // Refresh only a quiet socket. A generation interrupted by voice
        // retains its response ID for steering, even during long dictation.
        (self.active.is_some() || self.idle_since.elapsed() < Duration::from_secs(45))
            && self.model == client.model
            && self.url == *request.url()
            && self.headers == connection_headers(request)
    }

    async fn start(
        &mut self,
        client: &Client,
        mut body: Value,
        allow: Admission<'_>,
    ) -> Result<Option<String>, Error> {
        let Some(parent) = self.active.take() else {
            send(&mut self.socket, &body, allow, Some(client)).await?;
            let first = event(&mut self.socket).await?;
            if first["type"] != "response.created" {
                return Err(Error::InvalidResponse);
            }
            return Ok(Some(id(&first["response"]["id"])?.to_owned()));
        };

        // A correction is a user message plus its new view. Never include the
        // old prompt, tool outputs, or another copy of already accepted input.
        let input = body["input"].as_array().ok_or(Error::Configuration)?;
        let update = input.last_chunk::<2>().ok_or(Error::Configuration)?;
        if !update.iter().all(|item| item["role"] == "user") {
            return Err(Error::Configuration);
        }
        let correction =
            json!({"type":"response.steer","previous_response_id":parent,"input":update});
        send(&mut self.socket, &correction, allow, Some(client)).await?;
        let mut accepted = None;
        let mut ended = false;
        let mut calls = Vec::new();
        let mut filled = false;
        loop {
            let e = event(&mut self.socket).await?;
            let steer = &e["steer"];
            let response = &e["response"];
            match id(&e["type"])? {
                "response.steer.accepted"
                    if steer["previous_response_id"] == parent && accepted.is_none() =>
                {
                    accepted = Some(id(&steer["id"])?.to_owned());
                }
                "response.steer.failed"
                    if !filled
                        && steer["previous_response_id"] == parent
                        && accepted.as_deref() == steer["id"].as_str()
                        && steer["input"] == correction["input"]
                        && e["error"].is_object() =>
                {
                    return Ok(None);
                }
                "response.incomplete" | "response.completed"
                    if !ended && response["id"] == parent =>
                {
                    reported(client, response);
                    if e["type"] == "response.incomplete" {
                        if response["incomplete_details"]["reason"] != "steered" {
                            return Err(gpt::incomplete_error(response));
                        }
                    } else {
                        calls = gpt::decode(response)?.calls;
                    }
                    ended = true;
                }
                "response.steer.pending"
                    if ended
                        && !filled
                        && accepted.is_some()
                        && accepted.as_deref() == steer["id"].as_str()
                        && steer["previous_response_id"] == parent =>
                {
                    // The old generation never crossed complete_if, so none of
                    // its calls can have reached the environment.
                    let required = e["required_input"]
                        .as_array()
                        .ok_or(Error::InvalidResponse)?;
                    if calls.is_empty()
                        || calls.len() != required.len()
                        || !calls.iter().all(|call| {
                            required.iter().any(|slot| {
                                slot["type"] == "function_call_output"
                                    && slot["call_id"] == call.id
                                    && slot["name"] == call.name
                            })
                        })
                    {
                        return Err(Error::InvalidResponse);
                    }
                    body["previous_response_id"] = parent.clone().into();
                    body["input"] = Value::Array(
                        calls
                            .iter()
                            .map(|c| {
                                json!({
                                    "type":"function_call_output","call_id":c.id,
                                    "output":"Not executed: superseded by new user input."
                                })
                            })
                            .collect(),
                    );
                    // This supplies results for the already counted successor.
                    // Enforce the wire budget on this transmission too.
                    send(&mut self.socket, &body, allow, None).await?;
                    filled = true;
                }
                "response.created"
                    if accepted.is_some()
                        && ended
                        && (calls.is_empty() || filled)
                        && (response["previous_response_id"].is_null()
                            || response["previous_response_id"] == parent)
                        && response["id"] != parent =>
                {
                    return Ok(Some(id(&response["id"])?.to_owned()));
                }
                "error"
                | "response.failed"
                | "response.created"
                | "response.completed"
                | "response.incomplete"
                | "response.cancelled" => return Err(Error::InvalidResponse),
                kind if kind.starts_with("response.steer.") => return Err(Error::InvalidResponse),
                _ => {}
            }
        }
    }

    async fn finish(
        &mut self,
        client: &Client,
        started: Instant,
        first: &mut Option<Duration>,
    ) -> Result<Reply<Value>, Error> {
        loop {
            let e = event(&mut self.socket).await?;
            match id(&e["type"])? {
                "response.output_text.delta" | "response.function_call_arguments.delta" => {
                    if let Some(response) = e.get("response_id")
                        && Some(id(response)?) != self.active.as_deref()
                    {
                        return Err(Error::InvalidResponse);
                    }
                    let Some(text) = e["delta"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    first.get_or_insert_with(|| started.elapsed());
                    if e["type"] == "response.output_text.delta"
                        && let Some(observer) = &client.observer
                        && let Ok(mut emit) = observer.lock()
                    {
                        emit(super::Delta::Text(text.to_owned()));
                    }
                }
                "response.completed" | "response.incomplete" => {
                    let response = &e["response"];
                    if Some(id(&response["id"])?) != self.active.as_deref() {
                        return Err(Error::InvalidResponse);
                    }
                    self.active = None;
                    self.idle_since = Instant::now();
                    reported(client, response);
                    if e["type"] == "response.incomplete" {
                        return Err(gpt::incomplete_error(response));
                    }
                    return gpt::decode(response);
                }
                "error" | "response.failed" | "response.cancelled" | "response.created" => {
                    return Err(Error::InvalidResponse);
                }
                _ => {}
            }
        }
    }
}

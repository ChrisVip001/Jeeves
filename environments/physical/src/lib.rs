//! One virtual handoff bay and one host-authorized operation per journal.
//! Only the `act` adapter is exposed to a model. The host drives time, site
//! changes and the receiver independently, including while disconnected.
mod act;
pub mod device;
pub mod handoff;
pub mod protocol;
pub mod qualification;
use jeeves_runtime::Store;
use serde::{Deserialize, Serialize};
use std::{io, path::Path, sync::Arc};
pub const DEVICE: &str = "sim://handoff-bay";
pub const FRESH_FOR: u64 = 5;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Simulation,
}
/// Bound once by the host. An operation ID or a model call cannot grant access.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub requester: String,
    pub goal: String,
    pub revision: u64,
    pub operation: String,
    pub parcel: String,
    pub destination: String,
    pub expires_at: u64,
    pub device: String,
}
impl Grant {
    pub fn new(
        requester: &str,
        goal: &str,
        operation: &str,
        parcel: &str,
        destination: &str,
        expires_at: u64,
    ) -> Self {
        Self {
            requester: requester.into(),
            goal: goal.into(),
            revision: 1,
            operation: operation.into(),
            parcel: parcel.into(),
            destination: destination.into(),
            expires_at,
            device: DEVICE.into(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Idle,
    Running,
    CancelRequested,
    Cancelled,
    Succeeded,
    Failed,
    /// A remote view only. The simulated device retains its own state.
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Condition {
    Ready,
    Moved,
    Unlocated,
    RecipientUnverified,
    Busy,
    RangeChanged,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub source: Source,
    pub device: String,
    pub operation: String,
    pub object: String,
    pub destination: String,
    pub observation: String,
    pub captured_at: u64,
    pub valid_until: u64,
    pub frame: String,
    /// The virtual bay only models perfect localization or complete loss.
    pub localized: bool,
    pub condition: Condition,
    pub state: State,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub source: Source,
    pub device: String,
    pub requester: String,
    pub goal: String,
    pub revision: u64,
    pub operation: String,
    pub parcel: String,
    pub destination: String,
    pub at: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub source: Source,
    pub device: String,
    pub operation: String,
    pub state: State,
    /// Only a current, authorized observation can describe the scene.
    pub condition: Option<Condition>,
    pub last_seen: Option<u64>,
    pub receipt: Option<Receipt>,
    pub cancel_requested_at: Option<u64>,
    pub cancel_acknowledged_at: Option<u64>,
    pub stopped_at: Option<u64>,
    /// The parcel may still be off the tray even after a confirmed stop.
    pub staged: Option<bool>,
    pub failure: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Location {
    Tray,
    Staging,
    Delivered(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    Observe,
    Submit,
    Stage,
    Cancel,
    Acknowledge,
    Stop,
    Handoff,
    Failed,
    Query,
    Disconnect,
    Reconnect,
    LostReceipt,
    RevokeRead,
    RevokeAction,
    Site(Condition),
}
/// Local audit trail. It is deliberately inaccessible through act.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub source: Source,
    pub operation: String,
    pub at: u64,
    pub kind: EventKind,
    pub reading: Option<Reading>,
    pub state: State,
    pub location: Location,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub submissions: u64,
    pub handoffs: u64,
    pub queries: u64,
}
#[derive(Serialize, Deserialize)]
struct World {
    grant: Grant,
    now: u64,
    online: bool,
    readable: bool,
    authorized: bool,
    needs_query: bool,
    condition: Condition,
    latest: Option<Reading>,
    accepted: Option<Reading>,
    local: Report,
    location: Location,
    events: Vec<Event>,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "simulation grant invalid or expired",
    )
}
impl World {
    fn new(grant: Grant) -> Self {
        Self {
            local: Report {
                source: Source::Simulation,
                device: grant.device.clone(),
                operation: grant.operation.clone(),
                state: State::Idle,
                condition: None,
                last_seen: None,
                receipt: None,
                cancel_requested_at: None,
                cancel_acknowledged_at: None,
                stopped_at: None,
                staged: Some(false),
                failure: None,
            },
            grant,
            now: 0,
            online: true,
            readable: true,
            authorized: true,
            needs_query: false,
            condition: Condition::Ready,
            latest: None,
            accepted: None,
            location: Location::Tray,
            events: vec![],
        }
    }
    fn record(&mut self, kind: EventKind) {
        self.events.push(Event {
            source: Source::Simulation,
            operation: self.grant.operation.clone(),
            at: self.now,
            kind,
            reading: match kind {
                EventKind::Observe => self.latest.clone(),
                EventKind::Submit => self.accepted.clone(),
                _ => None,
            },
            state: self.local.state,
            location: self.location.clone(),
        });
    }
    fn can_read(&self) -> bool {
        self.readable && self.now < self.grant.expires_at
    }
    fn can_submit(&self) -> bool {
        self.authorized && self.online && !self.needs_query && self.local.state == State::Idle
    }
    fn report(&mut self) -> Report {
        if !self.online || self.needs_query || !self.can_read() {
            return Report {
                state: State::Unknown,
                condition: None,
                receipt: None,
                staged: None,
                failure: None,
                cancel_requested_at: None,
                cancel_acknowledged_at: None,
                stopped_at: None,
                ..self.local.clone()
            };
        }
        self.local.last_seen = Some(self.now);
        Report {
            condition: self
                .latest
                .as_ref()
                .filter(|r| self.now < r.valid_until)
                .map(|r| r.condition),
            ..self.local.clone()
        }
    }
    fn check_scene(&self, reading: &Reading) -> io::Result<()> {
        if !self.authorized || self.now >= self.grant.expires_at {
            return Err(denied());
        }
        if self.condition == Condition::RecipientUnverified {
            return Err(invalid("receiver confirmation needed"));
        }
        if self.condition != Condition::Ready || reading.valid_until <= self.now {
            return Err(invalid("scene changed or expired, observe again"));
        }
        Ok(())
    }
    fn request_cancel(&mut self) {
        if self.local.state == State::Running {
            self.local.state = State::CancelRequested;
            self.local.cancel_requested_at = Some(self.now);
            self.record(EventKind::Cancel);
        }
    }
    fn acknowledge(&mut self) -> io::Result<()> {
        if self.local.state != State::CancelRequested {
            return Err(invalid("no outstanding cancellation"));
        }
        if self.local.cancel_acknowledged_at.is_none() {
            self.local.cancel_acknowledged_at = Some(self.now);
            self.record(EventKind::Acknowledge);
        }
        Ok(())
    }
}
#[derive(Clone)]
pub struct Simulator {
    store: Arc<Store<Option<World>>>,
    grant: Grant,
}
impl Simulator {
    /// A restart reuses the original scope and revocations, even for old handles.
    pub fn open(path: impl AsRef<Path>, grant: Grant) -> io::Result<Self> {
        if grant.device != DEVICE
            || grant.revision == 0
            || grant.expires_at == 0
            || [
                &grant.requester,
                &grant.goal,
                &grant.operation,
                &grant.parcel,
                &grant.destination,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(denied());
        }
        let store = Store::<Option<World>>::open(path)?;
        store.update(|slot| {
            let world = slot.get_or_insert_with(|| World::new(grant.clone()));
            if world.grant != grant {
                return Err(denied());
            }
            Ok(())
        })?;
        Ok(Self {
            store: Arc::new(store),
            grant,
        })
    }
    /// The authorized remote view. Reading it never resolves a lost receipt.
    pub fn report(&self) -> io::Result<Report> {
        self.edit(&self.grant.operation, |world| {
            if !world.can_read() {
                return Err(denied());
            }
            Ok(world.report())
        })
    }
    fn edit<T>(
        &self,
        operation: &str,
        f: impl FnOnce(&mut World) -> io::Result<T>,
    ) -> io::Result<T> {
        self.store.update(|slot| {
            let world = slot.as_mut().ok_or_else(denied)?;
            if world.grant != self.grant || operation != world.grant.operation {
                return Err(denied());
            }
            f(world)
        })
    }
    pub fn observe(&self, operation: &str) -> io::Result<Reading> {
        self.edit(operation, |w| {
            if !w.can_read() {
                return Err(denied());
            }
            if !w.online || w.needs_query {
                return Err(invalid("unknown, query original result after reconnecting"));
            }
            let reading = Reading {
                source: Source::Simulation,
                device: w.grant.device.clone(),
                operation: operation.into(),
                object: w.grant.parcel.clone(),
                destination: w.grant.destination.clone(),
                observation: format!("obs-{}", w.events.len() + 1),
                captured_at: w.now,
                valid_until: w.now.saturating_add(FRESH_FOR).min(w.grant.expires_at),
                frame: "bay-local".into(),
                localized: w.condition != Condition::Unlocated,
                condition: w.condition,
                state: w.local.state,
            };
            w.latest = Some(reading.clone());
            w.local.last_seen = Some(w.now);
            w.record(EventKind::Observe);
            Ok(reading)
        })
    }
    pub fn submit(&self, reading: &Reading) -> io::Result<Report> {
        self.edit(&reading.operation, |w| {
            if !w.can_read() || !w.authorized {
                return Err(denied());
            }
            if !w.can_submit() {
                return Err(invalid(
                    "submission unavailable, query the original operation",
                ));
            }
            if w.latest.as_ref() != Some(reading) {
                return Err(invalid("wrong object or stale observation, observe again"));
            }
            w.check_scene(reading)?;
            w.accepted = w.latest.take();
            w.local.state = State::Running;
            w.record(EventKind::Submit);
            Ok(w.report())
        })
    }
    /// The only remote recovery operation. This never runs a skill.
    pub fn result(&self, operation: &str) -> io::Result<Report> {
        self.edit(operation, |w| {
            if !w.can_read() {
                return Err(denied());
            }
            if w.online {
                w.needs_query = false;
                w.record(EventKind::Query);
            }
            Ok(w.report())
        })
    }
    pub fn cancel(&self, operation: &str) -> io::Result<Report> {
        self.edit(operation, |w| {
            if !w.can_read() {
                return Err(denied());
            }
            if w.online {
                w.request_cancel();
            }
            Ok(w.report())
        })
    }
    /// Receiver fixture. Completion can win a race with an unconfirmed stop.
    pub fn finish(&self, operation: &str, lose_receipt: bool) -> io::Result<Report> {
        self.edit(operation, |w| {
            if !matches!(w.local.state, State::Running | State::CancelRequested) {
                return Err(invalid("operation is not running"));
            }
            let scene = w.accepted.as_ref().ok_or_else(|| invalid("scene changed"));
            if let Err(error) = scene.and_then(|reading| w.check_scene(reading)) {
                w.local.state = State::Failed;
                w.local.failure = Some(error.to_string());
                w.record(EventKind::Failed);
            } else {
                w.location = Location::Delivered(w.grant.destination.clone());
                w.local.staged = Some(false);
                w.local.state = State::Succeeded;
                w.local.receipt = Some(Receipt {
                    source: Source::Simulation,
                    device: w.grant.device.clone(),
                    requester: w.grant.requester.clone(),
                    goal: w.grant.goal.clone(),
                    revision: w.grant.revision,
                    operation: operation.into(),
                    parcel: w.grant.parcel.clone(),
                    destination: w.grant.destination.clone(),
                    at: w.now,
                });
                w.record(EventKind::Handoff);
            }
            if lose_receipt || !w.online {
                w.needs_query = true;
                w.record(EventKind::LostReceipt);
            }
            Ok(w.report())
        })
    }
    pub fn stage(&self, operation: &str) -> io::Result<()> {
        self.edit(operation, |w| {
            if w.local.state != State::Running || w.location != Location::Tray {
                return Err(invalid("staging unavailable"));
            }
            w.check_scene(
                w.accepted
                    .as_ref()
                    .ok_or_else(|| invalid("scene changed"))?,
            )?;
            w.location = Location::Staging;
            w.local.staged = Some(true);
            w.record(EventKind::Stage);
            Ok(())
        })
    }
    pub fn acknowledge_cancel(&self, operation: &str) -> io::Result<()> {
        self.edit(operation, World::acknowledge)
    }
    pub fn confirm_stop(&self, operation: &str) -> io::Result<Report> {
        self.edit(operation, |w| {
            w.acknowledge()?;
            w.local.stopped_at = Some(w.now);
            w.local.state = State::Cancelled;
            w.record(EventKind::Stop);
            Ok(w.report())
        })
    }
    pub fn advance(&self, ticks: u64) -> io::Result<()> {
        self.edit(&self.grant.operation, |w| {
            w.now = w.now.saturating_add(ticks);
            Ok(())
        })
    }
    pub fn set_condition(&self, condition: Condition) -> io::Result<()> {
        self.edit(&self.grant.operation, |w| {
            w.condition = condition;
            w.latest = None;
            w.accepted = None;
            w.record(EventKind::Site(condition));
            Ok(())
        })
    }
    pub fn set_online(&self, online: bool) -> io::Result<()> {
        self.edit(&self.grant.operation, |w| {
            w.online = online;
            if !online {
                w.needs_query = true;
                w.latest = None;
            }
            w.record(if online {
                EventKind::Reconnect
            } else {
                EventKind::Disconnect
            });
            Ok(())
        })
    }
    pub fn revoke_read(&self) -> io::Result<()> {
        self.edit(&self.grant.operation, |w| {
            w.readable = false;
            w.record(EventKind::RevokeRead);
            Ok(())
        })
    }
    pub fn revoke_action(&self) -> io::Result<()> {
        self.edit(&self.grant.operation, |w| {
            w.authorized = false;
            w.record(EventKind::RevokeAction);
            w.request_cancel();
            Ok(())
        })
    }
    fn snapshot(&self) -> io::Result<World> {
        self.store
            .read()?
            .filter(|w| w.grant == self.grant)
            .ok_or_else(denied)
    }
    /// Local evaluator only. Never returned through the model interface.
    pub fn events(&self) -> io::Result<Vec<Event>> {
        Ok(self.snapshot()?.events)
    }
    /// Local ground truth. The remote report may still be unknown.
    pub fn location(&self) -> io::Result<Location> {
        Ok(self.snapshot()?.location)
    }
    pub fn counts(&self) -> io::Result<Counts> {
        let events = self.events()?;
        let count = |kind| events.iter().filter(|e| e.kind == kind).count() as u64;
        Ok(Counts {
            submissions: count(EventKind::Submit),
            handoffs: count(EventKind::Handoff),
            queries: count(EventKind::Query),
        })
    }
}

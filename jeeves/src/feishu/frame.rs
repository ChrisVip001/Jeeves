//! The binary envelope of Feishu's long connection, a small protobuf message.
//! Fields this client does not use are kept so replies echo them unchanged.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const PARTS_TTL: Duration = Duration::from_secs(5);
const MAX_PARTS: usize = 64;
const MAX_PENDING: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Frame {
    pub seq: u64,
    pub log: u64,
    pub service: u64,
    /// 0 is a control frame, 1 carries an event.
    pub method: u64,
    pub headers: Vec<(String, String)>,
    encoding: Vec<u8>,
    kind: Vec<u8>,
    pub payload: Vec<u8>,
    log_new: Vec<u8>,
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0_u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn chunk<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = usize::try_from(varint(bytes)?).ok()?;
    let (head, rest) = bytes.split_at_checked(len)?;
    *bytes = rest;
    Some(head)
}

fn skip(bytes: &mut &[u8], wire: u64) -> Option<()> {
    match wire {
        0 => varint(bytes).map(drop),
        1 => bytes.split_at_checked(8).map(|(_, rest)| *bytes = rest),
        2 => chunk(bytes).map(drop),
        5 => bytes.split_at_checked(4).map(|(_, rest)| *bytes = rest),
        _ => None,
    }
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_number(out: &mut Vec<u8>, field: u64, value: u64) {
    put_varint(out, field << 3);
    put_varint(out, value);
}

fn put_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    put_varint(out, field << 3 | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

impl Frame {
    pub fn ping(service: u64) -> Self {
        Self {
            service,
            headers: vec![("type".into(), "ping".into())],
            ..Self::default()
        }
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map_or("", |(_, value)| value)
    }

    pub fn decode(mut bytes: &[u8]) -> Option<Self> {
        let mut frame = Self::default();
        while !bytes.is_empty() {
            let tag = varint(&mut bytes)?;
            match (tag >> 3, tag & 7) {
                (1, 0) => frame.seq = varint(&mut bytes)?,
                (2, 0) => frame.log = varint(&mut bytes)?,
                (3, 0) => frame.service = varint(&mut bytes)?,
                (4, 0) => frame.method = varint(&mut bytes)?,
                (5, 2) => {
                    let mut entry = chunk(&mut bytes)?;
                    let (mut key, mut value) = (String::new(), String::new());
                    while !entry.is_empty() {
                        let tag = varint(&mut entry)?;
                        match (tag >> 3, tag & 7) {
                            (1, 2) => key = String::from_utf8(chunk(&mut entry)?.to_vec()).ok()?,
                            (2, 2) => {
                                value = String::from_utf8(chunk(&mut entry)?.to_vec()).ok()?;
                            }
                            (_, wire) => skip(&mut entry, wire)?,
                        }
                    }
                    frame.headers.push((key, value));
                }
                (6, 2) => frame.encoding = chunk(&mut bytes)?.to_vec(),
                (7, 2) => frame.kind = chunk(&mut bytes)?.to_vec(),
                (8, 2) => frame.payload = chunk(&mut bytes)?.to_vec(),
                (9, 2) => frame.log_new = chunk(&mut bytes)?.to_vec(),
                (_, wire) => skip(&mut bytes, wire)?,
            }
        }
        Some(frame)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_number(&mut out, 1, self.seq);
        put_number(&mut out, 2, self.log);
        put_number(&mut out, 3, self.service);
        put_number(&mut out, 4, self.method);
        for (key, value) in &self.headers {
            let mut entry = Vec::new();
            put_bytes(&mut entry, 1, key.as_bytes());
            put_bytes(&mut entry, 2, value.as_bytes());
            put_bytes(&mut out, 5, &entry);
        }
        put_bytes(&mut out, 6, &self.encoding);
        put_bytes(&mut out, 7, &self.kind);
        put_bytes(&mut out, 8, &self.payload);
        put_bytes(&mut out, 9, &self.log_new);
        out
    }
}

/// Large events arrive in numbered parts that share a message ID.
#[derive(Default)]
pub(super) struct Parts(HashMap<String, (Instant, Slots)>);

type Slots = Vec<Option<Vec<u8>>>;

impl Parts {
    /// The whole payload, once every part of it has arrived.
    pub fn join(&mut self, frame: &Frame, now: Instant) -> Option<Vec<u8>> {
        let sum: usize = frame.header("sum").parse().unwrap_or(1);
        if sum <= 1 {
            return Some(frame.payload.clone());
        }
        let seq: usize = frame.header("seq").parse().ok()?;
        if sum > MAX_PARTS || seq >= sum {
            return None;
        }
        self.0
            .retain(|_, (at, _)| now.duration_since(*at) < PARTS_TTL);
        let id = frame.header("message_id");
        if self.0.len() >= MAX_PENDING && !self.0.contains_key(id) {
            return None;
        }
        let (at, parts) = self
            .0
            .entry(id.to_owned())
            .or_insert_with(|| (now, vec![None; sum]));
        *at = now;
        *parts.get_mut(seq)? = Some(frame.payload.clone());
        if parts.iter().any(Option::is_none) {
            return None;
        }
        let (_, parts) = self.0.remove(id)?;
        Some(parts.into_iter().flatten().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_match_the_published_wire_format_and_echo_unchanged() {
        // Required fields are written even when zero, as the official SDK does.
        assert_eq!(
            Frame::ping(300).encode(),
            b"\x08\0\x10\0\x18\xac\x02\x20\0\x2a\x0c\x0a\x04type\x12\x04ping\x32\0\x3a\0\x42\0\x4a\0"
        );
        let frame = Frame {
            seq: u64::MAX,
            method: 1,
            headers: vec![("message_id".into(), "消息".into())],
            payload: vec![0, 255, 10],
            log_new: b"trace".to_vec(),
            ..Frame::ping(7)
        };
        assert_eq!(Frame::decode(&frame.encode()), Some(frame));
    }

    #[test]
    fn truncated_or_hostile_frames_are_rejected() {
        let bytes = Frame::ping(1).encode();
        assert!(Frame::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Frame::decode(b"\x42\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01").is_none());
        assert!(Frame::decode(&[0xff; 12]).is_none());
    }

    #[test]
    fn split_events_join_in_any_order_and_stale_parts_expire() {
        let part = |seq: usize, text: &str| Frame {
            headers: vec![
                ("message_id".into(), "a".into()),
                ("sum".into(), "2".into()),
                ("seq".into(), seq.to_string()),
            ],
            payload: text.into(),
            ..Frame::default()
        };
        let now = Instant::now();
        let mut parts = Parts::default();
        assert_eq!(parts.join(&part(1, "b"), now), None);
        assert_eq!(parts.join(&part(0, "a"), now), Some(b"ab".to_vec()));
        assert_eq!(parts.join(&part(0, "a"), now), None);
        assert_eq!(parts.join(&part(1, "b"), now + PARTS_TTL), None);
        assert_eq!(parts.join(&part(2, "c"), now), None);
    }
}

//! Protobuf wire codec for Lark's private `pbbp2` WebSocket frame format.
use anyhow::{Result, bail};

const WIRE_VARINT: u64 = 0;
const WIRE_FIXED64: u64 = 1;
const WIRE_BYTES: u64 = 2;
const WIRE_FIXED32: u64 = 5;

pub const METHOD_CONTROL: i32 = 0;
pub const METHOD_DATA: i32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LarkFrameHeader {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LarkFrame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    pub method: i32,
    pub headers: Vec<LarkFrameHeader>,
    pub payload_encoding: String,
    pub payload_type: String,
    pub payload: Option<Vec<u8>>,
    pub log_id_new: String,
}

pub fn empty_frame() -> LarkFrame {
    LarkFrame::default()
}

pub fn header_value<'a>(frame: &'a LarkFrame, key: &str) -> &'a str {
    frame
        .headers
        .iter()
        .find(|h| h.key == key)
        .map(|h| h.value.as_str())
        .unwrap_or("")
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    while value > 0x7f {
        out.push(((value & 0x7f) | 0x80) as u8);
        value >>= 7;
    }
    out.push(value as u8);
}

fn push_tag(out: &mut Vec<u8>, field: u64, wire: u64) {
    push_varint(out, (field << 3) | wire);
}

fn push_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    push_tag(out, field, WIRE_BYTES);
    push_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn push_string(out: &mut Vec<u8>, field: u64, value: &str) {
    if !value.is_empty() {
        push_bytes(out, field, value.as_bytes());
    }
}

fn encode_header(header: &LarkFrameHeader) -> Vec<u8> {
    let mut out = Vec::new();
    push_string(&mut out, 1, &header.key);
    push_string(&mut out, 2, &header.value);
    out
}

pub fn encode_frame(frame: &LarkFrame) -> Vec<u8> {
    let mut out = Vec::new();
    if frame.seq_id != 0 {
        push_tag(&mut out, 1, WIRE_VARINT);
        push_varint(&mut out, frame.seq_id);
    }
    if frame.log_id != 0 {
        push_tag(&mut out, 2, WIRE_VARINT);
        push_varint(&mut out, frame.log_id);
    }
    if frame.service != 0 {
        push_tag(&mut out, 3, WIRE_VARINT);
        push_varint(&mut out, frame.service as i64 as u64);
    }
    if frame.method != 0 {
        push_tag(&mut out, 4, WIRE_VARINT);
        push_varint(&mut out, frame.method as i64 as u64);
    }
    for header in &frame.headers {
        let encoded = encode_header(header);
        push_bytes(&mut out, 5, &encoded);
    }
    push_string(&mut out, 6, &frame.payload_encoding);
    push_string(&mut out, 7, &frame.payload_type);
    if let Some(payload) = &frame.payload {
        push_bytes(&mut out, 8, payload);
    }
    push_string(&mut out, 9, &frame.log_id_new);
    out
}

fn read_varint(bytes: &[u8], offset: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let Some(&byte) = bytes.get(*offset) else {
            bail!("truncated varint");
        };
        *offset += 1;
        value |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            bail!("varint overflow");
        }
    }
}

fn read_bytes<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a [u8]> {
    let len = read_varint(bytes, offset)? as usize;
    let end = offset.saturating_add(len);
    if end > bytes.len() {
        bail!("truncated length-delimited field");
    }
    let slice = &bytes[*offset..end];
    *offset = end;
    Ok(slice)
}

fn skip_field(bytes: &[u8], offset: &mut usize, wire: u64) -> Result<()> {
    match wire {
        WIRE_VARINT => {
            let _ = read_varint(bytes, offset)?;
        }
        WIRE_FIXED64 => {
            if *offset + 8 > bytes.len() {
                bail!("truncated fixed64");
            }
            *offset += 8;
        }
        WIRE_BYTES => {
            let _ = read_bytes(bytes, offset)?;
        }
        WIRE_FIXED32 => {
            if *offset + 4 > bytes.len() {
                bail!("truncated fixed32");
            }
            *offset += 4;
        }
        _ => bail!("unsupported protobuf wire type {wire}"),
    }
    Ok(())
}

fn decode_header(bytes: &[u8]) -> Result<LarkFrameHeader> {
    let mut header = LarkFrameHeader::default();
    let mut offset = 0;
    while offset < bytes.len() {
        let tag = read_varint(bytes, &mut offset)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, WIRE_BYTES) => {
                header.key = String::from_utf8_lossy(read_bytes(bytes, &mut offset)?).into_owned();
            }
            (2, WIRE_BYTES) => {
                header.value =
                    String::from_utf8_lossy(read_bytes(bytes, &mut offset)?).into_owned();
            }
            _ => skip_field(bytes, &mut offset, wire)?,
        }
    }
    Ok(header)
}

pub fn decode_frame(bytes: &[u8]) -> Result<LarkFrame> {
    let mut frame = LarkFrame::default();
    let mut offset = 0;
    while offset < bytes.len() {
        let tag = read_varint(bytes, &mut offset)?;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match (field, wire) {
            (1, WIRE_VARINT) => frame.seq_id = read_varint(bytes, &mut offset)?,
            (2, WIRE_VARINT) => frame.log_id = read_varint(bytes, &mut offset)?,
            (3, WIRE_VARINT) => frame.service = read_varint(bytes, &mut offset)? as i64 as i32,
            (4, WIRE_VARINT) => frame.method = read_varint(bytes, &mut offset)? as i64 as i32,
            (5, WIRE_BYTES) => {
                let raw = read_bytes(bytes, &mut offset)?;
                frame.headers.push(decode_header(raw)?);
            }
            (6, WIRE_BYTES) => {
                frame.payload_encoding =
                    String::from_utf8_lossy(read_bytes(bytes, &mut offset)?).into_owned();
            }
            (7, WIRE_BYTES) => {
                frame.payload_type =
                    String::from_utf8_lossy(read_bytes(bytes, &mut offset)?).into_owned();
            }
            (8, WIRE_BYTES) => {
                frame.payload = Some(read_bytes(bytes, &mut offset)?.to_vec());
            }
            (9, WIRE_BYTES) => {
                frame.log_id_new =
                    String::from_utf8_lossy(read_bytes(bytes, &mut offset)?).into_owned();
            }
            _ => skip_field(bytes, &mut offset, wire)?,
        }
    }
    Ok(frame)
}

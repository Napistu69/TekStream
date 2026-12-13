//! A small FLV reader and writer: just enough to fan one encoder's output out to several
//! independent outputs (recorder, livestream relay, replay buffer).
//!
//! FLV is what RTMP carries, so the encoder writes FLV to TekStream. TekStream keeps the
//! "start-up" tags (file header, onMetaData, and the codec configuration tags called sequence
//! headers) so any output that joins later receives a valid stream: header, then those tags, then
//! packets starting at the next video keyframe. Enhanced RTMP/FLV (HEVC and AV1) is understood too.

pub const HEADER_LEN: usize = 9;
pub const TAG_HEADER_LEN: usize = 11;
pub const TAG_AUDIO: u8 = 8;
pub const TAG_VIDEO: u8 = 9;
pub const TAG_SCRIPT: u8 = 18;

/// One FLV tag, stored exactly as it appears in the file (header + body + 4-byte back pointer).
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub kind: u8,
    pub timestamp_ms: u32,
    pub bytes: Vec<u8>,
}

impl Tag {
    pub fn body(&self) -> &[u8] {
        &self.bytes[TAG_HEADER_LEN..self.bytes.len() - 4]
    }

    pub fn is_video(&self) -> bool {
        self.kind == TAG_VIDEO
    }

    /// A video keyframe (legacy FLV frame type 1, or Enhanced RTMP key frame) that carries a
    /// picture, not a configuration record.
    pub fn is_keyframe(&self) -> bool {
        if self.kind != TAG_VIDEO {
            return false;
        }
        let b = self.body();
        let Some(&first) = b.first() else { return false };
        if first & 0x80 != 0 {
            // Enhanced RTMP: [IsExHeader:1][FrameType:3][PacketType:4]
            let frame_type = (first >> 4) & 0x07;
            let packet_type = first & 0x0F;
            frame_type == 1 && (packet_type == 1 || packet_type == 3)
        } else {
            let frame_type = first >> 4;
            let codec = first & 0x0F;
            // AVC (7) and legacy HEVC (12): byte 1 is the packet type, 1 = coded frames.
            frame_type == 1 && (!(codec == 7 || codec == 12) || b.get(1) == Some(&1))
        }
    }

    /// Codec configuration: AVC/HEVC sequence header, Enhanced RTMP SequenceStart, or the AAC
    /// AudioSpecificConfig. Every decoder needs these before the first frame.
    pub fn is_sequence_header(&self) -> bool {
        let b = self.body();
        match self.kind {
            TAG_VIDEO => match b.first() {
                Some(&first) if first & 0x80 != 0 => first & 0x0F == 0,
                Some(&first) => {
                    let codec = first & 0x0F;
                    (codec == 7 || codec == 12) && b.get(1) == Some(&0)
                }
                None => false,
            },
            // AAC: sound format 10 in the top nibble; byte 1 = 0 is the config record.
            TAG_AUDIO => b.first().is_some_and(|f| f >> 4 == 10) && b.get(1) == Some(&0),
            _ => false,
        }
    }

    /// The same tag with a new timestamp (24-bit + 8-bit extension, as FLV stores it).
    pub fn with_timestamp(&self, ts: u32) -> Tag {
        let mut bytes = self.bytes.clone();
        bytes[4] = (ts >> 16) as u8;
        bytes[5] = (ts >> 8) as u8;
        bytes[6] = ts as u8;
        bytes[7] = (ts >> 24) as u8;
        Tag { kind: self.kind, timestamp_ms: ts, bytes }
    }
}

/// Builds a tag from parts (used by tests and the self-check).
pub fn make_tag(kind: u8, ts: u32, body: &[u8]) -> Tag {
    let mut bytes = Vec::with_capacity(TAG_HEADER_LEN + body.len() + 4);
    let n = body.len() as u32;
    bytes.push(kind);
    bytes.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    bytes.extend_from_slice(&[(ts >> 16) as u8, (ts >> 8) as u8, ts as u8, (ts >> 24) as u8]);
    bytes.extend_from_slice(&[0, 0, 0]);
    bytes.extend_from_slice(body);
    let back = (TAG_HEADER_LEN + body.len()) as u32;
    bytes.extend_from_slice(&back.to_be_bytes());
    Tag { kind, timestamp_ms: ts, bytes }
}

/// The 9-byte FLV header plus the first 4-byte "previous tag size" (always 0).
pub fn file_header(audio: bool, video: bool) -> Vec<u8> {
    let flags = (if audio { 4 } else { 0 }) | (if video { 1 } else { 0 });
    vec![b'F', b'L', b'V', 1, flags, 0, 0, 0, 9, 0, 0, 0, 0]
}

/// Streaming parser: feed bytes as they arrive, get whole tags out.
#[derive(Default)]
pub struct Demuxer {
    buf: Vec<u8>,
    header: Option<Vec<u8>>,
    /// onMetaData and the latest sequence headers, in arrival order.
    startup: Vec<Tag>,
}

impl Demuxer {
    pub fn new() -> Demuxer {
        Demuxer::default()
    }

    /// The file header (with the 4-byte zero) once it has arrived.
    pub fn header(&self) -> Option<&[u8]> {
        self.header.as_deref()
    }

    /// Tags a late joiner needs first: onMetaData, then the codec configuration tags.
    pub fn startup_tags(&self) -> &[Tag] {
        &self.startup
    }

    pub fn feed(&mut self, data: &[u8]) -> crate::Result<Vec<Tag>> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut pos = 0usize;
        if self.header.is_none() {
            if self.buf.len() < HEADER_LEN + 4 {
                return Ok(out);
            }
            if &self.buf[0..3] != b"FLV" {
                return Err("the encoder did not send FLV data".into());
            }
            let hlen = u32::from_be_bytes([self.buf[5], self.buf[6], self.buf[7], self.buf[8]]) as usize;
            if !(9..=64).contains(&hlen) || self.buf.len() < hlen + 4 {
                return if hlen > 64 { Err("bad FLV header".into()) } else { Ok(out) };
            }
            let mut h = self.buf[..hlen].to_vec();
            h.extend_from_slice(&[0, 0, 0, 0]);
            self.header = Some(h);
            pos = hlen + 4;
        }
        loop {
            if self.buf.len() < pos + TAG_HEADER_LEN {
                break;
            }
            let b = &self.buf[pos..];
            let kind = b[0] & 0x1F;
            let size = ((b[1] as usize) << 16) | ((b[2] as usize) << 8) | b[3] as usize;
            let total = TAG_HEADER_LEN + size + 4;
            if size > 64 * 1024 * 1024 {
                return Err("FLV tag too large; the stream is damaged".into());
            }
            if b.len() < total {
                break;
            }
            let ts = ((b[7] as u32) << 24) | ((b[4] as u32) << 16) | ((b[5] as u32) << 8) | b[6] as u32;
            let tag = Tag { kind, timestamp_ms: ts, bytes: b[..total].to_vec() };
            pos += total;
            self.remember(&tag);
            out.push(tag);
        }
        self.buf.drain(..pos);
        Ok(out)
    }

    fn remember(&mut self, tag: &Tag) {
        let replace = |v: &mut Vec<Tag>, pred: &dyn Fn(&Tag) -> bool, t: &Tag| {
            if let Some(slot) = v.iter_mut().find(|x| pred(x)) {
                *slot = t.clone();
            } else {
                v.push(t.clone());
            }
        };
        if tag.kind == TAG_SCRIPT {
            replace(&mut self.startup, &|x: &Tag| x.kind == TAG_SCRIPT, tag);
        } else if tag.is_sequence_header() {
            let k = tag.kind;
            replace(&mut self.startup, &move |x: &Tag| x.kind == k && x.is_sequence_header(), tag);
        }
    }
}

/// Writes a whole FLV file from a header, start-up tags and media tags, rebasing timestamps so
/// the first media tag is at 0 (start-up tags are written at 0).
pub fn write_file(header: &[u8], startup: &[Tag], media: &[Tag]) -> Vec<u8> {
    let base = media.first().map(|t| t.timestamp_ms).unwrap_or(0);
    let mut out = Vec::with_capacity(header.len() + media.iter().map(|t| t.bytes.len()).sum::<usize>() + 1024);
    out.extend_from_slice(header);
    for t in startup {
        out.extend_from_slice(&t.with_timestamp(0).bytes);
    }
    for t in media {
        out.extend_from_slice(&t.with_timestamp(t.timestamp_ms.saturating_sub(base)).bytes);
    }
    out
}

/// Per-output gate: emits the header and start-up tags first, then passes media from the next
/// video keyframe on. After a drop (a full queue) it waits for a keyframe again.
#[derive(Default)]
pub struct JoinGate {
    started: bool,
    pub waiting_for_key: bool,
}

impl JoinGate {
    pub fn new() -> JoinGate {
        JoinGate { started: false, waiting_for_key: true }
    }

    /// Bytes to send for this tag (possibly empty), given the demuxer's cached start-up state.
    pub fn admit(&mut self, demux: &Demuxer, tag: &Tag, has_video: bool) -> Vec<u8> {
        if tag.kind == TAG_SCRIPT || tag.is_sequence_header() {
            // Already part of the start-up block, or sent below when we start.
            return if self.started && !self.waiting_for_key { tag.bytes.clone() } else { Vec::new() };
        }
        if self.waiting_for_key {
            let ok = if has_video { tag.is_keyframe() } else { true };
            if !ok {
                return Vec::new();
            }
            self.waiting_for_key = false;
            let mut out = Vec::new();
            if !self.started {
                if let Some(h) = demux.header() {
                    out.extend_from_slice(h);
                }
                for t in demux.startup_tags() {
                    out.extend_from_slice(&t.bytes);
                }
                self.started = true;
            }
            out.extend_from_slice(&tag.bytes);
            return out;
        }
        tag.bytes.clone()
    }

    /// Marks the gate as already started (the caller sent header, start-up tags and a keyframe).
    pub fn mark_started(&mut self) {
        self.started = true;
        self.waiting_for_key = false;
    }

    pub fn dropped(&mut self) {
        self.waiting_for_key = true;
    }
}

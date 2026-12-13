//! The rolling replay buffer: the last N seconds of encoded packets, kept in memory and always
//! starting on a video keyframe, so "Save replay" writes a clip instantly with no re-encode.
//! Memory is about bitrate x seconds (6 Mbps x 60 s = 45 MB).
use std::collections::VecDeque;

use crate::flv::Tag;

pub const LENGTHS: [u32; 4] = [15, 30, 60, 120];

pub struct ReplayRing {
    seconds: u32,
    tags: VecDeque<Tag>,
    bytes: usize,
}

impl ReplayRing {
    pub fn new(seconds: u32) -> ReplayRing {
        ReplayRing { seconds: seconds.clamp(5, 600), tags: VecDeque::new(), bytes: 0 }
    }

    pub fn seconds(&self) -> u32 {
        self.seconds
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.tags.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// Adds a media tag (start-up tags are kept by the demuxer, not here). The ring begins at a
    /// keyframe; it drops whole groups of pictures from the front while the next keyframe still
    /// leaves at least N seconds.
    pub fn push(&mut self, tag: Tag, has_video: bool) {
        if tag.kind == crate::flv::TAG_SCRIPT || tag.is_sequence_header() {
            return;
        }
        if self.tags.is_empty() && has_video && !tag.is_keyframe() {
            return;
        }
        self.bytes += tag.bytes.len();
        self.tags.push_back(tag);
        let newest = self.tags.back().map(|t| t.timestamp_ms).unwrap_or(0);
        let keep_from = newest.saturating_sub(self.seconds * 1000);
        loop {
            // Find the second keyframe (or, audio-only, the second tag): could we start there?
            let next_start = self.tags.iter().enumerate().skip(1).find(|(_, t)| !has_video || t.is_keyframe()).map(|(i, t)| (i, t.timestamp_ms));
            match next_start {
                Some((i, ts)) if ts <= keep_from => {
                    for t in self.tags.drain(..i) {
                        self.bytes -= t.bytes.len();
                    }
                }
                _ => break,
            }
        }
    }

    /// Seconds currently held (newest minus oldest timestamp).
    pub fn held_seconds(&self) -> f64 {
        match (self.tags.front(), self.tags.back()) {
            (Some(a), Some(b)) => b.timestamp_ms.saturating_sub(a.timestamp_ms) as f64 / 1000.0,
            _ => 0.0,
        }
    }

    pub fn snapshot(&self) -> Vec<Tag> {
        self.tags.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.tags.clear();
        self.bytes = 0;
    }
}

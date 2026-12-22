/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebM (the byte stream format of Media Source Extensions).

use std::sync::Arc;

use super::{Codec, Item, ParseError, RawFrame, SECOND, TrackInfo};

const MAX_ELEMENT: u64 = 64 * 1024 * 1024;

const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_a966;
const TRACKS: u32 = 0x1654_ae6b;
const CLUSTER: u32 = 0x1f43_b675;
const TIMESTAMP: u32 = 0xe7;
const SIMPLE_BLOCK: u32 = 0xa3;
const BLOCK_GROUP: u32 = 0xa0;

struct WebmTrack {
    id: u32,
    opus: bool,
    video: bool,
    default_duration: Option<i64>,
    /// The longest frame so far, for a frame that nothing follows.
    longest: i64,
    /// Waits for the next frame, which tells how long this one lasts.
    held: Option<RawFrame>,
}

pub struct WebmParser {
    data: Vec<u8>,
    base: u64,
    skip: u64,
    tracks: Vec<WebmTrack>,
    /// Nanoseconds for one unit of time.
    scale: u64,
    duration: Option<i64>,
    cluster_time: u64,
    /// Where the current cluster ends, if it says so.
    cluster_end: Option<u64>,
}

impl Default for WebmParser {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            base: 0,
            skip: 0,
            tracks: Vec::new(),
            scale: 1_000_000,
            duration: None,
            cluster_time: 0,
            cluster_end: None,
        }
    }
}

/// Reads a variable length number: its value and its length in bytes. `None`
/// for a value means "unknown", and an outer `None` means more data is needed.
fn number(data: &[u8], keep_marker: bool) -> Result<Option<(Option<u64>, usize)>, ParseError> {
    let Some(first) = data.first() else {
        return Ok(None);
    };
    let length = first.leading_zeros() as usize + 1;
    if length > 8 {
        return Err(ParseError::Broken);
    }
    let Some(bytes) = data.get(..length) else {
        return Ok(None);
    };
    let value = bytes
        .iter()
        .fold(0u64, |value, byte| value << 8 | u64::from(*byte));
    if keep_marker {
        return Ok(Some((Some(value), length)));
    }
    let mask = (1u64 << (7 * length)) - 1;
    let value = value & mask;
    Ok(Some(((value != mask).then_some(value), length)))
}

fn elements<'a>(
    mut data: &'a [u8],
    mut visit: impl FnMut(u32, &'a [u8]) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    while !data.is_empty() {
        let (id, id_length) = number(data, true)?.ok_or(ParseError::Broken)?;
        let (size, size_length) = number(&data[id_length..], false)?.ok_or(ParseError::Broken)?;
        let start = id_length + size_length;
        let end = size
            .and_then(|size| usize::try_from(size).ok())
            .and_then(|size| start.checked_add(size))
            .ok_or(ParseError::Broken)?;
        let body = data.get(start..end).ok_or(ParseError::Broken)?;
        visit(id.unwrap_or_default() as u32, body)?;
        data = &data[end..];
    }
    Ok(())
}

fn unsigned(data: &[u8]) -> u64 {
    data.iter()
        .fold(0, |value, byte| value << 8 | u64::from(*byte))
}

fn float(data: &[u8]) -> f64 {
    match data.len() {
        4 => f64::from(f32::from_bits(unsigned(data) as u32)),
        8 => f64::from_bits(unsigned(data)),
        _ => 0.,
    }
}

/// How long an Opus packet plays, from its first bytes.
fn opus_duration(packet: &[u8]) -> Option<i64> {
    let head = *packet.first()?;
    let config = head >> 3;
    let microseconds = match config {
        0..=11 => [10_000, 20_000, 40_000, 60_000][usize::from(config & 3)],
        12..=15 => [10_000, 20_000][usize::from(config & 1)],
        _ => [2_500, 5_000, 10_000, 20_000][usize::from(config & 3)],
    };
    let frames = match head & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => i64::from(packet.get(1)? & 0x3f),
    };
    Some(microseconds * frames * 1000)
}

impl WebmParser {
    pub fn append(&mut self, data: &[u8], out: &mut Vec<Item>) -> Result<(), ParseError> {
        self.data.extend_from_slice(data);
        let mut used = 0usize;
        let result = self.run(&mut used, out);
        self.data.drain(..used);
        self.base += used as u64;
        if self.data.is_empty() && self.data.capacity() > 1 << 20 {
            self.data = Vec::new();
        }
        result
    }

    pub fn reset(&mut self) {
        self.data = Vec::new();
        self.base = 0;
        self.skip = 0;
        self.cluster_end = None;
        for track in &mut self.tracks {
            track.held = None;
        }
    }

    fn run(&mut self, used: &mut usize, out: &mut Vec<Item>) -> Result<(), ParseError> {
        loop {
            if self.skip > 0 {
                let step = self.skip.min((self.data.len() - *used) as u64);
                *used += step as usize;
                self.skip -= step;
                if self.skip > 0 {
                    return Ok(());
                }
            }
            if self
                .cluster_end
                .is_some_and(|end| self.base + *used as u64 >= end)
            {
                self.cluster_end = None;
                self.release(out);
            }

            let rest = &self.data[*used..];
            let Some((id, id_length)) = number(rest, true)? else {
                return Ok(());
            };
            let id = id.unwrap_or_default() as u32;
            let Some((size, size_length)) = number(&rest[id_length..], false)? else {
                return Ok(());
            };
            let header = id_length + size_length;
            match id {
                SEGMENT => {
                    *used += header;
                    continue;
                },
                CLUSTER => {
                    self.release(out);
                    *used += header;
                    self.cluster_end = size.map(|size| self.base + *used as u64 + size);
                    continue;
                },
                _ => {},
            }
            let size = size.ok_or(ParseError::Broken)?;
            if !matches!(
                id,
                INFO | TRACKS | TIMESTAMP | SIMPLE_BLOCK | BLOCK_GROUP
            ) {
                // A real element name has as many bytes as its marker says,
                // so anything else that starts like one is broken data.
                if id_length > 4 {
                    return Err(ParseError::Broken);
                }
                self.skip = header as u64 + size;
                continue;
            }
            if size > MAX_ELEMENT {
                return Err(ParseError::Broken);
            }
            let end = header + size as usize;
            if rest.len() < end {
                return Ok(());
            }
            let body = rest[header..end].to_vec();
            *used += end;
            match id {
                INFO => self.info(&body)?,
                TRACKS => self.describe(&body, out)?,
                TIMESTAMP => self.cluster_time = unsigned(&body),
                SIMPLE_BLOCK => self.block(&body, None, None, out)?,
                _ => {
                    let mut block = None;
                    let mut duration = None;
                    let mut key = true;
                    elements(&body, |id, body| {
                        match id {
                            0xa1 => block = Some(body),
                            0x9b => duration = Some(unsigned(body)),
                            0xfb => key = false,
                            _ => {},
                        }
                        Ok(())
                    })?;
                    if let Some(block) = block {
                        let duration = duration.map(|units| (units * self.scale) as i64);
                        self.block(block, Some(key), duration, out)?;
                    }
                },
            }
        }
    }

    /// Hands out frames that nothing in their cluster follows.
    fn release(&mut self, out: &mut Vec<Item>) {
        for track in &mut self.tracks {
            if let Some(mut frame) = track.held.take() {
                frame.duration = track.longest;
                out.push(Item::Frame(frame));
            }
        }
    }

    fn info(&mut self, body: &[u8]) -> Result<(), ParseError> {
        self.scale = 1_000_000;
        let mut duration = 0.;
        elements(body, |id, body| {
            match id {
                0x2a_d7b1 => self.scale = unsigned(body).max(1),
                0x4489 => duration = float(body),
                _ => {},
            }
            Ok(())
        })?;
        let duration = duration * self.scale as f64;
        self.duration = (duration > 0. && duration < i64::MAX as f64).then_some(duration as i64);
        Ok(())
    }

    fn describe(&mut self, body: &[u8], out: &mut Vec<Item>) -> Result<(), ParseError> {
        let mut infos = Vec::new();
        let mut tracks = Vec::new();
        elements(body, |id, body| {
            if id != 0xae {
                return Ok(());
            }
            let mut info = TrackInfo {
                id: 0,
                codec: Codec::Vp9,
                width: 0,
                height: 0,
                rate: 0,
                channels: 0,
                config: Vec::new(),
            };
            let mut kind = 0;
            let mut codec = Vec::new();
            let mut default_duration = None;
            let mut encoded = false;
            elements(body, |id, body| {
                match id {
                    0xd7 => info.id = unsigned(body) as u32,
                    0x83 => kind = unsigned(body),
                    0x86 => codec = body.to_vec(),
                    0x63a2 => info.config = body.to_vec(),
                    0x23_e383 => {
                        default_duration = Some(unsigned(body) as i64).filter(|time| *time > 0)
                    },
                    0x6d80 => encoded = true,
                    0xe0 => elements(body, |id, body| {
                        match id {
                            0xb0 => info.width = unsigned(body) as u32,
                            0xba => info.height = unsigned(body) as u32,
                            _ => {},
                        }
                        Ok(())
                    })?,
                    0xe1 => elements(body, |id, body| {
                        match id {
                            0xb5 => info.rate = float(body) as u32,
                            0x9f => info.channels = unsigned(body) as u32,
                            _ => {},
                        }
                        Ok(())
                    })?,
                    _ => {},
                }
                Ok(())
            })?;
            if kind != 1 && kind != 2 {
                return Ok(());
            }
            if encoded {
                return Err(ParseError::Unsupported);
            }
            while codec.last() == Some(&0) {
                codec.pop();
            }
            info.codec = match codec.as_slice() {
                b"V_VP8" => Codec::Vp8,
                b"V_VP9" => Codec::Vp9,
                b"V_AV1" => Codec::Av1,
                b"A_OPUS" => Codec::Opus,
                b"A_VORBIS" => Codec::Vorbis,
                _ => return Err(ParseError::Unsupported),
            };
            info.channels = info.channels.max(1);
            if info.codec == Codec::Opus {
                info.rate = 48000;
            }
            tracks.push(WebmTrack {
                id: info.id,
                opus: info.codec == Codec::Opus,
                video: kind == 1,
                default_duration,
                longest: if kind == 1 { SECOND / 30 } else { SECOND / 50 },
                held: None,
            });
            infos.push(info);
            Ok(())
        })?;
        if infos.is_empty() {
            return Err(ParseError::Unsupported);
        }
        self.tracks = tracks;
        out.push(Item::Init(infos, self.duration));
        Ok(())
    }

    fn block(
        &mut self,
        body: &[u8],
        key: Option<bool>,
        duration: Option<i64>,
        out: &mut Vec<Item>,
    ) -> Result<(), ParseError> {
        if self.tracks.is_empty() {
            return Err(ParseError::Broken);
        }
        let (track, length) = number(body, false)?.ok_or(ParseError::Broken)?;
        let [high, low, flags, data @ ..] = &body[length..] else {
            return Err(ParseError::Broken);
        };
        let Some(track) = self
            .tracks
            .iter_mut()
            .find(|entry| Some(u64::from(entry.id)) == track)
        else {
            return Ok(());
        };
        if flags & 0x06 != 0 {
            // Several frames in one block; the format rules that out for video
            // and nobody makes it for streaming.
            return Err(ParseError::Unsupported);
        }
        let units = i64::try_from(self.cluster_time).map_err(|_| ParseError::Broken)? +
            i64::from(i16::from_be_bytes([*high, *low]));
        let time = units.saturating_mul(self.scale as i64);
        let key = key.unwrap_or(flags & 0x80 != 0) || !track.video;

        if let Some(mut held) = track.held.take() {
            held.duration = if time > held.pts {
                time - held.pts
            } else {
                track.longest
            };
            track.longest = held.duration.min(SECOND);
            out.push(Item::Frame(held));
        }
        let known = duration
            .filter(|time| *time > 0)
            .or_else(|| track.opus.then(|| opus_duration(data)).flatten())
            .or(track.default_duration);
        let frame = RawFrame {
            track: track.id,
            dts: time,
            pts: time,
            duration: known.unwrap_or_default(),
            key,
            data: Arc::from(data),
        };
        if known.is_some() {
            out.push(Item::Frame(frame));
        } else {
            track.held = Some(frame);
        }
        Ok(())
    }
}

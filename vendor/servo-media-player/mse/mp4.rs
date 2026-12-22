/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Fragmented MP4 (the ISO BMFF byte stream format of Media Source Extensions).

use std::collections::VecDeque;
use std::sync::Arc;

use super::{Codec, Item, ParseError, RawFrame, SECOND, TrackInfo};

/// A header box larger than this is broken data, not a real description.
const MAX_HEADER_BOX: u64 = 32 * 1024 * 1024;

struct Mp4Track {
    id: u32,
    timescale: u64,
    /// What the edit list takes off every presentation time.
    media_start: i64,
    default_duration: u32,
    default_size: u32,
    default_flags: u32,
    next_decode_time: u64,
}

struct Sample {
    track: u32,
    offset: u64,
    size: u32,
    dts: i64,
    pts: i64,
    duration: i64,
    key: bool,
}

#[derive(Default)]
pub struct Mp4Parser {
    data: Vec<u8>,
    /// Stream position of `data[0]`.
    base: u64,
    /// Bytes that still have to be thrown away.
    skip: u64,
    samples: VecDeque<Sample>,
    /// End of the media data that belongs to `samples`.
    media_end: Option<u64>,
    tracks: Vec<Mp4Track>,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], ParseError> {
        let (head, rest) = self.0.split_at_checked(count).ok_or(ParseError::Broken)?;
        self.0 = rest;
        Ok(head)
    }

    fn unsigned(&mut self, bytes: usize) -> Result<u64, ParseError> {
        Ok(self
            .take(bytes)?
            .iter()
            .fold(0, |value, byte| value << 8 | u64::from(*byte)))
    }

    fn u8(&mut self) -> Result<u8, ParseError> {
        Ok(self.unsigned(1)? as u8)
    }

    fn u16(&mut self) -> Result<u16, ParseError> {
        Ok(self.unsigned(2)? as u16)
    }

    fn u32(&mut self) -> Result<u32, ParseError> {
        Ok(self.unsigned(4)? as u32)
    }

    fn u64(&mut self) -> Result<u64, ParseError> {
        self.unsigned(8)
    }

    /// The next box inside a parent: its name and its contents.
    fn next_box(&mut self) -> Result<Option<([u8; 4], &'a [u8])>, ParseError> {
        if self.0.len() < 8 {
            return Ok(None);
        }
        let whole = self.0.len();
        let size = self.u32()?;
        let name = self.take(4)?.try_into().map_err(|_| ParseError::Broken)?;
        let size = match size {
            0 => whole as u64,
            1 => self.u64()?,
            size => u64::from(size),
        };
        let header = (whole - self.0.len()) as u64;
        let body = size.checked_sub(header).ok_or(ParseError::Broken)?;
        Ok(Some((
            name,
            self.take(usize::try_from(body).map_err(|_| ParseError::Broken)?)?,
        )))
    }
}

/// Calls `visit` for every box directly inside `data`.
fn boxes<'a>(
    data: &'a [u8],
    mut visit: impl FnMut([u8; 4], &'a [u8]) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    let mut reader = Reader(data);
    while let Some((name, body)) = reader.next_box()? {
        visit(name, body)?;
    }
    Ok(())
}

fn find<'a>(data: &'a [u8], wanted: &[u8; 4]) -> Result<Option<&'a [u8]>, ParseError> {
    let mut reader = Reader(data);
    while let Some((name, body)) = reader.next_box()? {
        if name == *wanted {
            return Ok(Some(body));
        }
    }
    Ok(None)
}

/// `value` units of `1 / timescale` in nanoseconds.
fn nanoseconds(value: i64, timescale: u64) -> i64 {
    (i128::from(value) * i128::from(SECOND) / i128::from(timescale.max(1))) as i64
}

impl Mp4Parser {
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
        self.samples.clear();
        self.media_end = None;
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
            if let Some(media_end) = self.media_end {
                while let Some(sample) = self.samples.front() {
                    if sample.offset + u64::from(sample.size) > media_end {
                        break;
                    }
                    let start = sample
                        .offset
                        .checked_sub(self.base)
                        .filter(|start| *start >= *used as u64)
                        .ok_or(ParseError::Broken)? as usize;
                    let end = start + sample.size as usize;
                    let Some(bytes) = self.data.get(start..end) else {
                        return Ok(());
                    };
                    out.push(Item::Frame(RawFrame {
                        track: sample.track,
                        dts: sample.dts,
                        pts: sample.pts,
                        duration: sample.duration,
                        key: sample.key,
                        data: Arc::from(bytes),
                    }));
                    *used = end;
                    self.samples.pop_front();
                }
                self.media_end = None;
                self.skip = media_end - (self.base + *used as u64);
                continue;
            }

            let rest = &self.data[*used..];
            if rest.len() < 8 {
                return Ok(());
            }
            let mut reader = Reader(rest);
            let size = reader.u32()?;
            let name: [u8; 4] = reader.take(4)?.try_into().map_err(|_| ParseError::Broken)?;
            let (header, size) = match size {
                1 => {
                    if rest.len() < 16 {
                        return Ok(());
                    }
                    (16, reader.u64()?)
                },
                size => (8, u64::from(size)),
            };
            if size < header || !name.iter().all(|byte| (0x20..0x7f).contains(byte)) {
                return Err(ParseError::Broken);
            }
            let start = self.base + *used as u64;
            match &name {
                b"moov" | b"moof" => {
                    if size > MAX_HEADER_BOX {
                        return Err(ParseError::Broken);
                    }
                    if (rest.len() as u64) < size {
                        return Ok(());
                    }
                    let end = *used + size as usize;
                    let body = self.data[*used + header as usize..end].to_vec();
                    if name == *b"moov" {
                        self.movie(&body, out)?;
                    } else {
                        self.fragment(&body, start)?;
                    }
                    *used = end;
                },
                b"mdat" => {
                    *used += header as usize;
                    self.media_end = Some(start + size);
                },
                _ => self.skip = size,
            }
        }
    }

    fn movie(&mut self, body: &[u8], out: &mut Vec<Item>) -> Result<(), ParseError> {
        let mut timescale = 1000;
        let mut duration = 0;
        let mut infos = Vec::new();
        let mut tracks: Vec<Mp4Track> = Vec::new();
        let mut defaults = Vec::new();
        let mut fragmented = false;
        boxes(body, |name, body| {
            match &name {
                b"mvhd" => {
                    let mut reader = Reader(body);
                    let long = reader.u32()? >> 24 == 1;
                    let width = if long { 8 } else { 4 };
                    reader.take(width * 2)?;
                    timescale = u64::from(reader.u32()?);
                    duration = reader.unsigned(width)?;
                    if !long && duration == u64::from(u32::MAX) {
                        duration = 0;
                    }
                },
                b"trak" => {
                    if let Some((track, info)) = track(body)? {
                        tracks.push(track);
                        infos.push(info);
                    }
                },
                b"mvex" => {
                    fragmented = true;
                    boxes(body, |name, body| {
                        let mut reader = Reader(body);
                        match &name {
                            b"mehd" => {
                                let long = reader.u32()? >> 24 == 1;
                                let total = reader.unsigned(if long { 8 } else { 4 })?;
                                if total > 0 {
                                    duration = total;
                                }
                            },
                            b"trex" => {
                                reader.u32()?;
                                let id = reader.u32()?;
                                reader.u32()?;
                                defaults.push((id, reader.u32()?, reader.u32()?, reader.u32()?));
                            },
                            _ => {},
                        }
                        Ok(())
                    })?;
                },
                _ => {},
            }
            Ok(())
        })?;
        if !fragmented || tracks.is_empty() {
            return Err(ParseError::Unsupported);
        }
        for (id, duration, size, flags) in defaults {
            if let Some(track) = tracks.iter_mut().find(|track| track.id == id) {
                track.default_duration = duration;
                track.default_size = size;
                track.default_flags = flags;
            }
        }
        self.tracks = tracks;
        self.samples.clear();
        let duration = (duration > 0 && duration < i64::MAX as u64)
            .then(|| nanoseconds(duration as i64, timescale));
        out.push(Item::Init(infos, duration));
        Ok(())
    }

    fn fragment(&mut self, body: &[u8], start: u64) -> Result<(), ParseError> {
        if self.tracks.is_empty() {
            return Err(ParseError::Broken);
        }
        self.samples.clear();
        let mut samples = Vec::new();
        let tracks = &mut self.tracks;
        boxes(body, |name, body| {
            if name != *b"traf" {
                return Ok(());
            }
            track_fragment(body, start, tracks, &mut samples)
        })?;
        samples.sort_by_key(|sample| sample.offset);
        self.samples = samples.into();
        Ok(())
    }
}

fn track_fragment(
    body: &[u8],
    start: u64,
    tracks: &mut [Mp4Track],
    samples: &mut Vec<Sample>,
) -> Result<(), ParseError> {
    let mut header = Reader(find(body, b"tfhd")?.ok_or(ParseError::Broken)?);
    let flags = header.u32()?;
    let id = header.u32()?;
    let Some(track) = tracks.iter_mut().find(|track| track.id == id) else {
        // Something that the initialization segment skipped, such as subtitles.
        return Ok(());
    };
    let mut base = start;
    let mut duration = track.default_duration;
    let mut size = track.default_size;
    let mut sample_flags = track.default_flags;
    if flags & 0x1 != 0 {
        base = header.u64()?;
    }
    if flags & 0x2 != 0 {
        header.u32()?;
    }
    if flags & 0x8 != 0 {
        duration = header.u32()?;
    }
    if flags & 0x10 != 0 {
        size = header.u32()?;
    }
    if flags & 0x20 != 0 {
        sample_flags = header.u32()?;
    }

    let mut time = track.next_decode_time;
    if let Some(body) = find(body, b"tfdt")? {
        let mut reader = Reader(body);
        time = if reader.u32()? >> 24 == 1 {
            reader.u64()?
        } else {
            u64::from(reader.u32()?)
        };
    }

    let mut offset = base;
    let timescale = track.timescale;
    let media_start = track.media_start;
    boxes(body, |name, body| {
        if name != *b"trun" {
            return Ok(());
        }
        let mut reader = Reader(body);
        let word = reader.u32()?;
        let (version, flags) = (word >> 24, word & 0xff_ffff);
        let count = reader.u32()?;
        if flags & 0x1 != 0 {
            offset = base
                .checked_add_signed(i64::from(reader.u32()? as i32))
                .ok_or(ParseError::Broken)?;
        }
        let first_flags = (flags & 0x4 != 0).then(|| reader.u32()).transpose()?;
        for index in 0..count {
            let duration = if flags & 0x100 != 0 { reader.u32()? } else { duration };
            let size = if flags & 0x200 != 0 { reader.u32()? } else { size };
            let own = if flags & 0x400 != 0 { reader.u32()? } else { sample_flags };
            let own = first_flags.filter(|_| index == 0).unwrap_or(own);
            let shift = match (flags & 0x800 != 0, version) {
                (false, _) => 0,
                (true, 0) => i64::from(reader.u32()?),
                (true, _) => i64::from(reader.u32()? as i32),
            };
            let decode = i64::try_from(time).map_err(|_| ParseError::Broken)?;
            samples.push(Sample {
                track: id,
                offset,
                size,
                dts: nanoseconds(decode - media_start, timescale),
                pts: nanoseconds(decode - media_start + shift, timescale),
                duration: nanoseconds(i64::from(duration), timescale),
                key: own & 0x1_0000 == 0,
            });
            offset += u64::from(size);
            time += u64::from(duration);
        }
        Ok(())
    })?;
    track.next_decode_time = time;
    Ok(())
}

fn track(body: &[u8]) -> Result<Option<(Mp4Track, TrackInfo)>, ParseError> {
    let mut header = Reader(find(body, b"tkhd")?.ok_or(ParseError::Broken)?);
    let long = header.u32()? >> 24 == 1;
    header.take(if long { 16 } else { 8 })?;
    let id = header.u32()?;

    let media = find(body, b"mdia")?.ok_or(ParseError::Broken)?;
    let mut reader = Reader(find(media, b"mdhd")?.ok_or(ParseError::Broken)?);
    let long = reader.u32()? >> 24 == 1;
    reader.take(if long { 16 } else { 8 })?;
    let timescale = u64::from(reader.u32()?);

    let mut media_start = 0;
    if let Some(edits) = find(body, b"edts")? &&
        let Some(list) = find(edits, b"elst")?
    {
        let mut reader = Reader(list);
        let long = reader.u32()? >> 24 == 1;
        for _ in 0..reader.u32()? {
            let time = if long {
                reader.u64()?;
                reader.u64()? as i64
            } else {
                reader.u32()?;
                i64::from(reader.u32()? as i32)
            };
            reader.u32()?;
            if time >= 0 {
                media_start = time;
                break;
            }
        }
    }

    let table = find(media, b"minf")?
        .map(|info| find(info, b"stbl"))
        .transpose()?
        .flatten()
        .map(|table| find(table, b"stsd"))
        .transpose()?
        .flatten()
        .ok_or(ParseError::Broken)?;
    let mut reader = Reader(table);
    reader.take(8)?;
    let Some((format, entry)) = reader.next_box()? else {
        return Err(ParseError::Broken);
    };
    let handler = Reader(find(media, b"hdlr")?.ok_or(ParseError::Broken)?)
        .take(12)?
        .get(8..12);
    let info = match handler {
        Some(b"vide") => video(id, format, entry)?,
        Some(b"soun") => audio(id, format, entry)?,
        _ => return Ok(None),
    };
    Ok(Some((
        Mp4Track {
            id,
            timescale,
            media_start,
            default_duration: 0,
            default_size: 0,
            default_flags: 0,
            next_decode_time: 0,
        },
        info,
    )))
}

fn video(id: u32, format: [u8; 4], entry: &[u8]) -> Result<TrackInfo, ParseError> {
    let mut reader = Reader(entry);
    reader.take(24)?;
    let width = u32::from(reader.u16()?);
    let height = u32::from(reader.u16()?);
    reader.take(50)?;
    let config = |name: &[u8; 4]| -> Result<Vec<u8>, ParseError> {
        Ok(find(reader.0, name)?.ok_or(ParseError::Broken)?.to_vec())
    };
    let (codec, config) = match &format {
        b"avc1" | b"avc3" => (
            Codec::H264 {
                in_band: format == *b"avc3",
            },
            config(b"avcC")?,
        ),
        b"hvc1" | b"hev1" => (
            Codec::H265 {
                in_band: format == *b"hev1",
            },
            config(b"hvcC")?,
        ),
        b"av01" => (Codec::Av1, config(b"av1C")?),
        b"vp09" => (Codec::Vp9, Vec::new()),
        b"vp08" => (Codec::Vp8, Vec::new()),
        _ => return Err(ParseError::Unsupported),
    };
    Ok(TrackInfo {
        id,
        codec,
        width,
        height,
        rate: 0,
        channels: 0,
        config,
    })
}

fn audio(id: u32, format: [u8; 4], entry: &[u8]) -> Result<TrackInfo, ParseError> {
    let mut reader = Reader(entry);
    reader.take(8)?;
    let version = reader.u16()?;
    reader.take(6)?;
    let mut channels = u32::from(reader.u16()?);
    reader.take(6)?;
    let mut rate = reader.u32()? >> 16;
    match version {
        1 => {
            reader.take(16)?;
        },
        2 => {
            reader.take(36)?;
        },
        _ => {},
    }
    let config = |name: &[u8; 4]| -> Result<Vec<u8>, ParseError> {
        Ok(find(reader.0, name)?.ok_or(ParseError::Broken)?.to_vec())
    };
    let (codec, config) = match &format {
        b"mp4a" => {
            let description = config(b"esds")?;
            let (object, config) = elementary_stream(&description)?;
            match object {
                0x40 | 0x66..=0x68 => {
                    if let Some((own_rate, own_channels)) = aac_layout(&config) {
                        rate = own_rate;
                        if own_channels > 0 {
                            channels = own_channels;
                        }
                    }
                    (Codec::Aac, config)
                },
                0x69 | 0x6b => (Codec::Mp3, Vec::new()),
                _ => return Err(ParseError::Unsupported),
            }
        },
        b".mp3" => (Codec::Mp3, Vec::new()),
        b"Opus" => {
            let config = config(b"dOps")?;
            channels = u32::from(*config.get(1).ok_or(ParseError::Broken)?);
            rate = 48000;
            (Codec::Opus, opus_head(&config)?)
        },
        b"fLaC" => (
            Codec::Flac,
            config(b"dfLa")?.get(4..).unwrap_or_default().to_vec(),
        ),
        b"ac-3" => (Codec::Ac3, Vec::new()),
        b"ec-3" => (Codec::Eac3, Vec::new()),
        _ => return Err(ParseError::Unsupported),
    };
    Ok(TrackInfo {
        id,
        codec,
        width: 0,
        height: 0,
        rate,
        channels,
        config,
    })
}

/// The Ogg header from the MP4 one, whose numbers have the other byte order.
fn opus_head(config: &[u8]) -> Result<Vec<u8>, ParseError> {
    if config.len() < 11 {
        return Err(ParseError::Broken);
    }
    let mut head = b"OpusHead\x01".to_vec();
    head.push(config[1]);
    head.extend([config[3], config[2]]);
    head.extend([config[7], config[6], config[5], config[4]]);
    head.extend([config[9], config[8]]);
    head.extend(&config[10..]);
    Ok(head)
}

/// The object type and the decoder configuration of an `esds` box.
fn elementary_stream(body: &[u8]) -> Result<(u8, Vec<u8>), ParseError> {
    fn descriptor<'a>(reader: &mut Reader<'a>) -> Result<(u8, &'a [u8]), ParseError> {
        let tag = reader.u8()?;
        let mut size = 0;
        for _ in 0..4 {
            let byte = reader.u8()?;
            size = size << 7 | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let size = size.min(reader.0.len());
        Ok((tag, reader.take(size)?))
    }

    let mut reader = Reader(body);
    reader.u32()?;
    let (3, stream) = descriptor(&mut reader)? else {
        return Err(ParseError::Broken);
    };
    let mut reader = Reader(stream);
    reader.u16()?;
    let flags = reader.u8()?;
    if flags & 0x80 != 0 {
        reader.u16()?;
    }
    if flags & 0x40 != 0 {
        let length = usize::from(reader.u8()?);
        reader.take(length)?;
    }
    if flags & 0x20 != 0 {
        reader.u16()?;
    }
    let (4, decoder) = descriptor(&mut reader)? else {
        return Err(ParseError::Broken);
    };
    let mut reader = Reader(decoder);
    let object = reader.u8()?;
    reader.take(12)?;
    let config = match descriptor(&mut reader) {
        Ok((5, config)) => config.to_vec(),
        _ => Vec::new(),
    };
    Ok((object, config))
}

/// Sampling rate and channel count of an AudioSpecificConfig.
fn aac_layout(config: &[u8]) -> Option<(u32, u32)> {
    const RATES: [u32; 13] = [
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
    ];
    let bits = config
        .iter()
        .chain(&[0; 8])
        .take(8)
        .fold(0u64, |value, byte| value << 8 | u64::from(*byte));
    let mut at = 0;
    let mut read = |count: u32| {
        let value = bits << at >> (64 - count);
        at += count;
        value as u32
    };
    if config.len() < 2 {
        return None;
    }
    if read(5) == 31 {
        read(6);
    }
    let rate = match read(4) {
        15 => read(24),
        index => *RATES.get(index as usize)?,
    };
    let channels = match read(4) {
        7 => 8,
        count => count,
    };
    Some((rate, channels))
}

/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: the media data behind a Media Source Extensions `MediaSource`.
//!
//! Script appends pieces of files, this module takes them apart into coded
//! frames and keeps them, and the player reads the frames back in decoding
//! order. Script and player share one [`MediaSourceData`].

mod mp4;
#[cfg(test)]
mod tests;
mod webm;

use std::collections::BTreeMap;
use std::ops::{Bound, Range};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// Starts of the codecs that the graphics card decodes, once the backend knows.
pub static HARDWARE_CODECS: OnceLock<Vec<&'static str>> = OnceLock::new();

pub fn decodes_on_hardware(codec: &str) -> bool {
    HARDWARE_CODECS
        .get()
        .is_some_and(|known| known.iter().any(|start| codec.starts_with(start)))
}

pub const SECOND: i64 = 1_000_000_000;

/// Beyond this much, what was played a while ago is thrown away.
const COMFORTABLE_BYTES: usize = 40 * 1024 * 1024;
/// How much of what was played stays when memory runs over the comfortable size.
const KEEP_BEHIND: i64 = 20 * SECOND;
/// Beyond this much, an append fails unless something can go.
const MOST_VIDEO_BYTES: usize = 128 * 1024 * 1024;
const MOST_AUDIO_BYTES: usize = 16 * 1024 * 1024;
/// Playback may start this much before the first frame of a recording.
const START_SLACK: i64 = SECOND;
/// Files cut by different tools leave gaps that nobody can hear or see.
const SMALL_GAP: i64 = SECOND / 10;
const ROUNDING: i64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParseError {
    Broken,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Container {
    Mp4,
    WebM,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    /// `in_band`: parameter sets may also stand between the frames.
    H264 { in_band: bool },
    H265 { in_band: bool },
    Vp8,
    Vp9,
    Av1,
    Aac,
    Mp3,
    Opus,
    Vorbis,
    Flac,
    Ac3,
    Eac3,
}

impl Codec {
    pub fn is_video(self) -> bool {
        matches!(
            self,
            Self::H264 { .. } | Self::H265 { .. } | Self::Vp8 | Self::Vp9 | Self::Av1
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackInfo {
    pub id: u32,
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub rate: u32,
    pub channels: u32,
    /// What the decoder needs before the first frame.
    pub config: Vec<u8>,
}

/// One coded frame as it stands in the file. Times are nanoseconds.
struct RawFrame {
    track: u32,
    dts: i64,
    pts: i64,
    duration: i64,
    key: bool,
    data: Arc<[u8]>,
}

enum Item {
    Init(Vec<TrackInfo>, Option<i64>),
    Frame(RawFrame),
}

enum Parser {
    Mp4(mp4::Mp4Parser),
    WebM(webm::WebmParser),
}

impl Parser {
    fn new(container: Container) -> Self {
        match container {
            Container::Mp4 => Self::Mp4(Default::default()),
            Container::WebM => Self::WebM(Default::default()),
        }
    }

    fn append(&mut self, data: &[u8], out: &mut Vec<Item>) -> Result<(), ParseError> {
        match self {
            Self::Mp4(parser) => parser.append(data, out),
            Self::WebM(parser) => parser.append(data, out),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Mp4(parser) => parser.reset(),
            Self::WebM(parser) => parser.reset(),
        }
    }
}

struct Frame {
    pts: i64,
    duration: i64,
    key: bool,
    /// Which run of consecutive frames this one belongs to.
    group: u64,
    info: Arc<TrackInfo>,
    data: Arc<[u8]>,
}

impl Frame {
    fn end(&self) -> i64 {
        self.pts + self.duration
    }
}

/// Where the player reads.
#[derive(Clone, Copy)]
enum Cursor {
    /// Looks for data at this time.
    Seeking(i64),
    /// The last frame that was read.
    After {
        dts: i64,
        group: u64,
        /// Until when everything was read.
        end: i64,
        /// Shown in another quality until here.
        hide_until: i64,
    },
}

struct Track {
    info: Arc<TrackInfo>,
    frames: BTreeMap<i64, Frame>,
    bytes: usize,
    longest: i64,
    last_dts: Option<i64>,
    last_duration: i64,
    highest_end: Option<i64>,
    need_key: bool,
    cursor: Cursor,
    ranges: Option<Vec<(i64, i64)>>,
}

/// A frame for the decoder.
pub struct ReadFrame {
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    pub key: bool,
    /// Other frames need it, but its time has already been shown.
    pub hidden: bool,
    pub info: Arc<TrackInfo>,
    pub data: Arc<[u8]>,
}

pub enum Read {
    Frame(ReadFrame),
    /// Nothing there yet.
    Wait,
    /// The page declared the stream complete and everything was read.
    End,
}

impl Track {
    fn new(info: TrackInfo) -> Self {
        Self {
            info: Arc::new(info),
            frames: BTreeMap::new(),
            bytes: 0,
            longest: 0,
            last_dts: None,
            last_duration: 0,
            highest_end: None,
            need_key: true,
            cursor: Cursor::Seeking(0),
            ranges: None,
        }
    }

    fn forget_group(&mut self) {
        self.last_dts = None;
        self.last_duration = 0;
        self.highest_end = None;
        self.need_key = true;
    }

    fn drop_frames(&mut self, keys: impl IntoIterator<Item = i64>) {
        for dts in keys {
            if let Some(frame) = self.frames.remove(&dts) {
                self.bytes -= frame.data.len();
                self.ranges = None;
            }
        }
    }

    fn insert(&mut self, dts: i64, frame: Frame) {
        self.bytes += frame.data.len();
        self.longest = self.longest.max(frame.duration.min(SECOND));
        self.ranges = None;
        if let Some(old) = self.frames.insert(dts, frame) {
            self.bytes -= old.data.len();
        }
    }

    /// Takes out frames shown in `window`, and what cannot be decoded without
    /// them. `group` is the run being written, which stays.
    fn clear_window(&mut self, window: Range<i64>, group: Option<u64>) {
        // Frames are sorted by decoding time, which is at most a few frames
        // away from the time they are shown.
        let near = window.start.saturating_sub(5 * SECOND)..;
        // Times come from fractions, so that equal ones may differ a little.
        let hit = |time: i64| window.contains(&time.saturating_add(ROUNDING));
        let mut doomed = Vec::new();
        let mut broken = false;
        for (dts, frame) in self.frames.range(near) {
            if Some(frame.group) == group {
                continue;
            }
            if hit(frame.pts) {
                broken = true;
            } else if frame.key {
                broken = false;
                if frame.pts.saturating_add(ROUNDING) >= window.end {
                    break;
                }
            }
            if broken {
                doomed.push(*dts);
            } else if *dts > window.end.saturating_add(5 * SECOND) {
                break;
            }
        }
        self.drop_frames(doomed);
    }

    /// Groups of frames that can be decoded alone: first and last decoding
    /// time, the last moment shown and the size.
    fn pictures(&self) -> Vec<(i64, i64, i64, usize)> {
        let mut list: Vec<(i64, i64, i64, usize)> = Vec::new();
        for (dts, frame) in &self.frames {
            match list.last_mut() {
                Some(last) if !frame.key => {
                    last.1 = *dts;
                    last.2 = last.2.max(frame.end());
                    last.3 += frame.data.len();
                },
                _ => list.push((*dts, *dts, frame.end(), frame.data.len())),
            }
        }
        list
    }

    fn ranges(&mut self) -> &[(i64, i64)] {
        let slack = (2 * self.longest).max(SECOND / 1000);
        self.ranges.get_or_insert_with(|| {
            let mut shown: Vec<_> = self
                .frames
                .values()
                .map(|frame| (frame.pts, frame.end()))
                .collect();
            shown.sort_unstable();
            let mut ranges: Vec<(i64, i64)> = Vec::new();
            for (start, end) in shown {
                match ranges.last_mut() {
                    Some(last) if start <= last.1.saturating_add(slack) => last.1 = last.1.max(end),
                    _ => ranges.push((start, end)),
                }
            }
            ranges
        })
    }

    /// The frame to start decoding with to show `time`.
    fn entry_point(&mut self, time: i64) -> Option<i64> {
        let range = *self
            .ranges()
            .iter()
            .find(|range| time < range.1 && time >= range.0 - start_slack(range.0))?;
        let time = time.max(range.0);
        let mut best = None;
        for (dts, frame) in &self.frames {
            if frame.pts > time && *dts > time {
                break;
            }
            if frame.key && frame.pts <= time {
                best = Some(*dts);
            }
        }
        // Everything there may be waiting for a frame that was removed.
        best.or_else(|| {
            self.frames
                .iter()
                .find(|(_, frame)| frame.key && frame.pts >= range.0 && frame.pts < range.1)
                .map(|(dts, _)| *dts)
        })
    }

    fn read(&mut self) -> Option<ReadFrame> {
        let (dts, shown, hide_until) = match self.cursor {
            Cursor::Seeking(time) => (self.entry_point(time)?, i64::MIN, i64::MIN),
            Cursor::After {
                dts,
                group,
                end,
                hide_until,
            } => {
                let after = (Bound::Excluded(dts), Bound::Unbounded);
                let (next, frame) = self.frames.range(after).next()?;
                let mut next = *next;
                if frame.group != group && !frame.key {
                    // The page replaced what comes next, usually with another
                    // quality. Decoding has to begin at a complete picture.
                    let wanted = frame.group;
                    next = self
                        .frames
                        .range(..next)
                        .rev()
                        .take_while(|(_, frame)| frame.group == wanted)
                        .find(|(_, frame)| frame.key)
                        .or_else(|| self.frames.range(next..).find(|(_, frame)| frame.key))
                        .map(|(dts, _)| *dts)?;
                }
                let frame = self.frames.get(&next)?;
                let slack = (4 * self.longest).max(SMALL_GAP);
                if frame.pts.min(next) > end.saturating_add(slack) {
                    return None;
                }
                let switched = frame.group != group;
                (next, end, if switched { end } else { hide_until })
            },
        };
        let frame = self.frames.get(&dts)?;
        self.cursor = Cursor::After {
            dts,
            group: frame.group,
            end: shown.max(frame.end()),
            hide_until,
        };
        Some(ReadFrame {
            pts: frame.pts,
            dts,
            duration: frame.duration,
            key: frame.key,
            hidden: frame.pts + frame.duration / 2 <= hide_until,
            info: frame.info.clone(),
            data: frame.data.clone(),
        })
    }

    fn finished(&self) -> bool {
        match self.cursor {
            Cursor::Seeking(time) => self
                .frames
                .values()
                .all(|frame| frame.end() <= time),
            Cursor::After { dts, .. } => self
                .frames
                .last_key_value()
                .is_none_or(|(last, _)| *last <= dts),
        }
    }
}

fn start_slack(start: i64) -> i64 {
    if start < START_SLACK {
        START_SLACK
    } else {
        SMALL_GAP
    }
}

struct Buffer {
    id: u32,
    parser: Parser,
    tracks: Vec<Track>,
    received_init: bool,
    timestamp_offset: i64,
    window: (i64, i64),
    sequence: bool,
    group_start: Option<i64>,
    group_end: i64,
    group: u64,
}

impl Buffer {
    fn bytes(&self) -> usize {
        self.tracks.iter().map(|track| track.bytes).sum()
    }

    fn start_group(&mut self) {
        self.group += 1;
        for track in &mut self.tracks {
            track.forget_group();
        }
    }

    fn init(&mut self, infos: Vec<TrackInfo>) -> Result<(), ParseError> {
        if self.received_init {
            // The tracks have to stay the same, their formats may change.
            if infos.len() != self.tracks.len() {
                return Err(ParseError::Broken);
            }
            let mut left = infos;
            for track in &mut self.tracks {
                let video = track.info.codec.is_video();
                let same = left
                    .iter()
                    .position(|info| info.id == track.info.id && info.codec.is_video() == video)
                    .or_else(|| left.iter().position(|info| info.codec.is_video() == video))
                    .ok_or(ParseError::Broken)?;
                let info = left.remove(same);
                if *track.info != info {
                    track.info = Arc::new(info);
                }
                track.need_key = true;
            }
        } else {
            self.tracks = infos.into_iter().map(Track::new).collect();
            self.received_init = true;
        }
        Ok(())
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-coded-frame-processing>
    fn frame(&mut self, raw: RawFrame) {
        let Some(index) = self
            .tracks
            .iter()
            .position(|track| track.info.id == raw.track)
        else {
            return;
        };
        for _ in 0..2 {
            if self.sequence &&
                let Some(start) = self.group_start.take()
            {
                self.timestamp_offset = start - raw.pts;
                self.group_end = start;
                self.start_group();
            }
            let pts = raw.pts.saturating_add(self.timestamp_offset);
            let dts = raw.dts.saturating_add(self.timestamp_offset);
            let track = &self.tracks[index];
            if let Some(last) = track.last_dts &&
                (dts < last || dts - last > (2 * track.last_duration).max(SMALL_GAP))
            {
                if self.sequence {
                    self.group_start = Some(self.group_end);
                } else {
                    self.group_end = pts;
                }
                self.start_group();
                continue;
            }

            let end = pts + raw.duration;
            let group = self.group;
            let window = self.window;
            let track = &mut self.tracks[index];
            // Sound may stick out a little: cutting inside a frame would leave
            // a hole at every place where a page joins two recordings.
            let edge = if track.info.codec.is_video() {
                SECOND / 1000
            } else {
                raw.duration
            };
            if pts < window.0.saturating_sub(edge) || end > window.1.saturating_add(edge) {
                track.need_key = true;
                return;
            }
            if track.need_key {
                if !raw.key {
                    return;
                }
                track.need_key = false;
            }
            // WebM counts in milliseconds, so a frame may seem to reach into the
            // next picture, which must not go for that.
            let until = end - (raw.duration / 4).min(2 * SECOND / 1000);
            match track.highest_end {
                None => track.clear_window(pts..until, Some(group)),
                Some(highest) if highest <= pts => track.clear_window(highest..until, Some(group)),
                _ => {},
            }
            let info = track.info.clone();
            track.insert(
                dts,
                Frame {
                    pts,
                    duration: raw.duration,
                    key: raw.key,
                    group,
                    info,
                    data: raw.data,
                },
            );
            track.last_dts = Some(dts);
            track.last_duration = raw.duration;
            track.highest_end = Some(track.highest_end.map_or(end, |highest| highest.max(end)));
            self.group_end = self.group_end.max(end);
            return;
        }
    }

    fn highest_end(&mut self) -> i64 {
        self.tracks
            .iter_mut()
            .filter_map(|track| track.ranges().last().map(|range| range.1))
            .max()
            .unwrap_or_default()
    }

    /// <https://w3c.github.io/media-source/#dom-sourcebuffer-buffered>
    fn buffered(&mut self, ended_at: Option<i64>) -> Vec<(i64, i64)> {
        self.tracks
            .iter_mut()
            .map(|track| {
                let mut ranges = track.ranges().to_vec();
                if let (Some(end), Some(last)) = (ended_at, ranges.last_mut()) {
                    last.1 = last.1.max(end);
                }
                ranges
            })
            .reduce(|left, right| intersect(&left, &right))
            .unwrap_or_default()
    }

    /// Makes room for `wanted` bytes. Whether there is room afterwards.
    fn evict(&mut self, wanted: usize, playhead: i64) -> bool {
        let most = if self.tracks.iter().any(|track| track.info.codec.is_video()) {
            MOST_VIDEO_BYTES
        } else {
            MOST_AUDIO_BYTES
        };
        let mut over = (self.bytes() + wanted).saturating_sub(most);
        if over == 0 && self.bytes() + wanted <= COMFORTABLE_BYTES {
            return true;
        }
        let keep = if over > 0 { SECOND } else { KEEP_BEHIND };
        for track in &mut self.tracks {
            let reading = match track.cursor {
                Cursor::After { dts, .. } => dts,
                Cursor::Seeking(time) => time,
            };
            let old: Vec<_> = track
                .pictures()
                .into_iter()
                .filter(|(_, last, end, _)| *end < playhead - keep && *last < reading)
                .collect();
            for (first, last, _, bytes) in old {
                let keys: Vec<_> = track.frames.range(first..=last).map(|(dts, _)| *dts).collect();
                track.drop_frames(keys);
                over = over.saturating_sub(bytes);
            }
        }
        // Then what lies far ahead, from the back, so that the part that
        // plays next is never touched.
        for track in &mut self.tracks {
            if over == 0 {
                break;
            }
            for (first, last, _, bytes) in track.pictures().into_iter().rev() {
                if over == 0 || first < playhead + 30 * SECOND {
                    break;
                }
                let keys: Vec<_> = track.frames.range(first..=last).map(|(dts, _)| *dts).collect();
                track.drop_frames(keys);
                over = over.saturating_sub(bytes);
            }
        }
        over == 0
    }
}

fn intersect(left: &[(i64, i64)], right: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(a), Some(b)) = (left.get(i), right.get(j)) {
        let (start, end) = (a.0.max(b.0), a.1.min(b.1));
        if start < end {
            out.push((start, end));
        }
        if a.1 < b.1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

struct State {
    buffers: Vec<Buffer>,
    next_id: u32,
    /// Seconds. Not a number until something tells it.
    duration: f64,
    ended: bool,
    closed: bool,
    playhead: i64,
    version: u64,
}

impl State {
    fn buffer(&mut self, id: u32) -> Option<&mut Buffer> {
        self.buffers.iter_mut().find(|buffer| buffer.id == id)
    }

    fn highest_end(&mut self) -> i64 {
        self.buffers
            .iter_mut()
            .map(Buffer::highest_end)
            .max()
            .unwrap_or_default()
    }

    /// <https://w3c.github.io/media-source/#htmlmediaelement-extensions-buffered>
    fn buffered(&mut self) -> Vec<(i64, i64)> {
        let end = self.ended.then(|| self.highest_end());
        self.buffers
            .iter_mut()
            .filter(|buffer| buffer.received_init)
            .map(|buffer| buffer.buffered(end))
            .reduce(|left, right| intersect(&left, &right))
            .unwrap_or_default()
    }

    fn track(&mut self, track: TrackId) -> Option<&mut Track> {
        self.buffer(track.0)?.tracks.get_mut(track.1)
    }
}

/// A buffer and the place of a track in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackId(u32, usize);

/// What a media element has to know before playback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Overview {
    pub width: u32,
    pub height: u32,
    pub audio_tracks: usize,
    pub video_tracks: usize,
}

pub struct MediaSourceData {
    state: Mutex<State>,
    changed: Condvar,
}

impl Default for MediaSourceData {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                buffers: Vec::new(),
                next_id: 1,
                duration: f64::NAN,
                ended: false,
                closed: false,
                playhead: 0,
                version: 0,
            }),
            changed: Condvar::new(),
        }
    }
}

pub fn to_nanoseconds(seconds: f64) -> i64 {
    // The conversion saturates, which is right for infinity.
    (seconds * SECOND as f64).round() as i64
}

fn to_seconds(ranges: Vec<(i64, i64)>) -> Vec<Range<f64>> {
    let seconds = |time| time as f64 / SECOND as f64;
    ranges
        .into_iter()
        .map(|(start, end)| seconds(start.max(0))..seconds(end))
        .collect()
}

impl MediaSourceData {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn change<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.lock();
        let result = change(&mut state);
        state.version += 1;
        drop(state);
        self.changed.notify_all();
        result
    }

    // What script does.

    pub fn add_buffer(&self, container: Container) -> u32 {
        self.change(|state| {
            let id = state.next_id;
            state.next_id += 1;
            state.buffers.push(Buffer {
                id,
                parser: Parser::new(container),
                tracks: Vec::new(),
                received_init: false,
                timestamp_offset: 0,
                window: (0, i64::MAX),
                sequence: false,
                group_start: None,
                group_end: 0,
                group: 0,
            });
            id
        })
    }

    pub fn remove_buffer(&self, id: u32) {
        self.change(|state| state.buffers.retain(|buffer| buffer.id != id));
    }

    pub fn change_type(&self, id: u32, container: Container) {
        self.change(|state| {
            if let Some(buffer) = state.buffer(id) {
                buffer.parser = Parser::new(container);
                buffer.start_group();
            }
        });
    }

    /// Makes room for new data. `false` when there is none.
    pub fn make_room(&self, id: u32, bytes: usize) -> bool {
        self.change(|state| {
            let playhead = state.playhead;
            state
                .buffer(id)
                .is_none_or(|buffer| buffer.evict(bytes, playhead))
        })
    }

    pub fn append(&self, id: u32, data: &[u8]) -> Result<(), ParseError> {
        self.change(|state| {
            let Some(buffer) = state.buffer(id) else {
                return Ok(());
            };
            let mut items = Vec::new();
            let result = buffer.parser.append(data, &mut items);
            let mut duration = None;
            for item in items {
                match item {
                    Item::Init(infos, length) => {
                        buffer.init(infos)?;
                        duration = Some(length);
                    },
                    Item::Frame(frame) => {
                        if !buffer.received_init {
                            return Err(ParseError::Broken);
                        }
                        buffer.frame(frame);
                    },
                }
            }
            if state.duration.is_nan() &&
                let Some(length) = duration
            {
                state.duration = length.map_or(f64::INFINITY, |time| time as f64 / SECOND as f64);
            }
            if state.duration.is_finite() {
                let end = state.highest_end() as f64 / SECOND as f64;
                state.duration = state.duration.max(end);
            }
            result
        })
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-reset-parser-state>
    pub fn reset_parser(&self, id: u32) {
        self.change(|state| {
            if let Some(buffer) = state.buffer(id) {
                buffer.parser.reset();
                buffer.start_group();
                if buffer.sequence {
                    buffer.group_start = Some(buffer.group_end);
                }
            }
        });
    }

    /// <https://w3c.github.io/media-source/#sourcebuffer-coded-frame-removal>
    pub fn remove(&self, id: u32, start: f64, end: f64) {
        let window = to_nanoseconds(start)..to_nanoseconds(end);
        self.change(|state| {
            for track in state.buffer(id).into_iter().flat_map(|b| &mut b.tracks) {
                track.clear_window(window.clone(), None);
                // Removing what is being written ends the run.
                track.need_key |= track.last_dts.is_some_and(|dts| !track.frames.contains_key(&dts));
            }
        });
    }

    pub fn timestamp_offset(&self, id: u32) -> f64 {
        self.lock()
            .buffer(id)
            .map_or(0., |buffer| buffer.timestamp_offset as f64 / SECOND as f64)
    }

    pub fn set_timestamp_offset(&self, id: u32, offset: f64) {
        self.change(|state| {
            if let Some(buffer) = state.buffer(id) {
                buffer.timestamp_offset = to_nanoseconds(offset);
                if buffer.sequence {
                    buffer.group_start = Some(buffer.timestamp_offset);
                }
            }
        });
    }

    pub fn set_append_window(&self, id: u32, start: f64, end: f64) {
        self.change(|state| {
            if let Some(buffer) = state.buffer(id) {
                buffer.window = (to_nanoseconds(start), to_nanoseconds(end));
            }
        });
    }

    pub fn set_sequence(&self, id: u32, sequence: bool) {
        self.change(|state| {
            if let Some(buffer) = state.buffer(id) {
                buffer.sequence = sequence;
                if sequence {
                    buffer.group_start = Some(buffer.group_end);
                }
            }
        });
    }

    pub fn buffered_in(&self, id: u32) -> Vec<Range<f64>> {
        let mut state = self.lock();
        let end = state.ended.then(|| state.highest_end());
        to_seconds(
            state
                .buffer(id)
                .map(|buffer| buffer.buffered(end))
                .unwrap_or_default(),
        )
    }

    pub fn buffered(&self) -> Vec<Range<f64>> {
        to_seconds(self.lock().buffered())
    }

    pub fn received_init(&self, id: u32) -> bool {
        self.lock()
            .buffer(id)
            .is_some_and(|buffer| buffer.received_init)
    }

    /// What is in the file, once every buffer has described its part.
    pub fn overview(&self) -> Option<Overview> {
        let state = self.lock();
        if state.buffers.is_empty() || state.buffers.iter().any(|buffer| !buffer.received_init) {
            return None;
        }
        let mut overview = Overview::default();
        for track in state.buffers.iter().flat_map(|buffer| &buffer.tracks) {
            if track.info.codec.is_video() {
                if overview.video_tracks == 0 {
                    overview.width = track.info.width;
                    overview.height = track.info.height;
                }
                overview.video_tracks += 1;
            } else {
                overview.audio_tracks += 1;
            }
        }
        Some(overview)
    }

    pub fn duration(&self) -> f64 {
        self.lock().duration
    }

    pub fn set_duration(&self, duration: f64) {
        self.change(|state| state.duration = duration);
    }

    /// When the last frame of all ends, in seconds.
    pub fn highest_end(&self) -> f64 {
        self.lock().highest_end() as f64 / SECOND as f64
    }

    /// When the last frame of all is shown, in seconds.
    pub fn highest_start(&self) -> f64 {
        self.lock()
            .buffers
            .iter()
            .flat_map(|buffer| &buffer.tracks)
            .filter_map(|track| {
                let last = track.frames.values().rev().take(32);
                last.map(|frame| frame.pts).max()
            })
            .max()
            .unwrap_or_default() as f64 /
            SECOND as f64
    }

    pub fn ended(&self) -> bool {
        self.lock().ended
    }

    pub fn set_ended(&self, ended: bool) {
        self.change(|state| state.ended = ended);
    }

    pub fn set_playhead(&self, time: f64) {
        self.lock().playhead = to_nanoseconds(time);
    }

    /// How many seconds can be played from `time` on without a stop. `None`
    /// when there is nothing at that time.
    pub fn ahead(&self, time: f64) -> Option<f64> {
        let mut state = self.lock();
        let time = to_nanoseconds(time);
        let (ended, ranges) = (state.ended, state.buffered());
        let last = ranges.last().map(|range| range.1);
        ranges
            .iter()
            .find(|range| time >= range.0 - start_slack(range.0) && time < range.1)
            .map(|range| {
                if ended && Some(range.1) == last {
                    f64::INFINITY
                } else {
                    (range.1 - time) as f64 / SECOND as f64
                }
            })
            .or_else(|| {
                (ended && last.is_some_and(|last| time >= last)).then_some(f64::INFINITY)
            })
    }

    /// Memory used by the frames.
    pub fn bytes(&self) -> usize {
        self.lock().buffers.iter().map(Buffer::bytes).sum()
    }

    /// The element lets go of the source: readers have to stop.
    pub fn close(&self) {
        self.change(|state| {
            state.closed = true;
            state.buffers.clear();
        });
    }

    /// Prepares the source for another element.
    pub fn open(&self) {
        self.change(|state| {
            state.closed = false;
            state.ended = false;
            state.duration = f64::NAN;
            state.playhead = 0;
            state.buffers.clear();
        });
    }

    // What the player does.

    pub fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// The tracks that get played: the first sound and the first picture.
    pub fn playable_tracks(&self) -> Vec<(TrackId, Arc<TrackInfo>)> {
        let state = self.lock();
        let mut found: Vec<(TrackId, Arc<TrackInfo>)> = Vec::new();
        for buffer in &state.buffers {
            for (index, track) in buffer.tracks.iter().enumerate() {
                let video = track.info.codec.is_video();
                if found
                    .iter()
                    .all(|(_, info)| info.codec.is_video() != video)
                {
                    found.push((TrackId(buffer.id, index), track.info.clone()));
                }
            }
        }
        found
    }

    pub fn seek_track(&self, track: TrackId, time: i64) {
        if let Some(track) = self.lock().track(track) {
            track.cursor = Cursor::Seeking(time);
        }
    }

    pub fn read(&self, track: TrackId) -> Read {
        let mut state = self.lock();
        let ended = state.ended;
        let Some(track) = state.track(track) else {
            return Read::End;
        };
        match track.read() {
            Some(frame) => Read::Frame(frame),
            None if ended && track.finished() => Read::End,
            None => Read::Wait,
        }
    }

    /// Waits until something other than `version` is there. The new version.
    pub fn wait(&self, version: u64, timeout: Duration) -> u64 {
        let state = self.lock();
        self.changed
            .wait_timeout_while(state, timeout, |state| state.version == version)
            .unwrap_or_else(|error| error.into_inner())
            .0
            .version
    }

    /// Wakes a waiting reader.
    pub fn wake(&self) {
        self.change(|_| {});
    }
}

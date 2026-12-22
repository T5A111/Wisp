/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use super::*;

fn mp4_box(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(name);
    out.extend(body);
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

/// A video track with one thousand units a second. `mark` tells its format.
fn init(mark: u8) -> Vec<u8> {
    let mut entry = vec![0; 78];
    entry[24..28].copy_from_slice(&[1, 0, 0, 200]);
    entry.extend(mp4_box(b"avcC", &[1, mark]));
    let mut table = words(&[0, 1]);
    table.extend(mp4_box(b"avc1", &entry));
    let table = mp4_box(b"stbl", &mp4_box(b"stsd", &table));
    let mut media = mp4_box(b"mdhd", &words(&[0, 0, 0, 1000, 0, 0]));
    media.extend(mp4_box(b"hdlr", b"\0\0\0\0\0\0\0\0vide\0\0\0\0\0\0\0\0\0\0\0\0\0"));
    media.extend(mp4_box(b"minf", &table));
    let mut track = mp4_box(b"tkhd", &words(&[0, 0, 0, 1, 0, 0]));
    track.extend(mp4_box(b"mdia", &media));
    let mut movie = mp4_box(b"mvhd", &words(&[0, 0, 0, 1000, 60_000]));
    movie.extend(mp4_box(b"trak", &track));
    movie.extend(mp4_box(b"mvex", &mp4_box(b"trex", &words(&[0, 1, 1, 100, 4, 0]))));
    let mut out = mp4_box(b"ftyp", b"iso5\0\0\0\0");
    out.extend(mp4_box(b"moov", &movie));
    out
}

/// Ten frames of 100 ms that begin with a complete picture.
fn media(start: u32, mark: u8) -> Vec<u8> {
    let run = |offset: u32| {
        let mut values = vec![0x0000_0405, 10, offset, 0];
        values.extend([0x1_0000; 10]);
        let mut fragment = mp4_box(b"tfhd", &words(&[0x2_0000, 1]));
        fragment.extend(mp4_box(b"tfdt", &words(&[0, start])));
        fragment.extend(mp4_box(b"trun", &words(&values)));
        mp4_box(b"moof", &mp4_box(b"traf", &fragment))
    };
    let mut out = run(0);
    out = run(out.len() as u32 + 8);
    out.extend(mp4_box(b"mdat", &[mark; 40]));
    out
}

fn source() -> (MediaSourceData, u32) {
    let data = MediaSourceData::default();
    let id = data.add_buffer(Container::Mp4);
    data.append(id, &init(1)).unwrap();
    (data, id)
}

/// The next frames: time in milliseconds, mark and whether it is hidden.
fn read(data: &MediaSourceData, count: usize) -> Vec<(i64, u8, bool)> {
    let track = data.playable_tracks()[0].0;
    (0..count)
        .map_while(|_| match data.read(track) {
            Read::Frame(frame) => Some((frame.pts / 1_000_000, frame.data[0], frame.hidden)),
            _ => None,
        })
        .collect()
}

#[test]
fn pieces_of_any_size() {
    let (data, id) = source();
    assert_eq!(data.duration(), 60.);
    let overview = data.overview().unwrap();
    assert_eq!((overview.width, overview.height), (256, 200));
    for piece in media(0, 1).chunks(7) {
        data.append(id, piece).unwrap();
    }
    assert_eq!(data.buffered(), vec![0.0..1.0]);
    // What has arrived counts before the piece is complete.
    let next = media(1000, 1);
    data.append(id, &next[..next.len() - 20]).unwrap();
    assert_eq!(data.buffered(), vec![0.0..1.5]);
    assert_eq!(data.ahead(1.), Some(0.5));
    assert_eq!(data.ahead(2.), None);
}

#[test]
fn another_quality_replaces_what_comes_next() {
    let (data, id) = source();
    data.append(id, &media(0, 1)).unwrap();
    data.append(id, &media(1000, 1)).unwrap();
    assert_eq!(read(&data, 13).last(), Some(&(1200, 1, false)));
    data.append(id, &init(2)).unwrap();
    data.append(id, &media(1000, 2)).unwrap();
    // Decoding starts again at a complete picture without showing it twice.
    let next = read(&data, 5);
    assert_eq!(next[0], (1000, 2, true));
    assert_eq!(next[2], (1200, 2, true));
    assert_eq!(next[3], (1300, 2, false));
    assert_eq!(data.buffered(), vec![0.0..2.0]);
}

#[test]
fn nothing_depends_on_a_removed_frame() {
    let (data, id) = source();
    data.append(id, &media(0, 1)).unwrap();
    data.append(id, &media(1000, 1)).unwrap();
    data.remove(id, 0.4, 0.6);
    assert_eq!(data.buffered(), vec![0.0..0.4, 1.0..2.0]);
    assert_eq!(read(&data, 9).len(), 4);
    data.append(id, &media(0, 1)).unwrap();
    // The first four come again, only for the decoder.
    let next = read(&data, 99);
    assert_eq!(next.len(), 20);
    assert_eq!(next.iter().filter(|frame| frame.2).count(), 4);
}

#[test]
fn seek_waits_for_data() {
    let (data, id) = source();
    data.append(id, &media(0, 1)).unwrap();
    let track = data.playable_tracks()[0].0;
    data.seek_track(track, to_nanoseconds(30.5));
    assert!(matches!(data.read(track), Read::Wait));
    data.append(id, &media(30_000, 1)).unwrap();
    assert_eq!(read(&data, 1), vec![(30_000, 1, false)]);
    data.set_ended(true);
    assert_eq!(read(&data, 99).len(), 9);
    assert!(matches!(data.read(track), Read::End));
    assert_eq!(data.ahead(30.5), Some(f64::INFINITY));
}

#[test]
fn offset_and_window() {
    let (data, id) = source();
    data.set_timestamp_offset(id, 5.);
    data.append(id, &media(0, 1)).unwrap();
    assert_eq!(data.buffered(), vec![5.0..6.0]);
    data.set_timestamp_offset(id, 0.);
    data.set_append_window(id, 0., 10.5);
    data.append(id, &media(10_000, 1)).unwrap();
    assert_eq!(data.buffered(), vec![5.0..6.0, 10.0..10.5]);
    data.set_append_window(id, 0., f64::INFINITY);
    data.reset_parser(id);
    data.set_sequence(id, true);
    data.append(id, &media(40_000, 1)).unwrap();
    // The frames outside the window still moved the end of the run.
    assert_eq!(data.buffered()[1], 10.0..11.7);
}

#[test]
fn old_data_makes_room() {
    let (data, id) = source();
    for second in 0..50 {
        data.append(id, &media(second * 1000, 1)).unwrap();
    }
    data.set_playhead(45.);
    read(&data, 450);
    assert!(data.make_room(id, COMFORTABLE_BYTES));
    assert_eq!(data.buffered(), vec![24.0..50.0]);
    // There is never room for this, but what plays now stays.
    assert!(!data.make_room(id, MOST_VIDEO_BYTES + 1000));
    assert_eq!(data.ahead(45.), Some(5.));
}

#[test]
fn broken_data_is_an_error() {
    let (data, id) = source();
    assert!(data.append(id, &[0, 0, 0, 9, 2, 3, 4, 5, 6]).is_err());
    let webm = data.add_buffer(Container::WebM);
    assert!(data.append(webm, &[0; 16]).is_err());
    let mut seed = 1u32;
    for length in 1..400 {
        let mut noise = [init(1), media(0, 1)].concat();
        for _ in 0..4 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = seed as usize % noise.len();
            noise[at] = (seed >> 24) as u8;
        }
        let data = MediaSourceData::default();
        let id = data.add_buffer(Container::Mp4);
        for piece in noise.chunks(length) {
            if data.append(id, piece).is_err() {
                break;
            }
        }
        data.buffered();
    }
}

fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.push(0x40 | (body.len() >> 8) as u8);
    out.push(body.len() as u8);
    out.extend(body);
    out
}

#[test]
fn webm_frames_last_until_the_next() {
    let mut picture = element(&[0xb0], &[1, 0]);
    picture.extend(element(&[0xba], &[200]));
    let mut track = element(&[0xd7], &[1]);
    track.extend(element(&[0x83], &[1]));
    track.extend(element(&[0x86], b"V_VP9"));
    track.extend(element(&[0xe0], &picture));
    let mut file = element(&[0x1a, 0x45, 0xdf, 0xa3], b"");
    file.extend([0x18, 0x53, 0x80, 0x67, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    file.extend(element(&[0x16, 0x54, 0xae, 0x6b], &element(&[0xae], &track)));
    let cluster = |time: u16| {
        let mut body = element(&[0xe7], &time.to_be_bytes());
        for (shift, flags) in [(0u8, 0x80u8), (40, 0), (80, 0)] {
            body.extend(element(&[0xa3], &[0x81, 0, shift, flags, 7]));
        }
        element(&[0x1f, 0x43, 0xb6, 0x75], &body)
    };
    file.extend(cluster(0));
    file.extend(cluster(120));

    let data = MediaSourceData::default();
    let id = data.add_buffer(Container::WebM);
    for piece in file.chunks(5) {
        data.append(id, piece).unwrap();
    }
    assert_eq!(data.duration(), f64::INFINITY);
    assert_eq!(data.overview().unwrap().width, 256);
    assert_eq!(data.buffered(), vec![0.0..0.24]);
    assert_eq!(read(&data, 9).len(), 6);
    // Writing the first part again leaves the second alone.
    data.set_append_window(id, 0., 0.1205);
    data.reset_parser(id);
    data.append(id, &file).unwrap();
    assert_eq!(data.buffered(), vec![0.0..0.24]);
}

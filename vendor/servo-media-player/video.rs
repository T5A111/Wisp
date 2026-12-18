/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;

use malloc_size_of::MallocSizeOf;
use malloc_size_of_derive::MallocSizeOf;

#[derive(Clone, MallocSizeOf)]
pub enum VideoFrameData {
    Raw(#[conditional_malloc_size_of] Arc<Vec<u8>>),
    Texture(u32),
    OESTexture(u32),
}

pub trait Buffer: Send + Sync + MallocSizeOf {
    fn to_vec(&self) -> Option<VideoFrameData>;
}

#[derive(Clone, MallocSizeOf)]
pub struct VideoFrame {
    width: i32,
    height: i32,
    data: VideoFrameData,
    #[ignore_malloc_size_of = "Difficult"]
    _texture_owner: Option<Arc<dyn Buffer>>,
}

impl VideoFrame {
    pub fn new(width: i32, height: i32, buffer: Arc<dyn Buffer>) -> Option<Self> {
        let data = buffer.to_vec()?;
        // Raw owns all pixel bytes. Release the mapped decoder/converter
        // buffer now so the pool can reuse it even while playback is paused.
        // A texture ID borrows storage until the last frame clone is dropped.
        let texture_owner = match &data {
            VideoFrameData::Raw(_) => None,
            VideoFrameData::Texture(_) | VideoFrameData::OESTexture(_) => Some(buffer),
        };
        Some(VideoFrame {
            width,
            height,
            data,
            _texture_owner: texture_owner,
        })
    }

    pub fn get_width(&self) -> i32 {
        self.width
    }

    pub fn get_height(&self) -> i32 {
        self.height
    }

    pub fn get_data(&self) -> Arc<Vec<u8>> {
        match self.data {
            VideoFrameData::Raw(ref data) => data.clone(),
            _ => unreachable!("invalid raw data request for texture frame"),
        }
    }

    pub fn get_texture_id(&self) -> u32 {
        match self.data {
            VideoFrameData::Texture(data) | VideoFrameData::OESTexture(data) => data,
            _ => unreachable!("invalid texture id request for raw data frame"),
        }
    }

    pub fn is_gl_texture(&self) -> bool {
        matches!(
            self.data,
            VideoFrameData::Texture(_) | VideoFrameData::OESTexture(_)
        )
    }

    pub fn is_external_oes(&self) -> bool {
        matches!(self.data, VideoFrameData::OESTexture(_))
    }
}

pub trait VideoFrameRenderer: Send + MallocSizeOf + 'static {
    fn render(&mut self, frame: VideoFrame);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(MallocSizeOf)]
    struct Source(Option<VideoFrameData>);

    impl Buffer for Source {
        fn to_vec(&self) -> Option<VideoFrameData> {
            self.0.clone()
        }
    }

    #[test]
    fn raw_pixels_survive_pool_return() {
        let pixels = Arc::new(vec![7, 11, 13, 255]);
        let source = Arc::new(Source(Some(VideoFrameData::Raw(pixels.clone()))));
        let weak = Arc::downgrade(&source);
        let frame = VideoFrame::new(1, 1, source).unwrap();
        assert!(weak.upgrade().is_none());
        let paused = frame.clone();
        drop(frame);
        assert!(Arc::ptr_eq(&pixels, &paused.get_data()));
        assert_eq!(&*paused.get_data(), &[7, 11, 13, 255]);
    }

    #[test]
    fn textures_keep_owner_until_last_clone() {
        for data in [VideoFrameData::Texture(3), VideoFrameData::OESTexture(3)] {
            let source = Arc::new(Source(Some(data)));
            let weak = Arc::downgrade(&source);
            let frame = VideoFrame::new(1, 1, source).unwrap();
            let retained = frame.clone();
            drop(frame);
            assert!(weak.upgrade().is_some());
            assert_eq!(retained.get_texture_id(), 3);
            drop(retained);
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    fn failed_conversion_releases_source() {
        let source = Arc::new(Source(None));
        let weak = Arc::downgrade(&source);
        assert!(VideoFrame::new(1, 1, source).is_none());
        assert!(weak.upgrade().is_none());
    }
}

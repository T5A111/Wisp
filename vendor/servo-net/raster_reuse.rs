// Per-pipeline reuse after fetch and CORS validation. Never share WebRender
// keys, load times or animation state. The index cannot pin decoded pixels.
use super::*;
use std::sync::Weak;

const MAX_ENTRIES: usize = 32;
const MAX_SOURCE: usize = 64 * 1024;
const BUDGET: usize = 256 * 1024;

#[derive(MallocSizeOf)]
struct Entry {
    origin: ImmutableOrigin,
    cors: Option<CorsSettings>,
    #[conditional_malloc_size_of]
    source: Arc<Vec<u8>>,
    pixels: Weak<Vec<u8>>,
    metadata: ImageMetadata,
    opaque: bool,
}

#[derive(Default, MallocSizeOf)]
pub(super) struct RasterReuse(VecDeque<Entry>);

impl RasterReuse {
    #[cfg(feature = "wisp-network-metrics")]
    pub(super) fn usage(&self) -> (usize, usize) {
        (
            self.0.len(),
            self.0.iter().map(|e| e.source.capacity()).sum(),
        )
    }

    fn source(load: &PendingLoad) -> Option<&Arc<Vec<u8>>> {
        #[cfg(feature = "wisp-network-metrics")]
        if crate::wisp_metrics::BYPASS_REUSE.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let ImageBytes::Complete(bytes) = &load.bytes else {
            return None;
        };
        if load.cors_status != CorsStatus::Safe
            || bytes.capacity() > MAX_SOURCE
            || load
                .content_type
                .as_ref()
                .is_some_and(|mime| mime.essence_str() == "image/svg+xml")
        {
            return None;
        }
        Some(bytes)
    }

    pub(super) fn find(&self, load: &PendingLoad) -> Option<RasterImage> {
        let source = Self::source(load)?;
        self.0.iter().rev().find_map(|entry| {
            if entry.cors != load.cors_setting
                || entry.origin != load.load_origin
                || entry.source.as_slice() != source.as_slice()
            {
                return None;
            }
            let bytes = entry.pixels.upgrade()?;
            let metadata = entry.metadata;
            Some(RasterImage {
                preview: None,
                metadata,
                format: PixelFormat::RGBA8,
                id: None,
                cors_status: load.cors_status,
                load_time: None,
                is_opaque: entry.opaque,
                loop_count: None,
                frames: vec![ImageFrame {
                    delay: None,
                    byte_range: 0..bytes.len(),
                    width: metadata.width,
                    height: metadata.height,
                }],
                bytes,
            })
        })
    }

    // Two decoders can finish before either result has a WebRender key.
    // Resolve that race under the existing store lock before uploading.
    pub(super) fn remember(&mut self, load: &PendingLoad, image: &mut RasterImage) {
        let Some(source) = Self::source(load) else {
            return;
        };
        if image.preview.is_some()
            || image.loop_count.is_some()
            || image.frames.len() != 1
            || image.format != PixelFormat::RGBA8
            || image.bytes.len() < 64 * 1024
            || image.bytes.len() < 4 * source.len()
        {
            return;
        }
        if let Some(existing) = self.find(load) {
            #[cfg(feature = "wisp-network-metrics")]
            crate::wisp_metrics::MERGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            image.bytes = existing.bytes;
            return;
        }
        self.0.retain(|e| e.pixels.strong_count() != 0);
        let mut used = self.0.iter().map(|e| e.source.capacity()).sum::<usize>();
        while self.0.len() >= MAX_ENTRIES || used + source.capacity() > BUDGET {
            used -= self.0.pop_front().unwrap().source.capacity();
        }
        self.0.push_back(Entry {
            origin: load.load_origin.clone(),
            cors: load.cors_setting,
            source: source.clone(),
            pixels: Arc::downgrade(&image.bytes),
            metadata: image.metadata,
            opaque: image.is_opaque,
        });
    }
}

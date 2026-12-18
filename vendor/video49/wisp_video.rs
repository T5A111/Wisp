//! Experimental, single-process Windows media image bridge.
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use webrender_api::{ExternalImage, ExternalImageSource, units::TexelRect};

// Separate from Servo's ascending ID range. Never reuse an ID while WR
// might still hold an old display list, even across player resets.
pub(crate) const VIDEO: u64 = 1 << 63;
static NEXT: AtomicU64 = AtomicU64::new(VIDEO);
type Frame = (gstreamer::Sample, i32, i32);
struct Published {
    frame: Frame,
    upload_only: bool,
}
static FRAMES: LazyLock<Mutex<HashMap<u64, Published>>> = LazyLock::new(Default::default);

#[derive(Default)]
pub struct Stream(Option<(u64, i32, i32)>);

impl Stream {
    pub fn publish(&mut self, sample: gstreamer::Sample, width: i32, height: i32) -> u64 {
        if self.0.is_some_and(|(_, w, h)| (w, h) != (width, height)) {
            self.retire();
        }
        let (id, _, _) = *self.0.get_or_insert_with(|| {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            assert!(id >= VIDEO);
            eprintln!("WISP49 publish {id} {width}x{height}");
            (id, width, height)
        });
        // Drop the previous sample outside the registry mutex.
        let mut frames = FRAMES.lock();
        let upload_only = frames.get(&id).is_some_and(|slot| slot.upload_only);
        let previous = frames.insert(
            id,
            Published {
                frame: (sample, width, height),
                upload_only,
            },
        );
        drop(frames);
        drop(previous);
        id
    }

    fn retire(&mut self) {
        if let Some((id, _, _)) = self.0.take() {
            let old = FRAMES.lock().remove(&id);
            drop(old);
            eprintln!("WISP49 retire {id}");
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.retire();
    }
}

// SAFETY: matches the Windows C bridge compiled into the isolated binary.
// Called exclusively by WR on its current WGL rendering context.
unsafe extern "C" {
    fn wisp_video_acquire(
        sample: *const gstreamer::ffi::GstSample,
        upload: c_int,
        texture: *mut u32,
        native: *mut c_int,
    ) -> *mut c_void;
    fn wisp_video_release(lease: *mut c_void);
}

struct Lease {
    token: NonNull<c_void>,
    _frame: Frame,
    texture: u32,
    locks: usize,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // SAFETY: unique non-Send registration on the same render context.
        // Its sample is still pinned until after DX unlock and unregister.
        unsafe { wisp_video_release(self.token.as_ptr()) };
    }
}

#[derive(Default)]
pub(crate) struct Images(HashMap<u64, Lease>);

impl Images {
    pub(crate) fn lock(&mut self, id: u64) -> ExternalImage<'_> {
        let invalid = || ExternalImage {
            uv: TexelRect::new(0., 0., 0., 0.),
            source: ExternalImageSource::Invalid,
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = self.0.entry(id) {
            let current = FRAMES
                .lock()
                .get(&id)
                .map(|slot| (slot.frame.clone(), slot.upload_only));
            let Some((frame, upload_only)) = current else {
                return invalid();
            };
            let (mut texture, mut native) = (0, 0);
            let upload = upload_only || std::env::var_os("WISP_VIDEO49_UPLOAD").is_some();
            // SAFETY: sample owns the D3D resource through the matching unlock.
            // Both out parameters are live locals, never retained by C.
            let raw = unsafe {
                wisp_video_acquire(frame.0.as_ptr(), upload.into(), &mut texture, &mut native)
            };
            // Avoid reopening a failing DX device on every redraw. A new
            // stream or resolution gets a fresh ID and retries native import.
            // Never reinsert a stream retired while the driver was busy.
            if !upload && native == 0 {
                if let Some(slot) = FRAMES.lock().get_mut(&id) {
                    slot.upload_only = true;
                    eprintln!("WISP49 fallback {id}");
                }
            }
            let Some(token) = NonNull::new(raw) else {
                eprintln!("WISP49 invalid {id}");
                return invalid();
            };
            entry.insert(Lease {
                token,
                _frame: frame,
                texture,
                locks: 0,
            });
            eprintln!("WISP49 acquire {id} native={native}");
        }
        let lease = self.0.get_mut(&id).unwrap();
        lease.locks += 1;
        let (_, width, height) = &lease._frame;
        ExternalImage {
            uv: TexelRect::new(0., 0., *width as f32, *height as f32),
            source: ExternalImageSource::NativeTexture(lease.texture),
        }
    }

    pub(crate) fn unlock(&mut self, id: u64) {
        if let Some(lease) = self.0.get_mut(&id) {
            lease.locks -= 1;
            if lease.locks == 0 {
                self.0.remove(&id);
                eprintln!("WISP49 release {id}");
            }
        }
    }
}

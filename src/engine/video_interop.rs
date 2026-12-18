//! Windows integration fixture for Servo's Media external image handler.
//! Only the GStreamer consumer crosses threads. WGL ownership never does.
use euclid::default::Size2D;
use gstreamer::{self as gst, prelude::*};
use paint_api::{
    ExternalImageSource, WebRenderExternalImageApi, WebRenderExternalImageHandlers,
    WebRenderImageHandlerType,
};
use std::cell::RefCell;
use std::ffi::{c_int, c_void};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::mpsc::sync_channel;
use std::time::Duration;
use webrender_api::ExternalImageHandler;

// SAFETY: C ABI matches tests/video_interop.c. All three calls require
// the same current WGL context and are private to this single-threaded test.
unsafe extern "C" {
    fn wisp_video_acquire(
        sample: *const gst::ffi::GstSample,
        force_upload: c_int,
        texture: *mut u32,
        native: *mut c_int,
    ) -> *mut c_void;
    fn wisp_video_release(lease: *mut c_void);
    fn wisp_video_verify(texture: u32, channel: u32) -> c_int;
}

struct Lease {
    token: NonNull<c_void>,
    texture: u32,
    native: bool,
    _sample: gst::Sample,
}

impl Lease {
    fn acquire(sample: gst::Sample, force_upload: bool) -> Self {
        let (mut texture, mut native) = (0, 0);
        // SAFETY: the sample's refcounted allocation stays live through
        // release. Out parameters are local and C never retains them.
        let token = unsafe {
            wisp_video_acquire(
                sample.as_ptr(),
                force_upload.into(),
                &mut texture,
                &mut native,
            )
        };
        Self {
            token: NonNull::new(token).expect("both shared texture and BGRA upload failed"),
            texture,
            native: native != 0,
            _sample: sample,
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // SAFETY: unique, non-Send token, consumed exactly once on the
        // current render context before Rust releases the producer sample.
        unsafe { wisp_video_release(self.token.as_ptr()) };
    }
}

#[derive(Default)]
struct Frames {
    current: Option<gst::Sample>,
    locked: Option<Lease>,
    force_upload: bool,
}

struct Media(u64, Rc<RefCell<Frames>>);

impl WebRenderExternalImageApi for Media {
    fn lock(&mut self, id: u64) -> (ExternalImageSource<'_>, Size2D<i32>) {
        assert_eq!(self.0, id);
        let mut frames = self.1.borrow_mut();
        assert!(frames.locked.is_none());
        let sample = frames.current.clone().expect("no published frame");
        let lease = Lease::acquire(sample, frames.force_upload);
        let texture = lease.texture;
        frames.locked = Some(lease);
        (
            ExternalImageSource::NativeTexture(texture),
            Size2D::new(64, 64),
        )
    }

    fn unlock(&mut self, id: u64) {
        assert_eq!(self.0, id);
        drop(
            self.1
                .borrow_mut()
                .locked
                .take()
                .expect("unbalanced unlock"),
        );
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // A renderer shutdown can discard a pending unlock.
        *self.1.borrow_mut() = Frames::default();
    }
}

struct Pipeline(gst::Pipeline);

impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    Software,
    ForcedUpload,
    Shared,
}

fn stream(count: usize, route: Route, close_locked: bool) {
    let decoder = match route {
        Route::Software => {
            "avdec_h264 ! videoconvertscale ! video/x-raw,format=BGRA,width=64,height=64"
        }
        _ => {
            "d3d11h264dec ! video/x-raw(memory:D3D11Memory),format=NV12,width=1920,height=1080 ! \
              d3d11convert ! video/x-raw(memory:D3D11Memory),format=BGRA,width=64,height=64"
        }
    };
    eprintln!("Opening stream: route={route:?}, close_locked={close_locked}");
    let pipeline = Pipeline(
        gst::parse::launch(&format!(
            "filesrc location=target/interop-stream.h264 ! h264parse ! {decoder} ! \
             appsink name=frames max-buffers=1 wait-on-eos=false sync=false enable-last-sample=false"
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap(),
    );
    let sink = pipeline
        .0
        .by_name("frames")
        .unwrap()
        .downcast::<gstreamer_app::AppSink>()
        .unwrap();
    pipeline.0.set_state(gst::State::Playing).unwrap();
    let (tx, rx) = sync_channel(1);
    let worker = std::thread::spawn(move || {
        while let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_seconds(5)) {
            if tx.send(sample).is_err() {
                return;
            }
        }
    });
    let mut handlers = WebRenderExternalImageHandlers::new(Default::default());
    let mut ids = handlers.id_manager();
    let key = ids.next_id(WebRenderImageHandlerType::Media);
    let frames = Rc::new(RefCell::new(Frames {
        force_upload: route == Route::ForcedUpload,
        ..Default::default()
    }));
    handlers.set_handler(
        Box::new(Media(key.0, frames.clone())),
        WebRenderImageHandlerType::Media,
    );
    for index in 0..count {
        // Only the fixture waits for a frame. Never wait for the decoder
        // in WebRender's lock callback.
        let next = rx
            .recv_timeout(Duration::from_secs(6))
            .expect("missing decoded frame");
        frames.borrow_mut().current = Some(next);
        let ExternalImageSource::NativeTexture(texture) = handlers.lock(key, 0, false).source
        else {
            panic!("expected a media texture");
        };
        assert_eq!(
            frames.borrow().locked.as_ref().unwrap().native,
            route == Route::Shared
        );
        // SAFETY: the handler pins this texture until unlock or destruction.
        // The fixture alternates red and blue H.264 frames.
        let result = unsafe { wisp_video_verify(texture, (index as u32 % 2) * 2) };
        assert_eq!(result, 0, "frame {index} failed at C line {result}");
        if close_locked && index + 1 == count {
            break;
        }
        handlers.unlock(key, 0);
    }
    drop(handlers);
    ids.remove(&key);
    assert!(ids.get(&key).is_none());
    assert!(frames.borrow().locked.is_none() && frames.borrow().current.is_none());
    drop(rx); // Unblock a producer waiting on the bounded channel.
    pipeline.0.set_state(gst::State::Null).unwrap();
    worker.join().unwrap();
    println!("Media frames={count} route={route:?} close_locked={close_locked}");
}

pub(super) fn exercise() {
    gst::init().unwrap();
    stream(32, Route::Software, false);
    stream(32, Route::ForcedUpload, false);
    stream(32, Route::Shared, false);
    stream(5, Route::Shared, true);
}

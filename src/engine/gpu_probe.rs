//! Test-only timestamp pool. Read results only after the timed event loop.
use super::*;
use egui_glow::glow::{self, HasContext};
use std::sync::Arc;

pub(super) struct Probe {
    gl: Arc<glow::Context>,
    stamps: Vec<glow::NativeQuery>,
    used: usize,
}

impl Probe {
    pub fn new(gl: Arc<glow::Context>) -> Option<Self> {
        if !gl.supported_extensions().contains("GL_ARB_timer_query") {
            println!("9E GPU timestamps unavailable");
            return None;
        }
        let mut probe = Self {
            gl,
            stamps: Vec::with_capacity(480 * 4),
            used: 0,
        };
        for _ in 0..480 * 4 {
            // SAFETY: Created on the surfman window thread with its GL context
            // current. Drop releases even a partially allocated query pool.
            probe.stamps.push(unsafe { probe.gl.create_query() }.ok()?);
        }
        Some(probe)
    }

    pub fn mark(&mut self) {
        if let Some(&q) = self.stamps.get(self.used) {
            // SAFETY: Unique live query per stamp on the same current context.
            unsafe { self.gl.query_counter(q, glow::TIMESTAMP) };
            self.used += 1;
        }
    }

    pub fn report(&self) {
        let samples: Vec<_> = self.stamps[..self.used]
            .chunks_exact(4)
            .map(|chunk| {
                // SAFETY: These queries have been submitted and are still owned by
                // this probe. Only the diagnostic report can wait for completion.
                std::array::from_fn::<_, 4, _>(|i| unsafe {
                    self.gl
                        .get_query_parameter_u64(chunk[i], glow::QUERY_RESULT)
                })
            })
            .collect();
        for (stage, a, b) in [
            ("paint", 0, 1),
            ("blit", 1, 2),
            ("egui", 2, 3),
            ("total", 0, 3),
        ] {
            let mut times: Vec<_> = samples
                .iter()
                .filter_map(|s| s[b].checked_sub(s[a]))
                .collect();
            if times.is_empty() {
                continue;
            }
            times.sort_unstable();
            let n = times.len();
            println!(
                "9E {stage} n={n} median_ns={} p95_ns={}",
                times[(n - 1) / 2],
                times[(95 * n).div_ceil(100) - 1]
            );
        }
        // SAFETY: Same context as the timestamp submissions.
        assert_eq!(unsafe { self.gl.get_error() }, glow::NO_ERROR);
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        for q in self.stamps.drain(..) {
            // SAFETY: The test runs on the window thread. The probe is dropped
            // before the shared context and exclusively owns each query.
            unsafe { self.gl.delete_query(q) };
        }
    }
}

// Diagnostic candidate: only skip the clear for a complete 1:1 copy.
pub(super) fn direct(content: &OffscreenRenderingContext, area: Viewport) -> bool {
    let parent = content.parent_context();
    let size = parent.size();
    if content.size() != area.size
        || area.x + area.size.width > size.width
        || area.y + area.size.height > size.height
    {
        return false;
    }
    let gl = parent.glow_gl_api();
    let x = area.x as i32;
    let y = (size.height - area.y - area.size.height) as i32;
    let w = area.size.width as i32;
    let h = area.size.height as i32;
    content.prepare_for_rendering();
    // SAFETY: Both FBO owners live on this window thread, on the same current
    // surfman context. Query the active source after binding, never cache IDs
    // across resizes. Restore parent read/draw bindings before returning.
    unsafe {
        let src = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
        parent.prepare_for_rendering();
        if src.is_none() {
            return false;
        }
        gl.disable(glow::SCISSOR_TEST);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, src);
        gl.blit_framebuffer(
            0,
            0,
            w,
            h,
            x,
            y,
            x + w,
            y + h,
            glow::COLOR_BUFFER_BIT,
            glow::NEAREST,
        );
        parent.prepare_for_rendering();
    }
    true
}

/* Opt-in integration test. Never pass a native texture to a different GL
 * context, and never let the producer reuse it before DXUnlock/Unregister. */
#define WIN32_LEAN_AND_MEAN
#define GST_USE_UNSTABLE_API
#include <windows.h>
#include <GL/gl.h>
#include <gst/app/gstappsink.h>
#include <gst/d3d11/gstd3d11.h>
#include <stdio.h>
#include <stdint.h>

typedef HANDLE (WINAPI *OpenDevice)(void *);
typedef BOOL (WINAPI *CloseDevice)(HANDLE);
typedef HANDLE (WINAPI *RegisterObject)(HANDLE, void *, GLuint, GLenum, GLenum);
typedef BOOL (WINAPI *UnregisterObject)(HANDLE, HANDLE);
typedef BOOL (WINAPI *Transfer)(HANDLE, GLint, HANDLE *);

/* SAFETY: caller owns the current WGL context on this thread. Resolve the
 * exact WGL_NV_DX_interop signatures only while this context is current. */
static PROC lookup(const char *name) {
    PROC p = wglGetProcAddress(name);
    return (uintptr_t)p <= 3 || (uintptr_t)p == UINTPTR_MAX ? NULL : p;
}

#define REQUIRE(expr) do { if (!(expr)) { \
    fprintf(stderr, "interop: %s failed, win32=%lu\n", #expr, GetLastError()); \
    result = __LINE__; goto cleanup; } } while (0)


/* Test-only ownership token. The Rust guard owns the GstSample until this
 * registration has been destroyed on the same WGL context. */
typedef struct {
    HGLRC context;
    GstD3D11Device *producer;
    HANDLE device, object;
    GLuint texture;
    Transfer unlock;
    UnregisterObject detach;
    CloseDevice close_dx;
} Lease;

void wisp_video_release(Lease *lease) {
    if (lease->context != wglGetCurrentContext()) g_error("Wrong context");
    /* Never return a still-registered surface to the decoder on driver failure.
     * This runs only inside a dedicated integration-test process. */
    if (lease->object) {
        gst_d3d11_device_lock(lease->producer);
        if (!lease->unlock(lease->device, 1, &lease->object)) g_error("DXUnlock failed");
        if (!lease->detach(lease->device, lease->object)) g_error("DXUnregister failed");
    }
    glDeleteTextures(1, &lease->texture);
    if (lease->device && !lease->close_dx(lease->device)) g_error("DXClose failed");
    if (lease->producer) gst_d3d11_device_unlock(lease->producer);
    g_free(lease);
}

static int register_dx(GstSample *sample, Lease *lease) {
    /* Test process only. Simulate losing the import facility while the
     * decoder and its readable D3D11 surfaces are still operational. */
    static volatile LONG attempts = 0;
    const char *failure = g_getenv("WISP_VIDEO49_FAIL_IMPORT");
    if (failure) {
        LONG attempt = InterlockedIncrement(&attempts);
        if (attempt == 13 || (attempt > 13 && !g_str_equal(failure, "once")))
            return __LINE__;
    }
    GstD3D11Device *producer = NULL;
    int result = 0;
    HANDLE device = NULL, object = NULL;
    BOOL locked = FALSE;
    GLuint texture = 0;
    D3D11_TEXTURE2D_DESC desc;
    OpenDevice open_dx = (OpenDevice)lookup("wglDXOpenDeviceNV");
    CloseDevice close_dx = (CloseDevice)lookup("wglDXCloseDeviceNV");
    RegisterObject attach = (RegisterObject)lookup("wglDXRegisterObjectNV");
    UnregisterObject detach = (UnregisterObject)lookup("wglDXUnregisterObjectNV");
    Transfer lock = (Transfer)lookup("wglDXLockObjectsNV");
    Transfer unlock = (Transfer)lookup("wglDXUnlockObjectsNV");
    REQUIRE(open_dx && close_dx && attach && detach && lock && unlock);
    /* SAFETY: the sample owns the buffer, memory, device and borrowed
     * ID3D11Resource for the entire registration. No CPU map or upload. */
    GstBuffer *buf = gst_sample_get_buffer(sample);
    REQUIRE(buf && gst_buffer_n_memory(buf) == 1);
    GstMemory *mem = gst_buffer_peek_memory(buf, 0);
    if (!gst_is_d3d11_memory(mem)) return __LINE__; /* system-memory BGRA */
    GstD3D11Memory *dx = GST_D3D11_MEMORY_CAST(mem);
    REQUIRE(gst_d3d11_memory_get_texture_desc(dx, &desc));
    GstVideoInfo info;
    REQUIRE(gst_video_info_from_caps(&info, gst_sample_get_caps(sample)));
    REQUIRE(desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM &&
            desc.Width == (UINT)info.width && desc.Height == (UINT)info.height &&
            desc.ArraySize == 1 && desc.SampleDesc.Count == 1 &&
            gst_d3d11_memory_get_subresource_index(dx) == 0);
    ID3D11Resource *resource = gst_d3d11_memory_get_resource_handle(dx);
    REQUIRE(resource);
    /* WGL's driver can access the immediate device context during import.
     * Serialize with the decoder and converter using their device mutex.
     * Do not hold the mutex while waiting for the next sample. */
    producer = dx->device;
    gst_d3d11_device_lock(producer);
    device = open_dx(gst_d3d11_device_get_device_handle(producer));
    REQUIRE(device);
    glGenTextures(1, &texture);
    REQUIRE(texture);
    object = attach(device, resource, texture, GL_TEXTURE_2D, 0 /* WGL_ACCESS_READ_ONLY_NV */);
    REQUIRE(object);
    locked = lock(device, 1, &object);
    REQUIRE(locked);
    lease->producer = producer;
    lease->device = device;
    lease->object = object;
    lease->texture = texture;
    lease->unlock = unlock;
    lease->detach = detach;
    lease->close_dx = close_dx;
    gst_d3d11_device_unlock(producer);
    return 0;
cleanup:
    if (object && !detach(device, object)) g_error("DXUnregister failed");
    if (texture) glDeleteTextures(1, &texture);
    if (device && !close_dx(device)) g_error("DXClose failed");
    if (producer) gst_d3d11_device_unlock(producer);
    return result;
}

/* SAFETY: map negotiated BGRA read-only. Use the mapped pitch, with no
 * PBO or skip offsets, and restore GL state before unmapping the surface. */
static int upload_bgra(GstSample *sample, Lease *lease) {
    int result = 0;
    GstVideoInfo info;
    GstVideoFrame frame = {0};
    GLint binding = 0, unpack = 0;
    GLint alignment = 0;
    REQUIRE(gst_video_info_from_caps(&info, gst_sample_get_caps(sample)));
    REQUIRE(GST_VIDEO_INFO_FORMAT(&info) == GST_VIDEO_FORMAT_BGRA &&
            info.width > 0 && info.height > 0 && info.width <= G_MAXINT / 4);
    glGetIntegerv(0x88EF /* GL_PIXEL_UNPACK_BUFFER_BINDING */, &unpack);
    REQUIRE(unpack == 0);
    glGetIntegerv(GL_UNPACK_ROW_LENGTH, &unpack);
    GLint old_row = unpack;
    glGetIntegerv(GL_UNPACK_ALIGNMENT, &alignment);
    glGetIntegerv(GL_UNPACK_SKIP_ROWS, &unpack);
    REQUIRE(unpack == 0);
    glGetIntegerv(GL_UNPACK_SKIP_PIXELS, &unpack);
    REQUIRE(unpack == 0 && glGetError() == GL_NO_ERROR);
    REQUIRE(gst_video_frame_map(&frame, &info, gst_sample_get_buffer(sample), GST_MAP_READ));
    const gint pitch = GST_VIDEO_FRAME_PLANE_STRIDE(&frame, 0);
    const guint8 *src = GST_VIDEO_FRAME_PLANE_DATA(&frame, 0);
    if (pitch < info.width * 4 || pitch % 4 || !src ||
            frame.info.width != info.width || frame.info.height != info.height) {
        gst_video_frame_unmap(&frame);
        return __LINE__;
    }
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &binding);
    glGenTextures(1, &lease->texture);
    if (!lease->texture) {
        gst_video_frame_unmap(&frame);
        return __LINE__;
    }
    glBindTexture(GL_TEXTURE_2D, lease->texture);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, pitch / 4);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, info.width, info.height, 0,
                 0x80E1 /* GL_BGRA */, GL_UNSIGNED_BYTE, src);
    glPixelStorei(GL_UNPACK_ROW_LENGTH, old_row);
    glPixelStorei(GL_UNPACK_ALIGNMENT, alignment);
    glBindTexture(GL_TEXTURE_2D, (GLuint)binding);
    gst_video_frame_unmap(&frame);
    REQUIRE(glGetError() == GL_NO_ERROR);
cleanup:
    return result;
}

Lease *wisp_video_acquire(GstSample *sample, int force_upload, GLuint *texture, int *native) {
    *native = 0;
    *texture = 0;
    if (!wglGetCurrentContext() || !sample) return NULL;
    /* SAFETY: the sample pins its memory and borrowed D3D device. Avoid
     * importing or mapping a surface the driver already reports as lost.
     * The operation itself must still handle removal after this check. */
    GstBuffer *buffer = gst_sample_get_buffer(sample);
    if (!buffer || !gst_buffer_n_memory(buffer)) return NULL;
    GstMemory *memory = gst_buffer_peek_memory(buffer, 0);
    if (gst_is_d3d11_memory(memory)) {
        GstD3D11Device *owner = GST_D3D11_MEMORY_CAST(memory)->device;
        ID3D11Device *device = gst_d3d11_device_get_device_handle(owner);
        if (!device || FAILED(device->lpVtbl->GetDeviceRemovedReason(device))) {
            fprintf(stderr, "WISP49 device-removed\n");
            return NULL;
        }
    }
    Lease *lease = g_new0(Lease, 1);
    lease->context = wglGetCurrentContext();
    *native = !force_upload && register_dx(sample, lease) == 0;
    if (!*native && upload_bgra(sample, lease)) {
        wisp_video_release(lease);
        return NULL;
    }
    *texture = lease->texture;
    return lease;
}

int wisp_video_verify(GLuint texture, unsigned channel) {
    int result = 0;
    GLint binding = 0, pack = 0, width = 0, height = 0;
    GLubyte pixels[64 * 64 * 4] = {0};
    if (channel != 0 && channel != 2) return __LINE__;
    glGetIntegerv(GL_TEXTURE_BINDING_2D, &binding);
    glBindTexture(GL_TEXTURE_2D, texture);
    /* SAFETY: glGetTexImage is validation only. Refuse PBO offsets, row
     * padding or skips that could make the fixed-size output invalid. */
    glGetIntegerv(0x88ED /* GL_PIXEL_PACK_BUFFER_BINDING */, &pack);
    REQUIRE(pack == 0);
    glGetIntegerv(GL_PACK_ROW_LENGTH, &pack);
    REQUIRE(pack == 0);
    glGetIntegerv(GL_PACK_SKIP_ROWS, &pack);
    REQUIRE(pack == 0);
    glGetIntegerv(GL_PACK_SKIP_PIXELS, &pack);
    REQUIRE(pack == 0);
    glGetTexLevelParameteriv(GL_TEXTURE_2D, 0, GL_TEXTURE_WIDTH, &width);
    glGetTexLevelParameteriv(GL_TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, &height);
    REQUIRE(width == 64 && height == 64 && glGetError() == GL_NO_ERROR);
    glGetTexImage(GL_TEXTURE_2D, 0, GL_RGBA, GL_UNSIGNED_BYTE, pixels);
    REQUIRE(glGetError() == GL_NO_ERROR);
    for (unsigned i = 0; i < sizeof pixels; i += 4) {
        REQUIRE(pixels[i + channel] >= 240 && pixels[i + 2 - channel] <= 15 &&
                pixels[i + 1] <= 15 && pixels[i + 3] == 255);
    }
cleanup:
    glBindTexture(GL_TEXTURE_2D, (GLuint)binding);
    return result;
}

static int probe_color(const char *description, unsigned channel) {
    int result = 0, native = 0;
    GstElement *pipeline = NULL, *sink = NULL;
    GstSample *sample = NULL;
    GError *error = NULL;
    Lease *lease = NULL;
    GLuint texture = 0;
    pipeline = gst_parse_launch(description, &error);
    REQUIRE(!error && pipeline && GST_IS_BIN(pipeline));
    sink = gst_bin_get_by_name(GST_BIN(pipeline), "probe");
    REQUIRE(sink && GST_IS_APP_SINK(sink));
    REQUIRE(gst_element_set_state(pipeline, GST_STATE_PLAYING) != GST_STATE_CHANGE_FAILURE);
    sample = gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 5 * GST_SECOND);
    REQUIRE(sample);
    lease = wisp_video_acquire(sample, 0, &texture, &native);
    REQUIRE(lease && native);
    REQUIRE(wisp_video_verify(texture, channel) == 0);
    fprintf(stderr, "D3D11 -> WGL channel=%u 4096/4096\n", channel);
cleanup:
    if (lease) wisp_video_release(lease);
    if (sample) gst_sample_unref(sample);
    if (pipeline) gst_element_set_state(pipeline, GST_STATE_NULL);
    if (sink) gst_object_unref(sink);
    if (pipeline) gst_object_unref(pipeline);
    if (error) { fprintf(stderr, "%s\n", error->message); g_error_free(error); }
    return result;
}

#define CONVERT "! d3d11convert ! video/x-raw(memory:D3D11Memory),format=BGRA,width=64,height=64 " \
    "! appsink name=probe sync=false enable-last-sample=false"
#define SOURCE(color) "d3d11testsrc num-buffers=1 pattern=" color \
    " ! video/x-raw(memory:D3D11Memory),format=NV12,width=64,height=64 " CONVERT
#define DECODE(color) "filesrc location=target/interop-" color ".h264 ! h264parse " \
    "! d3d11h264dec ! video/x-raw(memory:D3D11Memory),format=NV12,width=1920,height=1080 " CONVERT

int wisp_video_probe(void) {
    if (!wglGetCurrentContext() || !gst_is_initialized()) return __LINE__;
    int status = probe_color(SOURCE("red"), 0);
    if (!status) status = probe_color(SOURCE("blue"), 2);
    if (!status) {
        fprintf(stderr, "Starting 1080p H.264 D3D11 decode and GPU downscale\n");
        status = probe_color(DECODE("red"), 0);
    }
    return status ? status : probe_color(DECODE("blue"), 2);
}

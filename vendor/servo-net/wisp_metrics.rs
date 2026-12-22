// Test-only process totals. No request identifiers or payloads are retained.
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

pub static REUSED: AtomicUsize = AtomicUsize::new(0);
pub static MERGED: AtomicUsize = AtomicUsize::new(0);
pub static BYPASS_REUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default, serde::Serialize)]
pub(crate) struct Sample {
    pub lookups: u64,
    pub hits: u64,
    pub bypassed: u64,
    pub network: u64,
    pub validated304: u64,
    pub inflight: u64,
    pub lookup_us: u128,
    pub inflight_us: u128,
    hit_percent: Option<f64>,
}

static ACTIVE: Mutex<Option<Sample>> = Mutex::new(None);

pub fn start() {
    *ACTIVE.lock().unwrap() = Some(Sample::default());
}

pub(crate) fn record(update: impl FnOnce(&mut Sample)) {
    if let Some(sample) = ACTIVE.lock().unwrap().as_mut() {
        update(sample);
    }
}

pub fn finish() -> serde_json::Value {
    let mut sample = ACTIVE.lock().unwrap().take().expect("missing sample");
    if sample.lookups > 0 {
        sample.hit_percent = Some(100.0 * sample.hits as f64 / sample.lookups as f64);
    }
    serde_json::to_value(sample).unwrap()
}

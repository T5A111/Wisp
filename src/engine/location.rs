//! Geolocation from Windows. Servo asks here only after the site has permission.
use libservo::{
    GeolocationDelegate, GeolocationError, GeolocationPositionData, GeolocationWatchId,
    PositionRequest, PositionWatch, WebView, WebViewId,
};
use std::cell::RefCell;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// Windows caches positions. Asking more often than this only costs power.
const INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Location {
    /// Dropping the sender ends the thread that serves a watch.
    watches: RefCell<Vec<(WebViewId, GeolocationWatchId, Sender<()>)>>,
}

impl Location {
    #[cfg(test)]
    pub fn watching(&self) -> usize {
        self.watches.borrow().len()
    }
    pub fn keep(&self, open: impl Fn(WebViewId) -> bool) {
        self.watches.borrow_mut().retain(|(id, ..)| open(*id));
    }
}

impl GeolocationDelegate for Location {
    fn request_position(&self, _: WebView, request: PositionRequest) {
        run(move || {
            let precise = request.options().high_accuracy;
            match position(precise) {
                Ok(found) => request.success(found),
                Err(error) => request.failure(error),
            }
        });
    }
    fn start_watch(&self, view: WebView, watch: PositionWatch) {
        let (sender, stopped) = channel();
        self.watches
            .borrow_mut()
            .push((view.id(), watch.id(), sender));
        run(move || {
            let precise = watch.options().high_accuracy;
            loop {
                match position(precise) {
                    Ok(found) => watch.update(found),
                    Err(error) => watch.error(error),
                }
                let waited = stopped.recv_timeout(INTERVAL);
                if waited != Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
    }
    fn stop_watch(&self, _: WebView, watch: &GeolocationWatchId) {
        self.watches.borrow_mut().retain(|(_, id, _)| id != watch);
    }
}

fn run(work: impl FnOnce() + Send + 'static) {
    // A failed spawn drops the request, which reports an error to the page.
    let _ = std::thread::Builder::new()
        .name("Location".into())
        .spawn(work);
}

#[cfg(test)]
fn position(_: bool) -> Result<GeolocationPositionData, GeolocationError> {
    Ok(GeolocationPositionData::new(25.03, 121.56, 30.))
}

#[cfg(all(windows, not(test)))]
fn position(precise: bool) -> Result<GeolocationPositionData, GeolocationError> {
    use windows::Devices::Geolocation::{Geolocator, PositionAccuracy};
    let find = || -> windows::core::Result<GeolocationPositionData> {
        let locator = Geolocator::new()?;
        locator.SetDesiredAccuracy(if precise {
            PositionAccuracy::High
        } else {
            PositionAccuracy::Default
        })?;
        let found = locator.GetGeopositionAsync()?.join()?.Coordinate()?;
        let point = found.Point()?.Position()?;
        Ok(GeolocationPositionData::new(
            point.Latitude,
            point.Longitude,
            found.Accuracy()?,
        ))
    };
    find().map_err(|error| {
        const ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;
        if error.code().0 == ACCESS_DENIED {
            GeolocationError::permission_denied("Location is turned off in Windows settings")
        } else {
            GeolocationError::position_unavailable(error.message())
        }
    })
}

#[cfg(all(not(windows), not(test)))]
fn position(_: bool) -> Result<GeolocationPositionData, GeolocationError> {
    Err(GeolocationError::position_unavailable("Not supported"))
}

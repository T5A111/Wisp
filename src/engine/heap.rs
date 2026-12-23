//! Giving memory of closed pages back to Windows.
use std::time::{Duration, Instant};

/// Closing a page takes a moment.
const SETTLE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Tidy {
    pages: usize,
    due: Option<Instant>,
}

impl Tidy {
    /// `pages` is the number of loaded pages. `busy` puts the work off, because allocations
    /// of the whole program wait for up to 25 ms.
    pub fn poll(&mut self, pages: usize, busy: bool) -> Option<Instant> {
        let now = Instant::now();
        if pages < self.pages {
            self.due = Some(now + SETTLE);
        }
        self.pages = pages;
        if self.due? > now {
            return self.due;
        }
        self.due = busy.then(|| now + 10 * SETTLE);
        if !busy {
            std::thread::spawn(compact);
        }
        self.due
    }
}

/// Heaps keep freed blocks for later. After pages with a lot of content this is 10 to 55 MB.
fn compact() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact};
        // SAFETY: The main heap lives as long as the process. Others belong to drivers and
        // system parts, which may destroy them at any time.
        unsafe { HeapCompact(GetProcessHeap(), 0) };
    }
}

#[test]
fn tidies_once_after_a_page_closed() {
    let mut tidy = Tidy::default();
    assert_eq!(tidy.poll(2, false), None);
    let due = tidy.poll(1, false).unwrap();
    assert_eq!(tidy.poll(1, false), Some(due));
    tidy.due = Some(Instant::now());
    assert!(tidy.poll(1, true).is_some());
    tidy.due = Some(Instant::now());
    assert_eq!(tidy.poll(1, false), None);
    assert_eq!(tidy.poll(1, false), None);
}

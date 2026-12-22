//! Notifications in the Windows notification centre.
use std::cell::RefCell;

pub struct Notice {
    pub title: String,
    pub body: String,
    pub site: String,
    #[cfg_attr(test, expect(dead_code))]
    pub tag: String,
    pub silent: bool,
}

#[cfg(test)]
thread_local!(pub static SHOWN: RefCell<Vec<Notice>> = const { RefCell::new(vec![]) });

/// `clicked` runs on a system thread.
#[cfg(test)]
pub fn show(notice: Notice, _clicked: impl Fn() + Send + 'static) {
    SHOWN.with_borrow_mut(|shown| shown.push(notice));
}

#[cfg(all(not(windows), not(test)))]
pub fn show(_: Notice, _: impl Fn() + Send + 'static) {}

#[cfg(all(windows, not(test)))]
pub fn show(notice: Notice, clicked: impl Fn() + Send + 'static) {
    if let Err(error) = toast(notice, clicked) {
        eprintln!("Notification: {error}");
    }
}

/// Page text is untrusted and becomes part of an XML document.
fn escape(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for c in text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(limit)
    {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn document(notice: &Notice) -> String {
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text><text placement=\"attribution\">{}</text></binding></visual>{}</toast>",
        escape(&notice.title, 200),
        escape(&notice.body, 1000),
        escape(&notice.site, 200),
        if notice.silent {
            "<audio silent=\"true\"/>"
        } else {
            ""
        },
    )
}

#[cfg(all(windows, not(test)))]
fn toast(notice: Notice, clicked: impl Fn() + Send + 'static) -> windows::core::Result<()> {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
        core::HSTRING,
    };
    const APP: &str = "Wisp.Browser";
    const KEPT: usize = 20;
    thread_local! {
        // The click handler lives as long as its notification object.
        static OPEN: RefCell<std::collections::VecDeque<ToastNotification>> = Default::default();
    }
    register(APP);
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(document(&notice)))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    if !notice.tag.is_empty() {
        // A notification replaces an earlier one with the same tag and site.
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (&notice.site, &notice.tag).hash(&mut hash);
        toast.SetTag(&HSTRING::from(format!("{:x}", hash.finish())))?;
    }
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        clicked();
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP))?.Show(&toast)?;
    OPEN.with_borrow_mut(|open| {
        open.push_back(toast);
        if open.len() > KEPT {
            open.pop_front();
        }
    });
    Ok(())
}

/// Windows shows notifications only for an application name it knows.
#[cfg(all(windows, not(test)))]
fn register(app: &str) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let key = wide(&format!("Software\\Classes\\AppUserModelId\\{app}"));
        let (name, value) = (wide("DisplayName"), wide("Wisp"));
        // SAFETY: Every string is terminated and outlives the call, and the
        // size covers the whole value including its terminator.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            );
        }
    });
}

#[test]
fn notification_text_cannot_add_elements() {
    let xml = document(&Notice {
        title: "<b>\"A&B\"\u{1}".into(),
        body: "</text><image src='x'/>".into(),
        site: "https://a.test".into(),
        tag: String::new(),
        silent: true,
    });
    assert!(xml.contains("<text>&lt;b&gt;&quot;A&amp;B&quot;</text>"));
    assert_eq!(xml.matches("<image").count(), 0);
    assert!(xml.contains("silent=\"true\""));
}

//! Offering saved passwords to a page, and offering to save new ones. Nothing
//! reaches a page until the user asks for it, and only the exact site that a
//! password was saved for can receive it.
use super::delegate::Event;
use super::prompts::Secret;
use crate::browser::credentials::Site;
use libservo::{JSValue, WebView, WebViewId};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

const SCRIPT: &str = include_str!("logins.js");
/// A sign-in that has not left its form by then did not succeed.
const LIFETIME: Duration = Duration::from_secs(120);
/// Pages that sign in without navigating get one more look.
const LOOK: Duration = Duration::from_millis(2500);

pub struct Login {
    pub user: String,
    pub password: Secret,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login")
    }
}

struct Attempt {
    view: WebViewId,
    site: Site,
    login: Login,
    at: Instant,
    look: Option<Instant>,
}

#[derive(Default)]
pub struct Logins {
    /// The page whose password field had focus.
    pub typing: Option<WebViewId>,
    /// The page that can be filled, and the saved name.
    pub offer: Option<(WebViewId, String)>,
    attempt: Option<Attempt>,
}

fn call(mode: &str, site: &Site) -> String {
    format!("{SCRIPT}('{mode}','{}')", site.label())
}

fn site(view: &WebView) -> Option<Site> {
    Site::from_url(&view.url()?)
}

impl Logins {
    /// Text entry began in a page.
    pub fn focused(&mut self, view: &WebView, secret: bool, proxy: EventLoopProxy<Event>) {
        let Some(site) = site(view) else {
            return;
        };
        let id = view.id();
        if secret {
            self.typing = Some(id);
        }
        if self.offer.as_ref().is_some_and(|(owner, _)| *owner == id) {
            return;
        }
        if let Ok(Some(user)) = site.username() {
            view.evaluate_javascript(call("present", &site), move |result| {
                if matches!(result, Ok(JSValue::Boolean(true))) {
                    let _ = proxy.send_event(Event::Fillable(id, user));
                }
            });
        }
    }
    /// Read the form just before the input that may submit it.
    pub fn submitting(&self, view: &WebView, proxy: EventLoopProxy<Event>) {
        if self.typing != Some(view.id()) || crate::browser::private::on() {
            return;
        }
        let Some(site) = site(view) else {
            return;
        };
        let id = view.id();
        view.evaluate_javascript(call("read", &site), move |result| {
            if let Ok(JSValue::Array(parts)) = result
                && let Ok([JSValue::String(user), JSValue::String(password)]) =
                    <[JSValue; 2]>::try_from(parts)
            {
                let password = Secret::new(password);
                let _ = proxy.send_event(Event::Submitted(id, Login { user, password }));
            }
        });
    }
    pub fn submitted(&mut self, view: &WebView, login: Login) {
        let now = Instant::now();
        self.attempt = None;
        if !login.password.is_empty()
            && let Some(site) = site(view)
        {
            self.attempt = Some(Attempt {
                view: view.id(),
                site,
                login,
                at: now,
                look: Some(now + LOOK),
            });
        }
    }
    /// The page moved on. Its password form being gone means it worked.
    pub fn moved(&mut self, view: &WebView, proxy: EventLoopProxy<Event>) {
        let id = view.id();
        if self.attempt.as_ref().is_none_or(|a| a.view != id) {
            return;
        }
        let Some(site) = site(view) else {
            return;
        };
        view.evaluate_javascript(call("secret", &site), move |result| {
            if matches!(result, Ok(JSValue::Boolean(false))) {
                let _ = proxy.send_event(Event::SignedIn(id));
            }
        });
    }
    /// When to look again, and whether that is now.
    pub fn poll(&mut self) -> (Option<Instant>, Option<WebViewId>) {
        let now = Instant::now();
        self.attempt.take_if(|a| now >= a.at + LIFETIME);
        let Some(attempt) = &mut self.attempt else {
            return (None, None);
        };
        if attempt.look.take_if(|look| *look <= now).is_some() {
            return (Some(attempt.at + LIFETIME), Some(attempt.view));
        }
        (attempt.look.or(Some(attempt.at + LIFETIME)), None)
    }
    pub fn signed_in(&mut self, id: WebViewId) -> Option<(Site, Login, bool)> {
        let Attempt { site, login, .. } = self.attempt.take_if(|a| a.view == id)?;
        let saved = site.username().ok()?;
        if site.holds(&login.user, &login.password) {
            return None;
        }
        Some((site, login, saved.is_some()))
    }
    /// The user pressed the button.
    pub fn fill(&self, view: &WebView) {
        let Some(site) = site(view) else {
            return;
        };
        let script = site.read(|user, blob| {
            let secret: Vec<u16> = std::str::from_utf8(blob)
                .map_err(|_| std::io::ErrorKind::InvalidData)?
                .encode_utf16()
                .collect();
            Ok(format!(
                "{SCRIPT}('fill','{}',{user:?},{secret:?})",
                site.label()
            ))
        });
        if let Ok(Some(script)) = script {
            view.evaluate_javascript(script, |_| {});
        }
    }
    pub fn started(&mut self, id: WebViewId) {
        self.typing.take_if(|owner| *owner == id);
        self.offer.take_if(|(owner, _)| *owner == id);
    }
}

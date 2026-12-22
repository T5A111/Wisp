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

/// A name from a page that asks for the password on the next one.
struct Name {
    view: WebViewId,
    site: Site,
    user: String,
    at: Instant,
}

#[derive(Default)]
pub struct Logins {
    /// The page whose password field had focus.
    pub typing: Option<WebViewId>,
    /// The page where another field had focus, which may be the name.
    naming: Option<WebViewId>,
    name: Option<Name>,
    /// The page that can be filled, and the saved names.
    pub offer: Option<(WebViewId, Vec<String>)>,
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
        } else {
            self.naming = Some(id);
        }
        if self.offer.as_ref().is_some_and(|(owner, _)| *owner == id) {
            return;
        }
        if let Ok(users) = site.accounts()
            && !users.is_empty()
        {
            view.evaluate_javascript(call("present", &site), move |result| {
                if matches!(result, Ok(JSValue::Boolean(true))) {
                    let _ = proxy.send_event(Event::Fillable(id, users));
                }
            });
        }
    }
    /// Read the form just before the input that may submit it.
    pub fn submitting(&self, view: &WebView, proxy: EventLoopProxy<Event>) {
        let id = Some(view.id());
        if self.typing != id && self.naming != id || crate::browser::private::on() {
            return;
        }
        let Some(site) = site(view) else {
            return;
        };
        let id = view.id();
        view.evaluate_javascript(call("read", &site), move |result| {
            let Ok(JSValue::Array(parts)) = result else {
                return;
            };
            let mut parts = parts.into_iter();
            match (parts.next(), parts.next()) {
                (Some(JSValue::String(user)), Some(JSValue::String(password))) => {
                    let password = Secret::new(password);
                    let _ = proxy.send_event(Event::Submitted(id, Login { user, password }));
                }
                (Some(JSValue::String(user)), None) => {
                    let _ = proxy.send_event(Event::Named(id, user));
                }
                _ => {}
            }
        });
    }
    pub fn named(&mut self, view: &WebView, user: String) {
        self.name = site(view).map(|site| Name {
            view: view.id(),
            site,
            user,
            at: Instant::now(),
        });
    }
    pub fn submitted(&mut self, view: &WebView, mut login: Login) {
        let now = Instant::now();
        self.attempt = None;
        let same = |a: &Site, b: &Site| {
            use crate::browser::site_registry::site;
            site(a.label()) == site(b.label())
        };
        if login.user.trim().is_empty()
            && let Some(site) = site(view)
            && let Some(name) = &self.name
            && name.view == view.id()
            && name.at.elapsed() < LIFETIME * 5
            && same(&name.site, &site)
        {
            login.user.clone_from(&name.user);
        }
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
        // Slow sites replace the form late, so look again after longer and longer waits.
        let due = attempt.look.is_some_and(|look| look <= now);
        if due {
            attempt.look = Some(now + (now - attempt.at));
        }
        let end = attempt.at + LIFETIME;
        let next = attempt.look.map_or(end, |look| look.min(end));
        (Some(next), due.then_some(attempt.view))
    }
    pub fn signed_in(&mut self, id: WebViewId) -> Option<(Site, Login, bool)> {
        let Attempt {
            site, mut login, ..
        } = self.attempt.take_if(|a| a.view == id)?;
        let saved = site.accounts().ok()?;
        // The page did not say who signed in, but there is only one possibility.
        if login.user.trim().is_empty()
            && let [only] = &saved[..]
        {
            login.user.clone_from(only);
        }
        if site.holds(&login.user, &login.password) {
            return None;
        }
        let known = saved.contains(&login.user);
        Some((site, login, known))
    }
    /// The user pressed the button.
    pub fn fill(&self, view: &WebView, name: &str) {
        let Some(site) = site(view) else {
            return;
        };
        let script = site.read(name, |user, blob| {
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
        self.naming.take_if(|owner| *owner == id);
        self.offer.take_if(|(owner, _)| *owner == id);
    }
}

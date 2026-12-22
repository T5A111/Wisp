//! Page requests that need an answer from the user. Dropping any of the
//! underlying Servo objects sends its safe default (cancel or no change).
use crate::browser::permissions::Feature;
use libservo::{
    AuthenticationRequest, EmbedderControlId, PermissionRequest, SelectElement, SimpleDialog,
    StringRequest, WebViewId,
};
use std::collections::HashMap;

/// Bounds how many unanswered requests a page can hold open.
const LIMIT: usize = 4;

#[cfg(windows)]
pub type Secret = zeroize::Zeroizing<String>;
#[cfg(not(windows))]
pub type Secret = Box<String>;

/// Dropping either one refuses.
pub enum Grant {
    Servo(PermissionRequest),
    Paste(StringRequest),
}

impl Grant {
    fn allow(self) {
        match self {
            Self::Servo(request) => request.allow(),
            Self::Paste(request) => super::clipboard::answer(request),
        }
    }
}

pub enum Kind {
    Permission {
        feature: Feature,
        grant: Grant,
    },
    Dialog {
        dialog: SimpleDialog,
        value: String,
    },
    Select {
        id: EmbedderControlId,
        select: SelectElement,
        highlight: Option<usize>,
    },
    Auth {
        request: AuthenticationRequest,
        user: String,
        password: Secret,
    },
    /// Offer the media component of Windows to a site that needs it.
    Protected,
    #[cfg(windows)]
    Save {
        site: crate::browser::credentials::Site,
        user: String,
        password: Secret,
        replaces: bool,
    },
}

pub struct Prompt {
    pub view: WebViewId,
    pub source: String,
    /// Offer to silence a page once it has opened several dialogs.
    pub repeated: bool,
    /// Give the first field keyboard focus on its first frame.
    pub fresh: bool,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reply {
    Accept,
    Cancel,
    Pick(usize),
    Silence,
    Block,
}

#[derive(Default)]
struct Dialogs {
    shown: u32,
    silenced: bool,
}

#[derive(Default)]
pub struct Prompts {
    queue: Vec<Prompt>,
    dialogs: HashMap<WebViewId, Dialogs>,
    closed: bool,
}

impl Prompts {
    pub fn push(&mut self, view: WebViewId, source: String, kind: Kind) -> bool {
        if self.closed || self.queue.iter().filter(|p| p.view == view).count() >= LIMIT {
            return false;
        }
        let mut repeated = false;
        if matches!(kind, Kind::Dialog { .. }) {
            let seen = self.dialogs.entry(view).or_default();
            if seen.silenced {
                return false;
            }
            seen.shown += 1;
            repeated = seen.shown > 1;
        }
        self.queue.push(Prompt {
            view,
            source,
            repeated,
            fresh: true,
            kind,
        });
        true
    }
    pub fn first(&mut self, visible: impl Fn(WebViewId) -> bool) -> Option<&mut Prompt> {
        self.queue.iter_mut().find(|p| visible(p.view))
    }
    /// Returns a decision to remember for the requesting site.
    pub fn answer(
        &mut self,
        visible: impl Fn(WebViewId) -> bool,
        reply: Reply,
    ) -> Option<(String, Feature, bool)> {
        let i = self.queue.iter().position(|p| visible(p.view))?;
        let prompt = self.queue.remove(i);
        if reply == Reply::Silence {
            self.dialogs.entry(prompt.view).or_default().silenced = true;
        }
        let accept = reply == Reply::Accept;
        match prompt.kind {
            Kind::Permission { feature, grant } => {
                if accept {
                    grant.allow();
                }
                let decided = accept || reply == Reply::Block;
                return (decided && feature.remembers(accept)).then_some((
                    prompt.source,
                    feature,
                    accept,
                ));
            }
            Kind::Dialog { mut dialog, value } => {
                if accept {
                    if let SimpleDialog::Prompt(prompt) = &mut dialog {
                        prompt.set_current_value(&value);
                    }
                    dialog.confirm();
                } else {
                    dialog.dismiss();
                }
            }
            Kind::Select { mut select, .. } => {
                if let Reply::Pick(option) = reply {
                    select.select(vec![option]);
                }
                select.submit();
            }
            Kind::Auth {
                request,
                user,
                password,
            } if accept => request.authenticate(user, password.to_string()),
            Kind::Auth { .. } => {}
            Kind::Protected => {
                return matches!(reply, Reply::Accept | Reply::Block).then_some((
                    prompt.source,
                    Feature::Protected,
                    accept,
                ));
            }
            #[cfg(windows)]
            Kind::Save {
                site,
                user,
                password,
                ..
            } => {
                if accept && let Err(e) = site.save(&user, &password) {
                    eprintln!("Password: {e}");
                }
                if reply == Reply::Block {
                    return Some((site.label().into(), Feature::Passwords, false));
                }
            }
        }
        None
    }
    /// The page withdrew a control, for example by removing its element.
    pub fn hide(&mut self, control: EmbedderControlId) {
        self.queue
            .retain(|p| !matches!(&p.kind, Kind::Select { id, .. } if *id == control));
    }
    /// A picker belongs to the moment it was opened, not to a later visit.
    pub fn leave(&mut self, view: WebViewId) {
        self.queue
            .retain(|p| p.view != view || !matches!(p.kind, Kind::Select { .. }));
    }
    pub fn new_document(&mut self, view: WebViewId) {
        self.queue.retain(|p| {
            p.view != view || !matches!(p.kind, Kind::Permission { .. } | Kind::Protected)
        });
        self.dialogs.remove(&view);
    }
    pub fn forget(&mut self, view: WebViewId) {
        self.queue.retain(|p| p.view != view);
        self.dialogs.remove(&view);
    }
    /// Script threads block inside dialogs, so shutdown must release them all.
    pub fn close(&mut self) {
        self.closed = true;
        self.queue.clear();
    }
}

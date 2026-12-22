use std::cell::RefCell;
use url::Url;

/// What `protected.js` says when a page needs a decryption module.
pub const MESSAGE: &str = "wisp-protected-media";

thread_local! {
    /// Origins that the user opens with the native view. Navigation is decided on this thread.
    static CHOSEN: RefCell<Vec<Url>> = const { RefCell::new(Vec::new()) };
}

pub fn script() -> String {
    include_str!("protected.js").replace("MESSAGE", &format!("'{MESSAGE}'"))
}

pub fn choose(origins: impl Iterator<Item = String>) {
    let list = origins.filter_map(|origin| Url::parse(&origin).ok());
    CHOSEN.set(list.collect());
}

fn plain(url: &Url) -> bool {
    cfg!(windows)
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn within(host: &str, roots: &[&str]) -> bool {
    roots.iter().any(|&root| {
        host == root
            || host
                .strip_suffix(root)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub fn eligible(url: &Url) -> bool {
    let Some(host) = url.domain().filter(|_| plain(url)) else {
        return false;
    };
    let known = [
        "netflix.com",
        "disneyplus.com",
        "primevideo.com",
        "open.spotify.com",
        "tv.apple.com",
    ];
    within(host, &known) || CHOSEN.with_borrow(|list| list.iter().any(|o| o.domain() == Some(host)))
}

/// Signing in often leads through other hosts. The two engines do not share cookies, so a
/// native view that is already open keeps these, or the player would never be signed in.
pub fn stays(url: &Url) -> bool {
    let Some(host) = url.domain().filter(|_| plain(url)) else {
        return false;
    };
    let sign_in = [
        "spotify.com",
        "apple.com",
        "amazon.com",
        "amazon.co.jp",
        "accounts.google.com",
        "facebook.com",
        "login.live.com",
        "login.microsoftonline.com",
    ];
    eligible(url)
        || within(host, &sign_in)
        || CHOSEN.with_borrow(|list| {
            list.iter()
                .filter_map(|origin| crate::browser::site_registry::site(origin.as_str()))
                .any(|site| within(host, &[&site]))
        })
}

#[test]
fn chosen_sites() {
    let url = |raw: &str| Url::parse(raw).unwrap();
    choose(["https://watch.example.co.uk".to_owned()].into_iter());
    assert_eq!(
        eligible(&url("https://watch.example.co.uk/film")),
        cfg!(windows)
    );
    assert!(!eligible(&url("https://example.co.uk/")));
    assert_eq!(stays(&url("https://login.example.co.uk/")), cfg!(windows));
    assert!(!stays(&url("https://other.co.uk/")));
    assert!(!stays(&url("http://login.example.co.uk/")));
    assert_eq!(stays(&url("https://accounts.spotify.com/")), cfg!(windows));
    assert!(!eligible(&url("https://accounts.spotify.com/")));
    choose(std::iter::empty());
    assert!(!eligible(&url("https://watch.example.co.uk/film")));
}

#[test]
fn domain_boundaries() {
    for url in [
        "https://netflix.com/",
        "https://www.disneyplus.com/",
        "https://open.spotify.com/",
    ] {
        assert_eq!(eligible(&Url::parse(url).unwrap()), cfg!(windows));
    }
    for url in [
        "https://notnetflix.com",
        "https://netflix.com.evil.test",
        "https://netflix.com@evil.test",
        "https://evil.test@netflix.com",
        "https://netflix.com:444",
        "http://netflix.com",
        "https://spotify.com",
        "https://example.org/?netflix.com",
    ] {
        assert!(!eligible(&Url::parse(url).unwrap()));
    }
}

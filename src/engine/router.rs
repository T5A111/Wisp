use url::Url;

pub fn eligible(url: &Url) -> bool {
    if !cfg!(windows)
        || url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.domain() else {
        return false;
    };
    [
        "netflix.com",
        "disneyplus.com",
        "primevideo.com",
        "open.spotify.com",
        "tv.apple.com",
    ]
    .iter()
    .any(|&root| {
        host == root
            || host
                .strip_suffix(root)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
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

//! Phase 14 desktop acceptance: filling and saving passwords.
use super::login::{Browser, page};
use super::security::{alone, secure};
use super::*;
use crate::browser::credentials::Site;
use crate::browser::permissions::Feature;
use crate::engine::prompts::{Kind, Reply};

const FORM: &str = "<script>const $=id=>document.getElementById(id);window.log=[]</script>\
<input id=search placeholder=search>\
<form action=/in><p><input id=u name=u autocomplete=username><p><input id=p name=p type=password>\
<p><button id=go style='width:90px;height:30px'>Sign in</button></form>\
<script>for(const i of ['u','p'])$(i).addEventListener('input',()=>log.push(i))</script>";

/// The test writes to the real vault, under a port that only it uses.
struct Cleanup(Site);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for name in self.0.accounts().unwrap_or_default() {
            let _ = self.0.delete(&name);
        }
    }
}

fn answer(path: &str) -> String {
    match path {
        "/" => page("Login", FORM),
        "/spa" => page(
            "App",
            &FORM.replace(
                "<form action=/in>",
                "<form onsubmit='event.preventDefault();this.remove()'>",
            ),
        ),
        "/first" => page(
            "Name",
            "<script>const $=id=>document.getElementById(id)</script><form action=/second>\
<input id=p name=identifier type=email><button id=go style='width:90px;height:30px'>Next</button></form>",
        ),
        _ if path.starts_with("/second") => page(
            "Secret",
            "<script>const $=id=>document.getElementById(id)</script><form onsubmit='event.preventDefault();setTimeout(()=>this.remove(),4000)'>\
<input id=p name=password type=password><button id=go style='width:90px;height:30px'>Sign in</button></form>",
        ),
        _ if path.contains("p=wrong") => page("Login", FORM),
        _ => page(
            "Home",
            "<script>const $=id=>document.getElementById(id)</script>in",
        ),
    }
}

/// Enter a name and password, then press the button as a person would.
fn sign_in(b: &mut Browser, user: &str, password: &str) {
    b.click("p");
    let id = b.host().view.id();
    b.wait("password focus", |h| h.logins.typing == Some(id));
    let password = serde_json::to_string(password).unwrap();
    b.run(&format!("$('u').value='{user}';$('p').value={password}"));
    press(b);
}

fn press(b: &mut Browser) {
    let at = b.js("(()=>{const r=$('go').getBoundingClientRect();return (r.x+20)*devicePixelRatio+','+(r.y+10)*devicePixelRatio})()");
    let (x, y) = at.split_once(',').unwrap();
    let area = b.host().viewport;
    let at = PhysicalPosition::new(
        f64::from(area.x) + x.parse::<f64>().unwrap(),
        f64::from(area.y) + y.parse::<f64>().unwrap(),
    );
    b.host().cursor_moved(at);
    for state in [ElementState::Pressed, ElementState::Released] {
        b.host().mouse(MouseButton::Left, state);
    }
}

fn asked(b: &mut Browser) -> (String, bool) {
    b.prompt();
    let delegate = b.host().delegate.clone();
    let mut prompts = delegate.prompts.borrow_mut();
    match &prompts.first(|_| true).unwrap().kind {
        Kind::Save { user, replaces, .. } => (user.clone(), *replaces),
        _ => panic!("another question"),
    }
}

#[test]
#[ignore = "Phase 14 desktop acceptance: passwords"]
fn phase14_passwords() {
    let port = secure(answer);
    let url = |path: &str| Url::parse(&format!("https://localhost:{port}{path}")).unwrap();
    let vault = Cleanup(Site::from_url(&url("/")).unwrap());
    let mut b = Browser::open(url("/").as_str());
    b.title("連線不安全");
    b.run("$('allow').click()");
    b.title("Login");

    sign_in(&mut b, "小明", "wrong");
    b.expect("location.pathname", "/in");
    b.title("Login");
    alone(&mut b);
    sign_in(&mut b, "小明", "");
    b.title("Home");
    alone(&mut b);
    b.host().view.load(url("/"));
    b.title("Login");
    println!("a failed sign-in is not saved");

    sign_in(&mut b, "小明", "p'ä\\\"密1");
    b.title("Home");
    assert_eq!(asked(&mut b), ("小明".into(), false));
    capture_overlay(b.host(), "phase14-save");
    assert!(vault.0.accounts().unwrap().is_empty());
    b.answer(Reply::Accept);
    assert!(vault.0.holds("小明", "p'ä\\\"密1"));
    println!("saving ok");

    b.host().view.load(url("/"));
    b.title("Login");
    b.expect("$('u').value+$('p').value", "");
    b.click("u");
    b.wait("fill button", |h| h.logins.offer.is_some());
    // Offering a password tells the page nothing.
    assert_eq!(b.js("$('u').value+$('p').value+log.length"), "0");
    b.host().draw();
    capture_overlay(b.host(), "phase14-fill");
    b.host().action(Action::Fill("小明".into()));
    b.expect("$('u').value+'|'+$('p').value", "小明|p'ä\\\"密1");
    assert_eq!(b.js("log.join()+$('search').value"), "u,p");
    b.run("$('go').click()");
    b.title("Home");
    alone(&mut b);
    println!("filling ok");

    b.host().view.load(url("/"));
    b.title("Login");
    sign_in(&mut b, "小明", "new");
    b.title("Home");
    assert_eq!(asked(&mut b), ("小明".into(), true));
    b.answer(Reply::Block);
    assert!(!vault.0.holds("小明", "new"));
    let site = vault.0.label().to_owned();
    let blocked = |b: &mut Browser| b.host().tabs.permissions.get(&site, Feature::Passwords);
    assert_eq!(blocked(&mut b), Some(false));
    b.host().view.load(url("/"));
    b.title("Login");
    sign_in(&mut b, "小明", "new");
    b.title("Home");
    alone(&mut b);
    b.host()
        .action(Action::Forget(site.clone(), Feature::Passwords));
    b.host().action(Action::Dismiss);
    println!("never asking ok");

    // Pages that sign in without loading another document.
    b.host().view.load(url("/spa"));
    b.title("App");
    sign_in(&mut b, "小明", "newer");
    assert_eq!(asked(&mut b), ("小明".into(), true));
    b.answer(Reply::Accept);
    assert!(vault.0.holds("小明", "newer"));
    println!("single page ok");

    // The name on one page, the password on the next, made readable, and a slow answer.
    b.host().view.load(url("/first"));
    b.title("Name");
    b.click("p");
    b.wait("name focus", |h| h.delegate.ime.get().is_some());
    b.run("$('p').value='two@example.org'");
    press(&mut b);
    b.title("Secret");
    b.click("p");
    let id = b.host().view.id();
    b.wait("password focus", |h| h.logins.typing == Some(id));
    b.run("$('p').value='second';$('p').type='text'");
    press(&mut b);
    assert_eq!(asked(&mut b), ("two@example.org".into(), false));
    b.answer(Reply::Accept);
    assert!(vault.0.holds("two@example.org", "second"));
    println!("two pages ok");

    // Both accounts are there. The page is filled with the one that is chosen.
    assert!(vault.0.holds("小明", "newer"));
    b.host().view.load(url("/"));
    b.title("Login");
    b.click("u");
    b.wait("both accounts", |h| {
        h.logins
            .offer
            .as_ref()
            .is_some_and(|(_, list)| list.len() == 2)
    });
    b.host().draw();
    capture_overlay(b.host(), "accounts-chip");
    b.host().action(Action::Accounts(egui::pos2(600., 60.)));
    capture_overlay(b.host(), "accounts-choice");
    b.host().action(Action::Fill("two@example.org".into()));
    b.expect("$('u').value+'|'+$('p').value", "two@example.org|second");
    b.host().action(Action::Passwords(vault.0.clone()));
    capture_overlay(b.host(), "accounts-sheet");
    b.host().action(Action::Dismiss);
    vault.0.delete("小明").unwrap();
    assert_eq!(vault.0.accounts().unwrap(), ["two@example.org"]);
    println!("several accounts ok");
}

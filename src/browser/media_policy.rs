//! Scope each command to its WebView. Servo's MediaSessionAction message
//! carries no WebViewId, so sending Pause globally could affect a visible pane.
use libservo::WebView;

// Capture non-bubbling play events, including elements inserted after the switch.
// A document owns its listener. No polling, Rust callbacks holding views, or
// automatic play on return (which could override a user's pause).
pub fn background(view: &WebView) {
    view.evaluate_javascript(
        r#"(() => {
        const key = Symbol.for('wisp.background.pause');
        function guard(doc) {
            if (!doc || doc[key]) return;
            const stop = e => {
                if (e.target.localName === 'iframe') visit(e.target.contentDocument);
                else if (e.target.localName === 'audio' || e.target.localName === 'video')
                    e.target.pause();
            };
            doc[key] = stop;
            doc.addEventListener('play', stop, true);
            doc.addEventListener('load', stop, true);
        }
        function visit(doc) {
            if (!doc) return;
            guard(doc);
            for (const m of doc.querySelectorAll('audio,video')) {
                if (!m.paused) m.pause();
            }
            for (const f of doc.querySelectorAll('iframe')) visit(f.contentDocument);
        }
        visit(document);
    })()"#,
        |_| {},
    );
}

pub fn foreground(view: &WebView) {
    view.evaluate_javascript(
        r#"(() => {
        const key = Symbol.for('wisp.background.pause');
        function visit(doc) {
            if (!doc) return;
            if (doc[key]) {
                doc.removeEventListener('play', doc[key], true);
                doc.removeEventListener('load', doc[key], true);
                delete doc[key];
            }
            for (const f of doc.querySelectorAll('iframe')) visit(f.contentDocument);
        }
        visit(document);
    })()"#,
        |_| {},
    );
}

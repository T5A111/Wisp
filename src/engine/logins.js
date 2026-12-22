// Called only by Wisp. It adds nothing to the page's own scope.
((mode, origin, user, password) => {
    if (window.top !== window || location.origin !== origin) return null;
    const shown = e => {
        const r = e.getBoundingClientRect();
        return r.width > 1 && r.height > 1 && getComputedStyle(e).visibility !== 'hidden';
    };
    const fields = [];
    const collect = root => {
        for (const e of root.querySelectorAll('*')) {
            if (e.localName === 'input') fields.push(e);
            if (e.shadowRoot) collect(e.shadowRoot);
        }
    };
    collect(document);
    const usable = fields.filter(e => !e.disabled && !e.readOnly && shown(e));
    const called = (e, words) => words.test(e.autocomplete) || words.test(e.name) || words.test(e.id);
    // A button of the page may have made the password readable.
    const secrets = usable.filter(e => e.type === 'password' ||
        e.type === 'text' && /^(current|new)-password$|passw(or)?d|^pwd$/i.test(e.autocomplete + ' ' + e.name + ' ' + e.id));
    const names = usable.filter(e => ['text', 'email', 'tel'].includes(e.type) && !secrets.includes(e));
    const USER = /user|email|login|account|identifier|phone|mobile/i;
    // The name comes before the password, in the same form if there is one.
    const nameFor = secret => {
        const near = names.filter(e => !secret ||
            e.form === secret.form && fields.indexOf(e) < fields.indexOf(secret));
        return near.findLast(e => /username|email/i.test(e.autocomplete)) ??
            (secret ? near.at(-1) : null) ?? null;
    };
    if (mode === 'present') return !!(secrets.length || nameFor(null));
    if (mode === 'secret') return !!secrets.length;
    if (mode === 'read') {
        // A page that changes a password asks for the old one first.
        const secret = secrets.findLast(e => e.value);
        // An empty form replaces an earlier attempt, a page without one does not.
        if (!secret) {
            if (secrets.length) return ['', ''];
            // Some sites ask for the name first and for the password on the next page.
            const name = names.find(e => e.value && (e.type === 'email' || called(e, USER)));
            return name ? [name.value] : null;
        }
        // There the name is often kept in a field that cannot be seen.
        const hidden = fields.find(e => e.form === secret.form && e.value && !secrets.includes(e) &&
            ['text', 'email', 'tel', 'hidden'].includes(e.type) &&
            (e.type === 'email' || /username|email/i.test(e.autocomplete) ||
                e.type !== 'hidden' && called(e, USER)));
        return [nameFor(secret)?.value || hidden?.value || '', secret.value];
    }
    const text = units => {
        let s = '';
        for (const unit of units) s += String.fromCharCode(unit);
        return s;
    };
    const native = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    const put = (field, value) => {
        field.focus();
        native.call(field, value);
        field.dispatchEvent(new Event('input', {bubbles: true, composed: true}));
        field.dispatchEvent(new Event('change', {bubbles: true}));
    };
    const secret = secrets.find(e => e === document.activeElement) ??
        secrets.find(e => !/new-password/i.test(e.autocomplete)) ?? null;
    const name = nameFor(secret);
    if (name) put(name, text(user));
    if (secret) put(secret, text(password));
    return !!(name || secret);
})

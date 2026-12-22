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
    const secrets = usable.filter(e => e.type === 'password');
    const names = usable.filter(e => ['text', 'email', 'tel'].includes(e.type));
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
        if (!secret) return secrets.length ? ['', ''] : null;
        const hidden = fields.find(e => e.form === secret.form &&
            /username/i.test(e.autocomplete) && e.type !== 'password');
        return [(nameFor(secret) ?? hidden)?.value ?? '', secret.value];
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

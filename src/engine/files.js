// Saving and dropping files. Servo has no `download` attribute and no drag events.
(() => {
    const DROP = Symbol.for('wisp.files.drop');
    if (window[DROP]) return;
    // Pages may replace these later.
    const {createObjectURL, revokeObjectURL} = URL;
    const nativeClick = HTMLElement.prototype.click;
    const nativeDispatch = EventTarget.prototype.dispatchEvent;
    const MARKER = '#wisp-download=';
    const KEEP = 60000;

    // Save helpers assign `a.download = name` and test `'download' in a`.
    for (const type of [HTMLAnchorElement, HTMLAreaElement]) {
        if ('download' in type.prototype) continue;
        Object.defineProperty(type.prototype, 'download', {
            configurable: true, enumerable: true,
            get() { return this.getAttribute('download') ?? ''; },
            set(value) { this.setAttribute('download', value); },
        });
    }

    // Pages often revoke a blob URL right after the click, before Servo has read
    // it. Remember the blob for exactly as long as its own URL is valid.
    const blobs = new Map();
    URL.createObjectURL = function createObjectURL(object) {
        const url = nativeCreate(object);
        if (object instanceof Blob) blobs.set(url, object);
        return url;
    };
    URL.revokeObjectURL = function revokeObjectURL(url) {
        blobs.delete(String(url));
        nativeRevoke(url);
    };
    function nativeCreate(object) { return createObjectURL.call(URL, object); }
    function nativeRevoke(url) { revokeObjectURL.call(URL, url); }

    function fromData(url) {
        const comma = url.indexOf(',');
        if (comma < 0) return null;
        const type = url.slice(5, comma);
        const body = decodeURIComponent(url.slice(comma + 1).replace(/%(?![\da-f]{2})/gi, '%25'));
        const base64 = /;\s*base64\s*$/i.test(type);
        const mime = type.replace(/;\s*base64\s*$/i, '');
        if (!base64) return new Blob([body], {type: mime});
        const text = atob(body.replace(/\s/g, ''));
        const bytes = new Uint8Array(text.length);
        for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
        return new Blob([bytes], {type: mime});
    }
    function go(url, name) {
        location.assign(url + MARKER + encodeURIComponent(name));
    }
    function saveBlob(blob, name) {
        const url = nativeCreate(blob);
        setTimeout(() => nativeRevoke(url), KEEP);
        go(url, name);
    }
    function save(anchor, event) {
        if (event.defaultPrevented || !anchor.hasAttribute('download') || !anchor.href) return;
        const name = anchor.getAttribute('download');
        const href = String(anchor.href);
        const url = href.split('#')[0];
        try {
            if (/^data:/i.test(url)) {
                const blob = fromData(href);
                if (!blob) return;
                event.preventDefault();
                saveBlob(blob, name);
            } else if (/^blob:/i.test(url)) {
                const blob = blobs.get(url);
                if (!blob && new URL(url).origin !== location.origin) return;
                event.preventDefault();
                if (blob) saveBlob(blob, name);
                else go(url, name);
            } else if (/^https?:/i.test(url)) {
                // As in other browsers, a file from another origin is only
                // saved if its server asks for it.
                if (new URL(url).origin !== location.origin) return;
                event.preventDefault();
                if (url === location.href.split('#')[0]) {
                    // Assigning the current URL would only change the fragment.
                    fetch(url).then(r => r.blob()).then(b => saveBlob(b, name), () => {});
                } else go(url, name);
            }
        } catch { /* Leave links that cannot be read to the engine. */ }
    }
    function anchorOf(event) {
        for (const node of event.composedPath())
            if (node instanceof HTMLAnchorElement) return node;
        return null;
    }
    addEventListener('click', event => {
        const anchor = anchorOf(event);
        if (anchor) save(anchor, event);
    });
    // The usual save helpers click an anchor that was never added to the page,
    // so its event does not reach the window.
    function detached(anchor, run) {
        if (!(anchor instanceof HTMLAnchorElement) || anchor.isConnected ||
            !anchor.hasAttribute('download')) return run();
        const listen = event => save(anchor, event);
        anchor.addEventListener('click', listen);
        try { return run(); }
        finally { anchor.removeEventListener('click', listen); }
    }
    HTMLElement.prototype.click = function click() {
        return detached(this, () => nativeClick.call(this));
    };
    EventTarget.prototype.dispatchEvent = function dispatchEvent(event) {
        if (event?.type !== 'click') return nativeDispatch.call(this, event);
        return detached(this, () => nativeDispatch.call(this, event));
    };

    // Wisp answers the next file picker of this page with the dropped files, so
    // the page never learns a path and scripts here never read a file.
    function fire(target, type, transfer, x, y) {
        const event = new MouseEvent(type, {bubbles: true, cancelable: true, composed: true,
            clientX: x, clientY: y, view: target.ownerDocument.defaultView});
        Object.defineProperty(event, 'dataTransfer', {value: transfer});
        return !nativeDispatch.call(target, event);
    }
    function hovering() {
        // While dragging, a page may know that there are files but not which.
        return {types: ['Files'], files: [], items: [{kind: 'file', type: '', getAsFile: () => null}],
            dropEffect: 'none', effectAllowed: 'all', getData: () => '', setData() {},
            clearData() {}, setDragImage() {}};
    }
    // Opening a picker needs a user gesture, which Servo does not see in a drop.
    // Wisp reports the drop with a key event that no page listener receives.
    let armed = null;
    addEventListener('keydown', event => {
        if (!armed || !event.isTrusted || event.key !== 'Unidentified') return;
        const input = armed;
        armed = null;
        event.stopImmediatePropagation();
        event.preventDefault();
        nativeClick.call(input);
    }, true);
    function arm(input) {
        // Keys go to the focused frame. This one has to arrive here.
        if (document.activeElement?.localName === 'iframe') document.activeElement.blur();
        armed = input;
        setTimeout(() => { if (armed === input) armed = null; }, 2000);
        return true;
    }
    function hit(x, y) {
        let doc = document, target = doc.elementFromPoint(x, y);
        while (target) {
            let inner = null;
            if (target.localName === 'iframe') {
                try { inner = target.contentDocument; } catch {}
                if (!inner) return null;
                const box = target.getBoundingClientRect();
                x -= box.left + target.clientLeft;
                y -= box.top + target.clientTop;
            } else inner = target.shadowRoot;
            const next = inner?.elementFromPoint(x, y);
            if (!next || next === target) break;
            target = next;
        }
        return target && {target, x, y};
    }
    // Returns whether a file picker is about to ask for the files.
    Object.defineProperty(window, DROP, {value: (left, top) => {
        const found = hit(left, top);
        if (!found) return false;
        const {target, x, y} = found;
        const hover = hovering();
        fire(target, 'dragenter', hover, x, y);
        const wanted = fire(target, 'dragover', hover, x, y);
        const field = target.closest('input[type=file]') ?? target.closest('label')?.control;
        const usable = field?.localName === 'input' && field.type === 'file' && !field.disabled;
        // A page that accepts the drag handles the drop itself.
        if (!wanted) {
            fire(target, 'dragleave', hover, x, y);
            if (!usable) return false;
            return arm(field);
        }
        const input = document.createElement('input');
        input.type = 'file';
        input.multiple = true;
        input.addEventListener('change', event => {
            event.stopImmediatePropagation();
            const transfer = new DataTransfer();
            for (const file of input.files) transfer.items.add(file);
            // An uncancelled drop on a file field selects the files.
            if (!fire(target, 'drop', transfer, x, y) && usable) {
                field.files = transfer.files;
                for (const type of ['input', 'change'])
                    nativeDispatch.call(field, new Event(type, {bubbles: true}));
            }
        });
        return arm(input);
    }});
})();

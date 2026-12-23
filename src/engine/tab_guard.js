// Universal page activity guard for tab hibernation.
// Tracks recognizable unsubmitted input, IME composition, in-flight uploads,
// beforeunload handlers, and active media playback without modifying page DOM
// or retaining sensitive values.
(() => {
    const INSPECT = Symbol.for('wisp.tabGuard.inspect');
    if (window[INSPECT]) return;

    const DIRTY = Symbol('wisp.tabGuard.dirty');
    const WAS_PLAYING = Symbol.for('wisp.media.wasPlaying');
    const XHR_META = new WeakMap();
    const MUTATING = new Set(['POST', 'PUT', 'PATCH', 'DELETE']);

    let composing = false;
    let activeUploads = 0;
    let beforeUnloadListeners = 0;
    const beforeUnloadSet = new Set();

    function isEditable(el) {
        if (!el || el.nodeType !== 1) return false;
        if (el.isContentEditable) return true;
        const attr = typeof el.getAttribute === 'function' ? el.getAttribute('contenteditable') : null;
        return attr !== null && attr.toLowerCase() !== 'false';
    }

    function editableHost(node) {
        let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
        while (cur) {
            if (isEditable(cur)) return cur;
            cur = cur.parentElement;
        }
        return null;
    }

    function isDirtyControl(el) {
        if (!el || el.nodeType !== 1 || el.disabled) return false;
        const tag = el.localName;
        if (tag === 'textarea') {
            return el.value !== (el.defaultValue ?? '');
        }
        if (tag === 'input') {
            const type = (el.type || 'text').toLowerCase();
            if (type === 'hidden' || type === 'button' || type === 'submit' || type === 'reset' || type === 'image') {
                return false;
            }
            if (type === 'file') {
                return Boolean(el.files && el.files.length > 0);
            }
            if (type === 'checkbox' || type === 'radio') {
                return Boolean(el.checked) !== Boolean(el.defaultChecked);
            }
            return el.value !== (el.defaultValue ?? '');
        }
        if (tag === 'select') {
            const opts = el.options || [];
            for (let i = 0; i < opts.length; i++) {
                if (Boolean(opts[i].selected) !== Boolean(opts[i].defaultSelected)) {
                    return true;
                }
            }
            return false;
        }
        return false;
    }

    // Pages set their own switches and lists, for example to show a saved preference. Such a
    // choice only counts after an event says that it was made here.
    function chosenByPage(el) {
        const type = (el.type || '').toLowerCase();
        return (el.localName === 'select' || type === 'checkbox' || type === 'radio') && !el[DIRTY];
    }

    function markTarget(target) {
        if (!target || target.nodeType !== 1) return;
        const tag = target.localName;
        if (tag === 'input' || tag === 'textarea' || tag === 'select') {
            target[DIRTY] = isDirtyControl(target);
            return;
        }
        const host = editableHost(target);
        if (host) {
            const text = (host.textContent || '').trim();
            host[DIRTY] = text.length > 0;
        }
    }

    function clearForm(form) {
        if (!form || typeof form.querySelectorAll !== 'function') return;
        for (const el of form.querySelectorAll('input,textarea,select,[contenteditable]')) {
            el[DIRTY] = false;
        }
    }

    const onInput = e => markTarget(e.target);
    const onCompStart = e => {
        composing = true;
        markTarget(e.target);
    };
    const onCompEnd = e => {
        composing = false;
        markTarget(e.target);
    };
    const onSubmitOrReset = e => clearForm(e.target);

    document.addEventListener('input', onInput, { capture: true, passive: true });
    document.addEventListener('change', onInput, { capture: true, passive: true });
    document.addEventListener('compositionstart', onCompStart, { capture: true, passive: true });
    document.addEventListener('compositionend', onCompEnd, { capture: true, passive: true });
    document.addEventListener('submit', onSubmitOrReset, { capture: true, passive: true });
    document.addEventListener('reset', onSubmitOrReset, { capture: true, passive: true });

    // Track beforeunload listeners without interfering with page semantics.
    if (typeof window.addEventListener === 'function' && typeof window.removeEventListener === 'function') {
        const origAdd = window.addEventListener;
        const origRemove = window.removeEventListener;
        window.addEventListener = function (type, listener, options) {
            if (type === 'beforeunload' && listener && !beforeUnloadSet.has(listener)) {
                beforeUnloadSet.add(listener);
                beforeUnloadListeners = beforeUnloadSet.size;
            }
            return origAdd.apply(this, arguments);
        };
        window.removeEventListener = function (type, listener, options) {
            if (type === 'beforeunload' && listener && beforeUnloadSet.delete(listener)) {
                beforeUnloadListeners = beforeUnloadSet.size;
            }
            return origRemove.apply(this, arguments);
        };
    }

    // Track in-flight uploads / mutating fetch requests.
    if (typeof window.fetch === 'function') {
        const origFetch = window.fetch;
        window.fetch = function (input, init) {
            let method = 'GET';
            let hasBody = false;
            try {
                if (init && init.method) {
                    method = String(init.method).toUpperCase();
                } else if (input && typeof input === 'object' && input.method) {
                    method = String(input.method).toUpperCase();
                }
                hasBody = Boolean(
                    (init && init.body !== undefined && init.body !== null) ||
                    (input && typeof input === 'object' && input.body !== undefined && input.body !== null)
                );
            } catch (_) {
                hasBody = true;
            }
            const tracked = hasBody || MUTATING.has(method);
            let result;
            if (tracked) activeUploads++;
            try {
                result = origFetch.apply(this, arguments);
            } catch (err) {
                if (tracked) activeUploads = Math.max(0, activeUploads - 1);
                throw err;
            }
            if (tracked) {
                if (result && typeof result.then === 'function') {
                    let done = false;
                    const release = () => {
                        if (!done) {
                            done = true;
                            activeUploads = Math.max(0, activeUploads - 1);
                        }
                    };
                    result.then(release, release);
                } else {
                    activeUploads = Math.max(0, activeUploads - 1);
                }
            }
            return result;
        };
    }

    // Track in-flight XMLHttpRequest uploads / mutations.
    if (typeof window.XMLHttpRequest === 'function' && window.XMLHttpRequest.prototype) {
        const proto = window.XMLHttpRequest.prototype;
        const origOpen = proto.open;
        const origSend = proto.send;
        if (typeof origOpen === 'function' && typeof origSend === 'function') {
            proto.open = function (method) {
                XHR_META.set(this, String(method || 'GET').toUpperCase());
                return origOpen.apply(this, arguments);
            };
            proto.send = function (body) {
                const method = XHR_META.get(this) || 'GET';
                const tracked = (body !== undefined && body !== null) || MUTATING.has(method);
                if (tracked) {
                    activeUploads++;
                    let done = false;
                    const release = () => {
                        if (!done) {
                            done = true;
                            activeUploads = Math.max(0, activeUploads - 1);
                        }
                    };
                    if (typeof this.addEventListener === 'function') {
                        this.addEventListener('loadend', release, { once: true });
                        this.addEventListener('error', release, { once: true });
                        this.addEventListener('abort', release, { once: true });
                    }
                    try {
                        return origSend.apply(this, arguments);
                    } catch (err) {
                        release();
                        throw err;
                    }
                }
                return origSend.apply(this, arguments);
            };
        }
    }

    function inspectDoc(doc, reasons, depth) {
        if (!doc || depth > 4) return;
        try {
            if (doc.readyState && doc.readyState !== 'complete') {
                reasons.add('loading');
            }
            const win = doc.defaultView;
            if (win && typeof win.onbeforeunload === 'function') {
                reasons.add('beforeunload');
            }
            const active = doc.activeElement;
            if (active && active.localName === 'iframe') {
                reasons.add('iframe');
            }
            if (typeof doc.querySelectorAll === 'function') {
                for (const el of doc.querySelectorAll('input,textarea,select,[contenteditable]')) {
                    const tag = el.localName;
                    if (tag === 'input' || tag === 'textarea' || tag === 'select') {
                        if (isDirtyControl(el) && !(depth === 0 && chosenByPage(el))) {
                            reasons.add(tag === 'input' && (el.type || '').toLowerCase() === 'file' ? 'upload' : 'input');
                            break;
                        }
                    } else if (el[DIRTY] && (el.textContent || '').trim().length > 0) {
                        reasons.add('input');
                        break;
                    }
                }
                for (const m of doc.querySelectorAll('audio,video')) {
                    const playing = !m.paused && !m.ended && (m.readyState === undefined || m.readyState >= 1);
                    const suspendedPlay = Boolean(m[WAS_PLAYING]) && !m.ended;
                    if (playing || suspendedPlay) {
                        reasons.add('media');
                        break;
                    }
                }
                for (const frame of doc.querySelectorAll('iframe')) {
                    try {
                        const child = frame.contentDocument;
                        if (child) inspectDoc(child, reasons, depth + 1);
                    } catch (_) {
                        // Cross-origin frame: only block if focused (handled above).
                    }
                }
            }
        } catch (_) {
            reasons.add('unknown');
        }
    }

    function inspect() {
        const reasons = new Set();
        if (composing) reasons.add('ime');
        if (activeUploads > 0) reasons.add('upload');
        if (beforeUnloadListeners > 0 || typeof window.onbeforeunload === 'function') {
            reasons.add('beforeunload');
        }
        try {
            // This window can still message its opener. The host knows whether
            // that tab is alive: Servo's cross-origin `closed` is always false.
            if (window.top === window && window.opener) reasons.add('popup');
        } catch (_) {
            reasons.add('unknown');
        }
        try {
            if (navigator && navigator.mediaSession && navigator.mediaSession.playbackState === 'playing') {
                reasons.add('media');
            }
        } catch (_) {}
        inspectDoc(document, reasons, 0);
        const x = Number(window.scrollX);
        const y = Number(window.scrollY);
        if (!Number.isFinite(x) || !Number.isFinite(y)) {
            return [false, 0, 0, 'unknown'];
        }
        return [true, x, y, [...reasons].join(',')];
    }

    Object.defineProperty(window, INSPECT, {
        value: inspect,
        configurable: true,
        enumerable: false,
        writable: false,
    });

    window.addEventListener('pagehide', e => {
        if (e && e.persisted) return;
        composing = false;
        activeUploads = 0;
        beforeUnloadListeners = 0;
        beforeUnloadSet.clear();
        document.removeEventListener('input', onInput, { capture: true });
        document.removeEventListener('change', onInput, { capture: true });
        document.removeEventListener('compositionstart', onCompStart, { capture: true });
        document.removeEventListener('compositionend', onCompEnd, { capture: true });
        document.removeEventListener('submit', onSubmitOrReset, { capture: true });
        document.removeEventListener('reset', onSubmitOrReset, { capture: true });
    }, { once: true });
})();

// Servo has no window.print(). Wisp recognises this message and prints the page
// instead of showing it. A sandbox that forbids dialogs also forbids printing.
(() => {
    if (typeof window.print === 'function') return;
    const say = window.alert, KEY = Symbol.for('wisp.print');
    const give = (w, frame) => {
        const print = {print() {
            if (frame) (window[KEY] || (window[KEY] = {})).frame = w;
            say.call(window, 'wisp:print');
        }}.print;
        Object.defineProperty(w, 'print', {value: print, writable: true, configurable: true, enumerable: true});
    };
    give(window, false);
    if (window.top !== window) return;
    // A new frame is often filled and printed by its parent.
    const old = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'contentWindow');
    if (!old?.get) return;
    Object.defineProperty(HTMLIFrameElement.prototype, 'contentWindow', {...old, get() {
        const w = old.get.call(this);
        try { if (w && typeof w.print !== 'function') give(w, true); } catch (_) {}
        return w;
    }});
})();

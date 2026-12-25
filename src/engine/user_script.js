// Runs one script of the user if this page is one of its pages. browser/scripts.rs fills in the
// two names in capitals. There is one world for all scripts of a page, so the
// functions here give a script nothing that the page could not do itself.
((about, script) => {
    const url = location.href;
    const fits = list => list.some(text => new RegExp(text, 'i').test(url));
    if (!/^(https?|file):/.test(url) || about.noframes && window.top !== window ||
        !fits(about.pages) || fits(about.excluded)) return;
    const key = name => 'wisp.script.' + about.id + '.' + name;
    const get = (name, other) => {
        try {
            const text = localStorage.getItem(key(name));
            return text === null ? other : JSON.parse(text);
        } catch (_) {
            return other;
        }
    };
    const set = (name, value) => localStorage.setItem(key(name), JSON.stringify(value));
    const remove = name => localStorage.removeItem(key(name));
    const names = () => Object.keys(localStorage).filter(k => k.startsWith(key(''))).map(k => k.slice(key('').length));
    const style = css => {
        const element = document.createElement('style');
        element.textContent = css;
        (document.head || document.documentElement).append(element);
        return element;
    };
    const tab = (address, how) => {
        const opened = window.open(address, '_blank');
        return {close() { opened?.close(); }, closed: !opened, active: how?.active ?? true};
    };
    const copy = text => navigator.clipboard.writeText(String(text));
    const info = {
        script: about.info, scriptHandler: 'Wisp', version: about.version, isIncognito: false,
        scriptMetaStr: about.head,
    };
    const later = f => (...args) => new Promise(done => done(f(...args)));
    const GM = {
        info, addStyle: later(style), getValue: later(get), setValue: later(set),
        deleteValue: later(remove), listValues: later(names), openInTab: later(tab),
        setClipboard: later(copy),
    };
    const run = () => script.call(window, window, GM, info, style, get, set, remove, names, tab, copy,
        (...args) => console.log('[' + about.info.name + ']', ...args));
    if (about.at === 'start' || document.readyState === 'complete') return run();
    const ready = () => about.at === 'end' ? run() : setTimeout(run, 0);
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', ready, {once: true});
    else ready();
})(WISP_ABOUT, function (unsafeWindow, GM, GM_info, GM_addStyle, GM_getValue, GM_setValue,
    GM_deleteValue, GM_listValues, GM_openInTab, GM_setClipboard, GM_log) {
WISP_SCRIPT
});

// Desktop tests only. Keep a bounded record without collecting page URLs.
(() => {
    if (window !== top) return;
    const marks = {}, errors = [], now = () => Math.round(performance.now());
    const mark = key => { marks[key] = now(); };
    mark('probe');
    document.addEventListener('load', event => {
        if (!marks.thumbnail && event.target instanceof HTMLImageElement &&
            event.target.closest('ytd-search') && event.target.naturalWidth >= 120) mark('thumbnail');
    }, true);
    for (const name of ['DOMContentLoaded', 'load']) {
        window.addEventListener(name, () => mark(name), {once:true});
    }
    requestAnimationFrame(() => mark('firstRaf'));
    function record(message) {
        if (errors.length >= 10) return;
        const text = String(message).replace(/https?:\/\/\S+/g, '[url]').slice(0,160);
        if (!errors.includes(text)) errors.push(text);
    }
    function report(message, error) {
        record(message);
        if (error?.stack) record(error.stack.split('\n').slice(0,4).map(s=>s.replace(/@.*?:([0-9]+):([0-9]+)$/, '@$1:$2')).join(' '));
    }
    window.addEventListener('error', e => report(e.message,e.error));
    window.addEventListener('unhandledrejection', e => report(e.reason,e.reason));
    window.__wispSiteReport = () => {
        const entries = type => typeof performance.getEntriesByType === 'function'
            ? performance.getEntriesByType(type) : [];
        const navigation = entries('navigation')[0] || {};
        const resources = entries('resource');
        const durations = resources.map(r=>r.duration).filter(Number.isFinite).sort((a,b)=>a-b);
        function visible(node) {
            if (!node) return false;
            const r=node.getBoundingClientRect();
            if (r.width<=0 || r.height<=0 || r.bottom<=0 || r.top>=innerHeight ||
                r.right<=0 || r.left>=innerWidth) return false;
            for(let n=node; n; n=n.parentElement) {
                const s=getComputedStyle(n);
                if(s.display==='none'||s.visibility==='hidden'||s.opacity==='0') return false;
            }
            return true;
        }
        const heading = visible(document.querySelector('main h1'));
        const thumbs = [...document.querySelectorAll('ytd-search img')]
            .filter(i=>i.naturalWidth>=120 && visible(i)).length;
        return JSON.stringify({marks, errors, ready: document.readyState,
            heading,thumbs,
            responseStart: navigation.responseStart, responseEnd: navigation.responseEnd,
            paint: entries('paint').map(p=>[p.name,Math.round(p.startTime)]),
            samples: durations.length, longest: durations.slice(-3),
            scripts: document.scripts.length, results: document.querySelectorAll('ytd-video-renderer').length,
            fonts: typeof document.fonts, resize:typeof ResizeObserver, db:typeof indexedDB,
            crypto:typeof crypto.subtle, idle:typeof requestIdleCallback});
    };
})();

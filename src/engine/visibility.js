// Compatibility for viewport-based lazy loading in the two affected sites.
(() => {
    if (window !== top || typeof IntersectionObserver !== 'undefined') return;
    if (location.origin === 'https://github.com' && location.pathname === '/') {
        // The signed-out marketing page starts transparent until its entrance
        // animation runs. Leave dashboards, dialogs and hidden elements alone.
        document.addEventListener('DOMContentLoaded', () => {
            const intro = document.querySelector('body.logged-out main.font-mktg [class^="Intro__content__"]');
            if (intro?.querySelector('h1') && getComputedStyle(intro).opacity === '0'
                && !intro.closest('[hidden],[aria-hidden="true"]')) intro.style.opacity = '1';
        }, {once:true});
        return;
    }
    if (location.origin !== 'https://www.youtube.com') return;
    // A populated search pane can remain collapsed after navigation. Limit
    // recovery to the active search page, never dialogs or inactive pages.
    function searchReady() {
        if (location.pathname !== '/results') return;
        const pane = document.querySelector('ytd-page-manager > ytd-search:not([hidden]) ytd-two-column-search-results-renderer[hidden]');
        if (!pane || pane.closest('[aria-hidden="true"],[inert]')) return;
        if (pane.querySelector('a[href^="/watch?"],a[href^="/shorts/"]')) {
            pane.hidden = false;
            schedule();
        }
    }
    document.addEventListener('yt-navigate-finish', searchReady);
    document.addEventListener('yt-page-data-updated', searchReady);
    window.addEventListener('load', searchReady, {once:true});
    const active = new Set();
    // Lazy thumbnails may acquire a size after the last DOM insertion.
    // Share one observer across clients that watch the same target.
    const refs = new WeakMap();
    const sizes = typeof ResizeObserver === 'function' ? new ResizeObserver(schedule) : null;
    function release(node) {
        const count = refs.get(node);
        if (count > 1) refs.set(node,count-1);
        else {
            sizes?.unobserve(node);
            refs.delete(node);
        }
    }
    let frame = 0;
    function schedule() {
        if (!frame && active.size && !document.hidden) frame = requestAnimationFrame(update);
    }
    function update(time) {
        frame = 0;
        if (document.hidden) return;
        // Read layout before invoking any page callbacks that can dirty it.
        const deliveries = [];
        const boxes = new Map();
        const bounds = node => {
            if (!boxes.has(node)) boxes.set(node,node.getBoundingClientRect());
            return boxes.get(node);
        };
        for (const observer of [...active]) {
            const entries = observer.check(time,bounds);
            if (entries.length) deliveries.push([observer,entries]);
        }
        for (const [observer,entries] of deliveries) {
            try { observer.callback(entries,observer); } catch (error) { console.error(error); }
        }
    }
    const events = ['scroll','resize','load','visibilitychange','pageshow'];
    const changes = new MutationObserver(schedule);
    class IntersectionObserverEntry {
        constructor(values) { Object.assign(this, values); }
    }
    Object.defineProperty(IntersectionObserverEntry.prototype,'isIntersecting',{value:false,writable:true});
    class ViewportObserver {
        constructor(callback, options = {}) {
            this.callback = callback;
            this.root = options.root || null;
            this.rootMargin = options.rootMargin || '0px';
            const [t,r=t,b=t,l=r] = this.rootMargin.trim().split(/\s+/);
            this.margin = [t,r,b,l];
            this.thresholds = [].concat(options.threshold ?? 0).sort((a,b)=>a-b);
            this.targets = new Map();
        }
        observe(node) {
            if (this.targets.has(node)) return;
            if (!refs.has(node)) sizes?.observe(node);
            refs.set(node,(refs.get(node)||0)+1);
            this.targets.set(node,null);
            if (!active.size) {
                for (const e of events) addEventListener(e,schedule,true);
                changes.observe(document,{childList:true,subtree:true});
            }
            active.add(this);
            schedule();
        }
        unobserve(node) {
            if (this.targets.delete(node)) release(node);
            if (!this.targets.size) this.disconnect();
        }
        disconnect() {
            for (const node of this.targets.keys()) release(node);
            this.targets.clear();
            if (active.delete(this) && !active.size) {
                for (const e of events) removeEventListener(e,schedule,true);
                changes.disconnect();
                if (frame) cancelAnimationFrame(frame);
                frame = 0;
            }
        }
        takeRecords() { return []; }
        check(time,bounds) {
            const rect = this.root?.getBoundingClientRect ? bounds(this.root) : new DOMRect(0,0,innerWidth,innerHeight);
            const [t,r,b,l] = this.margin.map(v=>parseFloat(v)*(v.endsWith('%') ? rect.width/100 : 1));
            const rootBounds = new DOMRect(rect.left-l,rect.top-t,rect.width+l+r,rect.height+t+b);
            const entries = [];
            for (const [target,old] of this.targets) {
                const box = bounds(target);
                const x = Math.max(box.left,rootBounds.left), y = Math.max(box.top,rootBounds.top);
                const w = Math.min(box.right,rootBounds.right)-x, h = Math.min(box.bottom,rootBounds.bottom)-y;
                const hit = target.isConnected && w>=0 && h>=0 && box.width>0 && box.height>0;
                const ratio = hit ? w*h/(box.width*box.height) : 0;
                let index = hit ? 0 : -1;
                while (hit && index<this.thresholds.length && this.thresholds[index]<=ratio) index++;
                if (old === index) continue;
                this.targets.set(target,index);
                entries.push(new IntersectionObserverEntry({time,target,rootBounds,boundingClientRect:box,
                    intersectionRect:hit ? new DOMRect(x,y,w,h) : new DOMRect(),
                    isIntersecting:hit,intersectionRatio:ratio}));
            }
            return entries;
        }
    }
    window.IntersectionObserverEntry = IntersectionObserverEntry;
    window.IntersectionObserver = ViewportObserver;
})();

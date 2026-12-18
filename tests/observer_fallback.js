// Viewport-based lazy loading for top-level web documents. No observer
// work runs until a page actually calls observe().
(() => {
    if (window !== top) return;
    if (!['https:', 'http:', 'data:'].includes(location.protocol)) return;
    const useFallback = typeof IntersectionObserver !== 'function';
    if (!useFallback) return;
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
    let frame = 0, suspended = false;
    function schedule() {
        if (!frame && !suspended && active.size && !document.hidden) frame = requestAnimationFrame(update);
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
        let viewport;
        for (const observer of [...active]) {
            const rect = observer.root instanceof Element ? bounds(observer.root)
                : (viewport ??= new DOMRect(0,0,innerWidth,innerHeight));
            const entries = observer.check(time,bounds,rect);
            if (entries.length) {
                observer.queue.push(...entries);
                deliveries.push(observer);
            }
        }
        for (const observer of deliveries) {
            const entries = observer.takeRecords();
            if (!entries.length) continue;
            try { observer.callback(entries,observer); } catch (error) { console.error(error); }
        }
    }
    const events = ['scroll','resize','visibilitychange','transitionend','animationend'];
    function resourceLoaded(event) {
        // Script downloads alone don't move targets. DOM changes and size
        // notifications cover the layout changes made by those scripts.
        if (event.target?.localName !== 'script') schedule();
    }
    const changes = new MutationObserver(schedule);
    function watchTree() {
        if (!suspended && active.size) {
            changes.observe(document,{childList:true,subtree:true});
            schedule();
        }
    }
    function start() {
        for (const e of events) addEventListener(e,schedule,true);
        addEventListener('load',resourceLoaded,true);
        // During parsing prefer target sizes over tracking every insertion.
        if (sizes && document.readyState === 'loading')
            document.addEventListener('DOMContentLoaded',watchTree,{once:true});
        else watchTree();
        schedule();
    }
    function stop() {
        for (const e of events) removeEventListener(e,schedule,true);
        removeEventListener('load',resourceLoaded,true);
        document.removeEventListener('DOMContentLoaded',watchTree);
        changes.disconnect();
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
    }
    addEventListener('pagehide', event => {
        suspended = true;
        stop();
        sizes?.disconnect();
        if (!event.persisted) for (const observer of active) observer.disconnect();
    });
    addEventListener('pageshow', () => {
        if (!suspended) return;
        suspended = false;
        if (active.size) {
            for (const observer of active) for (const node of observer.targets.keys()) sizes?.observe(node);
            start();
        }
    });
    class IntersectionObserverEntry {
        constructor(values) { Object.assign(this, values); }
    }
    Object.defineProperty(IntersectionObserverEntry.prototype,'isIntersecting',{value:false,writable:true});
    // Option parsing adapted from intersection-observer 0.12.2.
    // Copyright 2016 Google Inc. All Rights Reserved.
    // W3C SOFTWARE AND DOCUMENT NOTICE AND LICENSE (vendor/intersection-observer/LICENSE)
    // https://www.w3.org/Consortium/Legal/2015/copyright-software-and-document
    // Wisp validates shorthand length, sorts numerically and shares one frame scheduler.
    class ViewportObserver {
        constructor(callback, options = {}) {
            if (typeof callback !== 'function') throw new TypeError('Expected callback');
            options ??= {};
            this.callback = callback;
            this.root = options.root ?? null;
            if (this.root !== null && this.root !== document && !(this.root instanceof Element))
                throw new TypeError('Invalid root');
            const parts = String(options.rootMargin ?? '0px').trim().split(/\s+/);
            if (parts.length > 4 || parts.some(m => !/^[-+]?\d*\.?\d+(px|%)$/i.test(m)))
                throw new DOMException('Expected px or % margins','SyntaxError');
            const [t,r=t,b=t,l=r] = parts;
            this.margin = [t,r,b,l];
            this.rootMargin = this.margin.join(' ');
            this.offsets = this.margin.map(v => ({value:parseFloat(v), percent:v.endsWith('%')}));
            const values = [].concat(options.threshold ?? 0).map(Number);
            if (values.some(v => !Number.isFinite(v) || v < 0 || v > 1))
                throw new RangeError('Threshold outside [0,1]');
            this.thresholds = Object.freeze([...new Set(values.length ? values : [0])].sort((a,b)=>a-b));
            this.targets = new Map();
            this.queue = [];
        }
        observe(node) {
            if (!(node instanceof Element)) throw new TypeError('Expected Element');
            if (this.targets.has(node)) return;
            if (!refs.has(node)) sizes?.observe(node);
            refs.set(node,(refs.get(node)||0)+1);
            this.targets.set(node,null);
            const first = !active.size;
            active.add(this);
            if (first && !suspended) start();
            else schedule();
        }
        unobserve(node) {
            if (this.targets.delete(node)) release(node);
            if (!this.targets.size) this.disconnect();
        }
        disconnect() {
            for (const node of this.targets.keys()) release(node);
            this.targets.clear();
            this.queue.length = 0;
            if (active.delete(this) && !active.size) stop();
        }
        takeRecords() { return this.queue.splice(0); }
        check(time,bounds,rect) {
            const [t,r,b,l] = this.offsets.map(m=>m.percent ? m.value*rect.width/100 : m.value);
            const rootBounds = new DOMRect(rect.left-l,rect.top-t,rect.width+l+r,rect.height+t+b);
            const entries = [];
            for (const [target,old] of this.targets) {
                if (old === -1 && !target.isConnected) continue;
                const box = bounds(target);
                const x = Math.max(box.left,rootBounds.left), y = Math.max(box.top,rootBounds.top);
                const w = Math.min(box.right,rootBounds.right)-x, h = Math.min(box.bottom,rootBounds.bottom)-y;
                const hit = target.isConnected && (!this.root || this.root.contains(target))
                    && w>=0 && h>=0 && box.width>0 && box.height>0;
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
    if (!window.IntersectionObserverEntry) window.IntersectionObserverEntry = IntersectionObserverEntry;
    window.IntersectionObserver = ViewportObserver;
})();

// Supply CSS pixel dimensions to Stylo without querying layout on style workers.
// Prioritize form and media ancestors. Discover other size containers in
// bounded slices without reading author stylesheets (which may be opaque).
(() => {
    if (typeof ResizeObserver !== 'function') return;
    const width = '--wisp-cq-width', height = '--wisp-cq-height';
    const pending = new Set(), roots = new Set(), changed = new Set();
    const measurements = new Map();
    let walker = null;
    let observed = new WeakMap();
    let frame = 0, paused = false;
    // Keep just the last suppressed size per container, with one trailing
    // update after continuous resizing stops.
    const settling = new Map();
    let timer = 0;
    function settle() {
        timer = 0;
        const now = performance.now();
        for (const [node, value] of settling) {
            if (node.isConnected && now - value.state.last < 100) continue;
            settling.delete(node);
            if (node.isConnected && observed.get(node) === value.state)
                measurements.set(node, value);
        }
        if (settling.size) timer = setTimeout(settle, 100);
        schedule();
    }
    function write(node, key, value) {
        const next = String(Math.round(value * 64) / 64);
        if (node.style.getPropertyValue(key) !== next) node.style.setProperty(key, next);
    }
    const sizes = new ResizeObserver(entries => {
        if (paused) return;
        const viewportWidth = innerWidth, viewportHeight = innerHeight;
        const now = performance.now();
        for (const {target, contentRect} of entries) {
            const state = observed.get(target);
            if (!state || !target.isConnected) {
                sizes.unobserve(target);
                observed.delete(target);
                continue;
            }
            // Servo lacks full layout containment. Bound feedback if a child's
            // size changes its own ancestor's size on successive frames.
            const resized = state.vw !== viewportWidth || state.vh !== viewportHeight;
            state.vw = viewportWidth;
            state.vh = viewportHeight;
            state.burst = !resized && now - state.last < 80 ? state.burst + 1 : 0;
            state.last = now;
            const value = {state, w:contentRect.width, h:contentRect.height};
            if (state.burst > 5) {
                measurements.delete(target);
                settling.set(target,value);
                if (!timer) timer = setTimeout(settle, 100);
                continue;
            }
            settling.delete(target);
            measurements.set(target, value);
        }
        schedule();
    });
    function schedule() {
        if (!paused && (measurements.size || pending.size || changed.size || roots.size || walker) && !frame && !document.hidden && document.readyState !== 'loading')
            frame = requestAnimationFrame(inspect);
    }
    function watch(node) {
        if (!node.style || (!node.firstElementChild && !observed.has(node))) return;
        const style = getComputedStyle(node);
        const type = style.getPropertyValue('container-type');
        const old = observed.get(node);
        const both = type === 'size';
        const inline = type === 'inline-size';
        if (!both && !inline && !old) return;
        const vertical = /^(vertical|sideways)/.test(style.getPropertyValue('writing-mode'));
        const x = both || (inline && !vertical), y = both || (inline && vertical);
        if (old && old.x === x && old.y === y) return;
        if (old) {
            sizes.unobserve(node);
            observed.delete(node);
            if (old.x && !x) node.style.removeProperty(width);
            if (old.y && !y) node.style.removeProperty(height);
        }
        if (x || y) {
            observed.set(node, {x,y,last:0,burst:0});
            sizes.observe(node);
        }
    }
    function inspect() {
        frame = 0;
        if (paused || document.hidden) return;
        // A style read can synchronously flush layout. Yield between media
        // chains, with a count limit even when the browser rounds its clock.
        const deadline = performance.now() + 2;
        let count = 0, steps = 0;
        const visited = new Set();
        for (const media of pending) {
            if (steps >= 128 || count >= 32 || (steps && performance.now() >= deadline)) break;
            pending.delete(media);
            if (!media.isConnected || visited.has(media)) { steps++; continue; }
            for (let node = media; node && !visited.has(node); node = node.parentElement) {
                if (steps >= 128 || count >= 32 || (steps && performance.now() >= deadline)) {
                    pending.add(node);
                    break;
                }
                // Bound traversal separately. Leaf images do not read style,
                // so they must not consume the ancestor's style-read budget.
                steps++;
                visited.add(node);
                if (!node.style || (!node.firstElementChild && !observed.has(node))) continue;
                count++;
                watch(node);
            }
        }
        for (const node of changed) {
            if (count >= 32 || performance.now() >= deadline) break;
            count++;
            changed.delete(node);
            if (node.isConnected && !visited.has(node)) watch(node);
        }
        // TreeWalker avoids allocating a document-sized list of elements.
        // New content is queued by subtree, never by rescanning the document.
        while (count < 32 && performance.now() < deadline && (walker || roots.size)) {
            count++;
            if (!walker) {
                const root = roots.values().next().value;
                roots.delete(root);
                if (!root.isConnected) continue;
                walker = document.createTreeWalker(root,1);
            }
            const node = walker.currentNode;
            // This traversal already includes the queued descendant.
            roots.delete(node);
            if (node.isConnected && node.firstElementChild && !visited.has(node)) watch(node);
            if (!walker.nextNode()) walker = null;
        }
        // Write only after style reads, outside ResizeObserver delivery.
        // Superseded observations must not restore a removed axis.
        for (const [target,{state,w,h}] of measurements) {
            if (!target.isConnected || observed.get(target) !== state) continue;
            if (state.x) write(target, width, w);
            if (state.y) write(target, height, h);
        }
        measurements.clear();
        schedule();
    }
    function queue(media) {
        if (paused || !media.isConnected ||
            (media.localName !== 'img' && media.localName !== 'video' && media.localName !== 'canvas')) return;
        pending.add(media);
        schedule();
    }
    function initial() {
        for (const node of document.querySelectorAll('form,input,img,video,canvas,[style*="container" i]')) pending.add(node);
        if (document.body) roots.add(document.body);
        changes.observe(['class','style']);
        schedule();
    }
    const changes = documentChanges(records => {
        for (const record of records) {
            if (record.type === 'attributes') {
                // SVG paint attributes also arrive on the shared observer.
                if (record.attributeName !== 'class' && record.attributeName !== 'style') continue;
                const target = record.target;
                if (target.firstElementChild && (record.attributeName === 'class' ||
                    observed.has(target) || target.getAttribute('style')?.includes('container')))
                    changed.add(target);
                continue;
            }
            for (const node of record.addedNodes) {
                if (node.nodeType !== 1 || !node.isConnected) continue;
                if (node.firstElementChild && !roots.has(node.parentElement)) roots.add(node);
                if (node.parentElement) pending.add(node.parentElement);
            }
        }
        schedule();
    });
    const loaded = event => queue(event.target);
    function start() {
        paused = false;
        document.addEventListener('visibilitychange', schedule);
        document.addEventListener('load', loaded, true);
        document.addEventListener('loadedmetadata', loaded, true);
        if (document.readyState === 'loading')
            document.addEventListener('DOMContentLoaded', initial, {once:true});
        else initial();
    }
    addEventListener('pagehide', () => {
        paused = true;
        document.removeEventListener('visibilitychange', schedule);
        document.removeEventListener('load', loaded, true);
        document.removeEventListener('loadedmetadata', loaded, true);
        document.removeEventListener('DOMContentLoaded', initial);
        if (timer) clearTimeout(timer);
        timer = 0;
        settling.clear();
        sizes.disconnect();
        measurements.clear();
        changes.disconnect();
        roots.clear();
        changed.clear();
        walker = null;
        observed = new WeakMap();
        pending.clear();
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
    });
    addEventListener('pageshow', event => {
        if (event.persisted) start();
    });
    start();
})();

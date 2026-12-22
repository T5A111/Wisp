// Resolve the leading auto keyword for lazy, width-described image sets.
// Servo still selects the URL at its own device scale and owns the pixels.
(() => {
    if (typeof ResizeObserver !== 'function') return;
    const states = new WeakMap();
    // Pictures that Wisp sizes. Removed ones leave with the next change.
    const watched = new Set();
    const pending = new Map();
    const resize = new ResizeObserver(entries => {
        for (const {target,contentRect} of entries) {
            const state = states.get(target);
            if (!state || !target.isConnected) continue;
            // Keep a loaded larger source when shrinking. Coalesce growth
            // during transitions without making other images wait.
            const width = Math.ceil(contentRect.width);
            if (width <= state.width) {
                cancel(target);
                continue;
            }
            const job = pending.get(target);
            if (job) job.width = width;
            else {
                const next = {width,timer:setTimeout(() => {
                    pending.delete(target);
                    if (target.isConnected && states.get(target) === state)
                        apply(target,state,next.width);
                },100)};
                pending.set(target,next);
            }
        }
    });
    function cancel(img) {
        const job = pending.get(img);
        if (job) {
            clearTimeout(job.timer);
            pending.delete(img);
        }
    }
    function apply(img,state,width) {
        if (!(width > 0) || img.getAttribute('sizes') !== state.written) return;
        state.width = Math.ceil(width);
        const size = state.width + 'px';
        if (size === state.written) return;
        state.written = size;
        img.setAttribute('sizes',size);
    }
    function inspect(img, writes) {
        const old = states.get(img);
        const sizes = img.getAttribute('sizes');
        const owned = old && sizes === old.written;
        const original = owned ? old.original : sizes;
        if (img.isConnected && /^auto\s*(,|$)/i.test(original || '') &&
            /^lazy$/i.test(img.getAttribute('loading')) &&
            img.parentElement?.localName !== 'picture' &&
            /\s\d+w(?:\s|,|$)/.test(img.getAttribute('srcset') || '')) {
            if (owned) return;
            cancel(img);
            const state = {original,written:sizes,width:0};
            states.set(img,state);
            watched.add(img);
            resize.observe(img);
            // Read all layout widths before any sizes mutation invalidates layout.
            writes.push([img,state,img.clientWidth]);
        } else if (old) {
            cancel(img);
            resize.unobserve(img);
            states.delete(img);
            watched.delete(img);
            if (owned && sizes !== original) writes.push([img,old,null]);
        }
    }
    function inspectBatch(images) {
        const writes = [];
        for (const img of images) inspect(img,writes);
        for (const [img,state,width] of writes) {
            if (width !== null) {
                if (states.get(img) === state && img.isConnected) apply(img,state,width);
            } else if (!states.has(img) && img.getAttribute('sizes') === state.written) {
                img.setAttribute('sizes',state.original);
            }
        }
    }
    const changes = documentChanges(records => {
        const roots = new Set();
        const images = new Set();
        for (const record of records) {
            if (record.type === 'attributes') {
                if (record.target.localName === 'img' && attrs.includes(record.attributeName))
                    images.add(record.target);
            } else {
                if (record.removedNodes.length)
                    for (const img of watched) if (!img.isConnected) images.add(img);
                for (const node of record.addedNodes) {
                    if (node.localName === 'img') images.add(node);
                    else if (node.firstElementChild) roots.add(node);
                }
            }
        }
        // One search of the document is cheaper than many overlapping ones.
        if (roots.size > 32) {
            for (const img of document.querySelectorAll('img[sizes]')) images.add(img);
        } else for (const root of roots) {
            if (roots.has(root.parentElement)) continue;
            for (const img of root.querySelectorAll('img[sizes]')) images.add(img);
        }
        inspectBatch(images);
    });
    const attrs = ['loading','srcset','sizes'];
    changes.observe(attrs);
    addEventListener('pagehide', () => {
        changes.disconnect();
        resize.disconnect();
        for (const img of pending.keys()) cancel(img);
    });
    addEventListener('pageshow', event => {
        if (!event.persisted) return;
        changes.observe(attrs);
        const images = document.querySelectorAll('img[sizes]');
        for (const img of images) {
            if (states.has(img)) resize.observe(img);
        }
        inspectBatch(images);
    });
})();

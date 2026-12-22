// Servo serializes inline SVG into a standalone image. Copy paint values
// that otherwise depend on the surrounding HTML document.
(() => {
    if (document.contentType !== 'text/html') return;
    const paint = '[fill="currentColor" i],[stroke="currentColor" i]';
    const inlineMask = '[style*="mask-image" i]';
    const shapes = 'svg,g,path,rect,circle,ellipse,line,polyline,polygon,stop,use';
    const effects = 'clipPath,mask,linearGradient,radialGradient';
    const selector = shapes + ',' + inlineMask + ',' + effects;
    // The older inline SVG fallback only handles intrinsic-size data URLs.
    const supported = CSS.supports('mask-image','url("data:image/svg+xml,")');
    const loading = new WeakSet();
    const external = new WeakMap();
    let generation = 0;
    // Reuse Stylo's alpha-mask tiling and positioning. Read pixels only from
    // an anonymous CORS image. Never retry a failed request with credentials.
    function externalMask(node) {
        const value = node.style.getPropertyValue('mask-image');
        const match = /^url\(["']?(https?:\/\/[^"'\s]+?)["']?\)$/i.exec(value);
        if (!match) return;
        const apply = data => node.style.setProperty('mask-image', 'url("'+data+'")',
            node.style.getPropertyPriority('mask-image'));
        const previous = external.get(node);
        if (previous?.value === value && previous.epoch === generation) {
            if (previous.data) apply(previous.data);
            return;
        }
        const image = new Image();
        const epoch = generation;
        const job = {value,epoch};
        external.set(node,job);
        image.crossOrigin = 'anonymous';
        image.onerror = () => { if (external.get(node) === job) external.delete(node); };
        image.onload = () => {
            if (epoch !== generation || external.get(node) !== job) return;
            const w = image.naturalWidth, h = image.naturalHeight;
            if (!w || !h || w > 512 || h > 512) return;
            try {
                const canvas = document.createElement('canvas');
                canvas.width = w;
                canvas.height = h;
                const ctx = canvas.getContext('2d');
                ctx.drawImage(image,0,0);
                const data = canvas.toDataURL('image/png');
                if (!data.startsWith('data:image/png;base64,') || data.length > 32768) return;
                job.data = data;
                // Hydration may temporarily clear the declaration. Cache the
                // result for reattachment, but never overwrite a newer mask.
                if (node.isConnected && !node.childNodes.length &&
                    node.style.getPropertyValue('mask-image') === value) apply(data);
            } catch { /* Canvas readback may be unavailable. */ }
        };
        image.src = match[1];
    }
    function mask(node) {
        if (loading.has(node) || node.childNodes.length || !(node instanceof HTMLElement)) return;
        const raw = node.getAttribute('style');
        if (!raw || raw.length > 32768) return;
        if (/https?:/i.test(raw)) externalMask(node);
        if (supported) return;
        const match = /^\s*(?:-webkit-)?mask-image\s*:\s*url\(\s*(['"]?)(data:image\/svg\+xml(?:;base64)?,[^"'()\\]+)\1\s*\)\s*;?\s*$/i.exec(raw);
        if (!match) return;
        const image = new Image();
        const epoch = generation;
        loading.add(node);
        image.onerror = () => loading.delete(node);
        image.onload = () => {
            loading.delete(node);
            if (epoch !== generation || !node.isConnected || node.childNodes.length ||
                node.getAttribute('style') !== raw) return;
            const w = image.naturalWidth, h = image.naturalHeight;
            if (!w || !h || w > 256 || h > 256 || node.clientWidth !== w || node.clientHeight !== h) return;
            const style = getComputedStyle(node);
            if (style.backgroundImage !== 'none' || style.backgroundColor === 'rgba(0, 0, 0, 0)') return;
            // Servo cannot draw SVG images into Canvas2D yet. Keep the mask
            // inside a standalone SVG image. Only base64 and numeric color
            // channels cross into XML, never author markup or CSS tokens.
            const color = style.backgroundColor;
            if (!/^rgba?\([\d., %]+\)$/.test(color)) return;
            let encoded;
            try {
                const data = match[2].slice(match[2].indexOf(',')+1);
                encoded = btoa(/^data:image\/svg\+xml;base64,/i.test(match[2]) ?
                    atob(data) : String.fromCharCode(...new TextEncoder().encode(decodeURIComponent(data))));
            } catch { return; }
            const size = 'width="'+w+'" height="'+h+'"';
            const svg = '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '+size+'>'+
                '<defs><mask id="m" mask-type="alpha"><image '+size+' xlink:href="data:image/svg+xml;base64,'+
                encoded+'"/></mask></defs><rect '+size+' fill="'+color+'" mask="url(#m)"/></svg>';
            node.style.background = 'url("data:image/svg+xml;base64,'+btoa(svg)+'") center / 100% 100% no-repeat';
        };
        image.src = match[2];
    }
    const pending = new Set();
    const owned = new WeakMap();
    const mirrors = new WeakMap();
    const repaints = new WeakSet();
    const defaults = {
        fill:'rgb(0, 0, 0)', stroke:'none', 'stroke-width':'1px',
        'fill-opacity':'1', 'stroke-opacity':'1', 'fill-rule':'nonzero',
        'stop-color':'rgb(0, 0, 0)', 'stop-opacity':'1', opacity:'1'
    };
    const attributes = Object.keys(defaults);
    // Presentation attributes can contain variables even when Servo's
    // computed fill has already fallen back to black. Only allow literal
    // colors, alpha and typed fragments inside the same SVG image.
    function resolve(value, style, key, node) {
        for (let i=0; i<6 && value.startsWith('var('); i++) {
            const m = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.*))?\)$/.exec(value);
            if (!m) return null;
            value = style.getPropertyValue(m[1]).trim() || m[2]?.trim() || '';
        }
        if (key === 'opacity' || key.endsWith('-opacity')) {
            const match = /^([+-]?(?:\d*\.\d+|\d+)(?:e[+-]?\d+)?)(%?)$/i.exec(value);
            if (!match) return null;
            const alpha = Number(match[1]) / (match[2] ? 100 : 1);
            return Number.isFinite(alpha) ? String(Math.max(0, Math.min(1, alpha))) : null;
        }
        if (key === 'mask' || key === 'clip-path' || key === 'fill' || key === 'stroke') {
            const ref = /^url\(\s*(['"]?)#([\w-]+)\1\s*\)$/i.exec(value);
            if (ref) {
                const target = document.getElementById(ref[2]);
                if (!target || target.namespaceURI !== node.namespaceURI ||
                    target.closest('svg') !== node.closest('svg')) return null;
                const type = target.localName;
                const valid = key === 'mask' ? type === 'mask' :
                    key === 'clip-path' ? type === 'clipPath' :
                    type === 'linearGradient' || type === 'radialGradient';
                return valid ? 'url(#'+ref[2]+')' : null;
            }
        }
        if (key !== 'fill' && key !== 'stroke' && key !== 'stop-color') return null;
        if (value.toLowerCase() === 'currentcolor') return style.color;
        if (value === 'none' || value === 'transparent') return value;
        if (!/^(?:#[\da-f]{3,8}|[a-z]+|(?:rgb|hsl)a?\([\d., %+-]+\))$/i.test(value)) return null;
        return CSS.supports('color',value) ? value : null;
    }
    const properties = [...attributes,'mask','clip-path'];
    function mirror(node, writes, styleFor) {
        const style = styleFor(node);
        let parentStyle;
        const previous = mirrors.get(node);
        const stop = node.localName === 'stop';
        for (const key of properties) {
            if (stop !== key.startsWith('stop-')) continue;
            // The root's opacity is applied by WebRender. Avoid baking it
            // twice, or freezing an animation at a single sampled frame.
            if (key === 'opacity' && (node.localName === 'svg' || style.animationName !== 'none')) continue;
            const actual = node.getAttribute(key);
            const last = previous?.get(key);
            const original = last && last.value === actual ? last.original : actual;
            const variable = original?.trim().startsWith('var(');
            if (original !== null && !variable) {
                previous?.delete(key);
                continue;
            }
            let next = original;
            if (variable) {
                next = resolve(original.trim(),style,key,node) ?? original;
            } else {
                if (key === 'mask' || key === 'clip-path') continue;
                const value = style.getPropertyValue(key);
                if (value && value !== defaults[key] && !/url\(/i.test(value)) {
                    // Let SVG inherit from its own parent. Copying a computed
                    // child fill can flatten an author's color/currentColor pair.
                    if (!stop && key !== 'opacity' && node.parentElement?.namespaceURI === 'http://www.w3.org/2000/svg') {
                        parentStyle ??= styleFor(node.parentElement);
                        if (value === parentStyle.getPropertyValue(key)) continue;
                    }
                    next = value;
                }
            }
            if (actual !== next) writes.push([node,key,next,original]);
        }
    }
    const changedRoots = new Set();
    const scans = new Map();
    let refreshAll = false;
    let frame = 0;
    function flush() {
        frame = 0;
        if (document.hidden) {
            discardWork();
            return;
        }
        const deadline = performance.now() + 2;
        if (refreshAll) {
            refreshAll = false;
            scans.clear();
            scan(document,true);
        } else {
            let visited = 0;
            for (const [root,reset] of scans) {
                if (visited && (visited >= 32 || performance.now() >= deadline)) break;
                visited++;
                scans.delete(root);
                if (root.isConnected) scan(root,reset);
            }
        }
        // Share computed values only during this frame's read phase. Writes
        // below and subsequent author changes must see a fresh cascade.
        const styles = new Map();
        function styleFor(node) {
            if (!styles.has(node)) styles.set(node,getComputedStyle(node));
            return styles.get(node);
        }
        const writes = [];
        const dirty = new Set(changedRoots);
        changedRoots.clear();
        let count = 0;
        for (const node of pending) {
            if (count && (count >= 32 || performance.now() >= deadline)) break;
            pending.delete(node);
            count++;
            if (!node.isConnected) continue;
            if (repaints.delete(node)) markRoot(node,dirty);
            mirror(node,writes,styleFor);
            if (node.localName !== 'svg') continue;
            const svg = node;
            if (!svg.matches(paint) && !svg.querySelector(paint)) continue;
            const before = svg.getAttribute('color');
            if (before !== null && owned.get(svg) !== before) continue;
            const color = styleFor(svg).color;
            if (before === null && color === 'rgb(0, 0, 0)') continue;
            if (color && color !== before) writes.push([svg,'color',color,null]);
        }
        for (const [node,key,value,original] of writes) {
            if (key === 'color') owned.set(node,value);
            else {
                if (!mirrors.has(node)) mirrors.set(node,new Map());
                mirrors.get(node).set(key,{value,original});
            }
            if (value === null) node.removeAttribute(key);
            else node.setAttribute(key,value);
            markRoot(node,dirty);
        }
        // de9da00 caches the serialized SVG at the root. A descendant's
        // attribute change alone does not invalidate that cached image.
        // Touch the root once per batch without leaving a marker in the XML.
        for (const root of dirty) {
            if (!root.isConnected || root.hasAttribute('data-wisp-paint')) continue;
            root.setAttribute('data-wisp-paint','');
            root.removeAttribute('data-wisp-paint');
        }
        schedule();
    }
    function markRoot(node,dirty) {
        let root = node.closest('svg');
        while (root?.parentElement?.closest('svg')) root = root.parentElement.closest('svg');
        if (root && root !== node) dirty.add(root);
    }
    function schedule() {
        if ((refreshAll || scans.size || pending.size || changedRoots.size) && !frame && !document.hidden) frame = requestAnimationFrame(flush);
    }
    function collect(node, reset = false) {
        if (node.nodeType !== 1) return;
        if (node.matches(inlineMask)) mask(node);
        if (node.namespaceURI !== 'http://www.w3.org/2000/svg') return;
        if (node.matches(effects)) {
            effectChanges.observe(node,effectOptions);
            markRoot(node,changedRoots);
            return;
        }
        if (!node.matches(shapes)) return;
        // Re-read the cascade after a theme or class change without the
        // presentation attributes we supplied. Preserve later author edits.
        if (reset) {
            const values = mirrors.get(node);
            if (values) for (const [key,{value,original}] of values) {
                if (node.getAttribute(key) !== value || original !== null) continue;
                node.removeAttribute(key);
                repaints.add(node);
                values.delete(key);
            }
        }
        pending.add(node);
        if (node.matches(paint) && node.ownerSVGElement) pending.add(node.ownerSVGElement);
    }
    function scan(root, reset = false) {
        collect(root,reset);
        if (root.firstElementChild) for (const node of root.querySelectorAll(selector)) {
            // A subtree may have been queued before its ancestor. A simple
            // insertion scan cannot replace a pending cascade reset.
            if (reset || scans.get(node) === false) scans.delete(node);
            collect(node,reset);
        }
    }
    function queueScan(root,reset) {
        if (refreshAll || !root.isConnected) return;
        // Ordinary text rows and images often arrive by the hundreds. They
        // cannot contain SVG, and a later child insertion gets its own record.
        if (!root.firstElementChild && root.namespaceURI !== 'http://www.w3.org/2000/svg' &&
            (supported || !root.matches(inlineMask))) return;
        // A new subtree scan must not downgrade a queued cascade reset.
        if (scans.has(root)) {
            if (reset) scans.set(root,true);
            return;
        }
        // Cap ancestor lookup on deeply nested documents. Missing a distant
        // ancestor only costs a redundant scan.
        let parent = root.parentElement;
        for (let depth=0; parent && depth<12; depth++, parent=parent.parentElement) {
            if (scans.has(parent) && (!reset || scans.get(parent))) return;
        }
        scans.set(root,reset);
    }
    // Avoid observing every layout resize and animated path on the page.
    // Only these definition subtrees need geometry-driven cache invalidation.
    const effectOptions = {subtree:true,childList:true,attributeFilter:[
        'offset','x','y','width','height','x1','x2','y1','y2','cx','cy','r','rx','ry',
        'fx','fy','d','points','transform','gradientTransform','gradientUnits','spreadMethod',
        'maskUnits','maskContentUnits','clipPathUnits'
    ]};
    const effectChanges = new MutationObserver(records => {
        if (document.hidden) return;
        for (const {target} of records) {
            if (target.isConnected) markRoot(target,changedRoots);
        }
        schedule();
    });
    const changes = documentChanges(records => {
        if (document.hidden) return;
        for (const record of records) {
            if (record.type === 'attributes') {
                const node = record.target;
                if (record.attributeName === 'style' && /mask-image/i.test(node.getAttribute('style'))) mask(node);
                if (node.namespaceURI !== 'http://www.w3.org/2000/svg') continue;
                if (record.attributeName === 'class' || record.attributeName === 'style') {
                    queueScan(node,true);
                    continue;
                }
                const last = mirrors.get(node)?.get(record.attributeName);
                if (last && node.getAttribute(record.attributeName) === last.value) continue;
                repaints.add(node);
                collect(node);
            }
            else for (const node of record.addedNodes) {
                if (node.nodeType === 1) queueScan(node,false);
            }
        }
        schedule();
    });
    function discardWork() {
        scans.clear();
        pending.clear();
        changedRoots.clear();
        refreshAll = false;
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
    }
    function refresh() {
        if (document.hidden) {
            discardWork();
            return;
        }
        refreshAll = true;
        schedule();
    }
    const theme = matchMedia('(prefers-color-scheme: dark)');
    // Limit class tracking to the usual theme roots, not every animated element.
    const themeChanges = new MutationObserver(refresh);
    function start() {
        changes.observe([...properties,'class','style']);
        for (const root of [document.documentElement,document.body]) {
            if (root) themeChanges.observe(root,{attributeFilter:['class','data-theme','data-color-mode']});
        }
        document.addEventListener('visibilitychange',refresh);
        theme.addEventListener('change',refresh);
        refresh();
    }
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded',start,{once:true});
    else start();
    addEventListener('pagehide', () => {
        generation++;
        document.removeEventListener('DOMContentLoaded',start);
        document.removeEventListener('visibilitychange',refresh);
        theme.removeEventListener('change',refresh);
        changes.disconnect();
        effectChanges.disconnect();
        themeChanges.disconnect();
        discardWork();
    });
    addEventListener('pageshow', e => { if (e.persisted) start(); });
})();

// Desktop tests only. Keep a bounded record without collecting page URLs.
(() => {
    if (window !== top) return;
    const marks = {}, errors = [], now = () => Math.round(performance.now());
    const mark = key => { marks[key] = now(); };
    mark('probe');
    // Timer lateness includes layout, script and scheduling delays.
    let due = now() + 50;
    marks.late50 = marks.maxDelay = marks.samples = 0;
    setTimeout(function sample() {
        const t = now(), delay = t - due;
        marks.samples++;
        marks.maxDelay = Math.max(marks.maxDelay, delay);
        if (delay >= 50) marks.late50++;
        if (t - marks.probe >= 8000) return;
        due = t + 50;
        setTimeout(sample, 50);
    }, 50);
    const media = {created:0, removed:0, src:0, starts:0, metadata:0, playing:0, errors:0};
    const seen = new WeakSet();
    if (location.origin === 'https://github.com') {
        window.__wispMediaReport = () => JSON.stringify({media,errors});
        const count = (node, removed) => {
            if (node.nodeType !== 1) return;
            for (const video of node.localName === 'video' ? [node] : node.querySelectorAll('video')) {
                if (removed) media.removed++;
                else if (!seen.has(video)) {
                    seen.add(video);
                    media.created++;
                }
            }
        };
        new MutationObserver(records => {
            for (const r of records) {
                if (r.type === 'attributes' && r.target.localName === 'video') media.src++;
                for (const node of r.addedNodes) count(node,false);
                for (const node of r.removedNodes) count(node,true);
            }
        }).observe(document,{subtree:true,childList:true,attributeFilter:['src']});
        for (const [name, key] of Object.entries({loadstart:'starts',loadedmetadata:'metadata',playing:'playing',error:'errors'}))
            document.addEventListener(name, e=>{if (e.target.localName==='video') media[key]++;},true);
    }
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
        const paints = entries('paint');
        const milestones = ['first-contentful-paint', 'first-paint'].map(name =>
            [name, paints.find(p => p.name === name)?.startTime]);
        milestones.push(['DOMContentLoaded', marks.DOMContentLoaded], ['load', marks.load]);
        const [milestone, atMs] = milestones.find(([,t]) => Number.isFinite(t) && t > 0)
            || [null, null];
        // Resource Timing only exposes recorded entries. A zero timestamp may be redacted.
        const early = resources.filter(r => atMs !== null && Number.isFinite(r.startTime)
            && r.startTime >= 0 && r.startTime <= atMs);
        const ttfb = r => Number.isFinite(r.requestStart) && r.requestStart > 0 &&
            Number.isFinite(r.responseStart) && r.responseStart >= r.requestStart
            ? r.responseStart - r.requestStart : null;
        const waits = early.map(ttfb).filter(Number.isFinite).sort((a,b) => a-b);
        const percentile = p => waits[Math.ceil(waits.length * p) - 1] ?? null;
        const earlyNetwork = {milestone, atMs, navigationTtfbMs:ttfb(navigation),
            started: atMs === null ? null : early.length,
            completed: atMs === null ? null : early.filter(r => Number.isFinite(r.responseEnd)
                && r.responseEnd > 0 && r.responseEnd <= atMs).length,
            ttfbSamples:waits.length, p50Ms:percentile(.5), p95Ms:percentile(.95)};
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
        const layout = {viewport: [innerWidth,innerHeight], width: document.documentElement.scrollWidth};
        // Sample only in the test harness. No source URLs or form values.
        layout.imageScale = [];
        for (let i=0; i<Math.min(64,document.images.length); i++) {
            const img = document.images[i], r = img.getBoundingClientRect();
            if (!r.width || !r.height || r.bottom<=0 || r.top>=innerHeight) continue;
            const css = getComputedStyle(img);
            layout.imageScale.push({
                state: !img.complete ? 'pending' : img.naturalWidth ? 'decoded' :
                    img.currentSrc || img.getAttribute('src') ? 'failed' : 'empty',
                svg: /^(data:image\/svg\+xml)|\.svg([?#]|$)/i.test(img.currentSrc),
                intrinsic:[img.naturalWidth,img.naturalHeight],
                device:[r.width*devicePixelRatio,r.height*devicePixelRatio],
                fit:css.objectFit, rendering:css.imageRendering
            });
        }
        if (location.origin === 'https://github.com') {
            const describe = node => {
                const r = node.getBoundingClientRect(), s = getComputedStyle(node);
                return [node.localName, String(node.className).slice(0,64),
                    ...[r.x,r.y,r.width,r.height].map(Math.round), s.opacity, s.overflow, s.transform, s.objectFit];
            };
            const chain = (node, limit = 8) => {
                const result = [];
                for (;node && result.length < limit;node=node.parentElement) result.push(describe(node));
                return result;
            };
            layout.hero = chain(document.querySelector('main h1'));
            const bg = document.querySelector('main [class*="Background__"] svg');
            if (bg) {
                layout.svg = [bg,...bg.querySelectorAll('*')].slice(0,30).map(node => {
                    const s = getComputedStyle(node);
                    return [node.localName, node.getAttribute('class'),node.getAttribute('fill'),
                        s.fill,node.getAttribute('stroke'),s.stroke,s.strokeWidth,s.opacity,
                        node.getAttribute('style')?.slice(0,110),node.getAttribute('mask')];
                });
            }
            const form = document.querySelector('main form[action="/signup"]');
            if (form) {
                const box = form.closest('[class*="Intro__content"]');
                const field = form.querySelector('input[type="email"]');
                const submit = form.querySelector('button');
                layout.signup = {
                    direction:getComputedStyle(form).flexDirection,
                    name:box && getComputedStyle(box).getPropertyValue('container-name'),
                    width:box && box.style.getPropertyValue('--wisp-cq-width'),
                    field:field && describe(field),
                    submit:submit && describe(submit)
                };
            }
            layout.media = [...document.querySelectorAll('main [class^="Product__media__"]')]
                .slice(0,6).map(n => chain(n.querySelector('video, img') || n,6));
            layout.videos = [...document.querySelectorAll('main video')].slice(0,6)
                .map(v=>[v.readyState,v.paused,v.muted,v.videoWidth,v.videoHeight,v.duration,v.currentTime]);
        }
        // Capture geometry and paint inputs, never text, URLs or path data.
        const inspect = n => {
            const r = n.getBoundingClientRect(), s = getComputedStyle(n);
            return {tag:n.localName, box:[r.x,r.y,r.width,r.height].map(Math.round),
                display:s.display, visibility:s.visibility, opacity:s.opacity,
                color:s.color, fill:s.fill, masked:!!s.maskImage && s.maskImage !== 'none',
                shadow:!!n.shadowRoot, hidden:n.hasAttribute('hidden'), children:n.childElementCount};
        };
        const icons = {};
        if (location.hostname === 'www.google.com') {
            icons.clips = [];
            for (const n of document.querySelectorAll('span,div,i')) {
                const r=n.getBoundingClientRect();
                if (!r.width || !r.height || r.width>512 || r.height>128 || r.bottom<=0 || r.top>=innerHeight) continue;
                const s=getComputedStyle(n);
                const polygon=s.clipPath?.startsWith('polygon(');
                if (!polygon && !s.maskImage?.startsWith('url')) continue;
                icons.clips.push({box:inspect(n).box,polygon,gradient:s.backgroundImage.startsWith('linear-gradient')});
                if (icons.clips.length===12) break;
            }
        }
        icons.aspect = Array.from(document.querySelectorAll('svg[viewBox]')).slice(0,250)
            .filter(svg => {
                const r = svg.getBoundingClientRect();
                return r.width>0 && r.height>0 && r.width<=48 && r.height<=48 &&
                    Math.abs(r.width-r.height)>1 && r.bottom>0 && r.top<innerHeight;
            }).slice(0,12).map(svg=>({
                box:inspect(svg).box, viewBox:svg.getAttribute('viewBox'),
                aspect:svg.getAttribute('preserveAspectRatio')
            }));
        const mini = document.querySelector('ytd-mini-guide-entry-renderer');
        if (mini) {
            icons.parts = Array.from(mini.querySelectorAll('*')).slice(0,25).map(n => ({
                ...inspect(n), id:n.id, cls:n.getAttribute('class'),
                inline:n.style?.display, before:getComputedStyle(n,'::before').display
            }));
            const node = mini.querySelector('yt-icon');
            const rules = icons.displayRules = [];
            let remaining = 40000;
            function scan(list) {
                for (const rule of list) {
                    if (--remaining <= 0 || rules.length >= 20) break;
                    if (rule.style?.display && rule.selectorText && node.matches(rule.selectorText))
                        rules.push([rule.selectorText.slice(0,180),rule.style.display]);
                    if (rule.cssRules) scan(rule.cssRules);
                }
            }
            if (node) for (const sheet of document.styleSheets) {
                try { scan(sheet.cssRules); } catch { /* Cross-origin stylesheets can be opaque. */ }
            }
        }
        const groups = location.hostname === 'www.youtube.com'
            ? {mini:'ytd-mini-guide-entry-renderer', guide:'ytd-guide-entry-renderer',
               header:'ytd-masthead yt-icon'}
            : {nav:'header svg', content:'main svg'};
        for (const [key,selector] of Object.entries(groups)) {
            icons[key] = Array.from(document.querySelectorAll(selector)).slice(0,6).map(row => {
                const root = row.shadowRoot || row;
                const icon = root.querySelector('yt-icon') || row;
                const tree = icon.shadowRoot || icon;
                const svg = icon.localName === 'svg' ? icon : tree.querySelector('svg');
                const path = svg?.querySelector('path,use');
                const img = tree.querySelector('img');
                const chain = [];
                for (let n = path || svg || img || icon; n && chain.length < 10; n = n.parentElement) {
                    chain.push(inspect(n));
                    if (n === row) break;
                }
                const iconOnly = key === 'mini' && !!row.data?.icon && !row.data.thumbnail;
                return {row:inspect(row), chain, iconOnly, viewBox:svg?.getAttribute('viewBox'),
                    paths:svg?.querySelectorAll('path').length, pathLength:path?.getAttribute('d')?.length,
                    image:img && [img.complete,img.naturalWidth,img.naturalHeight]};
            });
        }
        return JSON.stringify({marks, errors, media, layout, icons, dpr:devicePixelRatio, ready: document.readyState,
            heading,thumbs,earlyNetwork,
            responseStart: navigation.responseStart, responseEnd: navigation.responseEnd,
            paint: paints.map(p=>[p.name,Math.round(p.startTime)]),
            samples: durations.length, longest: durations.slice(-3),
            scripts: document.scripts.length, results: document.querySelectorAll('ytd-video-renderer').length,
            fonts: typeof document.fonts, resize:typeof ResizeObserver, db:typeof indexedDB,
            crypto:typeof crypto.subtle, idle:typeof requestIdleCallback});
    };
})();

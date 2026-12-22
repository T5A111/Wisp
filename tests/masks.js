(() => {
    const out = [];
    for (const node of document.querySelectorAll('body *')) {
        for (const pseudo of [null, '::before', '::after']) {
            const s = getComputedStyle(node, pseudo);
            const m = s.getPropertyValue('mask-image');
            if (!m || m === 'none') continue;
            const r = node.getBoundingClientRect();
            if (!r.width || !r.height || r.top > innerHeight) continue;
            out.push([node.tagName, pseudo || '', String(node.className).slice(0, 50),
                Math.round(r.x), Math.round(r.y), s.width, s.height, m.slice(0, 90),
                s.maskSize, s.maskRepeat, s.maskPosition, s.backgroundColor,
                s.backgroundImage.slice(0, 30), s.maskMode, s.maskOrigin, s.maskClip]);
            if (out.length > 40) return JSON.stringify(out);
        }
    }
    return JSON.stringify(out);
})()

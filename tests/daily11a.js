(() => {
    const started = performance.now();
    const body = document.body;
    const text = body?.innerText || "";
    const images = Array.from(document.images).filter(img => {
        const r = img.getBoundingClientRect();
        return r.width && r.height && r.bottom > 0 && r.top < innerHeight &&
            r.right > 0 && r.left < innerWidth;
    });
    const masks = {};
    const geometry = [];
    const elements = body?.getElementsByTagName("*") || [];
    for (let i = 0; i < Math.min(elements.length, 180); ++i) {
        const node = elements[i];
        if (!node.getClientRects().length) continue;
        for (const pseudo of [null, "::before", "::after"]) {
            const style = getComputedStyle(node, pseudo);
            const value = style.getPropertyValue("mask-image");
            if (!value || value === "none") continue;
            const kind = /data:image\/svg/i.test(value) ? "svg" :
                /https?:/i.test(value) ? "external" : "other";
            const key = kind + (pseudo || "");
            masks[key] = (masks[key] || 0) + 1;
            if (geometry.length < 8) geometry.push([key, style.width, style.height,
                style.maskSize, style.maskPosition, style.maskRepeat,
                value.includes(location.origin + "/"), node.getBoundingClientRect().x,
                style.backgroundImage.slice(0, 4), style.backgroundColor, style.maskMode,
                value.match(/\.(svg|png|webp|php)\b/i)?.[1], style.filter, node.tagName]);
        }
    }
    const sample = {
        cacheStorage: typeof window.caches?.open === "function",
        autoImages: document.querySelectorAll('img[loading=lazy][srcset][sizes]').length,
        sampleCostMs: Math.round(performance.now() - started),
        diagnostics: window.__wispDailyStats, masks, geometry, sampledMs: Math.round(performance.now()),
        host: location.hostname, state: document.readyState, chars: text.length,
        title: document.title.slice(0, 100), links: document.links.length,
        images: images.length, decoded: images.filter(i => i.naturalWidth > 0).length,
        inputs: document.querySelectorAll("input:not([type=hidden]),textarea,[contenteditable=true]").length,
        before: scrollY, max: (document.scrollingElement?.scrollHeight || 0) - innerHeight,
        width: innerWidth, height: innerHeight
    };
    window.scrollBy(0, 400);
    return JSON.stringify(sample);
})()

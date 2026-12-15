// The host serializes the search string as UTF-16 code units, never source text.
((units, index) => {
    const needle = String.fromCharCode(...units).toLowerCase();
    const selection = window.getSelection();
    selection.removeAllRanges();
    if (!needle || !document.body) return "0 / 0";
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const hits = [];
    for (let node; (node = walker.nextNode()) && hits.length < 10000;) {
        if (node.parentElement.closest("script,style,noscript,template,textarea,[hidden]")) continue;
        const text = node.data.toLowerCase();
        for (let i = text.indexOf(needle); i !== -1 && hits.length < 10000; i = text.indexOf(needle, i + needle.length)) {
            if (i + needle.length > node.length) continue;
            const r = document.createRange();
            r.setStart(node, i);
            r.setEnd(node, i + needle.length);
            if (r.getClientRects().length) hits.push(r);
        }
    }
    if (!hits.length) return "0 / 0";
    index = ((index % hits.length) + hits.length) % hits.length;
    const hit = hits[index];
    selection.addRange(hit);
    const box = hit.getBoundingClientRect();
    window.scrollBy(box.left < 0 || box.right > innerWidth ? box.left - innerWidth / 2 : 0, box.top - innerHeight / 2);
    return (index + 1) + " / " + hits.length;
})

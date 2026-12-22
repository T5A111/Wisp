((step, a, b) => {
    // Runs in the page that is printed, once for each step.
    const KEY = Symbol.for('wisp.print'), here = window[KEY] || (window[KEY] = {});
    const target = () => here.active || window;
    const set = (style, name, value) => {
        here.undo.push([style, name, style.getPropertyValue(name), style.getPropertyPriority(name)]);
        style.setProperty(name, value, 'important');
    };
    const event = (w, name) => { try { w.dispatchEvent(new w.Event(name)); } catch (_) {} };
    // Servo lays out for screens only, so choose the rules for paper here.
    const paper = text => text.split(',').map(query => {
        const type = /^\s*(not\s+|only\s+)?(print|screen)\b/i.exec(query);
        if (!type) return query;
        const not = /^not/i.test(type[1] || ''), print = /print/i.test(type[2]);
        if (not) return print ? 'not all' : 'all';
        return print ? query.replace(type[0], 'all') : 'not all';
    }).join(',');
    const media = list => {
        try {
            const old = list?.mediaText, next = old && paper(old);
            if (old && next !== old) { here.media.push([list, old]); list.mediaText = next; }
        } catch (_) {}
    };
    const rules = sheet => {
        media(sheet.media);
        let list;
        try { list = sheet.cssRules; } catch (_) { return; }
        for (const rule of list || []) {
            if (rule.styleSheet) rules(rule.styleSheet);
            else { if (rule.media) media(rule.media); if (rule.cssRules) nested(rule); }
        }
    };
    const nested = group => {
        for (const rule of group.cssRules) { if (rule.media) media(rule.media); if (rule.cssRules) nested(rule); }
    };
    if (step === 'begin') {
        if (here.undo) return 'busy';
        const frame = here.frame;
        here.frame = null;
        here.undo = []; here.media = []; here.fixed = []; here.active = null;
        if (frame) try {
            // Only the frame that called print() goes on the paper.
            const element = frame.frameElement;
            if (element?.isConnected) {
                const wanted = {display: 'block', visibility: 'visible', position: 'fixed', left: '0', top: '0', width: '100vw',
                    height: '100vh', 'max-width': 'none', 'max-height': 'none', margin: '0', border: '0', padding: '0', opacity: '1',
                    transform: 'none', 'z-index': '2147483647', background: '#fff'};
                for (const name in wanted) set(element.style, name, wanted[name]);
                here.active = frame;
            }
        } catch (_) {}
        const w = target(), d = w.document;
        here.scroll = [w.scrollX, w.scrollY];
        event(w, 'beforeprint');
        for (const sheet of d.styleSheets) rules(sheet);
        for (const image of d.querySelectorAll('img[loading=lazy]')) image.loading = 'eager';
        return 'ok';
    }
    if (!here.undo) return 'gone';
    const w = target(), d = w.document;
    if (step === 'end') {
        for (const [list, old] of here.media.reverse()) try { list.mediaText = old; } catch (_) {}
        for (const [style, name, value, priority] of here.undo.reverse()) style.setProperty(name, value, priority);
        w.scrollTo(...here.scroll);
        delete window[KEY];
        event(w, 'afterprint');
        return 'ok';
    }
    // step 'cut': a is the top of the sheet, b its size as [width, height].
    for (const view of new Set([window, w]))
        if (Math.abs(view.innerWidth - b[0]) > 2 || Math.abs(view.innerHeight - b[1]) > 2) return 'wait';
    if (a === 0) {
        here.breaks = [];
        for (const element of d.querySelectorAll('body *')) {
            const style = w.getComputedStyle(element);
            if (element !== here.active && style.position === 'fixed') here.fixed.push(element);
            if (style.position === 'sticky') {
                set(element.style, 'position', 'relative');
                for (const side of ['top', 'bottom', 'left', 'right']) set(element.style, side, 'auto');
            }
            const before = style.breakBefore || style.pageBreakBefore, after = style.breakAfter || style.pageBreakAfter;
            if (/^(always|page|left|right)$/.test(before)) here.breaks.push([element, 0]);
            if (/^(always|page|left|right)$/.test(after)) here.breaks.push([element, 1]);
        }
    } else {
        // A fixed bar would cover the text below it on every further sheet.
        for (const element of here.fixed.splice(0)) set(element.style, 'visibility', 'hidden');
    }
    const root = d.scrollingElement || d.documentElement, height = w.innerHeight;
    const total = Math.max(root.scrollHeight, 1);
    w.scrollTo({left: 0, top: a, behavior: 'instant'});
    const top = a - w.scrollY;
    let end = Math.min(height, top + total - a), last = a + height >= total - 1;
    for (const [element, after] of here.breaks) {
        const box = element.getBoundingClientRect(), at = after ? box.bottom : box.top;
        if (at > top + 2 && at < end - (last && after ? 2 : 0)) { end = at; last = false; }
    }
    if (!last) {
        // Move the end of the sheet above any line or picture that it crosses.
        const WHOLE = /^(IMG|SVG|CANVAS|VIDEO|TR|BUTTON|INPUT|SELECT|TEXTAREA|IFRAME)$/i;
        let cut = end;
        for (let round = 0; round < 12; round++) {
            let next = cut;
            const seen = new Set();
            for (let x = 4; x < w.innerWidth; x += 8) {
                for (let e = d.elementFromPoint(x, cut - .5); e && !seen.has(e) && e !== d.body; e = e.parentElement) {
                    seen.add(e);
                    const box = e.getBoundingClientRect();
                    if (WHOLE.test(e.tagName) && box.top < cut - .5 && box.bottom > cut + .5 && box.top > top + height / 2) next = Math.min(next, box.top);
                    for (const node of e.childNodes) {
                        if (node.nodeType !== 3 || !node.data.trim()) continue;
                        const range = d.createRange();
                        range.selectNodeContents(node);
                        for (const line of range.getClientRects())
                            if (line.top < cut - .5 && line.bottom > cut + .5 && line.top > top + height / 2) next = Math.min(next, line.top);
                    }
                }
            }
            if (next === cut) break;
            cut = next;
        }
        end = cut;
    }
    return [top, Math.max(1, end - top), total].join();
})

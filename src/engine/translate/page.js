// Finds the text of a page and replaces it by its translation. Wisp calls this again and
// again: with the last translations it returns the next texts, those in view first.
// Elements are never replaced and text nodes stay in use, so that the page keeps working.
((command, from, to, answers) => {
    const key = '__wispTranslation';
    const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'TEXTAREA', 'CODE', 'PRE',
        'KBD', 'SAMP', 'IFRAME', 'OBJECT', 'CANVAS', 'VIDEO', 'AUDIO', 'MATH', 'svg', 'math']);
    const INLINE = new Set(['A', 'ABBR', 'B', 'BDI', 'BDO', 'CITE', 'DEL', 'DFN', 'EM', 'FONT',
        'I', 'INS', 'LABEL', 'MARK', 'Q', 'S', 'SMALL', 'SPAN', 'STRONG', 'SUB', 'SUP', 'TIME',
        'U', 'VAR']);
    const LETTER = /\p{L}/u;
    const EAST = /[\p{sc=Han}\p{sc=Hira}\p{sc=Kana}\p{sc=Hang}]/u;
    const LONGEST = 4000;

    // The language of the text, by its letters and its most common words.
    const detect = () => {
        const said = (document.documentElement.lang || '').toLowerCase();
        const text = (document.body?.innerText || '').slice(0, 6000);
        const count = pattern => (text.match(pattern) || []).length;
        const letters = count(/\p{L}/gu);
        if (letters < 5) return '';
        const kana = count(/[\p{sc=Hira}\p{sc=Kana}]/gu);
        const han = count(/\p{sc=Han}/gu);
        const hangul = count(/\p{sc=Hang}/gu);
        if (kana > 5 && kana * 12 > han) return 'ja';
        if (hangul * 3 > letters) return 'ko';
        if (han * 3 > letters) {
            const simple = count(/[这说们国时会对发个为来过还没开关门问题应该样东车书长马]/gu);
            const full = count(/[這說們國時會對發個為來過還沒開關門問題應該樣東車書長馬]/gu);
            if (simple === full) return /^zh-(cn|hans|sg)/.test(said) ? 'zh-Hans' : 'zh-Hant';
            return simple > full ? 'zh-Hans' : 'zh-Hant';
        }
        const base = said.split(/[-_]/)[0];
        for (const [script, names] of [
            [/\p{sc=Cyrillic}/gu, ['ru', 'uk', 'bg', 'sr', 'be']], [/\p{sc=Arabic}/gu, ['ar', 'fa', 'ur']],
            [/\p{sc=Hebrew}/gu, ['he']], [/\p{sc=Greek}/gu, ['el']], [/\p{sc=Thai}/gu, ['th']],
            [/\p{sc=Devanagari}/gu, ['hi', 'mr']], [/\p{sc=Bengali}/gu, ['bn']], [/\p{sc=Tamil}/gu, ['ta']],
        ]) {
            if (count(script) * 2 > letters) return names.includes(base) ? base : names[0];
        }
        const common = {
            en: 'the and of to in is that for with are this you',
            es: 'el los las que del por una con para es como más',
            fr: 'le les des est et une dans pour que vous sur pas',
            de: 'der die und das ist den mit nicht ein auch auf für',
            it: 'il che di della per una sono con gli non del è',
            pt: 'os que uma para com não por mais das como ao em',
            nl: 'de het een van en dat niet voor met zijn ook op',
            pl: 'nie się na jest że do to jak dla od po czy',
            tr: 'bir ve bu için ile da de çok olarak daha gibi en',
            vi: 'và của là có không được cho người một trong các những',
            id: 'yang dan di untuk dengan ini dari itu tidak pada adalah ke',
            sv: 'och att det som är på inte för med till den ett',
        };
        const words = new Map();
        for (const word of text.toLowerCase().match(/\p{L}+/gu) || []) {
            words.set(word, (words.get(word) || 0) + 1);
        }
        const score = name => common[name].split(' ').reduce((sum, word) => sum + (words.get(word) || 0), 0);
        const best = Object.keys(common).sort((a, b) => score(b) - score(a))[0];
        // Many pages say English because nobody changed it.
        if (!base || base in common) return score(best) > 0 || !base ? best : base;
        return base === 'no' ? 'nb' : base;
    };

    if (command === 'detect') return detect();

    let state = window[key];
    if (command === 'stop') {
        state?.stop();
        delete window[key];
        return '';
    }
    if (!state) {
        if (!document.body) return '';
        state = start();
        Object.defineProperty(window, key, {value: state, configurable: true});
    }
    for (const [id, text] of answers || []) state.apply(id, text);
    return JSON.stringify(state.next());

    function start() {
        const east = /^(ja|ko|zh)/.test(from);
        const wanted = text => east ? EAST.test(text) : LETTER.test(text.replace(/[\p{sc=Han}\p{sc=Hira}\p{sc=Kana}\p{sc=Hang}]/gu, ''));
        const waiting = new Set();
        const asked = new Map();
        // What each text node showed, and what it shows now.
        const before = new Map();
        const orders = [];
        const added = [];
        let last = 0;

        const inline = element => {
            if (!INLINE.has(element.tagName) || element.shadowRoot) return false;
            const display = getComputedStyle(element).display;
            return display.startsWith('inline') || display === 'contents';
        };
        const plain = element => {
            for (const child of element.children) {
                if (child.tagName === 'SUP' || skipped(child) || !inline(child) || !plain(child)) return false;
            }
            return true;
        };
        function skipped(element) {
            return SKIP.has(element.tagName) || element.isContentEditable ||
                element.getAttribute('translate') === 'no' || element.classList.contains('notranslate');
        }
        const done = node => before.has(node) && before.get(node).now === node.data;

        // Text and inline elements next to each other are translated together.
        const collect = root => {
            if (root.nodeType === Node.TEXT_NODE) root = root.parentNode;
            if (!root || root.nodeType === Node.ELEMENT_NODE && skipped(root)) return;
            if (root.shadowRoot) {
                collect(root.shadowRoot);
                observe(root.shadowRoot);
            }
            if (root.tagName === 'INPUT') {
                if (root.placeholder && wanted(root.placeholder) && !before.has(root)) {
                    waiting.add({place: root, input: root});
                }
                return;
            }
            let run = [];
            const end = () => {
                const nodes = run;
                run = [];
                const texts = nodes.flatMap(textsOf);
                if (!texts.some(node => wanted(node.data) && !done(node))) return;
                if (nodes.length === 1 && nodes[0].nodeType === Node.ELEMENT_NODE) {
                    collect(nodes[0]);
                    return;
                }
                const long = texts.reduce((sum, node) => sum + node.length, 0) > LONGEST;
                if (long) for (const node of texts) waiting.add({place: root, nodes: [node]});
                else waiting.add({place: root, nodes});
            };
            for (const child of [...root.childNodes]) {
                if (child.nodeType === Node.TEXT_NODE) run.push(child);
                else if (child.nodeType !== Node.ELEMENT_NODE) continue;
                // Footnotes would end up somewhere else in the sentence.
                else if (child.tagName !== 'SUP' && !skipped(child) && inline(child) && plain(child)) run.push(child);
                else {
                    end();
                    collect(child);
                }
            }
            end();
        };
        function textsOf(node) {
            if (node.nodeType === Node.TEXT_NODE) return [node];
            return [...node.childNodes].flatMap(child =>
                child.nodeType === Node.TEXT_NODE || child.nodeType === Node.ELEMENT_NODE ? textsOf(child) : []);
        }

        const escape = text => text.replace(/[\u00ad\u200b]/g, '').replace(/\s+/g, ' ')
            .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
        const source = node => before.has(node) && done(node) ? before.get(node).was : node.data;
        const write = (node, elements) => {
            if (node.nodeType === Node.TEXT_NODE) return escape(source(node));
            const inner = [...node.childNodes].filter(child => child.nodeType === Node.TEXT_NODE ||
                child.nodeType === Node.ELEMENT_NODE).map(child => write(child, elements)).join('');
            if (!inner.trim()) return inner;
            elements.push(node);
            return `<b id="${elements.length - 1}">${inner}</b>`;
        };

        const observer = new MutationObserver(records => {
            for (const record of records) {
                if (record.type === 'characterData') {
                    if (!done(record.target)) collect(record.target);
                } else for (const node of record.addedNodes) {
                    if (node.nodeType === Node.ELEMENT_NODE || node.nodeType === Node.TEXT_NODE) changed.add(node);
                }
            }
        });
        const changed = new Set();
        function observe(root) {
            observer.observe(root, {childList: true, subtree: true, characterData: true});
        }

        const put = (node, text) => {
            const known = before.get(node);
            if (!known || known.now !== node.data) before.set(node, {was: node.data, now: text});
            else known.now = text;
            if (node.data !== text) node.data = text;
        };
        // "a <b id=1>c</b>" as a tree.
        const read = text => {
            const root = {items: []};
            const path = [root];
            for (const part of text.split(/(<[^>]*>)/)) {
                const top = path[path.length - 1];
                if (part.startsWith('</')) {
                    if (path.length > 1) path.pop();
                } else if (part.startsWith('<')) {
                    const item = {id: Number(/id="?(\d+)/.exec(part)?.[1] ?? -1), items: []};
                    top.items.push(item);
                    path.push(item);
                } else if (part) {
                    top.items.push(part.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"')
                        .replace(/&#39;/g, "'").replace(/&nbsp;/g, '\u00a0').replace(/&amp;/g, '&'));
                }
            }
            return root;
        };
        const flat = item => typeof item === 'string' ? item : item.items.map(flat).join('');

        // Give `nodes`, the children of `parent`, the texts and the order of `items`.
        const fill = (parent, nodes, items, elements) => {
            const own = nodes.filter(node => elements.includes(node));
            const order = [];
            const texts = [''];
            for (const item of items) {
                const element = typeof item === 'string' ? null : elements[item.id];
                if (element && own.includes(element) && !order.includes(element)) {
                    order.push(element);
                    texts.push('');
                    fill(element, [...element.childNodes], item.items, elements);
                } else texts[texts.length - 1] += flat(item);
            }
            if (order.some((element, i) => element !== own[i])) {
                orders.push({parent, nodes: [...parent.childNodes]});
                const places = own.map(element => {
                    const mark = document.createComment('');
                    element.before(mark);
                    return mark;
                });
                order.forEach((element, i) => places[i].before(element));
                places.forEach(mark => mark.remove());
                nodes = [...parent.childNodes].filter(node => nodes.includes(node));
            }
            // The text before the first element, after it, and so on.
            const gaps = [[]];
            const ends = [];
            for (const node of nodes) {
                if (order.includes(node)) {
                    ends.push(node);
                    gaps.push([]);
                } else gaps[gaps.length - 1].push(...textsOf(node));
            }
            gaps.forEach((gap, i) => {
                const text = texts[i] ?? '';
                if (gap.length) {
                    // A space at the edge often keeps things apart.
                    const start = i === 0 ? /^\s*/.exec(source(gap[0]))[0] : '';
                    const end = i === gaps.length - 1 ? /\s*$/.exec(source(gap[gap.length - 1]))[0] : '';
                    gap.forEach((node, k) => put(node, k ? '' : start + (text.trim() ? text : '') + end));
                } else if (text.trim()) {
                    const node = document.createTextNode(text);
                    if (ends[i]) ends[i].before(node);
                    else if (ends[i - 1]) ends[i - 1].after(node);
                    else parent.append(node);
                    before.set(node, {was: '', now: text});
                    added.push(node);
                }
            });
        };

        // Each part of a sentence for itself.
        const split = unit => {
            for (const node of unit.nodes.flatMap(textsOf)) {
                if (wanted(node.data)) waiting.add({place: unit.place, nodes: [node], title: unit.title});
            }
        };
        const current = unit => unit.nodes.every(node => node.isConnected && node.parentNode === unit.nodes[0].parentNode) &&
            unit.nodes.flatMap(textsOf).map(node => node.data).join('\n') === unit.was;
        const set = (unit, items) => {
            fill(unit.nodes[0].parentNode, unit.nodes, items, unit.elements);
            // These changes are ours, and what came before them is not lost.
            for (const record of observer.takeRecords()) for (const node of record.addedNodes) {
                if (node.nodeType === Node.ELEMENT_NODE && !unit.elements.includes(node)) changed.add(node);
            }
        };
        // The longest part of `words` in `text`, if it is most of them.
        const search = (text, words, free) => {
            for (let size = words.length; size > 0 && size >= words.length * 0.6; size--) {
                if (size === 1 && words.length > 1) break;
                for (let from = 0; from + size <= words.length; from++) {
                    const part = words.slice(from, from + size);
                    if (part !== part.trim()) continue;
                    for (let start = text.indexOf(part); start >= 0; start = text.indexOf(part, start + 1)) {
                        if (free(start, start + size)) return {start, end: start + size};
                    }
                }
            }
            return null;
        };
        // Put the links back where their words are in the whole sentence.
        const join = unit => {
            const words = unit.words;
            if (unit.elements.some((_, i) => words[i] === undefined)) return;
            if (!current(unit)) {
                if (unit.place.isConnected) collect(unit.place);
                return;
            }
            const places = [];
            const free = (start, end) => places.every(place => end <= place.start || start >= place.end);
            // Long ones first, since short words may be part of them.
            for (const i of [...words.keys()].sort((a, b) => words[b].length - words[a].length)) {
                const place = search(unit.whole, words[i], free);
                if (!place) {
                    split(unit);
                    return;
                }
                places.push({i, ...place});
            }
            places.sort((a, b) => a.start - b.start);
            const items = [];
            let at = 0;
            for (const {i, start, end} of places) {
                if (start > at) items.push(unit.whole.slice(at, start));
                items.push({id: i, items: [unit.whole.slice(start, end)]});
                at = end;
            }
            if (at < unit.whole.length) items.push(unit.whole.slice(at));
            set(unit, items);
        };

        const near = unit => {
            if (unit.whole?.words) return unit.place.isConnected ? 0 : null;
            const nodes = unit.nodes;
            if (!unit.place.isConnected && unit.place !== document.head) return null;
            if (unit.title) return 0;
            let box;
            if (nodes) {
                const range = document.createRange();
                try {
                    range.setStartBefore(nodes[0]);
                    range.setEndAfter(nodes[nodes.length - 1]);
                } catch {
                    return null;
                }
                box = range.getBoundingClientRect();
            } else box = unit.place.getBoundingClientRect();
            if (!box.width && !box.height) return Infinity;
            if (box.bottom < 0) return -box.bottom * 2;
            return Math.max(0, box.top - innerHeight);
        };

        const title = document.querySelector('head > title');
        if (title?.firstChild && wanted(title.textContent)) {
            waiting.add({place: title, nodes: [title.firstChild], title: true});
        }
        collect(document.body);
        observe(document.body);

        return {
            next() {
                for (const node of changed) if (node.isConnected) collect(node);
                changed.clear();
                const list = [];
                for (const unit of waiting) {
                    const distance = near(unit);
                    if (distance === null || unit.nodes?.some(node => !node.isConnected)) waiting.delete(unit);
                    else if (distance < innerHeight * 2) list.push([distance, unit]);
                }
                list.sort((a, b) => a[0] - b[0]);
                const out = [];
                let size = 0;
                for (const [, unit] of list) {
                    if (size > 700 || out.length >= 12) break;
                    waiting.delete(unit);
                    let text;
                    if (unit.input) text = escape(unit.input.placeholder);
                    else if (unit.whole?.words) text = escape(unit.whole.elements[unit.part].textContent).trim();
                    else {
                        if (unit.nodes.flatMap(textsOf).every(node => done(node) || !wanted(node.data))) continue;
                        unit.elements = [];
                        text = unit.nodes.map(node => write(node, unit.elements)).join('').trim();
                    }
                    if (!text) continue;
                    unit.was = unit.nodes?.flatMap(textsOf).map(node => node.data).join('\n');
                    asked.set(++last, unit);
                    out.push([last, text]);
                    size += text.length;
                }
                return out;
            },
            apply(id, text) {
                const unit = asked.get(id);
                asked.delete(id);
                if (!unit || typeof text !== 'string') return;
                if (unit.whole?.words) {
                    unit.whole.words[unit.part] = flat(read(text)).replace(/[\s.。]+$/, '').trim();
                    join(unit.whole);
                    return;
                }
                if (unit.input) {
                    before.set(unit.input, unit.input.placeholder);
                    unit.input.placeholder = flat(read(text));
                    return;
                }
                const nodes = unit.nodes;
                if (!current(unit)) {
                    // The page changed it meanwhile.
                    if (unit.place.isConnected) collect(unit.place);
                    return;
                }
                const tree = read(text);
                const found = new Set();
                (function walk(item) {
                    if (typeof item === 'string') return;
                    if (flat(item).trim()) found.add(item.id);
                    item.items.forEach(walk);
                })(tree);
                if (unit.elements.some((_, i) => !found.has(i))) {
                    // A link lost its words. They are translated alone and looked for.
                    const single = unit.elements.every(element => nodes.includes(element) && !element.children.length);
                    if (single && unit.elements.length <= 12) {
                        unit.whole = flat(tree);
                        unit.words = [];
                        unit.elements.forEach((element, i) => waiting.add({place: unit.place, whole: unit, part: i}));
                    } else split(unit);
                    return;
                }
                set(unit, tree.items);
            },
            stop() {
                observer.disconnect();
                for (const {parent, nodes} of orders.reverse()) {
                    const here = nodes.filter(node => node.parentNode === parent);
                    here.forEach((node, i) => { if (i) here[i - 1].after(node); });
                }
                for (const node of added) node.remove();
                for (const [node, value] of before) {
                    if (typeof value === 'string') node.placeholder = value;
                    else if (node.data === value.now) node.data = value.was;
                }
            },
        };
    }
})

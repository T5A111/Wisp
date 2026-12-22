'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const SOURCE = fs.readFileSync(
    path.join(__dirname, '..', 'src', 'engine', 'tab_guard.js'),
    'utf8'
);

function createEnv() {
    const docListeners = new Map();
    const winListeners = new Map();
    const elements = [];
    const media = [];
    const iframes = [];

    function addListener(map, type, fn) {
        if (!map.has(type)) map.set(type, new Set());
        map.get(type).add(fn);
    }
    function removeListener(map, type, fn) {
        if (map.has(type)) map.get(type).delete(fn);
    }
    function dispatch(map, type, event) {
        const set = map.get(type);
        if (!set) return;
        for (const fn of [...set]) fn(event);
    }

    function MockXHR() {
        this._listeners = new Map();
    }
    MockXHR.prototype.open = function (method, url) {
        this._method = method;
        this._url = url;
    };
    MockXHR.prototype.send = function (body) {
        this._body = body;
    };
    MockXHR.prototype.addEventListener = function (type, fn) {
        addListener(this._listeners, type, fn);
    };
    MockXHR.prototype.finish = function (type = 'loadend') {
        dispatch(this._listeners, type, { type });
    };

    const pendingFetches = [];
    const windowObj = {
        scrollX: 12,
        scrollY: 345,
        onbeforeunload: null,
        addEventListener(type, fn) { addListener(winListeners, type, fn); },
        removeEventListener(type, fn) { removeListener(winListeners, type, fn); },
        fetch(url, init) {
            return new Promise((resolve, reject) => {
                pendingFetches.push({ url, init, resolve, reject });
            });
        },
        XMLHttpRequest: MockXHR,
    };

    const documentObj = {
        readyState: 'complete',
        defaultView: windowObj,
        activeElement: null,
        addEventListener(type, fn) { addListener(docListeners, type, fn); },
        removeEventListener(type, fn) { removeListener(docListeners, type, fn); },
        querySelectorAll(sel) {
            if (sel === 'input,textarea,select,[contenteditable]') return elements;
            if (sel === 'audio,video') return media;
            if (sel === 'iframe') return iframes;
            return [];
        },
    };

    const navigatorObj = {
        mediaSession: { playbackState: 'none' },
    };

    const context = vm.createContext({
        window: windowObj,
        document: documentObj,
        navigator: navigatorObj,
        Symbol,
        Set,
        WeakMap,
        JSON,
        Number,
        Boolean,
        String,
        Math,
        Object,
    });
    windowObj.window = windowObj;
    vm.runInContext(SOURCE, context);

    const inspect = () => {
        const [ok, x, y, reasonsCsv] = windowObj[Symbol.for('wisp.tabGuard.inspect')]();
        return {
            ok,
            scroll: [x, y],
            reasons: reasonsCsv ? reasonsCsv.split(',') : [],
        };
    };
    return {
        window: windowObj,
        document: documentObj,
        navigator: navigatorObj,
        elements,
        media,
        iframes,
        pendingFetches,
        dispatchDoc: (type, event) => dispatch(docListeners, type, event),
        dispatchWin: (type, event) => dispatch(winListeners, type, event),
        inspect,
    };
}

async function run() {
    // 1. Clean ordinary page -> allowed to hibernate with scroll position.
    {
        const env = createEnv();
        env.elements.push({
            nodeType: 1,
            localName: 'input',
            type: 'text',
            value: 'preset',
            defaultValue: 'preset',
        });
        const res = env.inspect();
        assert.equal(res.ok, true);
        assert.deepEqual(res.scroll, [12, 345]);
        assert.deepEqual(res.reasons, []);
    }

    // 2. Unsubmitted text input, textarea, checkbox, select, contenteditable.
    {
        const env = createEnv();
        const input = {
            nodeType: 1,
            localName: 'input',
            type: 'text',
            value: 'draft',
            defaultValue: '',
        };
        env.elements.push(input);
        env.dispatchDoc('input', { target: input });
        assert.deepEqual(env.inspect().reasons, ['input']);

        // Clearing back to defaultValue makes it clean again.
        input.value = '';
        env.dispatchDoc('input', { target: input });
        assert.deepEqual(env.inspect().reasons, []);

        // Contenteditable dirty -> blocked; cleared -> clean.
        const editor = {
            nodeType: 1,
            localName: 'div',
            isContentEditable: true,
            textContent: '尚未送出的回覆',
            getAttribute: () => 'true',
        };
        env.elements.push(editor);
        env.dispatchDoc('input', { target: editor });
        assert.deepEqual(env.inspect().reasons, ['input']);

        // Form submit clears dirty flag on contenteditable inside form.
        env.dispatchDoc('submit', {
            target: { querySelectorAll: () => [editor] },
        });
        assert.deepEqual(env.inspect().reasons, []);
    }

    // 3. Chinese IME compositionstart -> blocked by 'ime'; compositionend with text -> 'input'.
    {
        const env = createEnv();
        const input = {
            nodeType: 1,
            localName: 'textarea',
            value: '',
            defaultValue: '',
        };
        env.elements.push(input);
        env.dispatchDoc('compositionstart', { target: input });
        assert.ok(env.inspect().reasons.includes('ime'));

        input.value = '中文輸入測試';
        env.dispatchDoc('compositionend', { target: input });
        assert.deepEqual(env.inspect().reasons, ['input']);
    }

    // 4. File input selected and active fetch / XHR uploads.
    {
        const env = createEnv();
        const fileInput = {
            nodeType: 1,
            localName: 'input',
            type: 'file',
            files: [{ name: 'report.pdf' }],
        };
        env.elements.push(fileInput);
        assert.deepEqual(env.inspect().reasons, ['upload']);
        fileInput.files = [];
        assert.deepEqual(env.inspect().reasons, []);

        // fetch POST with body blocks until settled.
        const p = env.window.fetch('https://example.org/upload', {
            method: 'POST',
            body: 'payload',
        });
        assert.deepEqual(env.inspect().reasons, ['upload']);
        env.pendingFetches.shift().resolve({ ok: true });
        await p;
        assert.deepEqual(env.inspect().reasons, []);

        // GET without body does NOT block.
        const g = env.window.fetch('https://example.org/data', { method: 'GET' });
        assert.deepEqual(env.inspect().reasons, []);
        env.pendingFetches.shift().resolve({ ok: true });
        await g;

        // XHR PUT blocks until loadend.
        const xhr = new env.window.XMLHttpRequest();
        xhr.open('PUT', 'https://example.org/upload');
        xhr.send('bytes');
        assert.deepEqual(env.inspect().reasons, ['upload']);
        xhr.finish('loadend');
        assert.deepEqual(env.inspect().reasons, []);
    }

    // 5. Active media playback and background-paused media (wasPlaying).
    {
        const env = createEnv();
        const video = { paused: false, ended: false, readyState: 4 };
        env.media.push(video);
        assert.deepEqual(env.inspect().reasons, ['media']);

        // User paused manually -> clean.
        video.paused = true;
        assert.deepEqual(env.inspect().reasons, []);

        // Paused by media_policy::background -> still protected until ended or foregrounded.
        video[Symbol.for('wisp.media.wasPlaying')] = true;
        assert.deepEqual(env.inspect().reasons, ['media']);
        video.ended = true;
        assert.deepEqual(env.inspect().reasons, []);
    }

    // 6. beforeunload listener and focused iframe conservative guard.
    {
        const env = createEnv();
        const handler = () => 'unsaved';
        env.window.addEventListener('beforeunload', handler);
        assert.deepEqual(env.inspect().reasons, ['beforeunload']);
        env.window.removeEventListener('beforeunload', handler);
        assert.deepEqual(env.inspect().reasons, []);

        env.document.activeElement = { localName: 'iframe' };
        assert.deepEqual(env.inspect().reasons, ['iframe']);
        env.document.activeElement = null;
        assert.deepEqual(env.inspect().reasons, []);
    }

    // 7. pagehide cleanup resets state.
    {
        const env = createEnv();
        env.dispatchDoc('compositionstart', { target: null });
        assert.ok(env.inspect().reasons.includes('ime'));
        env.dispatchWin('pagehide', { persisted: false });
        assert.deepEqual(env.inspect().reasons, []);
    }

    // 8. A window with an opener reports the link. Frames and noopener do not.
    {
        const env = createEnv();
        env.window.top = env.window;
        env.window.opener = null;
        assert.deepEqual(env.inspect().reasons, []);
        env.window.opener = {};
        assert.deepEqual(env.inspect().reasons, ['popup']);
        env.window.top = {};
        assert.deepEqual(env.inspect().reasons, []);
    }

    console.log('tab_guard.cjs: all 8 test groups passed');
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});

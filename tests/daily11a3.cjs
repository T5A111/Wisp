const vm = require('node:vm');
const assert = require('node:assert/strict');
const script = require('./compat_script.cjs');
let notify;
vm.runInNewContext(script(require.resolve('../src/engine/responsive.js')), {
    document: {}, addEventListener() {},
    ResizeObserver: class { observe() {} unobserve() {} },
    MutationObserver: class { constructor(fn) { notify = fn; } observe() {} }
});
const order = [];
const images = Array.from({length: 100}, (_, i) => ({
    nodeType: 1, localName: 'img', isConnected: true,
    attrs: {sizes:'auto, 100vw', loading:'lazy', srcset:'a 100w, b 500w'},
    getAttribute(k) { return this.attrs[k]; },
    setAttribute(k,v) { order.push('w'); this.attrs[k] = v; },
    get clientWidth() { order.push('r'); return 100 + i; }
}));
const batch = {type:'childList', addedNodes:images, removedNodes:[]};
notify([batch, batch]);
assert.equal(order.join(''), 'r'.repeat(100) + 'w'.repeat(100));
assert.equal(images[99].attrs.sizes, '199px');
images[0].isConnected = false;
notify([{type:'childList', addedNodes:[], removedNodes:[images[0]]}]);
assert.equal(images[0].attrs.sizes, 'auto, 100vw');

class Request { constructor(u) { this.url = new URL(u, 'https://site.test/a/').href; } }
const read = require('node:fs').readFileSync(require.resolve('../src/engine/cache_read.js'), 'utf8');
const asked = [];
class Cache { async keys(r) { asked.push(r?.url); return []; } }
vm.runInNewContext(read, {Cache, isSecureContext:false});
assert.equal(Cache.prototype.match, undefined);
vm.runInNewContext(read, {Cache, Request, isSecureContext:true});
(async () => {
    assert.equal(await new Cache().match('/asset'), undefined);
    assert.deepEqual(asked, ['https://site.test/asset']);
    await assert.rejects(new Cache().match(), /Missing request/);
    for (const ready of [false, true]) {
        class Navigator { get serviceWorker() { return {}; } }
        class ServiceWorkerContainer {}
        if (ready) ServiceWorkerContainer.prototype.ready = 1;
        vm.runInNewContext(read, {Navigator, ServiceWorkerContainer, isSecureContext:false});
        assert.equal('serviceWorker' in new Navigator(), ready);
    }
    const native = Cache.prototype.match = async () => 'native';
    vm.runInNewContext(read, {Cache, Request, isSecureContext:true});
    assert.equal(Cache.prototype.match, native);
    console.log('100 image reads before writes, restoration and Cache fallback passed');
})().catch(e => { console.error(e); process.exitCode = 1; });

// node tests/media_containers.cjs
const assert = require('node:assert/strict');
const vm = require('node:vm');
const handlers = new Map();
const frames = new Map();
const media = Array.from({length:100}, () => ({
    localName:'img', isConnected:true, parentElement:{style:{},firstElementChild:{}}
}));
let clock = 0, cost = 0, reads = 0, id = 0;
const events = {
    addEventListener(name, fn) { handlers.set(name, fn); },
    removeEventListener(name) { handlers.delete(name); }
};
const document = {...events, readyState:'complete', querySelectorAll:() => media};
let deliver;
const writes = [];
const container = media[0].parentElement;
container.isConnected = true;
container.style = {
    getPropertyValue:() => '',
    setProperty:(key,value) => writes.push([key,value])
};
vm.runInNewContext(require('./compat_script.cjs')(require.resolve('../src/engine/media_containers.js')), {
    ...events, document, innerWidth:800, innerHeight:600, performance:{now:() => clock},
    ResizeObserver:class { constructor(fn) { deliver = fn; } observe() {} disconnect() {} },
    MutationObserver:class { observe() {} disconnect() {} },
    requestAnimationFrame(fn) { frames.set(++id, fn); return id; },
    cancelAnimationFrame(key) { frames.delete(key); },
    getComputedStyle(node) {
        reads++;
        clock += cost;
        return {getPropertyValue:key => node === container && key === 'container-type' ? 'inline-size' : 'normal'};
    }
});
function tick() {
    assert.equal(frames.size, 1);
    const [key, fn] = frames.entries().next().value;
    frames.delete(key);
    fn();
}
tick();
assert.equal(reads, 32);
cost = 1;
tick();
assert.equal(reads, 34);
document.hidden = true;
tick();
assert.equal(frames.size, 0);
document.hidden = false;
handlers.get('visibilitychange')();
cost = 0;
tick();
tick();
tick();
assert.equal(reads, 100);
assert.equal(frames.size, 0);
// A deep branch must continue on the next frame without restarting at the leaf.
let branch = null;
for (let n=0; n<70; n++) {
    branch = {isConnected:true,style:{},firstElementChild:{},parentElement:branch};
}
handlers.get('load')({target:{localName:'img',isConnected:true,parentElement:branch}});
for (const expected of [132,164,170]) {
    tick();
    assert.equal(reads,expected);
}
assert.equal(frames.size,0);
const resize = width => deliver([{target:container,contentRect:{width,height:80}}]);
resize(455);
resize(456);
assert.deepEqual(writes, []);
tick();
assert.deepEqual(writes, [['--wisp-cq-width','456']]);
resize(500);
handlers.get('load')({target:media[0]});
assert.equal(frames.size, 1);
handlers.get('pagehide')();
assert.equal(frames.size, 0);
assert.equal(handlers.has('visibilitychange'), false);
assert.equal(writes.length,1);

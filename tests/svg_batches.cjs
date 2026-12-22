// Exercise the real compatibility script with deterministic DOM/style counters.
const assert = require('node:assert/strict');
const vm = require('node:vm');
const file = process.argv[2] || require.resolve('../src/engine/svg_color.js');
let reads = 0, scans = 0, id = 0, color = 'rgb(10, 20, 30)';
const listeners = new Map(), frames = new Map(), observers = [];
const events = {
    addEventListener(key, fn) { listeners.set(key,fn); },
    removeEventListener(key) { listeners.delete(key); }
};
function shape(name, parentElement) {
    const attrs = new Map();
    return {
        localName:name, parentElement, isConnected:true, nodeType:1,
        namespaceURI:'http://www.w3.org/2000/svg',
        matches(selector) {
            if (selector.includes('currentColor')) return attrs.get('stroke') === 'currentColor';
            return selector.split(',').includes(name);
        },
        closest() { return name === 'svg' ? this : parentElement; },
        getAttribute(key) { return attrs.get(key) ?? null; },
        hasAttribute(key) { return attrs.has(key); },
        setAttribute(key,value) { attrs.set(key,value); },
        removeAttribute(key) { attrs.delete(key); }
    };
}
const svg = shape('svg',null);
const paths = Array.from({length:24},()=>shape('path',svg));
paths[0].setAttribute('stroke','currentColor');
paths[1].setAttribute('fill','#123456');
svg.firstElementChild = paths[0];
svg.querySelectorAll = () => {scans++; return paths;};
svg.querySelector = selector => paths.find(p=>p.matches(selector));
const document = {
    ...events,contentType:'text/html',readyState:'complete',firstElementChild:svg,
    querySelectorAll() { scans++; return [svg,...paths]; }
};
vm.runInNewContext(require('./compat_script.cjs')(file),{
    ...events,document,matchMedia:()=>events,performance:{now:()=>0},
    CSS:{supports:()=>true},
    MutationObserver:class {
        constructor(fn) { this.fn=fn; }
        observe(target,opts) { if (target===document && opts.childList) observers.push(this.fn); }
        disconnect() {}
    },
    requestAnimationFrame(fn) { frames.set(++id,fn); return id; },
    cancelAnimationFrame(key) { frames.delete(key); },
    getComputedStyle() {
        reads++;
        return {color,animationName:'none',getPropertyValue:key=>key==='fill'?color:''};
    }
});
function drain() {
    let n = 0;
    while(frames.size) {
        assert.ok(++n<10);
        const [key,fn]=frames.entries().next().value;
        frames.delete(key);
        fn();
    }
}
function paints() {
    // The engine supplies the root's own colors.
    assert.equal(svg.getAttribute('color'),null);
    assert.equal(svg.getAttribute('fill'),null);
    assert.equal(paths[0].getAttribute('stroke'),'currentColor');
    assert.equal(paths[1].getAttribute('fill'),'#123456');
    assert.equal(paths[2].getAttribute('fill'),null);
}
drain();
paints();
const initialReads=reads;
reads=scans=0;
color='rgb(4, 5, 6)';
const change = () => observers[0]([{type:'attributes',target:svg,attributeName:'class'}]);
for(let n=0;n<12;n++) change();
drain();
paints();
const burstScans=scans, burstReads=reads;
reads=scans=0;
document.hidden=true;
listeners.get('visibilitychange')();
change();
assert.equal(frames.size,0);
document.hidden=false;
color='rgb(40, 50, 60)';
listeners.get('visibilitychange')();
listeners.get('change')();
drain();
paints();
const themeScans=scans;
change();
listeners.get('pagehide')();
assert.equal(frames.size,0);
assert.equal(listeners.has('visibilitychange'),false);
listeners.get('pageshow')({persisted:true});
drain();
paints();
console.log({initialReads,burstScans,burstReads,themeScans});
if (!process.argv[2]) {
    assert.equal(initialReads,25);
    assert.equal(burstScans,1);
    assert.equal(burstReads,25);
    assert.equal(themeScans,1);
    const insert = addedNodes => observers[0]([{type:'childList',addedNodes}]);
    const wrapper = {nodeType:1,isConnected:true,firstElementChild:svg,matches:()=>false,
        querySelectorAll(){scans++;return [svg,...paths];}};
    svg.parentElement={parentElement:wrapper};
    scans=0;
    insert([wrapper,svg]);
    drain();
    assert.equal(scans,1);
    svg.parentElement=null;
    insert(Array.from({length:500},()=>({nodeType:1,isConnected:true})));
    assert.equal(frames.size,0);
    // The reset must survive an insertion record for the same element.
    color='rgb(30, 40, 50)';
    scans=0;
    change();
    insert([svg]);
    drain();
    assert.equal(scans,1);
    paints();
    scans=0;
    change();
    svg.isConnected=false;
    drain();
    assert.equal(scans,0);
    svg.isConnected=true;
    insert([svg]);
    document.hidden=true;
    listeners.get('visibilitychange')();
    assert.equal(frames.size,0);
    document.hidden=false;
    listeners.get('visibilitychange')();
    drain();
    assert.equal(scans,1);
    paints();
}

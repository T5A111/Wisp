// Run with node tests/container_settle.cjs. No browser or site fixtures.
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
let now=100, resize, frame, timer;
const listeners={}, props=new Map();
const body={firstElementChild:{},isConnected:true,style:{
    getPropertyValue:key=>props.get(key),
    setProperty:(key,value)=>props.set(key,value)
}};
const env={
    performance:{now:()=>now},innerWidth:800,innerHeight:600,
    addEventListener:(key,fn)=>listeners[key]=fn,
    requestAnimationFrame:fn=>{frame=fn;return 1},cancelAnimationFrame:()=>frame=null,
    setTimeout:fn=>{timer=fn;return 1},clearTimeout:()=>timer=null,
    getComputedStyle:()=>({getPropertyValue:key=>key==='container-type'?'inline-size':''}),
    ResizeObserver:class {constructor(fn){resize=fn} observe(){} disconnect(){}},
    MutationObserver:class {observe(){} disconnect(){}},
    document:{body,readyState:'complete',querySelectorAll:()=>[],
        createTreeWalker:()=>({currentNode:body,nextNode:()=>null}),
        addEventListener(){},removeEventListener(){}}
};
vm.runInNewContext(fs.readFileSync(require.resolve('../src/engine/media_containers.js'),'utf8'),env);
function flush(){const fn=frame;frame=null;fn?.()}
function measure(width){
    now+=10;
    resize([{target:body,contentRect:{width,height:10}}]);
    flush();
}
flush();
for(let w=100;w<=112;w++) measure(w);
assert.notEqual(props.get('--wisp-cq-width'),'112');
now+=120;
timer();
flush();
assert.equal(props.get('--wisp-cq-width'),'112');
for(let w=113;w<=125;w++) measure(w);
assert.ok(timer);
listeners.pagehide();
assert.equal(timer,null);
assert.equal(frame,null);

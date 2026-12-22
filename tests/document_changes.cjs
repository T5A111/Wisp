const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const document = {};
let deliver, filter, disconnects=0, received=0, errors=0;
const subscribe = vm.runInNewContext(
    fs.readFileSync(require.resolve('../src/engine/document_changes.js'),'utf8')+'\ndocumentChanges',
    {document, console:{error(){errors++;}}, MutationObserver:class {
        constructor(callback){assert.equal(deliver,undefined);deliver=callback;}
        observe(root,options){assert.equal(root,document);filter=[...options.attributeFilter];}
        disconnect(){disconnects++;}
    }});
const svg=subscribe(()=>{throw Error('simulated failure');});
const containers=subscribe(batch=>{received+=batch.length;});
svg.observe(['class','style','fill']);
containers.observe(['class','style']);
assert.deepEqual(filter,['class','style','fill']);
const a = {nodeType:1}, b = {nodeType:1}, text = {nodeType:3};
let last;
const watcher = subscribe(batch => { last = batch; });
watcher.observe(['class']);
// Repeated changes of one node arrive once, and text never arrives.
deliver([
    {type:'attributes',attributeName:'class',target:a},
    {type:'childList',addedNodes:[b,text],removedNodes:[]},
    {type:'attributes',attributeName:'class',target:a},
    {type:'attributes',attributeName:'style',target:a},
    {type:'childList',addedNodes:[b],removedNodes:[a]},
]);
assert.deepEqual(JSON.parse(JSON.stringify(last.map(r => [r.type,r.attributeName ?? r.addedNodes.length]))),
    [['childList',1],['attributes','class'],['attributes','style']]);
assert.equal(last[0].removedNodes[0],a);
deliver([{type:'childList',addedNodes:[text],removedNodes:[]}]);
assert.equal(last.length,3);
watcher.disconnect();
received = 0; errors = 0;
const change = {type:'attributes',attributeName:'class',target:a};
deliver([change,{...change,target:b}]);
assert.equal(received,2);
assert.equal(errors,1);
svg.disconnect();
assert.deepEqual(filter,['class','style']);
assert.equal(disconnects,0);
containers.disconnect();
assert.equal(disconnects,1);
containers.observe(['style']);
deliver([change]);
assert.equal(received,3);
assert.equal(errors,1);

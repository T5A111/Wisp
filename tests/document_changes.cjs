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
deliver([{},{}]);
assert.equal(received,2);
assert.equal(errors,1);
svg.disconnect();
assert.deepEqual(filter,['class','style']);
assert.equal(disconnects,0);
containers.disconnect();
assert.equal(disconnects,1);
containers.observe(['style']);
deliver([{}]);
assert.equal(received,3);
assert.equal(errors,1);

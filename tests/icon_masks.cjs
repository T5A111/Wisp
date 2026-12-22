// Simulate an author temporarily clearing or replacing an inline CSS mask.
const assert = require('node:assert/strict');
const vm = require('node:vm');
let change, teardown;
const images = [];
const events = {addEventListener(k,f){if(k==='pagehide') teardown=f;}, removeEventListener(){}};
class HTMLElement {}
const document = {
    ...events, contentType:'text/html',readyState:'complete',
    createElement(){return {getContext:()=>({drawImage(){}}),toDataURL:()=> 'data:image/png;base64,AAAA'};}
};
vm.runInNewContext(require('./compat_script.cjs')(require.resolve('../src/engine/svg_color.js')),{
    ...events, document, HTMLElement, CSS:{supports:()=>false}, matchMedia:()=>events,
    requestAnimationFrame:()=>1, cancelAnimationFrame(){},
    Image:class {constructor(){images.push(this);this.naturalWidth=20;this.naturalHeight=10;}},
    MutationObserver:class {
        constructor(fn){this.fn=fn;}
        observe(n,opts){if(n===document && opts.childList)change=this.fn;}
        disconnect(){}
    }
});
const url = 'url("https://example.org/icon.png")';
let value;
const target = Object.assign(new HTMLElement(),{
    isConnected:true,childNodes:[],matches:()=>true,getAttribute:()=>'mask-image:'+value,
    style:{getPropertyValue:()=>value,getPropertyPriority:()=>'',setProperty(k,v){value=v;}}
});
function update(v){
    value=v;
    change([{type:'attributes',attributeName:'style',target}]);
}
update(url);
assert.equal(images[0].crossOrigin,'anonymous');
update('');
images[0].onload();
assert.equal(value,'');
update(url);
assert.match(value,/^url\("data:image\/png/);
assert.equal(images.length,1);
update(url.replace('icon','two'));
const third=url.replace('icon','three');
update(third);
images[1].onload();
assert.equal(value,third);
teardown();
images[2].onload();
assert.equal(value,third);
console.log('Inline alpha masks: hydration, superseded loads and teardown passed');

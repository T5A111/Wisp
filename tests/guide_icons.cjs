// node tests/guide_icons.cjs
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const script = fs.readFileSync(require.resolve('../src/engine/visibility.js'), 'utf8');

function run(document, protocol = 'https:') {
    // No DOM scans, timers or event hooks are needed for component bindings.
    const page = {location:{protocol}, document, IntersectionObserver:class {}};
    page.top = page.window = page;
    vm.runInNewContext(script, page);
    return document;
}
const html = {contentType:'text/html'};
for (const protocol of ['https:', 'http:', 'data:']) {
    const doc = run({...html}, protocol);
    assert.ok(!doc.all);
    for (const value of [undefined, null, false, '', 0]) {
        assert.notStrictEqual(doc.all, value);
    }
    assert.equal(Object.keys(doc).includes('all'),false);
    assert.equal(delete doc.all, true);
}
const native = Object.create({get all() { throw Error('must not read native getter'); }});
run(Object.assign(native,html));
assert.ok(!Object.hasOwn(native,'all'));
assert.equal(run({...html,all:42}).all,42);
assert.ok(!('all' in run({contentType:'image/svg+xml'})));
assert.ok(!('all' in run({...html}, 'file:')));

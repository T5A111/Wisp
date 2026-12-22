const assert = require('node:assert/strict');
const vm = require('node:vm');
const source = require('node:fs').readFileSync(__dirname + '/site_probe.js', 'utf8');
const listeners = {};
const window = {addEventListener(name, fn) { listeners[name] = fn; }};
const entries = {
    navigation: [{requestStart: 2, responseStart: 42}],
    resource: [
        {startTime: 1, requestStart: 2, responseStart: 12, responseEnd: 15},
        {startTime: 5, requestStart: 10, responseStart: 110, responseEnd: 130},
        {startTime: 8, requestStart: 0, responseStart: 0, responseEnd: 16,
            transferSize: 0, name: 'https://example.org/private'},
        {startTime: 101, requestStart: 102, responseStart: 800, responseEnd: 810}
    ]
};
vm.runInNewContext(source, {
    window, top: window, location: {}, crypto: {}, innerWidth: 800, innerHeight: 600,
    devicePixelRatio: 1, setTimeout() {}, requestAnimationFrame() {},
    document: {addEventListener() {}, querySelector() {}, querySelectorAll: () => [],
        documentElement: {}, images: [], scripts: []},
    performance: {now: () => 90, getEntriesByType: type => entries[type] || []}
});
const sample = () => JSON.parse(window.__wispSiteReport()).earlyNetwork;
assert.equal(sample().started, null);
listeners.DOMContentLoaded();
assert.equal(sample().milestone, 'DOMContentLoaded');
entries.paint = [{name:'first-paint', startTime: 4}];
assert.equal(sample().started, 1);
entries.paint.push({name:'first-contentful-paint', startTime: 100});
assert.deepEqual(sample(), {
    milestone:'first-contentful-paint', atMs:100, navigationTtfbMs:40,
    started:3, completed:2, ttfbSamples:2, p50Ms:10, p95Ms:100
});
entries.resource = [entries.resource[2]];
assert.equal(sample().p95Ms, null);
assert.equal(sample().ttfbSamples, 0);
console.log('8B timing checks passed');

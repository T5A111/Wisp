// Diagnostic user script for tests/phase9a.html only. Count native deliveries,
// including warm-up. Do not use this wrapper for uninstrumented timing runs.
(() => {
    const native = window.MutationObserver;
    const tracked = new WeakSet();
    let batches = 0, records = 0;
    window.MutationObserver = class extends native {
        constructor(callback) {
            super(function(batch, observer) {
                if (tracked.has(observer)) {
                    batches++;
                    records += batch.length;
                }
                callback.call(this, batch, observer);
            });
        }
        observe(node, options) {
            if (node === document && options?.childList && options.attributeFilter?.includes('style'))
                tracked.add(this);
            super.observe(node,options);
        }
    };
    addEventListener('load', () => {
        const sample = window.sample9;
        if (sample) window.sample9 = () => JSON.stringify({...JSON.parse(sample()), batches, records});
    }, {once:true});
})();

// Private to the injected script. Share the native mutation queue, not the
// consumers' work queues. A subscriber can leave independently on pagehide.
const documentChanges = (() => {
    const subscriptions = new Map();
    const observer = new MutationObserver(records => {
        for (const callback of subscriptions.keys()) {
            try { callback(records); }
            catch (error) { console.error(error); }
        }
    });
    function update() {
        if (!subscriptions.size) {
            observer.disconnect();
            return;
        }
        const filter = new Set();
        for (const names of subscriptions.values())
            for (const name of names) filter.add(name);
        observer.observe(document,{subtree:true,childList:true,attributeFilter:[...filter]});
    }
    return callback => ({
        observe(attributes) {
            subscriptions.set(callback,attributes);
            update();
        },
        disconnect() {
            if (subscriptions.delete(callback)) update();
        }
    });
})();

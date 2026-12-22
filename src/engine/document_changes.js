// Private to the injected script. Share the native mutation queue, not the
// consumers' work queues. A subscriber can leave independently on pagehide.
const documentChanges = (() => {
    const subscriptions = new Map();
    // A page can change tens of thousands of nodes in one task. Name each changed
    // node once, so that no consumer repeats its queries for the same node.
    function digest(records) {
        const attributes = new Map(), added = new Set(), removed = new Set();
        const collect = (nodes,into) => {
            for (let i = 0, count = nodes?.length || 0; i < count; i++) {
                const node = nodes[i];
                if (node.nodeType === 1) into.add(node);
            }
        };
        for (const record of records) {
            if (record.type === 'attributes') {
                const name = record.attributeName;
                let targets = attributes.get(name);
                if (!targets) attributes.set(name,targets = new Set());
                targets.add(record.target);
            } else {
                collect(record.addedNodes,added);
                collect(record.removedNodes,removed);
            }
        }
        const changes = [];
        if (added.size || removed.size)
            changes.push({type:'childList',addedNodes:[...added],removedNodes:[...removed]});
        for (const [attributeName,targets] of attributes)
            for (const target of targets) changes.push({type:'attributes',attributeName,target});
        return changes;
    }
    const observer = new MutationObserver(all => {
        const records = digest(all);
        if (!records.length) return;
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

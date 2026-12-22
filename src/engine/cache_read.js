// Servo de9da00 exposes Cache.keys but has no response store or Cache.match.
// An empty result lets cache-first fetchers continue to their network branch.
(() => {
    if (!isSecureContext || typeof Cache === "undefined") return;
    const proto = Cache.prototype;
    if ("match" in proto || "put" in proto || typeof proto.keys !== "function") return;
    const keys = proto.keys;
    Object.defineProperty(proto, "match", {
        configurable: true, writable: true, enumerable: true,
        async value(request, options = {}) {
            if (!arguments.length) throw new TypeError("Missing request");
            // Servo parses strings as absolute URLs. Resolve them against the
            // document first, as the Request constructor does.
            if (!(request instanceof Request)) request = new Request(request);
            const matches = await keys.call(this, request, options);
            if (matches.length) throw new DOMException("Cache response unavailable", "NotSupportedError");
            return undefined;
        }
    });
})();
// The same preference exposes navigator.serviceWorker, but registration always
// rejects without IndexedDB, and ready and getRegistrations are missing. Report
// the feature as absent so pages take their ordinary network path.
(() => {
    if (typeof Navigator === "undefined" || typeof ServiceWorkerContainer === "undefined") return;
    if ("ready" in ServiceWorkerContainer.prototype) return;
    delete Navigator.prototype.serviceWorker;
})();

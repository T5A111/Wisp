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
            const matches = await keys.call(this, request, options);
            if (matches.length) throw new DOMException("Cache response unavailable", "NotSupportedError");
            return undefined;
        }
    });
})();

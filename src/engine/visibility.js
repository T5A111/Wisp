// Compatibility for legacy document.all comparisons in top-level HTML.
(() => {
    if (window !== top) return;
    if (!['https:', 'http:', 'data:'].includes(location.protocol)) return;
    // Servo de9da00 lacks HTMLAllCollection. Legacy bindings distinguish
    // missing values from document.all with strict equality. NaN is falsy
    // and cannot collide with undefined, null, false, 0 or an empty string.
    // This only models that guard, not lookup, typeof or loose equality.
    // Never replace a native collection or an existing page property.
    if (document.contentType === 'text/html' && !('all' in document)) {
        Object.defineProperty(document, 'all', {value: NaN, configurable: true});
    }
})();

// Wrapped together with web-animations-js by ServoHost at document start.
(() => {
    const proto = Element.prototype;
    if (!/^https?:$/.test(location.protocol) || 'animate' in proto) return;
    function initialize() {
        // The library probes animate() during initialization. A saved getter
        // must not reinstall it or overwrite a subsequent page override.
        if (Object.getOwnPropertyDescriptor(proto, 'animate')?.get === initialize) {
            delete proto.animate;
            installWispAnimations();
        }
        return proto.animate;
    }
    Object.defineProperty(proto, 'animate', {
        configurable: true,
        get: initialize,
        set(value) {
            Object.defineProperty(this, 'animate', {value, writable:true, configurable:true});
        }
    });
})();

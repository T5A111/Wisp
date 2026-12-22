// Servo has no decryption module. Answer the standard question the way a browser
// without one does, and tell Wisp when the page then plays nothing.
(() => {
    if (!isSecureContext || 'requestMediaKeySystemAccess' in navigator) return;
    const tell = window.alert, later = window.setTimeout;
    let noted = false;
    const playing = () => [...document.querySelectorAll('video,audio')]
        .some(m => m.currentTime > 0 && !m.error);
    function note() {
        if (noted) return;
        noted = true;
        // Many players only ask what they could use, and play without it.
        later.call(window, () => { if (!playing()) tell.call(window, MESSAGE); }, 6000);
    }
    Object.defineProperty(Navigator.prototype, 'requestMediaKeySystemAccess', {
        configurable: true, enumerable: true, writable: true,
        value: function requestMediaKeySystemAccess(keySystem) {
            if (/widevine|playready/i.test(keySystem)) note();
            return Promise.reject(new DOMException(
                'Unsupported keySystem or supportedConfigurations.', 'NotSupportedError'));
        }
    });
    // Players look for these first and do not even ask when one is missing.
    const media = HTMLMediaElement.prototype;
    for (const name of ['MediaKeys', 'MediaKeySession', 'MediaKeySystemAccess']) {
        const type = { [name]: class { constructor() { throw new TypeError('Illegal constructor'); } } }[name];
        Object.defineProperty(window, name, { configurable: true, writable: true, value: type });
    }
    MediaKeySystemAccess.prototype.getConfiguration = function getConfiguration() { return {}; };
    MediaKeySystemAccess.prototype.createMediaKeys = function createMediaKeys() {
        return Promise.reject(new DOMException('Unsupported', 'NotSupportedError'));
    };
    Object.defineProperty(media, 'mediaKeys', { configurable: true, enumerable: true, get() { return null; } });
    media.setMediaKeys = function setMediaKeys(keys) {
        return keys ? Promise.reject(new DOMException('Unsupported', 'NotSupportedError')) : Promise.resolve();
    };
    for (const name of ['onencrypted', 'onwaitingforkey']) media[name] = null;
    // The newer way to ask.
    const capabilities = window.MediaCapabilities?.prototype, decoding = capabilities?.decodingInfo;
    if (decoding) capabilities.decodingInfo = function decodingInfo(configuration) {
        const protection = configuration?.keySystemConfiguration;
        if (!protection) return decoding.apply(this, arguments);
        if (/widevine|playready/i.test(protection.keySystem)) note();
        return Promise.resolve({ supported: false, smooth: false, powerEfficient: false,
            keySystemAccess: null, configuration });
    };
})();

// Servo de9da00 withdraws a dropdown on any focus event except blur, so the
// click that first focuses a <select> opens and immediately cancels its list.
// Focus it before the default action. Focusing again then fires no event.
window.addEventListener("mousedown", event => {
    const target = event.composedPath()[0];
    const select = event.isTrusted && event.button === 0 && target?.closest?.("select");
    if (select && !select.disabled) select.focus({ preventScroll: true });
}, { capture: true, passive: true });

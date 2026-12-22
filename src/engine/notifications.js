// Servo shows a notification when its last picture has loaded, so one without
// any picture never appears. Give those a transparent pixel, which Wisp ignores.
(() => {
    if (typeof Notification !== 'function') return;
    const BLANK = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR42mNgAAIAAAUAAen63NgAAAAASUVORK5CYII=';
    window.Notification = new Proxy(Notification, {
        construct(target, args, derived) {
            if (args.length && !args[1]?.icon && !args[1]?.image && !args[1]?.badge)
                args = [args[0], {...args[1], icon: BLANK}];
            return Reflect.construct(target, args, derived);
        },
    });
})();

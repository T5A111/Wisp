(() => {
    if (window !== top) return;
    const stats = {scripts: 0, errors: [], rejected: 0, milestones: {}, digest: "missing"};
    const mark = name => { stats.milestones[name] = Math.round(performance.now()); };
    Object.defineProperty(window, "__wispDailyStats", {value: stats, configurable: true});
    document.addEventListener("DOMContentLoaded", () => mark("dom"), {once: true});
    window.addEventListener("load", () => mark("load"), {once: true});
    window.addEventListener("error", e => {
        if (e.target instanceof HTMLScriptElement) stats.scripts++;
        if (e instanceof ErrorEvent && stats.errors.length < 5) {
            // Avoid retaining page text, URL parameters or exception payloads.
            const type = /^(?:Uncaught )?(\w{1,24}Error)\b/.exec(e.message)?.[1];
            const missing = /can't access property "([a-zA-Z_$][\w$]{0,40})"/.exec(e.message)?.[1];
            const file = e.filename?.split(/[?#]/)[0].split("/").pop();
            const script = /^[\w.-]{1,80}\.m?js$/.test(file) ? file : null;
            stats.errors.push([type || "Error", e.lineno, e.colno, missing, script]);
        }
    }, true);
    window.addEventListener("unhandledrejection", () => stats.rejected++);
    if (window.crypto?.subtle) {
        stats.digest = "pending";
        crypto.subtle.digest("SHA-256", new Uint8Array()).then(buf => {
            const hex = Array.from(new Uint8Array(buf), n => n.toString(16).padStart(2,"0")).join("");
            stats.digest = hex === "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" ? "ok" : "mismatch";
        }, () => { stats.digest = "failed"; });
    }
})();

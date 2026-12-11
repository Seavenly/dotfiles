if (!globalThis.collieAndroidDraftChannel) {
    let port;
    let pending;
    globalThis.collieAndroidDraftChannel = {
        postMessage(mark) {
            const message = JSON.stringify(mark);
            if (port) port.postMessage(message);
            else pending = message;
        },
    };
    window.addEventListener("message", function connect(event) {
        if (event.source && event.source !== window) return;
        if (event.data !== "collie-report-drafts" || event.ports.length !== 1) return;
        window.removeEventListener("message", connect);
        [port] = event.ports;
        if (pending !== undefined) {
            port.postMessage(pending);
            pending = undefined;
        }
    });
}

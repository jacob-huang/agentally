// Report the focused application to agentallyd, for [profiles].
//
// On every focus change, sends one JSON line to
// $XDG_RUNTIME_DIR/agentally/agentallyd.sock:
//   {"cmd":"focus","app":"firefox","names":["org.mozilla.firefox", ...]}
// app is the window class; names are the application id, class instance and
// sandboxed app id, so a [profiles.<name>] match list can use any of them.
// Window titles are never sent. If agentallyd is not running the message is
// retried a few seconds later; the current focus is also re-sent every
// minute so a restarted daemon learns it without waiting for a focus change.

import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

// Loaded by extension.js under a `?v=` path: daemon.js from the same one.
const {request} = await import(`./daemon.js${import.meta.url.match(/\?.*$/)?.[0] ?? ''}`);

const RETRY_S = 5;
const REFRESH_S = 60;

export class FocusReporter {
    constructor() {
        this._tracker = Shell.WindowTracker.get_default();
        this._sent = null;
        this._retryId = 0;
        this._focusId = global.display.connect('notify::focus-window', () => this._report());
        this._refreshId = GLib.timeout_add_seconds(GLib.PRIORITY_LOW, REFRESH_S, () => {
            this._sent = null;
            this._report();
            return GLib.SOURCE_CONTINUE;
        });
        this._report();
    }

    destroy() {
        if (this._focusId)
            global.display.disconnect(this._focusId);
        for (const id of [this._retryId, this._refreshId]) {
            if (id)
                GLib.source_remove(id);
        }
        this._focusId = this._retryId = this._refreshId = 0;
        this._tracker = null;
        this._sent = null;
    }

    _message() {
        const win = global.display.focus_window;
        const names = [];
        if (win) {
            const app = this._tracker.get_window_app(win);
            for (const n of [win.get_wm_class(), app?.get_id(), win.get_wm_class_instance(), win.get_sandboxed_app_id?.()]) {
                // Windows Shell cannot match to an app get ids like "window:42".
                if (n && !n.startsWith('window:') && !names.includes(n))
                    names.push(n);
            }
        }
        return JSON.stringify({cmd: 'focus', app: names[0] ?? '', names: names.slice(1)});
    }

    _report() {
        if (!this._tracker)
            return;
        const msg = this._message();
        if (msg !== this._sent)
            this._send(msg);
    }

    _retry() {
        if (this._retryId || !this._tracker)
            return;
        this._retryId = GLib.timeout_add_seconds(GLib.PRIORITY_LOW, RETRY_S, () => {
            this._retryId = 0;
            this._report();
            return GLib.SOURCE_REMOVE;
        });
    }

    async _send(msg) {
        try {
            await request(JSON.parse(msg));
            this._sent = msg;
        } catch {
            this._retry(); // agentallyd not running (yet)
        }
    }
}

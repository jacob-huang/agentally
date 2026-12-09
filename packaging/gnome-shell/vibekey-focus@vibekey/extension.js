// vibekey focus: report the focused application to vibekeyd.
//
// On every focus change, sends one JSON line to
// $XDG_RUNTIME_DIR/vibekey/vibekeyd.sock:
//   {"cmd":"focus","app":"firefox","names":["org.mozilla.firefox", ...]}
// app is the window class; names are the application id, class instance and
// sandboxed app id, so a [profiles.<name>] match list can use any of them.
// Window titles are never sent. If vibekeyd is not running the message is
// retried a few seconds later; the current focus is also re-sent every
// minute so a restarted daemon learns it without waiting for a focus change.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const RETRY_S = 5;
const REFRESH_S = 60;

export default class VibekeyFocusExtension extends Extension {
    enable() {
        this._socket = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'vibekey', 'vibekeyd.sock']);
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

    disable() {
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

    _send(msg) {
        const client = new Gio.SocketClient();
        client.connect_async(Gio.UnixSocketAddress.new(this._socket), null, (c, res) => {
            let conn;
            try {
                conn = c.connect_finish(res);
            } catch {
                this._retry(); // vibekeyd not running (yet)
                return;
            }
            const bytes = new GLib.Bytes(new TextEncoder().encode(`${msg}\n`));
            conn.get_output_stream().write_bytes_async(bytes, GLib.PRIORITY_DEFAULT, null, (out, r) => {
                try {
                    out.write_bytes_finish(r);
                    this._sent = msg;
                } catch {
                    this._retry();
                }
                // Read the one-line reply so the daemon is not writing to a closed socket.
                conn.get_input_stream().read_bytes_async(512, GLib.PRIORITY_DEFAULT, null, (inp, r2) => {
                    try {
                        inp.read_bytes_finish(r2);
                    } catch {}
                    conn.close_async(GLib.PRIORITY_DEFAULT, null, null);
                });
            });
        });
    }
}

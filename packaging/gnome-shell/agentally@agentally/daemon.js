// agentallyd's local socket: one JSON object per line each way
// (docs/API.md). No GNOME Shell imports, so plain gjs can
// load this file too.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

export function socketPath() {
    return GLib.build_filenamev([GLib.get_user_runtime_dir(), 'agentally', 'agentallyd.sock']);
}

/// Present while agentally is quit (`agentally stop`); agentallyd removes it
/// when it starts.
export function quitMarkerPath() {
    return GLib.build_filenamev([GLib.get_user_runtime_dir(), 'agentally', 'quit']);
}

function connect(cancellable) {
    return new Promise((resolve, reject) => {
        new Gio.SocketClient().connect_async(
            Gio.UnixSocketAddress.new(socketPath()), cancellable, (c, res) => {
                try {
                    resolve(c.connect_finish(res));
                } catch (e) {
                    reject(e);
                }
            });
    });
}

function writeLine(conn, obj, cancellable) {
    const bytes = new GLib.Bytes(new TextEncoder().encode(`${JSON.stringify(obj)}\n`));
    return new Promise((resolve, reject) => {
        conn.get_output_stream().write_bytes_async(bytes, GLib.PRIORITY_DEFAULT, cancellable, (o, r) => {
            try {
                o.write_bytes_finish(r);
                resolve();
            } catch (e) {
                reject(e);
            }
        });
    });
}

function readLine(input, cancellable) {
    return new Promise((resolve, reject) => {
        input.read_line_async(GLib.PRIORITY_DEFAULT, cancellable, (i, r) => {
            try {
                const [line] = i.read_line_finish_utf8(r);
                resolve(line);
            } catch (e) {
                reject(e);
            }
        });
    });
}

/** Send one request and return the parsed one-line reply. Throws if
 * agentallyd is not running. */
export async function request(obj) {
    const conn = await connect(null);
    try {
        await writeLine(conn, obj, null);
        const line = await readLine(new Gio.DataInputStream({base_stream: conn.get_input_stream()}), null);
        if (line === null)
            throw new Error('agentallyd closed the connection');
        return JSON.parse(line);
    } finally {
        conn.close_async(GLib.PRIORITY_DEFAULT, null, null);
    }
}

/** Subscribe to events: `onMessage` gets each parsed line, `onClose` is
 * called once when the connection fails or ends (not after `stop`).
 * Returns `stop`. */
export function subscribe(onMessage, onClose) {
    const cancellable = new Gio.Cancellable();
    (async () => {
        let conn = null;
        try {
            conn = await connect(cancellable);
            await writeLine(conn, {cmd: 'subscribe'}, cancellable);
            const input = new Gio.DataInputStream({base_stream: conn.get_input_stream()});
            for (;;) {
                const line = await readLine(input, cancellable);
                if (line === null)
                    break;
                try {
                    onMessage(JSON.parse(line));
                } catch (e) {
                    logError(e, 'agentally: event');
                }
            }
        } catch {
            // Not running, or stopped: either way the loop ends here.
        }
        conn?.close_async(GLib.PRIORITY_DEFAULT, null, null);
        if (!cancellable.is_cancelled())
            onClose();
    })();
    return () => cancellable.cancel();
}

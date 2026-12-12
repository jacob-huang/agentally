// Top-bar indicator: a dot in the colour of the most urgent agent state,
// and a menu with the keypad, its battery and every agent session. A
// session in an Orca terminal can be clicked to bring that terminal to the
// front, as the knob tap does.
//
// Updates come from agentallyd's event stream (agent, device and battery
// events), with a full refresh when the menu opens and every 30 s.

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import St from 'gi://St';

import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {request, subscribe} from './daemon.js';

const RECONNECT_S = 5;
const REFRESH_S = 30;
/// Most urgent first, as agentallyd ranks them.
const ORDER = ['listening', 'waiting', 'error', 'working', 'done', 'idle'];
const WORDS = {
    listening: 'listening',
    waiting: 'waiting for you',
    error: 'error',
    working: 'working',
    done: 'done',
    idle: 'idle',
};

function dirName(cwd) {
    return cwd ? GLib.path_get_basename(cwd) : '';
}

export const Indicator = GObject.registerClass(
class AgentallyIndicator extends PanelMenu.Button {
    _init() {
        super._init(0.5, 'Agentally');
        this._dot = new St.Widget({
            style_class: 'agentally-dot agentally-offline',
            y_align: Clutter.ActorAlign.CENTER,
        });
        this.add_child(this._dot);

        this._header = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._summary = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._sessions = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._header);
        this.menu.addMenuItem(this._summary);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addMenuItem(this._sessions);
        this.menu.connect('open-state-changed', (_m, open) => {
            if (open)
                this._refresh();
        });

        this._status = null;
        this._list = [];
        this._running = false;
        this._busy = false;
        this._again = false;
        this._stop = null;
        this._reconnectId = 0;
        this._refreshId = GLib.timeout_add_seconds(GLib.PRIORITY_LOW, REFRESH_S, () => {
            this._refresh();
            return GLib.SOURCE_CONTINUE;
        });
        this._render();
        this._connect();
    }

    _connect() {
        this._stop = subscribe(m => this._onMessage(m), () => {
            this._stop = null;
            this._running = false;
            this._render();
            this._reconnectId = GLib.timeout_add_seconds(GLib.PRIORITY_LOW, RECONNECT_S, () => {
                this._reconnectId = 0;
                this._connect();
                return GLib.SOURCE_REMOVE;
            });
        });
    }

    _onMessage(m) {
        if (m.type === 'subscribed' ||
            (m.type === 'event' && ['agent', 'device', 'battery'].includes(m.event?.kind)))
            this._refresh();
    }

    /// Read status and sessions; one at a time, the latest request wins.
    async _refresh() {
        if (this._busy) {
            this._again = true;
            return;
        }
        this._busy = true;
        do {
            this._again = false;
            try {
                const st = await request({cmd: 'status'});
                const ss = await request({cmd: 'sessions'});
                this._status = st.status ?? null;
                this._list = ss.sessions ?? [];
                this._running = true;
            } catch {
                this._running = false;
            }
        } while (this._again && !this._destroyed);
        this._busy = false;
        if (!this._destroyed)
            this._render();
    }

    _state() {
        if (!this._running)
            return 'offline';
        if (!this._status?.connected)
            return 'noreceiver';
        return this._status.agent_state ?? 'idle';
    }

    _headerText() {
        const st = this._status;
        if (!this._running)
            return 'agentallyd is not running';
        if (!st.connected)
            return st.conflict ? `Keypad: ${st.conflict}` : 'Keypad: receiver not connected';
        if (st.key_unit_online === false)
            return 'Keypad: off or asleep';
        const b = st.battery;
        if (!b)
            return 'Keypad: connected';
        return `Keypad: battery ${b.percent}%${b.charging ? ', charging' : ''}`;
    }

    _render() {
        const state = this._state();
        this._dot.style_class = `agentally-dot agentally-${state}`;
        this.accessible_name = `Agentally: ${WORDS[state] ?? state}`;
        this._header.label.text = this._headerText();

        const list = [...this._list].sort((a, b) =>
            ORDER.indexOf(a.state) - ORDER.indexOf(b.state) || a.updated_ms_ago - b.updated_ms_ago);
        this._summary.visible = this._running;
        this._summary.label.text = list.length
            ? `Agents: ${WORDS[this._status?.agent_state] ?? 'idle'}`
            : 'No agent sessions';

        this._sessions.removeAll();
        for (const s of list) {
            const where = dirName(s.cwd) || s.id.slice(0, 8);
            const item = new PopupMenu.PopupMenuItem(`${s.source}   ${where}   ${WORDS[s.state] ?? s.state}`);
            item.insert_child_at_index(new St.Widget({
                style_class: `agentally-dot agentally-small agentally-${s.state}`,
                y_align: Clutter.ActorAlign.CENTER,
            }), 1);
            if (s.orca) {
                item.connect('activate', () => {
                    request({cmd: 'orca.show', handle: s.orca}).catch(() => {});
                });
            } else {
                // Not in Orca: nothing to switch to.
                item.reactive = false;
            }
            this._sessions.addMenuItem(item);
        }
    }

    destroy() {
        this._destroyed = true;
        this._stop?.();
        for (const id of [this._reconnectId, this._refreshId]) {
            if (id)
                GLib.source_remove(id);
        }
        this._reconnectId = this._refreshId = 0;
        super.destroy();
    }
});

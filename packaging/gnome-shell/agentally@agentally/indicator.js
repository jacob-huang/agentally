// Top-bar indicator: one shape per agent session, in the colour of its
// state, with the session's number (the same as in `agentally sessions`),
// in fixed order by number. The shape says which agent it is: a circle for
// Claude Code, a square for Codex, a triangle for pi, a diamond for others.
// With no sessions, one grey circle; a ring when the receiver or the daemon
// is missing. The menu shows the device (the keypad), its battery and every
// session; a session in an Orca terminal can be clicked to bring that
// terminal to the front, as the knob tap does.
//
// Updates come from agentallyd's event stream (agent, device and battery
// events), with a full refresh when the menu opens and every 30 s.

import Cairo from 'cairo';
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Pango from 'gi://Pango';
import PangoCairo from 'gi://PangoCairo';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

// Loaded by extension.js under a `?v=` path; daemon.js comes from the same
// version (a plain import would get the copy GJS kept from login).
const VERSION = import.meta.url.match(/\?.*$/)?.[0] ?? '';
const {quitMarkerPath, request, subscribe} = await import(`./daemon.js${VERSION}`);

const RECONNECT_S = 5;
const REFRESH_S = 30;
/// More sessions than this show as "+N" after the last shape.
const MAX_SHAPES = 6;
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
const SHAPES = {claude: 'circle', codex: 'square', pi: 'triangle'};
/// Longest problem line in the menu, in characters.
const PROBLEM_MAX = 90;

/// A problem's line, cut to fit. As in the menu bar's view.rs.
function problemLine(text) {
    const chars = [...(text ?? '').split('\n')[0]];
    return chars.length > PROBLEM_MAX
        ? `${chars.slice(0, PROBLEM_MAX - 1).join('')}…`
        : chars.join('');
}

/// Where dictation goes, in words: as the menu bar's view.rs.
const DICTATION = {
    type: 'types at the cursor',
    orca: 'goes to the waiting agent in Orca',
    command: 'goes to your command',
};

/// How long ago, in words: as agentally_api::ago.
function ago(ms) {
    const s = Math.floor((ms ?? 0) / 1000);
    if (s < 60)
        return 'just now';
    if (s < 3600)
        return `${Math.floor(s / 60)} min ago`;
    if (s < 172800)
        return `${Math.floor(s / 3600)} h ago`;
    return `${Math.floor(s / 86400)} days ago`;
}

function agentallyCli() {
    return GLib.find_program_in_path('agentally') ??
        GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'agentally']);
}

/// Run the agentally command: `config agent` (the coding agent in a
/// terminal, asked to help configure agentally), `config summary --window`
/// (the settings in words) or `stop` (quit until the next login). `done`
/// runs when it has finished.
function runAgentally(args, done = () => {}) {
    const cli = agentallyCli();
    try {
        const proc = Gio.Subprocess.new([cli, ...args],
            Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
        proc.wait_async(null, () => done());
    } catch (e) {
        console.error(`agentally: cannot run ${cli} ${args.join(' ')}: ${e.message}`);
    }
}

/// The coding agents installed here, `[{id, name, picked}]`
/// (`agentally config agent --list --json`); `[]` if that fails.
function listAgents() {
    return new Promise(resolve => {
        try {
            const proc = Gio.Subprocess.new([agentallyCli(), 'config', 'agent', '--list', '--json'],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
            proc.communicate_utf8_async(null, null, (p, res) => {
                try {
                    const [, out] = p.communicate_utf8_finish(res);
                    const list = JSON.parse(out);
                    resolve(Array.isArray(list) ? list : []);
                } catch {
                    resolve([]);
                }
            });
        } catch {
            resolve([]);
        }
    });
}

function dirName(cwd) {
    return cwd ? GLib.path_get_basename(cwd) : '';
}

/// The shape for a kind of agent.
function shapeOf(agent) {
    return SHAPES[agent] ?? 'diamond';
}

function tracePath(cr, shape, w, h) {
    const m = Math.min(w, h);
    const [x, y] = [(w - m) / 2, (h - m) / 2];
    switch (shape) {
    case 'circle':
    case 'ring':
        cr.arc(w / 2, h / 2, m / 2 - (shape === 'ring' ? 1 : 0), 0, 2 * Math.PI);
        break;
    case 'square':
        cr.rectangle(x + m * 0.08, y + m * 0.08, m * 0.84, m * 0.84);
        break;
    case 'triangle':
        cr.moveTo(w / 2, y);
        cr.lineTo(x + m, y + m * 0.92);
        cr.lineTo(x, y + m * 0.92);
        cr.closePath();
        break;
    default: // diamond
        cr.moveTo(w / 2, y);
        cr.lineTo(x + m, h / 2);
        cr.lineTo(w / 2, y + m);
        cr.lineTo(x, h / 2);
        cr.closePath();
    }
}

/// Where a character sits inside each shape: centre (fractions of the size)
/// and text height. A triangle's room is low and narrow.
const TEXT_BOX = {
    circle: [0.5, 0.5, 0.68],
    square: [0.5, 0.5, 0.7],
    triangle: [0.5, 0.68, 0.66],
    diamond: [0.5, 0.5, 0.6],
};

/// Cut `text` out of what is drawn so far, centred on its ink.
function cutText(cr, node, shape, text, w, h) {
    const [fx, fy, size] = TEXT_BOX[shape] ?? TEXT_BOX.circle;
    const font = node.get_font().copy();
    font.set_weight(Pango.Weight.BOLD);
    font.set_absolute_size(Math.min(w, h) * size * Pango.SCALE);
    const layout = PangoCairo.create_layout(cr);
    layout.set_font_description(font);
    layout.set_text(text, -1);
    const [ink] = layout.get_pixel_extents();
    cr.setOperator(Cairo.Operator.CLEAR);
    cr.moveTo(Math.round(w * fx - ink.x - ink.width / 2), Math.round(h * fy - ink.y - ink.height / 2));
    PangoCairo.show_layout(cr, layout);
}

/// A shape drawn in the foreground colour its style classes give it, with
/// `text` (one character) cut out of it.
function shapeWidget(shape, classes, text = '') {
    const area = new St.DrawingArea({
        style_class: `agentally-shape ${classes}`,
        y_align: Clutter.ActorAlign.CENTER,
    });
    area.connect('repaint', a => {
        const cr = a.get_context();
        const [w, h] = a.get_surface_size();
        const c = a.get_theme_node().get_foreground_color();
        cr.setSourceRGBA(c.red / 255, c.green / 255, c.blue / 255, c.alpha / 255);
        tracePath(cr, shape, w, h);
        if (shape === 'ring') {
            cr.setLineWidth(2);
            cr.stroke();
        } else {
            cr.fill();
            if (text)
                cutText(cr, a.get_theme_node(), shape, text, w, h);
        }
        cr.$dispose();
    });
    return area;
}

/// The character inside a session's mark (older daemons send only `n`).
function markOf(s) {
    if (s.mark)
        return s.mark;
    const n = s.n || 0;
    const chars = '123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
    return n ? chars[n - 1] ?? '*' : '';
}

/// The window an agent runs in, for agents not in Orca: the window of the
/// nearest process above the one that reported the session (its terminal,
/// editor…). Several windows of one process (a terminal server): the one
/// whose title names the agent's folder, else the one used last.
function windowFor(s) {
    const pids = s.pids ?? [];
    if (!pids.length)
        return null;
    const windows = global.get_window_actors()
        .map(a => a.meta_window)
        .filter(w => w && !w.is_skip_taskbar());
    const dir = dirName(s.cwd);
    for (const pid of pids) {
        const mine = windows.filter(w => w.get_pid() === pid);
        if (mine.length === 1)
            return mine[0];
        if (mine.length > 1) {
            return mine.find(w => dir && (w.get_title() ?? '').includes(dir)) ??
                mine.sort((a, b) => b.get_user_time() - a.get_user_time())[0];
        }
    }
    return null;
}

/// Sessions by number; agentally's own (no number) last.
function byNumber(list) {
    return [...list].sort((a, b) => ((a.n || 1e9) - (b.n || 1e9)) || a.id.localeCompare(b.id));
}

// A GType name is taken for the session: each loaded version needs its own.
export const Indicator = GObject.registerClass({
    GTypeName: `AgentallyIndicator${VERSION.replace(/[^A-Za-z0-9]/g, '_')}`,
}, class AgentallyIndicator extends PanelMenu.Button {
    _init(menuVersion) {
        super._init(0.5, 'Agentally');
        this._menuVersion = menuVersion;
        this._agents = [];
        this._bar = new St.BoxLayout({style_class: 'agentally-bar'});
        this.add_child(this._bar);

        this._header = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._summary = new PopupMenu.PopupMenuItem('', {reactive: false});
        // What agentallyd sees wrong, a line each, and one action for all.
        this._problems = new PopupMenu.PopupMenuSection();
        this._fix = new PopupMenu.PopupMenuItem('');
        this._fix.connect('activate', () => runAgentally(['fix']));
        this._sessions = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._header);
        this.menu.addMenuItem(this._summary);
        this.menu.addMenuItem(this._problems);
        this.menu.addMenuItem(this._fix);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addMenuItem(this._sessions);
        this._legend = new PopupMenu.PopupBaseMenuItem({reactive: false});
        this._legendSeparator = new PopupMenu.PopupSeparatorMenuItem();
        this.menu.addMenuItem(this._legendSeparator);
        this.menu.addMenuItem(this._legend);
        // Which shape is which agent: a grey shape before each name.
        const row = new St.BoxLayout({style_class: 'agentally-legend'});
        for (const [shape, name] of [['circle', 'Claude Code'], ['square', 'Codex'], ['triangle', 'pi'], ['diamond', 'other']]) {
            row.add_child(shapeWidget(shape, 'agentally-small agentally-idle'));
            row.add_child(new St.Label({text: name, style_class: 'agentally-legend-name', y_align: Clutter.ActorAlign.CENTER}));
        }
        this._legend.add_child(row);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._version = new PopupMenu.PopupMenuItem('', {reactive: false});
        this._update = new PopupMenu.PopupMenuItem('', {reactive: false});
        this.menu.addMenuItem(this._version);
        this.menu.addMenuItem(this._update);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        // With no coding agent installed it shows the settings instead.
        this._configure = this.menu.addAction('', () => runAgentally(
            this._agents.length ? ['config', 'agent'] : ['config', 'summary', '--window']));
        this._agentMenu = new PopupMenu.PopupSubMenuMenuItem('Coding agent');
        this.menu.addMenuItem(this._agentMenu);
        this._dictation = new PopupMenu.PopupSubMenuMenuItem('Dictation');
        this._dictationKey = null;
        this.menu.addMenuItem(this._dictation);
        // Which device is active: only when another one is set up.
        this._deviceMenu = new PopupMenu.PopupSubMenuMenuItem('Device');
        this._deviceKey = null;
        this.menu.addMenuItem(this._deviceMenu);
        this._showSettings = this.menu.addAction('Show settings…',
            () => runAgentally(['config', 'summary', '--window']));
        this.menu.addAction('Quit agentally', () => runAgentally(['stop'], () => this._refresh()));
        this.menu.connect('open-state-changed', (_m, open) => {
            if (open) {
                this._refresh();
                this._refreshAgents();
            }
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
        this._refreshAgents();
        this._connect();
    }

    async _refreshAgents() {
        const agents = await listAgents();
        if (this._destroyed)
            return;
        this._agents = agents;
        this._renderAgents();
    }

    /// "Configure with …", the "Coding agent" submenu and "Show settings…".
    _renderAgents() {
        const picked = this._agents.find(a => a.picked);
        this._configure.label.text = picked ? `Configure with ${picked.name}…` : 'Show settings…';
        this._showSettings.visible = this._agents.length > 0;
        this._agentMenu.visible = this._agents.length > 1;
        this._agentMenu.menu.removeAll();
        for (const a of this._agents) {
            const item = new PopupMenu.PopupMenuItem(a.name);
            item.setOrnament(a.picked ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
            item.connect('activate', () => runAgentally(['config', 'agent', '--choose', a.id],
                () => this._refreshAgents()));
            this._agentMenu.menu.addMenuItem(item);
        }
        this._renderProblems();
    }

    /// Where dictation goes, and the choices: switches with `agentally voice
    /// deliver` until agentallyd restarts.
    _renderDictation() {
        const mode = this._running ? this._status?.voice_deliver : null;
        const switched = Boolean(this._status?.voice_deliver_switched);
        this._dictation.visible = Boolean(mode);
        if (!mode)
            return;
        this._dictation.label.text = `Dictation: ${DICTATION[mode] ?? mode}`;
        // Rebuilt only on a change: an open submenu would close.
        const key = `${mode} ${switched}`;
        if (key === this._dictationKey)
            return;
        this._dictationKey = key;
        const options = [['Type at the cursor', 'type'], ['Send to the waiting agent in Orca', 'orca']];
        // Only for those who set up a command (voice.deliver_command).
        if (mode === 'command')
            options.push(['Run my command', 'command']);
        this._dictation.menu.removeAll();
        for (const [label, m] of options) {
            const item = new PopupMenu.PopupMenuItem(label);
            item.setOrnament(m === mode ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
            item.connect('activate', () => runAgentally(['voice', 'deliver', m]));
            this._dictation.menu.addMenuItem(item);
        }
        if (switched) {
            this._dictation.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
            this._dictation.menu.addAction("Back to the config's choice",
                () => runAgentally(['voice', 'deliver', 'default']));
        }
    }

    /// The "Device" submenu, as the menu bar's view.rs: "Automatic", then
    /// the devices set up; shown only when one other than the active device
    /// is set up, one can be set up ("Set up …") or removed ("Remove …"). Switches with
    /// `agentally device use`.
    _renderDevices() {
        const known = this._running ? this._status?.devices ?? [] : [];
        const setups = known.filter(d => d.supported && !d.set_up);
        // Not the AU05 while it is the only supported device set up (the daemon refuses).
        const removes = known.filter(d => d.supported && d.set_up &&
            (d.id !== 'au05' || known.some(o => o.supported && o.set_up && o.id !== 'au05')));
        const show = setups.length > 0 || removes.length > 0 || known.some(d => d.set_up && !d.active);
        this._deviceMenu.visible = show;
        if (!show) {
            this._deviceKey = null;
            return;
        }
        const automatic = Boolean(this._status?.device?.automatic);
        const items = [{id: 'auto', label: 'Automatic', active: automatic}];
        for (const d of known.filter(k => k.set_up || k.active)) {
            items.push({
                id: d.id,
                label: d.present ? d.name : `${d.name} (not connected)`,
                active: d.active,
            });
        }
        // Rebuilt only on a change: an open submenu would close.
        const key = JSON.stringify([items, setups.map(d => [d.id, d.name]),
            removes.map(d => [d.id, d.name])]);
        if (key === this._deviceKey)
            return;
        this._deviceKey = key;
        this._deviceMenu.menu.removeAll();
        // "Automatic" and the device it picked are both marked.
        for (const it of items) {
            const item = new PopupMenu.PopupMenuItem(it.label);
            item.setOrnament(it.active ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
            item.connect('activate', () => runAgentally(['device', 'use', it.id]));
            this._deviceMenu.menu.addMenuItem(item);
        }
        if (setups.length > 0)
            this._deviceMenu.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        for (const d of setups) {
            const item = new PopupMenu.PopupMenuItem(`Set up ${d.name}…`);
            item.connect('activate', () => runAgentally(['device', 'setup', d.id, '--window']));
            this._deviceMenu.menu.addMenuItem(item);
        }
        if (removes.length > 0)
            this._deviceMenu.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        for (const d of removes) {
            const item = new PopupMenu.PopupMenuItem(`Remove ${d.name}…`);
            item.connect('activate', () => runAgentally(['device', 'remove', d.id, '--window']));
            this._deviceMenu.menu.addMenuItem(item);
        }
    }

    _problemList() {
        return this._running ? this._status?.problems ?? [] : [];
    }

    _renderProblems() {
        const problems = this._problemList();
        this._problems.removeAll();
        for (const p of problems) {
            const item = new PopupMenu.PopupMenuItem(problemLine(p.text), {reactive: false});
            item.label.add_style_class_name('agentally-error');
            this._problems.addMenuItem(item);
        }
        const picked = this._agents.find(a => a.picked);
        this._fix.visible = problems.length > 0 && picked !== undefined;
        this._fix.label.text = picked ? `Fix with ${picked.name}…` : '';
    }

    /// agentallyd's version, and this menu's if it differs.
    _versionText() {
        const daemon = this._running ? this._status?.daemon : null;
        const menu = this._menuVersion;
        // extension.js loads this file again when it changes, so a
        // difference is an update half done (or a daemon not restarted).
        if (daemon && menu && daemon !== menu)
            return `agentally ${daemon} (this menu ${menu})`;
        return `agentally ${daemon ?? menu ?? ''}`.trim();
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
            (m.type === 'event' && ['agent', 'sessions', 'device', 'battery', 'config', 'voice_deliver', 'active_device'].includes(m.event?.kind)))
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

    /// As the menu bar's view.rs. An older agentallyd names no device: it
    /// drives the AU05 ("Ulanzi Vibekey AU05").
    _headerText() {
        const st = this._status;
        if (!this._running)
            return 'agentallyd is not running';
        const name = st.device?.name ?? 'Ulanzi Vibekey AU05';
        const au05 = !st.device || st.device.id === 'au05';
        if (!st.connected) {
            if (st.conflict)
                return `${name}: ${st.conflict}`;
            return au05 ? `${name}: receiver not connected` : `${name}: not connected`;
        }
        if (st.key_unit_online === false)
            return `${name}: off or asleep`;
        const b = st.battery;
        if (b?.percent === null || b?.percent === undefined)
            return `${name}: connected`;
        return `${name}: battery ${b.percent}%${b.charging ? ', charging' : ''}`;
    }

    /// The top bar: a mark per session (shape, state colour, ID inside), or
    /// one overall mark.
    _renderBar(state, list) {
        this._bar.destroy_all_children();
        const shown = this._running && this._status?.connected ? list : [];
        if (!shown.length) {
            const hollow = state === 'offline' || state === 'noreceiver';
            this._bar.add_child(shapeWidget(hollow ? 'ring' : 'circle', `agentally-${state}`));
            return;
        }
        for (const s of shown.slice(0, MAX_SHAPES)) {
            this._bar.add_child(shapeWidget(shapeOf(s.agent || s.source), `agentally-${s.state}`, markOf(s)));
        }
        if (shown.length > MAX_SHAPES) {
            this._bar.add_child(new St.Label({
                text: `+${shown.length - MAX_SHAPES}`,
                style_class: 'agentally-num agentally-more',
                y_align: Clutter.ActorAlign.CENTER,
            }));
        }
    }

    _render() {
        // Quit: no icon until agentallyd runs again (it removes the marker;
        // the reconnect every few seconds then finds it).
        this.container.visible = this._running ||
            !GLib.file_test(quitMarkerPath(), GLib.FileTest.EXISTS);
        const state = this._state();
        const list = byNumber(this._list);
        this._renderBar(state, list);
        const urgent = [...list].sort((a, b) => ORDER.indexOf(a.state) - ORDER.indexOf(b.state))[0];
        const problems = this._problemList();
        this.accessible_name = `Agentally: ${list.length} agents, ${WORDS[urgent?.state ?? state] ?? state}` +
            (problems.length === 1 ? `; ${problems[0].text}` : '') +
            (problems.length > 1 ? `; ${problems.length} problems` : '');
        this._header.label.text = this._headerText();

        this._summary.visible = this._running;
        this._renderProblems();
        this._renderDictation();
        this._renderDevices();
        this._version.label.text = this._versionText();
        const update = this._running ? this._status?.update : null;
        this._update.visible = Boolean(update);
        this._update.label.text = update ? `Update available: ${update} (agentally update)` : '';
        this._summary.label.text = list.length
            ? `Agents: ${WORDS[this._status?.agent_state] ?? 'idle'}`
            : 'No agent sessions';

        this._sessions.removeAll();
        for (const s of list) {
            const where = dirName(s.cwd) || s.id.slice(0, 8);
            const agent = s.agent || s.source;
            // Why it is in its state (an older agentallyd: the state), and
            // how long ago.
            const why = s.reason ?? WORDS[s.state] ?? s.state;
            const item = new PopupMenu.PopupMenuItem(`${agent}   ${where}   ${why} · ${ago(s.updated_ms_ago)}`);
            item.insert_child_at_index(shapeWidget(shapeOf(agent), `agentally-menu-mark agentally-${s.state}`, markOf(s)), 1);
            if (s.orca) {
                item.connect('activate', () => {
                    request({cmd: 'orca.show', handle: s.orca}).catch(() => {});
                });
            } else if (windowFor(s)) {
                item.connect('activate', () => {
                    // Looked up again: windows come and go.
                    const w = windowFor(s);
                    if (w)
                        Main.activateWindow(w);
                });
            } else {
                // No window found: nothing to switch to.
                item.reactive = false;
            }
            this._sessions.addMenuItem(item);
        }
        this._legend.visible = this._legendSeparator.visible = list.length > 0;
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

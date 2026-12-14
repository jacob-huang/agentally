// agentally for GNOME Shell: reports the focused application to agentallyd (for
// per-application bindings) and shows the agents' state in the top bar.
// Talks only to the local agentallyd socket; never sends window titles.
//
// This file is the loader. GJS keeps a module by its exact URL until the
// next login, so after an update the same path would give back the old
// code. The loader imports the rest (focus.js, indicator.js, and through
// them daemon.js) under a new `?v=` path each time the files change, and
// swaps the menu: an update shows within seconds. Keep this file small and
// rare to change: it is itself only loaded again at login.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

/// Quiet time after the last file change before loading again: a package
/// install replaces the files one by one.
const SETTLE_MS = 2000;

export default class AgentallyExtension extends Extension {
    enable() {
        this._generation = 0;
        this._settleId = 0;
        this._monitor = this.dir.monitor_directory(Gio.FileMonitorFlags.WATCH_MOVES, null);
        this._monitor.connect('changed', () => this._changed());
        this._load(false);
    }

    disable() {
        // A load still under way drops what it imported.
        this._generation++;
        if (this._settleId)
            GLib.source_remove(this._settleId);
        this._settleId = 0;
        this._monitor?.cancel();
        this._monitor = null;
        this._drop();
    }

    _changed() {
        if (this._settleId)
            GLib.source_remove(this._settleId);
        this._settleId = GLib.timeout_add(GLib.PRIORITY_LOW, SETTLE_MS, () => {
            this._settleId = 0;
            this._load(true);
            return GLib.SOURCE_REMOVE;
        });
    }

    async _load(update) {
        const generation = ++this._generation;
        const v = `?v=${GLib.get_real_time()}`;
        let focus, indicator;
        try {
            [focus, indicator] = await Promise.all([
                import(`./focus.js${v}`),
                import(`./indicator.js${v}`),
            ]);
        } catch (e) {
            console.error(`agentally: could not load the ${update ? 'updated ' : ''}menu: ${e}`);
            return;
        }
        if (generation !== this._generation)
            return;
        // Made before the old ones go: if this fails, the old menu stays.
        let next;
        try {
            next = {
                focus: new focus.FocusReporter(),
                indicator: new indicator.Indicator(this._versionName()),
            };
        } catch (e) {
            console.error(`agentally: could not start the ${update ? 'updated ' : ''}menu: ${e}`);
            return;
        }
        this._drop();
        if (update)
            this._reloadStylesheet();
        this._focus = next.focus;
        this._indicator = next.indicator;
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    _drop() {
        this._focus?.destroy();
        this._indicator?.destroy();
        this._focus = this._indicator = null;
    }

    /// The installed version, read again: the package writes it into
    /// metadata.json.
    _versionName() {
        try {
            const [, bytes] = this.dir.get_child('metadata.json').load_contents(null);
            return JSON.parse(new TextDecoder().decode(bytes))['version-name'] ?? null;
        } catch {
            return this.metadata['version-name'] ?? null;
        }
    }

    _reloadStylesheet() {
        const file = this.dir.get_child('stylesheet.css');
        const theme = St.ThemeContext.get_for_stage(global.stage).get_theme();
        theme.unload_stylesheet(file);
        try {
            theme.load_stylesheet(file);
        } catch (e) {
            console.error(`agentally: could not load the updated stylesheet: ${e}`);
        }
    }
}

// agentally for GNOME Shell: reports the focused application to agentallyd (for
// per-application bindings) and shows the agents' state in the top bar.
// Talks only to the local agentallyd socket; never sends window titles.

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {FocusReporter} from './focus.js';
import {Indicator} from './indicator.js';

export default class AgentallyExtension extends Extension {
    enable() {
        this._focus = new FocusReporter();
        this._indicator = new Indicator(this.metadata['version-name'] ?? null);
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    disable() {
        this._focus?.destroy();
        this._indicator?.destroy();
        this._focus = this._indicator = null;
    }
}

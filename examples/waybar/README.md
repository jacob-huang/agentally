# agentally in Waybar

A [Waybar](https://github.com/Alexays/Waybar) module showing your agents as
agentally's menus do: a mark per agent session (● Claude Code, ■ Codex,
▲ pi, ◆ others) in the colour of its state, with its number, and the
keypad's battery and every session in the tooltip. It is an example of the
[socket API](../../docs/API.md): standard-library Python, no agentally
code.

Install:

    install -m 755 agentally-waybar.py ~/.local/bin/

In `~/.config/waybar/config.jsonc`, add `"custom/agentally"` to a
`modules-…` list, and:

    "custom/agentally": {
        "exec": "~/.local/bin/agentally-waybar.py",
        "return-type": "json",
        "restart-interval": 5
    }

Optional, in `~/.config/waybar/style.css` (the class is the most urgent
state, or `offline` / `noreceiver`):

    #custom-agentally.waiting { background: rgba(246, 160, 10, 0.25); }
    #custom-agentally.error   { background: rgba(224, 27, 36, 0.25); }

It updates on agentallyd's events and shows a grey ring while agentallyd
or the receiver is away. Tests: `python3 -m unittest discover -s
examples/waybar` (a fake agentallyd on a temporary socket).

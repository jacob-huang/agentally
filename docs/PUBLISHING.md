# Before making the repo public

**Decided 2026-12-09:** publish the TEA key with the README notice (option A),
MIT for the whole repo, and commit author rewritten to the GitHub `noreply`
address; session links, hostname and serial kept.

Decisions to make before the first push to a public remote. Checked on
2026-12-09 against the repo and the reference clones in `refs/` (ignored by
git). Nothing here is legal advice.

## Already in order

- **halokey attribution.** `crates/agentally-proto` and `crates/agentally-hid` are
  derived from halokey (MIT). `THIRD_PARTY_NOTICES.md` carries its copyright and
  licence text, the commit used and what was changed; both crates' `Cargo.toml`
  say `license = "MIT"` and credit jiangzhuo. MIT asks for nothing more. The
  Chinese source comments can stay; translating them is optional.
- **No vendor material.** `refs/` (other projects' clones) and `build/`
  (including a Studio log excerpt and a halokey build) are in `.gitignore` and
  have never been committed. The repo describes what Studio does (function
  names from its decoded logs, its event-to-state mapping) but holds none of
  its code, binaries or assets. `tools/xlog_decode.py` reads the open Tencent
  mars log format and contains no Ulanzi constants.

## 1. The TEA key

The vendor protocol encrypts frames with TEA under one fixed 16-byte key taken
from Ulanzi's host software. It is the same for every unit. It appears in
`crates/agentally-proto/src/tea.rs` (from halokey) and `tools/au05cap.py`, and has
been in the history since the Phase 0 commit.

Among the ten reference projects, seven carry it in their source: au05ctl,
halokey, olanzi, vibekey-lite, vibekey-elements, vibekey-driver and
openvibe-vibekey-mac. au05ctl states the reasoning in its README: it is a
protocol constant needed for interoperability, no Ulanzi code is included, and
rights holders can open an issue. The plan mentions a project that deliberately
keeps the key out; it is not among the clones here.

| Option | What it takes | Cost |
| --- | --- | --- |
| **A. Publish it as a protocol constant** (recommended) | Add an au05ctl-style notice to the README: unofficial, trademarks, interoperability, no vendor code, contact for objections | None; matches most of the community |
| B. Keep it out | Load the key from a file or environment variable at runtime, document how users find it, remove it from both files, and rewrite the history (it is in every commit since Phase 0) | Install no longer works out of the box; history rewrite |

## 2. A licence for the rest of the repo

Only the two vendored crates declare a licence. The workspace, the other four
crates, the tools and the docs have none, so as published they would be "all
rights reserved".

| Option | Notes |
| --- | --- |
| **MIT** (recommended) | Same as halokey and every licensed reference project. Add `LICENSE`, and `license = "MIT"` to the workspace and each crate |
| MIT OR Apache-2.0 | The usual Rust dual licence; Apache-2.0 adds an explicit patent grant. Fine alongside the MIT crates |

## 3. Personal details in the history and docs

- **Commit author.** All commits carry your personal email address. GitHub
  shows it on every commit. To hide it, rewrite the author to your GitHub
  `noreply` address before the first push (`git filter-repo --mailmap`), and set
  that address for future commits. After the first public push, a rewrite no
  longer removes it.
- **Session links.** Every commit message ends with a `Claude-Session:` link.
  The links need your login to open, but they show that sessions exist; keep
  them or strip them in the same rewrite.
- **Hostname.** `ser9max` appears in `docs/VOICE.md` and the plan, as the
  benchmark machine. Harmless; replace with "a Ryzen mini PC" if you prefer.
- **Device serial.** `202609081030` appears in `docs/PROTOCOL.md`,
  `docs/phase0-report.md` and two descriptor dumps. It looks like a build
  timestamp, not a per-unit secret; it identifies only this unit.

## 4. Smaller items

- README: add the notice from option A whatever is chosen for the key, and say
  which firmware it was tested with (4.6.3).
- The plan moved to `docs/PLAN.md` (done 2026-12-09).

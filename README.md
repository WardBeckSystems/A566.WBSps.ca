# A566.WBSps.ca

The **A566** rack of the Ward-Beck XTM (the footer's MIX drop-up): an automatic microphone mixer. Eight modules,
**HOST**, **SIDEKICK**, **GUEST 1 … 4**, **REMOTE 1 · 2**, each an MXL flow.

Gain sharing, the Dugan topology: the program path is clean (input → VCA → bus); a side chain weights each input
(WEIGHT), filters it toward speech (FOCUS) and detects its level Lᵢ, and every VCA gets gᵢ = wᵢLᵢ / ΣwL within its
group. The gains always add up to one: one open microphone's worth, however many are up.

Each module: the input selector, **DIALOG** (a talker detected), the input bar and **REDUCTION**, **WEIGHT**,
**FOCUS**, **GROUP** (A · B · C automixers, X a ducker dipped while anyone talks), **BUS 1 … 4** assigns, **MUTE**,
**AUTO** (out: removed from the automix, straight through).

## Layout

| | |
|---|---|
| `web/` | the XTM face, mounted in [XTM.WBSps.ca](https://github.com/WardBeckSystems/XTM.WBSps.ca) as `A566.WBSps.ca/` |
| `rust/` | the [Ward-Beck Audio Tap](https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap) plugin (crate `wbs-a566`, `/api/a566`, transmitting `wbs-a566-bus1 … 4`), mounted in the Tap as `modules/A566.WBSps.ca/` |

Test procedure and link check: [TEST.md](TEST.md).

Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).

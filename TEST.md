# Test: A566 automixer

The automatic microphone mixer: HOST, SIDEKICK, GUEST 1-4, REMOTE 1-2, gain sharing.

## Automated

From the XTM ([XTM.WBSps.ca](https://github.com/WardBeckSystems/XTM.WBSps.ca), where this repo is a submodule):

```sh
node tools/module-test.mjs A566.WBSps.ca
```

It runs what [test/module-test.json](test/module-test.json) lists:

- links: every link in this repo's Markdown and HTML resolves, files tracked by git, `#anchors` on their headings
- rust: `cargo test` of `wbs-a566` in the Audio Tap's checkout
- browser: the XTM built and opened headless, MIXERS → A566 pressed: at least 8 modules; A566 shown; no part spilling out of a module, no script error
- api (when the Tap answers on :8467, GET only): `/api/a566` answers 200 JSON with the listed keys

Exit 0: every part passed or was skipped. A failure says why under the summary table; the screenshot is in the scratch folder.

## By hand

Start the Audio Tap (`http://localhost:8467`) and open the XTM.

1. Open MIXERS → A566. Pick a source on each module's input selector.
2. Talk into one: its DIALOG lamp lights and its REDUCTION is near 0; the others are reduced. The gains add up to one open mic.
3. Turn WEIGHT up on one input: it wins more of the gain. FOCUS filters its side chain toward speech.
4. Put an input in GROUP X: it ducks while anyone talks. Groups A, B, C mix apart.
5. Press MUTE: silent. Release AUTO: straight through, out of the automix. BUS 1 … 4 assign it to `wbs-a566-bus1 … 4`.

## Links

[.github/workflows/links.yml](.github/workflows/links.yml) checks every Markdown link on each push, pull request and weekly
(two at a time; a 429 counts as fine). Outside links from here: add `--external` to the command above.

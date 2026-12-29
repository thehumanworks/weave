# Phone to coding agent to desktop

These synthetic documents capture one handoff with the 0.4 release. They refer to isolated test commands named `generate` and `pi`. For a standalone workflow that runs with POSIX commands, use [loop.json](../../../examples/loop.json).

1. The terminal editor saved [phone.json](phone.json) after 163 recorded inputs at 38×20, including the final quit. It has five cards, an inferred Pi output contract, a three-start cap, an If and a feedback edge.
2. A coding agent in a separate checkout wrote [edited.json](edited.json). It added two consumers of `decision.true` without positions. All five original node records and all five original connections stayed intact.
3. At 124×35, Save produced [desktop.json](desktop.json). The new cards landed at (27, 14) and (27, 21). All seven connections survived. The editor omitted the explicit default `"output": "text"` on the added shell. JSON key order, omitted defaults and whitespace can change on save.
4. The editor and CLI ran this document separately. The local generator asserted that each input was either the seed or the exact previous review. A test Pi command checked the prompt and returned a structured approval on draft three. The first two choices were false, the third was true and the fourth round skipped. Both runs emitted the review and the shell printed `Approved draft 3`.

You can check placement without calling any agent. From the bundle root, run the following commands with Weave on PATH.

```sh
d=$(mktemp -d)
cp tests/recordings/handoff/edited.json "$d/flow.json"
weave layout "$d/flow.json"
diff -u tests/recordings/handoff/desktop.json "$d/flow.json"
```

The [editor integration test](../../flow_editor.py) also repeats the file edit with an independently generated publisher on a bounded loop and a four-arm model route. It checks that the only document change after reopening is placement of the new card.

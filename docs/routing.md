# Decisions, structured results and bounded loops

[Try the local conditional loop](../examples/loop.json) with no account. It increments a draft number, reviews it and publishes only the approved object. To run a chain a fixed number of times, use the [fixed repeat example](../examples/repeat.json).

```sh
weave validate examples/loop.json
weave run examples/loop.json
weave edit examples/loop.json
```

The result is `{"draft":3,"approved":true}`. The fourth round costs no starts. In the editor press **r**, select **decide** and press **Enter**. Scroll through its decisions. In the CLI use `weave show ID --json` for the latest record per occurrence or `weave show ID --history --json` for the individual transitions.

## Give an agent a shape

Open [structured.json](../examples/structured.json). It uses Codex. The same contract works with Claude Code and Pi. To create one from scratch, select the agent, press **e o** and paste an example before wiring its output.

```json
{"approved":true,"confidence":0.92,"reason":"All checks passed"}
```

Type just `approved` for a single boolean property. The editor stores the object in `task.output_example`. A blank field restores plain text after you disconnect the JSON output. Describe the meaning of each field in the prompt. An example defines the required types and keys. The value 0.92 requires a number, with no implied probability range.

| Example value | Accepted response |
|---|---|
| `true` or `false` | A JSON boolean |
| `42` or `0.92` | A JSON number |
| `"text"` | A string |
| `{"reason":"text"}` | An object with exactly the required keys, checked recursively |
| `[{"path":"src/main.rs"}]` | An array of that shape, possibly empty |

The example itself must be an object. Use a representative element in each list. Mixed types, empty example arrays, nulls and duplicate keys fail. Both example and inferred schema are limited to 96 KiB. Use at most ten levels of arrays and objects. For reuse, save the configured agent as a preset with **e p**.

Weave passes Claude a JSON Schema and reads its structured result. Codex gets a private temporary schema file. Pi gets the schema in its prompt. All three pass through the same local validator, including during recovery. A reply with missing keys, extra keys, incorrect types or a Markdown wrapper fails with a diagnostic. The raw structured response and provider stderr stay out of progress and failure records. Validated output goes into the run as ordinary JSON. A declared text receiver cannot accept that JSON. Use a shell with a JSON input to extract or convert a field.

## Route without a model

Choose **Add → Decision** (**a b**). A new Decision uses **If**, even with an API key. Press **e e** and type `approved`, or use a JSON Pointer such as `/review/approved`. The editor turns a bare name into one literal field. In the document use the leading slash.

```json
{"id":"route","task":{"kind":"decision","mode":"if","pointer":"/approved"}}
```

Wire `review.out` to `route.in`. Connect `route.true` to a JSON output and `route.false` to a revision step. **The selected port sends the entire input unchanged.** The revision step can still see the reason and confidence. Omit the pointer to test a root boolean, for example the JSON stdout of `printf false`. A missing field, null, a number or the string `"false"` fails. Preflight checks every statically known shape, including literals, agent examples, Join keys and each expanded feedback round. Data produced at runtime is checked when it arrives. Use `~0` for a tilde and `~1` for a slash in a pointer token. Array indices start at zero.

If never looks up credentials. An existing model Decision always keeps its mode. To switch, disconnect incompatible wires with **x**, use **e m**, and confirm the reset of the arms. This changes the document, so save the edit if you want to keep it.

## Route to one or several actions

[decision.json](../examples/decision.json) sends a synthetic brief to the [OpenAI Decisions endpoint](https://developers.openai.com/api/reference/resources/decisions). A live call can incur charges. Check the workflow and the data it will send first.

1. On a new Decision, press **e m**. Select text or JSON with **e f**. Connect the input.
2. Press **e e** for the arms. Select an arm to change its stable port ID, name, description or threshold. Use **a** in that menu to add one. Up to 32 arms are supported. Wire by ID, such as `route.docs`. Editing a name leaves all wires intact.
3. Set **e K** to an integer from 1 through the number of arms, or clear it to retain all qualifying arms. Choose an optional existing fallback with **e a**.
4. Connect each arm to a task and run with up to 32 workers. Press **Enter** on the Decision for scores, selected arms and reasons. The CLI reports the same details at `nodes.route.decision` in JSON.

Weave sends one input and one predicate per arm in a single request to `gpt-6-luna`. Each answer estimates how likely its condition is to hold. The [guide](https://developers.openai.com/api/docs/guides/decisions) gives no calibration or statistical independence guarantee. The estimates need not sum to one. Tune thresholds on your own examples.

A score qualifies at or above its arm's threshold. For scores `[0.8, 0.8, 0.6, 0.2]` and thresholds `[0.7, 0.8, 0.5, 0.9]`, all mode takes the first three. K of 1 takes the first arm. Higher estimates win and earlier declarations break ties. Weave lists winners in declaration order. Card coordinates and completion order have no effect.

If nothing qualifies, only the fallback runs. Without one every arm skips. Missing, duplicate, refused, out-of-order, out-of-range or malformed answers fail the entire Decision. No fallback handles an invalid response. The client makes one request with no automatic retry or redirect. The production endpoint is fixed and ignores proxy settings.

## Join selected branches

An ordinary node requires every wired input. One inactive input skips the entire node. A failure blocks it when no remaining guard can exclude it. This means a consumer may wait for a slow Decision even after a different input failed.

For independent reviews, use **Add → Join** (**a J**). Wire each review into a distinct named text or JSON input. Use **e e** to edit the names. A Join waits for all selected values and emits an object. With only Docs selected it could produce `{"docs":"Update the examples"}`. A failed active input blocks the Join. No selected inputs skips it. Package entry gates always apply. Each run still fails if any active step failed, including one outside the Join.

A `skipped` record has a reason, no output, no attempt and no compensation. Only active explicit results reach stdout. If all results skip, the pipe receives no bytes. Branch status, scores and diagnostics remain available through `--json`.

## Repeat a fixed number of times

Open the [local repeat](../examples/repeat.json). `draft` appends a `draft` line to the previous text and `review` uppercases it. `publish` receives the final text after three passes.

```sh
weave run examples/repeat.json
weave edit examples/repeat.json
```

1. Connect the cards with ordinary wires. Open **Menu → Loops** (**L**), choose **New loop** (**n**), then choose the start and end cards. Choose the same card twice to repeat a single task.
2. Enter the number of extra repeats from 0 through 255. Enter 2 for three total passes.
3. Choose a compatible free input on the start card, choose **Add** (**f**) where offered, or choose **No feedback** (**n**). To insert the new input into a command or prompt, use **e e** and **Tab** or **Vars**. Save with **s**.

The loop covers all cards on paths from start to end. Inputs from outside keep their original sources. Only the end card's `out` can feed outside, and only from the final pass. The end waits for all other cards in its pass to succeed or skip. Each subsequent pass waits for the preceding end to succeed. With feedback, the start receives empty text or `{}` on the first pass and the preceding `out` on later passes. Without feedback, the same execution order applies.

Open **Loops** again and select the loop to change its count, feedback or endpoints, or remove it. During inspection, use occurrence IDs such as `review/@2` to find a specific pass. The [workflow format](workflows.md#fixed-repeats) describes the JSON and limits.

## Repeat until a decision stops

```text
Seed ──► Loop ──► Generate ──► Review ──► If ──true──► Publish
          ▲                                │
          └──────────── false ──────────────┘
```

1. Add the conditional **Loop** with **a l**. Choose JSON with **e f**. Set the maximum number of rounds with **e e**. Start with 4.
2. Wire an object to `seed` and `Loop.out` to Generate. In the first round Generate gets the seed. In subsequent rounds it gets the previous decision's full value.
3. Wire Generate through Review to an If that tests `/approved`. Send `true` to Publish and `false` back to `Loop.again`. Connect feedback last and disconnect it first when restructuring the body.
4. In [the example](../examples/loop.json) change `max_iterations` from 4 to 2. Round two selects feedback and reaches the limit. Inspect `decide/@2` to see why Publish never started.

The Loop and feedback Decision delimit the repeated tasks. All tasks inside must contribute to that Decision. Use parallel branches and a Join inside if needed. A Join can finish before a slow producer whose consumer was excluded. The closing Decision waits for all work within that round to succeed or skip. A failure there prevents feedback and publication. Inputs from outside are fixed for the run. Only an If or a model with `top_k: 1` can close a loop. The feedback port is reserved for `again`. Other arms can leave the loop. No selection ends the loop without an exit value. A new round reads only its own producers, its declared invariant inputs and the exact previous feedback via its header.

Use separate non-overlapping loops. Unstructured cycles, nested loops, bypass exits and repeated native writes to one destination are rejected. Place file publication after the exit. The fully expanded graph must fit 256 steps. Check the count with `weave validate FILE`.

## Budget, retry and undo

`max_iterations` is required on the conditional Loop node and includes the first round. A fixed loop's `repeats` counts only the extra passes. A positive `max_steps` is optional on each primitive node or preset instance. It sits alongside `id` and `task`. In the editor use **e l** and clear to remove. For a package, configure its internal nodes.

Each committed forward start costs one step, including retries, failed attempts and starts interrupted after intent. The counter covers every round of the same logical node in this run. A skipped, blocked or refused start costs nothing. Compensation is separate. Selecting feedback on the last round records the decision and marks it `limited`. A budget refusal also marks the affected occurrence `limited`. Its consumers get no value. Other independent branches can finish.

```sh
weave retry ID --from review/@2 --dry-run
weave retry ID --from review/@2 --revision N
weave show ID --history
```

Use the revision from the preview. A logical name such as `review` selects eligible failures across rounds. A qualified name selects only that occurrence. Successful siblings and committed decisions are reused. An interrupted request stays unknown until reconciled. Only an explicit retry of a failed decision or a fresh run can ask again. A fresh `weave retry ID --all` uses the original graph with new budgets. Run the edited file to change a cap. [Recovery](recovery.md) explains evidence, rollback and possible duplicate effects.

## Configure an OpenAI key

Use **K** or **Menu → OpenAI API key**, or run these commands.

```sh
weave key status
weave key set
weave key remove
```

Set uses a hidden prompt or one line from stdin. Never put a key on the command line. Set replaces the stored key and Remove removes only that stored key. **OPENAI_API_KEY takes precedence**, including an invalid or empty override, which causes an error. Unset it to use the OS store.

Storage uses macOS Keychain or a Linux Secret Service default collection with an unlocked account session. Locked, ambiguous or unavailable stores fail explicitly. Unlock the store or supply the variable to Weave at launch. There is no plaintext fallback. A timeout can leave the outcome of a storage change uncertain. Check before retrying it.

The key is only used by model Decisions. Weave removes the variable from its subprocesses, including rollback. Configure the coding CLIs with their own sign-ins. Keep credentials out of prompts, values, commands, diagnostic output and captures. Workflows execute with your OS privileges. Trusted code can access other resources under the same account.

# Decisions and joins

Run `nix --offline develop -c ./formal/branch/check` from the repository root.
Use `--traces` for the seven expected counterexamples. After an intentional
change, run with `--update` and review both tab-separated fixtures.

## Selection

[Selection.tla](Selection.tla) enumerates three named outputs in declaration
order `z, a, m`. Each score and threshold ranges independently over 0, ½ and 1.
A score equal to its own threshold qualifies. Count higher-ranked qualifiers
to select all or the best one, two or three. Earlier declarations win ties.
Only an empty result can select an optional fallback. A separate If rule
maps each strict boolean to its one output.

The invariant checks eligibility, exact capacity, and every winner against
every excluded qualifier. TLC 2.19 checked 5,832 Decision cases and two If
cases. This bound tests order and equality. Real number parsing, malformed
provider responses and JSON path lookup need implementation tests.

[selection.tsv](selection.tsv) contains 162 cases with no fallback and two
threshold triples. Read the eight fields without a header.

1. Mode (`all`, `1`, `2`).
2. Three scores for `z, a, m`, divided by two.
3. Three thresholds in the same order, also divided by two.
4. Selected names in declaration order, comma separated, or `-` for none.

## Scheduling

[Branch.tla](Branch.tla) starts with the typed input already available at
decision `d`. Its successful result can select any subset of two arms. This
covers every mask from the selection rules. An independent step `u` supplies
a second required input to ordinary task `l`.

```text
u ──────────┐
            ▼
d.left  ──► l ──┐
                ├─► j ──► t
d.right ──► r ──┘
```

- When `u` fails first, `l` waits for `d`. An inactive left edge skips `l`,
  even if `u` failed. An active left edge blocks `l` on that failure. A
  failed decision blocks both arms. Skips consume zero attempts.
- Explicit Join `j` waits for **all selected** arms and consumes exactly
  their keyed results. Any selected failure or block immediately blocks
  the join and its ordinary consumer `t`. Selecting nothing skips both.
- A stop cancels ready work and prevents starts. Workers can still return
  successes. A retry reopens one failed or cancelled node, or all of them,
  and recomputes blocked states. Successful decisions and skips stay fixed.
  A fresh run clears selections, attempts and input provenance.

TLC 2.19 generated 9,945 states, 4,346 distinct, to depth 21 in each of
[Safety](Safety.cfg) and [Liveness](Liveness.cfg). Safety checks the local
rules above, capacity, exact current-run bindings and retention across
retry. Two workers can finish in either order. The model allows up to two
runs, one repair per run and a stop before or after repair. Under weak
fairness of starts and delivered outcomes, ready tasks start or encounter
a stop, and the system eventually stays terminal. The bounds prevent an
infinite sequence of operator retries. No worker has to succeed.

One scheduler owns all transitions. A worker reports once and eventually
returns or times out. Output identity is a pair of source and run. Test
payload bytes, JSON encoding, process termination, crash reconciliation and
graphs beyond this shape separately.

### Driving the Rust comparison

[endings.tsv](endings.tsv) projects the 15 terminal states of run one with
no stop or repair and with errors allowed only at `u`, `l`, `r`. Each row
contains the selection (`-`, `l`, `r`, `lr`) and five statuses in order
`u l r j t`. The letters mean success (S), failure (F), blocked (B) and
skipped (X). There is no header.

Start `d` and `u` together and try both completion orders. Return the mask
from `d`. Inject errors only for F cells. Succeed every other launched
task, including `j` and `t`. Assert B and X cells have zero attempts and
compare the full row. A successful join must contain just the keys of the
selected arms. In `r F X S S S`, the failed independent step still makes the
overall run fail, while the right arm, join and consumer all succeed.

## Reproduced counterexamples

| Control | Witness |
|---|---|
| [Tie](Tie.cfg) | Three equal qualifiers, K=1. Reverse tie order selects `m` instead of `z`. |
| [Filter](Filter.cfg) | Only `z` and `m` qualify at equal scores. Ranking before filtering lets `a` displace `m` at K=2. |
| [Early](Early.cfg) | Both arms selected. The right completes while the left awaits `u`. Starting the join consumes an unpublished left result. |
| [Eager](Eager.cfg) | A failed `u` blocks the left before the decision selects only the right. The successful right can no longer feed the join. |
| [Stale](Stale.cfg) | Reusing a successful decision lets the second run start an arm with run one's value. |
| [Flip](Flip.cfg) | Retrying a cancelled `u` changes an already committed empty selection to both arms. |
| [Wait](Wait.cfg) | Requiring two successes when one arm skipped leaves the join pending forever, even under weak fairness. |

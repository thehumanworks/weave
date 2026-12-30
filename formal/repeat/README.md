# Counted repeat execution

Run `nix --offline develop -c ./formal/repeat/check` at the repository root.
Use `--traces` to inspect counterexamples or `--update` to regenerate the
[transition fixture](transitions.tsv) after changing the model.

[Repeat.tla](Repeat.tla) follows one run of a fixed diamond. The
[region model](../region/) checks which nodes belong inside the repeat.
Here every member lies on a path from Start to End.

```text
                    ┌─ Left  ─┐
Context ──► Start ──┤         ├──► End ──► Exit
             ▲      └─ Right ─┘     │
             └── previous value ────┘
```

Two repeats permit three passes. Context is fixed. With feedback connected,
Start receives a bound empty string on pass one, End 1 on pass two and
End 2 on pass three. Only End 3 reaches Exit. Without feedback the same
passes run with no feedback binding. Tokens identify each producer, pass
and local attempt. This distinguishes a repaired producer from a failed one.

The two arms can overlap and finish in either order. Each may be excluded
by a guard. End abstracts a Join and its terminal operation. It waits for
both arms to succeed or skip and reads only the selected values. With
neither arm selected, End skips. A skipped Start or End prevents further
passes and publication. A failed active member blocks closure. The model
omits records of blocked descendants. The [separate barrier
model](../iteration/Barrier.tla) covers a delayed producer upstream of an
excluded consumer. [PackageEnd](../iteration/PackageEnd.tla) checks the same
boundary when setup and publication are separate package operations. A
package at Start must also finish before its output releases the body.

## Checks and bounds

Each dispatch spends one logical node credit. A refusal spends none.
The model recounts all attempts across the journal and checks that
committed results stay fixed. A crash may occur between recording End
and exposing its value. Interrupted starts require explicit resolution
before dispatch resumes. One repair can retry any subset of failed nodes
with credit. Successful siblings retain their original results.

TLC 2.19 checked the following configurations with at most one crash and
one repair. These are exploration bounds. The model assumes a fixed plan,
one writer, atomic commits and correct operator evidence. The
[ownership model](../ownership/) covers launch timing. The
[iteration model](../iteration/) also explores cancellation and
concurrent completion.

| Configuration | Repeats | Credits per node | Feedback | Fair assistance | Distinct states |
|---|---:|---:|---|---|---:|
| [Zero](Zero.cfg) | 0 | 2 | Connected | Yes | 457 |
| [One](One.cfg) | 1 | 2 | Connected | Yes | 1,492 |
| [Two](Two.cfg) | 2 | 4 | Connected | Yes | 14,902 |
| [Detached](Detached.cfg) | 2 | 3 | Disconnected | No | 8,810 |

Weak fairness of work assumes that enabled work eventually runs and workers
eventually report. With fair resolution and resume the run eventually
settles. Without assistance the run can also wait for an operator.
Settling permits success, skip, failure or exhausted credit.

## Negative controls

| Configuration | Fault detected |
|---|---|
| [Early](Early.cfg) | Expose the first result outside a multi-pass repeat. |
| [Overflow](Overflow.cfg) | Open an extra pass. |
| [Failed](Failed.cfg) | Advance after a failed End. |
| [Skipped](Skipped.cfg) | Advance after a skipped End. |
| [Missing](Missing.cfg) | Omit the first connected feedback binding. |
| [Stale](Stale.cfg) | Give Start 3 the output of End 1. |
| [OldBranch](OldBranch.cfg) | Read the previous pass's Left result. |
| [Race](Race.cfg) | Start End before both arms settle. |
| [Replay](Replay.cfg) | Reset unknown work on resume. |
| [Abandoned](Abandoned.cfg) | Require termination without fair operator assistance. |

## Comparing Rust with TLC

The seven tab-separated columns give the repeat count, current pass,
Start's feedback source pass (zero for bound empty text), End outcome,
next action, destination pass (zero outside the body) and delivered source
pass (zero for no delivery). For example, `2 2 1 ok start 3 2` means Start 2
read End 1 and Start 3 receives End 2. The fixture projects actual dispatch
bindings, exits and failed or skipped End records. It merges equivalent
interleavings and excludes repairs and disconnected feedback. The checks
cover those cases separately.

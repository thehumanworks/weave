//! Help shares the inspector's wrapping and scrolling. Two page buttons
//! fit alongside Back and the scroll controls on a 22-column terminal.
use super::view::{ACCENT, DETAIL, INK};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Guide {
    Wires,
    Data,
    Keys,
    Flow,
}

impl Guide {
    pub fn turn(self, backward: bool) -> Self {
        use Guide::*;
        match (self, backward) {
            (Wires, false) | (Keys, true) => Data,
            (Data, false) | (Flow, true) => Keys,
            (Keys, false) | (Wires, true) => Flow,
            (Flow, false) | (Data, true) => Wires,
        }
    }

    pub fn others(self) -> [Self; 2] {
        let next = self.turn(false);
        [next, next.turn(false)]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Wires => "I/O",
            Self::Data => "Data",
            Self::Keys => "Keys",
            Self::Flow => "Flow",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Wires => "Inputs & outputs",
            Self::Data => "Text, JSON & files",
            Self::Keys => "Keyboard shortcuts",
            Self::Flow => "Decisions & loops",
        }
    }

    pub fn blocks(self) -> &'static [(u32, &'static str)] {
        match self {
            Self::Wires => WIRES,
            Self::Data => DATA,
            Self::Keys => KEYS,
            Self::Flow => FLOW,
        }
    }
}

const WIRES: &[(u32, &str)] = &[
    (ACCENT, "One wire into a shell"),
    (
        INK,
        "The shell reads the exact upstream output on stdin, including newlines.",
    ),
    (DETAIL, "ls -la  →  cat > test.txt"),
    (
        INK,
        "Wire shell to a new shell. Weave fills in {{shell.out}}. Press e e and append  > test.txt",
    ),
    (DETAIL, "{{shell.out}} > test.txt"),
    (
        INK,
        "Use >> to append. To write the file and forward the listing, use",
    ),
    (DETAIL, "{{shell.out}} | tee test.txt"),
    (ACCENT, "\nUsing variables"),
    (
        INK,
        "Choose Edit → Command or Prompt. Tap Vars or press Tab. The variable uses the receiving port name, initially named after the sender. Enter on a node shows its wires.",
    ),
    (DETAIL, "{{a.out}} {{b.out}} | sort"),
    (
        INK,
        "Shell variables go first. Weave sends only those streams in order, with no separator. Repeating a name repeats its bytes. Data never becomes shell code.",
    ),
    (ACCENT, "\nShell without variables"),
    (
        INK,
        "Zero inputs give immediate EOF. One gives the raw value. Two or more give a JSON object keyed by input name.",
    ),
    (DETAIL, "{\"a\":\"hi\",\"b\":2}\njq -j .a > test.txt"),
    (
        INK,
        "Here jq reads key a. A plain listing has no .a or .shell key. Adding a second text or JSON input to a bare starter restores cat for the whole object.",
    ),
    (ACCENT, "\nClaude, Codex and Pi"),
    (
        INK,
        "Insert variables anywhere in a prompt. Unused inputs follow as named JSON, even with just one wire. Each variable expands once.",
    ),
    (DETAIL, "Review this diff: {{diff.out}}"),
    (ACCENT, "\nWhat leaves a node"),
    (
        INK,
        "out carries a successful value. A shell sends stdout. Agents send text or validated JSON with e o. Decisions forward the input on selected arms. Press H for examples. A package exposes its chosen result. Port types must match. See Data for files and media.",
    ),
    (
        INK,
        "Redirecting with > leaves stdout empty. stderr is a separate log. Press Enter to inspect it. A shell requires all wired inputs, even the ones it ignores.",
    ),
    (
        INK,
        "Rollback commands read their own step’s original successful output on stdin.",
    ),
    (ACCENT, "\nWorkflow JSON"),
    (
        INK,
        "For hand-edited commands and prompts, set \"template\": true to use variables. The editor does this for you.",
    ),
];

const DATA: &[(u32, &str)] = &[
    (ACCENT, "Inputs   a i"),
    (
        INK,
        "Choose Text, JSON or File. Tap to place or press Enter. Edit with e e.",
    ),
    (DETAIL, "Text → shell → Text output"),
    (
        INK,
        "Text sends exactly what you type. Ctrl+N adds a line. Braces stay literal. JSON takes an object, including nested data.",
    ),
    (DETAIL, "{\"prompt\":\"Review\",\"ids\":[1,2]}"),
    (
        INK,
        "File reads the contents when it runs. Choose a format with e f.",
    ),
    (ACCENT, "\nOutputs   a o"),
    (
        INK,
        "Wire a matching out to in. The writer also forwards that value on out.",
    ),
    (
        INK,
        "Text and JSON show the result and can also write a file. Leave the path blank for a result only. With one result, piping the CLI sends the exact bytes.",
    ),
    (
        INK,
        "File output needs a path. Relative paths start where you launched Weave. Use an existing folder. To replace an existing regular file, enable Overwrite with e w.",
    ),
    (DETAIL, "ls -la → File output\nPath  test.txt\nFormat  text"),
    (ACCENT, "\nFormats   e f"),
    (
        INK,
        "Text and JSON are UTF-8 up to 1 MiB. JSON files and shell JSON can hold any valid JSON value. Use matching formats on both ends.",
    ),
    (
        INK,
        "Image, audio and video carry raw bytes. Choose the type yourself. Weave does not convert or preview media. Connect a file directly to a file or stream through a shell.",
    ),
    (DETAIL, "File (video) → File (video)"),
    (
        INK,
        "Use a shell variable for multiple inputs with media. Set the shell output format to match what it produces. Convert to text or JSON before sending to an agent.",
    ),
    (ACCENT, "\nRetrying"),
    (
        INK,
        "Retry reuses successful reads, even if the source changed. Fresh reads all files again. Saved runs keep private media until you forget them. Rollback requires a command you supply.",
    ),
];

const FLOW: &[(u32, &str)] = &[
    (ACCENT, "Counted loops   L"),
    (
        INK,
        "Wire the steps first. Choose Menu → Loops → New loop. Pick Start and End. Pick the same card twice to repeat one step. Enter the number of extra passes, then choose feedback or none.",
    ),
    (DETAIL, "Draft → Review → Publish\nL1 start +2"),
    (
        INK,
        "L1 marks the first loop. With Draft as Start and Review as End, +2 runs both three times. Each new pass waits for Review to succeed. Only the final Review feeds Publish. Set repeats to 0 for a single pass.",
    ),
    (
        INK,
        "For feedback, send Review.out to a free text or JSON input on Draft. It starts with empty text or {}. Each later pass gets the previous Review. Use Vars in the prompt to insert it.",
    ),
    (
        INK,
        "Every path from Start to End repeats. Only End can feed steps outside. Loops cannot overlap or nest. Press Enter to inspect passes or L to edit or remove a loop.",
    ),
    (ACCENT, "\nA local decision   a b"),
    (
        INK,
        "New Decisions use If. Wire a JSON value to in. Leave e e blank for a true or false value. For an object, enter approved or /review/approved. A string like \"false\" fails.",
    ),
    (DETAIL, "Review → If → Publish or Revise"),
    (
        INK,
        "Wire true to Publish and false to Revise. The selected port forwards the whole input unchanged. The other path skips. If runs locally without a key.",
    ),
    (ACCENT, "\nAgent shape   e o"),
    (
        INK,
        "On Claude, Codex or Pi, set a JSON example before wiring. Type approved for a single boolean field or paste an object.",
    ),
    (
        DETAIL,
        "{\"approved\":true,\"confidence\":0.92,\"reason\":\"All checks passed\"}",
    ),
    (
        INK,
        "The example defines required fields and types. Values may differ. For a list, include one example item. No nulls, empty example lists or extra fields. Weave checks replies before sending them on. Clear e o to return to text.",
    ),
    (ACCENT, "\nModel arms   e m"),
    (
        INK,
        "Choose model mode to send the input and arm descriptions to OpenAI Decisions. Use e f for text or JSON. In e e add an arm or select one to edit its name, description, threshold and port ID. Wire each port separately.",
    ),
    (
        DETAIL,
        "Docs .8   Tests .8   API .4\nThreshold .6   Top K 1 → Docs",
    ),
    (
        INK,
        "Each condition gets an estimated probability. A score at or above the arm threshold qualifies. Blank e K takes all qualifying arms. Otherwise the highest K win. Ties go to earlier arms. Scores need not sum to one.",
    ),
    (
        INK,
        "When none qualify, e a can choose an existing fallback. Otherwise all arms skip. Missing scores or refusals fail. Press Enter on the Decision for scores, selections and reasons.",
    ),
    (ACCENT, "\nParallel results   a J"),
    (DETAIL, "Docs + Tests → Join → Summary"),
    (
        INK,
        "Join waits for every selected input and sends a JSON object keyed by input name. No active inputs means skip. A failed active input blocks it. Other nodes require every wired input.",
    ),
    (ACCENT, "\nConditional Loop   a l"),
    (
        DETAIL,
        "Seed → Loop → Generate → Review → If\nfalse → Loop.again\ntrue → Publish",
    ),
    (
        INK,
        "Set e f to JSON on Loop. Wire an initial object into seed. Read Loop.out in Generate. Have Review return a new object with approved. Test approved on If. Wire false to again last. The next round uses that new object.",
    ),
    (
        INK,
        "Only If or a model with Top K 1 can feed again. Other inputs from outside the loop stay fixed. The closing Decision waits for every step of the round to succeed or skip. Leave through that Decision. Put file writers after the exit. Nested loops are unsupported.",
    ),
    (ACCENT, "\nLimits and retry"),
    (
        INK,
        "Loop e e counts rounds including the first. With 3 rounds, a third retry signal stops at the limit. The expanded graph can have at most 256 steps.",
    ),
    (
        INK,
        "e l caps starts of a primitive across all rounds of this run. Failed, cancelled and retried starts count. Skips and rollback cost zero. Only a fresh run resets the budget.",
    ),
    (
        INK,
        "u opens runs. Retry keeps completed decisions and starts eligible failures. After an interruption, verify unknown effects before resolving them. A fresh run evaluates decisions again.",
    ),
    (ACCENT, "\nOpenAI key   K"),
    (
        INK,
        "Set OPENAI_API_KEY before launch or use K to check, save, replace or remove a key. The environment wins. Storage needs macOS Keychain or Linux Secret Service. If unavailable, use the environment.",
    ),
    (
        INK,
        "Opening a model workflow keeps its mode. To work offline, disconnect incompatible wires with x and switch with e m. Keep keys out of commands and prompts.",
    ),
];

const KEYS: &[(u32, &str)] = &[
    (ACCENT, "Canvas"),
    (
        INK,
        "S   Starters on a blank board\n1   Event report · offline\n2   Agent review · shares diff on run\na   Add a node\na i / a o   Inputs / Outputs\nTab / Shift+Tab   Cycle nodes\nn   Find a node\n#   Jump to a number, then Enter. Numbers follow file order from 1. Moving preserves them. Deleting closes gaps.\nM   Mobile flow / canvas. Swipe or use ↑ ↓ to select. Tap again to inspect.\n+ or =   Zoom in\n-   Zoom out\n0   Reset zoom\nCtrl+wheel   Zoom if sent by your terminal\nf   Fit workflow\nF   Focus selected\nArrows   Move one cell on canvas\nm   Move by tap or arrows\nh j k l   Pan left, down, up, right\np   Tap to pan\nWheel   Pan vertically. Shift for horizontal.\nt   Toggle text / Kitty",
    ),
    (ACCENT, "\nWiring"),
    (
        INK,
        "w   Choose a target\nx   Choose a wire to remove\nTap a wire or connected input, then Delete. Tap shared lines again to cycle. This removes the variable too. Fixed ports still need a source.\nW   Choose a source\nDrag between ports in either direction or tap them one at a time. Tap the card to use a free input. Shells and agents can add inputs.",
    ),
    (ACCENT, "\nEditing"),
    (
        INK,
        "e   Edit configuration or make preset\ne e   Edit the main field\ne m   Agent model\ne s   Service tier on supported Codex models\ne r   Reasoning effort (agent default unless set)\ne t   Timeout in ms (blank: no timeout)\nCtrl+O   Copy the current field\ne f   File or shell format\ne w   Toggle overwrite for a path\ng   Package a subgraph ending here\nd   Delete node and attached wires\nz / y   Undo / redo\ns / o   Save / reload\nSpace   All actions, including Save copy\nCtrl+U   Clear field\nCtrl+N   New line\nTab   Insert a variable in a command or prompt",
    ),
    (ACCENT, "\nWorkflow files   b"),
    (
        INK,
        "b n   New. Type a name or a path such as ../plans/review.json\nb o   Open a file or folder\nb o p   Enter a path\nb g   Global workflows · open, create or copy here\nb r   Recent\nO   Compare draft and disk\nb m   Rename\nb c   Duplicate the draft\nb d   Review deletion, then confirm",
    ),
    (
        INK,
        "Save edits with s. If the file changed, press O or tap the conflict hint. Review both sides. Use m then y to combine compatible edits in memory. Save with s, undo with z. For a conflict, keep a copy with Space c. Use o to reload. A rename keeps existing runs at the old path. Use u a to find all runs.",
    ),
    (ACCENT, "\nAgent proposals   P"),
    (
        INK,
        "Open the saved file from its directory. Use P to list proposals or refresh. Read the full change. Use a to allow one use or x to revoke, then y to confirm. Esc goes back. The client must still apply or execute. After the client saves, compare with O. Reload a clean board with o.",
    ),
    (ACCENT, "\nExecution"),
    (
        INK,
        "L   Counted loops\nT   Schedules and webhooks\nA   Trigger activity or refresh\nA then Enter opens the blocking run if one is listed. Check the listener terminal for readiness.\na b   Decision · If or model\na l   Conditional Loop\na J   Join\ne o   Agent result example\ne l   Max steps\nH   Decisions, schemas and loops\nK   OpenAI key\nv   Validate\nr   Run or view the result\nCtrl+C   Stop, keep an open edit\nDuring a run tap Stop at the top, even in a field. Apply again after the run ends. Inspect and go Back before starting another run.\nEnter   Inspect result and logs\nI   Show or hide Inspect sidebar\nb   Saved inputs in Inspect\nc   Copy result or draft text\nC   Choose a block to copy in Inspect\nTab   Change node while inspecting\nf   Inspect the cause of a blocked step\ns   Preview retry of this failed step\nu   Runs & recovery",
    ),
    (ACCENT, "\nIn a saved run menu"),
    (
        INK,
        "t   Retry failures\ns   Retry selected\nm   Resume pending work\nb   Rollback\nf   Fresh run\nx   Resolve unknown\nReview commands. Apply with y. Esc cancels.\ne b   Edit rollback command\nSpace b   Toggle automatic rollback on failure",
    ),
    (ACCENT, "\nNavigation"),
    (
        INK,
        "?   Help   ·   Tab switches pages\nEsc   Back\nq   Quit\nOnly run trusted workflows.",
    ),
];

//! Short pages share the inspector's wrapping and scrolling. Both alternative
//! pages are always one tap away, including on the smallest usable terminal.
use super::view::{INK, MINT, SKY};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Guide {
    Wires,
    Data,
    Keys,
}

impl Guide {
    pub fn others(self) -> [Self; 2] {
        match self {
            Self::Wires => [Self::Data, Self::Keys],
            Self::Data => [Self::Keys, Self::Wires],
            Self::Keys => [Self::Wires, Self::Data],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Wires => "I/O",
            Self::Data => "Data",
            Self::Keys => "Keys",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Wires => "Inputs & outputs",
            Self::Data => "Text, JSON & files",
            Self::Keys => "Keyboard shortcuts",
        }
    }

    pub fn blocks(self) -> &'static [(u32, &'static str)] {
        match self {
            Self::Wires => WIRES,
            Self::Data => DATA,
            Self::Keys => KEYS,
        }
    }
}

const WIRES: &[(u32, &str)] = &[
    (MINT, "One wire into a shell"),
    (
        INK,
        "The shell reads the exact upstream output on stdin, including newlines.",
    ),
    (SKY, "ls -la  →  cat > test.txt"),
    (
        INK,
        "Wire shell to a new shell. Weave fills in {{shell.out}}. Press e e and append  > test.txt",
    ),
    (SKY, "{{shell.out}} > test.txt"),
    (
        INK,
        "Use >> to append. To write the file and forward the listing, use",
    ),
    (SKY, "{{shell.out}} | tee test.txt"),
    (MINT, "\nUsing variables"),
    (
        INK,
        "Choose Edit → Command or Prompt. Tap Vars or press Tab. The variable uses the receiving port name, initially named after the sender. Enter on a node shows its wires.",
    ),
    (SKY, "{{a.out}} {{b.out}} | sort"),
    (
        INK,
        "Shell variables go first. Weave sends only those streams in order, with no separator. Repeating a name repeats its bytes. Data never becomes shell code.",
    ),
    (MINT, "\nShell without variables"),
    (
        INK,
        "Zero inputs give immediate EOF. One gives the raw value. Two or more give a JSON object keyed by input name.",
    ),
    (SKY, "{\"a\":\"hi\",\"b\":2}\njq -j .a > test.txt"),
    (
        INK,
        "Here jq reads key a. A plain listing has no .a or .shell key. Adding a second text or JSON input to a bare starter restores cat for the whole object.",
    ),
    (MINT, "\nClaude, Codex and Pi"),
    (
        INK,
        "Insert variables anywhere in a prompt. Unused inputs follow as named JSON, even with just one wire. Each variable expands once.",
    ),
    (SKY, "Review this diff: {{diff.out}}"),
    (MINT, "\nWhat leaves a node"),
    (
        INK,
        "out carries a successful value. A shell sends stdout. Agent replies are text. A package exposes its chosen result. Port types must match. See Data for files and media.",
    ),
    (
        INK,
        "Redirecting with > leaves stdout empty. stderr is a separate log. Press Enter to inspect it. Every wired input must succeed, even if the command ignores it.",
    ),
    (
        INK,
        "Rollback commands read their own step’s original successful output on stdin.",
    ),
    (MINT, "\nWorkflow JSON"),
    (
        INK,
        "For hand-edited commands and prompts, set \"template\": true to use variables. The editor does this for you.",
    ),
];

const DATA: &[(u32, &str)] = &[
    (MINT, "Inputs   a i"),
    (
        INK,
        "Choose Text, JSON or File. Tap to place or press Enter. Edit with e e.",
    ),
    (SKY, "Text → shell → Text output"),
    (
        INK,
        "Text sends exactly what you type. Ctrl+N adds a line. Braces stay literal. JSON takes an object, including nested data.",
    ),
    (SKY, "{\"prompt\":\"Review\",\"ids\":[1,2]}"),
    (
        INK,
        "File reads the contents when it runs. Choose a format with e f.",
    ),
    (MINT, "\nOutputs   a o"),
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
    (SKY, "ls -la → File output\nPath  test.txt\nFormat  text"),
    (MINT, "\nFormats   e f"),
    (
        INK,
        "Text and JSON are UTF-8 up to 1 MiB. JSON files and shell JSON can hold any valid JSON value. Use matching formats on both ends.",
    ),
    (
        INK,
        "Image, audio and video carry raw bytes. Choose the type yourself. Weave does not convert or preview media. Connect a file directly to a file or stream through a shell.",
    ),
    (SKY, "File (video) → File (video)"),
    (
        INK,
        "Use a shell variable for multiple inputs with media. Set the shell output format to match what it produces. Convert to text or JSON before sending to an agent.",
    ),
    (MINT, "\nRetrying"),
    (
        INK,
        "Retry reuses successful reads, even if the source changed. Fresh reads all files again. Saved runs keep private media until you forget them. Rollback requires a command you supply.",
    ),
];

const KEYS: &[(u32, &str)] = &[
    (MINT, "Canvas"),
    (
        INK,
        "a   Add a node\na i / a o   Inputs / Outputs\nTab / Shift+Tab   Cycle nodes\nn   Find a node\nArrows   Move one cell\nm   Move by tap or arrows\nh j k l   Pan left, down, up, right\nf   Frame graph or center selection\nt   Toggle text / Kitty",
    ),
    (MINT, "\nWiring"),
    (
        INK,
        "w   Choose a target\nx   Disconnect a wire\nDrag from out to an input or tap each port. Tap the card to use a free input. Shells and agents can add inputs.",
    ),
    (MINT, "\nEditing"),
    (
        INK,
        "e   Edit configuration or make preset\ne e   Edit the main field\ne f   File or shell format\ne w   Toggle overwrite for a path\ng   Package a subgraph ending here\nd   Delete node and attached wires\nz / y   Undo / redo\ns / o   Save / reload\nSpace   All actions, including Save copy\nCtrl+U   Clear field\nCtrl+N   New line\nTab   Insert a variable in a command or prompt",
    ),
    (MINT, "\nExecution"),
    (
        INK,
        "v   Validate\nr   Run or stop\nEnter   Inspect result and logs\nTab   Change node while inspecting\nu   Runs & recovery",
    ),
    (MINT, "\nRecovery"),
    (
        INK,
        "t   Retry failures\ns   Retry selected\nm   Resume pending work\nb   Rollback\nf   Fresh run\nx   Resolve unknown\nReview commands. Apply with y. Esc cancels.\ne b   Edit rollback command\nSpace b   Toggle automatic rollback on failure",
    ),
    (MINT, "\nNavigation"),
    (
        INK,
        "?   Help   ·   Tab switches pages\nEsc   Back\nq   Quit\nOnly run trusted workflows.",
    ),
];

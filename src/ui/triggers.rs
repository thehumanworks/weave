//! Trigger configuration only. These actions never start a listener.
use super::*;
use weave::{
    model::Primitive,
    plan::identifier,
    trigger::{MAX_TRIGGERS, Trigger, minute_now, schedule::Schedule},
};

const WEEKDAYS: &str = "0 9 * * 1-5";
const SHORTCUTS: &[u8; MAX_TRIGGERS] = b"123456789abcdefg";

/// Copy only the inert preview invocation. Use one POSIX shell argument
/// for the file, even if it contains spaces, quotes or expansion syntax.
fn preview_command(path: &std::path::Path, id: &str) -> Option<String> {
    use std::path::Component;
    let root = std::env::current_dir().ok()?;
    let relative = path.strip_prefix(root).unwrap_or(path);
    if relative
        .components()
        .any(|p| !matches!(p, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let file = relative.to_str()?;
    if file.chars().any(char::is_control) || crate::printable(file) != file {
        return None;
    }
    let file = file.replace('\'', "'\\''");
    let prefix = if file.starts_with('-') { "./" } else { "" };
    Some(format!("weave listen '{prefix}{file}' {id}"))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Command {
    List,
    ChooseSchedule,
    Schedule(&'static str),
    Webhook,
    Edit(usize),
    EditSchedule(usize),
    Rename(usize),
    Review(usize),
    Inputs(usize),
    Connect(usize, Option<usize>),
    Remove(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    /// None adds a webhook.
    Id(Option<usize>),
    /// None adds a schedule.
    Cron(Option<usize>),
}

impl Setting {
    pub(super) fn parent(self) -> Parent {
        match self {
            Self::Id(Some(i)) | Self::Cron(Some(i)) => Parent::Trigger(i),
            Self::Id(None) => Parent::TriggerList(1),
            Self::Cron(None) => Parent::Schedule,
        }
    }
}

pub(super) fn schedules(focus: usize) -> Menu {
    use Command::*;
    let act = Action::Triggers;
    let mut menu = Menu::new("New schedule · UTC");
    menu.add('h', "Hourly · :00", act(Schedule("0 * * * *")));
    menu.add('w', "Weekdays · 09:00", act(Schedule(WEEKDAYS)));
    menu.add('c', "Custom UTC · cron", act(Schedule("")));
    menu.parent = Parent::TriggerList(0);
    menu.focus = focus;
    menu
}

impl Editor {
    pub(super) fn trigger_list(&self, focus: usize) -> Menu {
        use Command::*;
        let act = Action::Triggers;
        let triggers = &self.graph().triggers;
        let mut menu = Menu::new(format!("Triggers · {} configured", triggers.len()));
        menu.kind = MenuKind::Triggers;
        menu.short_title = Some(format!("Triggers · {}", triggers.len()));
        menu.add('s', "Schedule · add", act(ChooseSchedule));
        menu.add('w', "Webhook · add", act(Webhook));
        for (i, t) in triggers.iter().enumerate() {
            let label = match t {
                Trigger::Schedule { id, cron, .. } => format!("{id} · UTC {cron}"),
                Trigger::Webhook { id, .. } => format!("{id} · POST"),
            };
            menu.add(SHORTCUTS[i] as char, label, act(Edit(i)));
        }
        menu.focus = focus;
        menu
    }

    pub(super) fn trigger_menu(&self, i: usize) -> Menu {
        use Command::*;
        let act = Action::Triggers;
        let t = &self.graph().triggers[i];
        let mut menu = Menu::new(format!("Trigger · {}", t.id()));
        menu.parent = Parent::TriggerList(i + 2);
        let id = t.id();
        menu.short_title = Some(if id.len() <= 15 {
            format!("{} · {id}", i + 1)
        } else {
            format!("{} · …{}", i + 1, &id[id.len() - 14..])
        });
        menu.add('r', "Review", act(Review(i)));
        menu.add(
            'i',
            t.input().map_or_else(
                || "Event input None".to_owned(),
                |name| format!("Event input · {name}"),
            ),
            act(Inputs(i)),
        );
        if let Trigger::Schedule { cron, .. } = t {
            menu.add('e', format!("Edit schedule · {cron}"), act(EditSchedule(i)));
        }
        menu.add('n', "Rename", act(Rename(i)));
        menu.add('d', "Remove", act(Remove(i)));
        menu
    }

    pub(super) fn triggers(&mut self, command: Command) -> Result<()> {
        use Command::*;
        let act = Action::Triggers;
        let triggers = &self.graph().triggers;
        if matches!(command, ChooseSchedule | Webhook | Schedule(_)) {
            ensure!(
                triggers.len() < MAX_TRIGGERS,
                "16 triggers · remove one first"
            );
        }
        let menu = match command {
            List => self.trigger_list(0),
            ChooseSchedule => schedules(0),
            Schedule("") => return self.trigger_field(Setting::Cron(None), WEEKDAYS.to_owned()),
            Schedule(cron) => return self.apply_trigger(Setting::Cron(None), cron.to_owned()),
            Webhook => {
                let name = edit::unique("webhook", |id| triggers.iter().any(|t| t.id() == id));
                return self.trigger_field(Setting::Id(None), name);
            }
            Edit(i) => self.trigger_menu(i),
            EditSchedule(i) => {
                if let Trigger::Schedule { cron, .. } = &triggers[i] {
                    return self.trigger_field(Setting::Cron(Some(i)), cron.clone());
                }
                return Ok(());
            }
            Rename(i) => {
                let name = triggers[i].id().to_owned();
                return self.trigger_field(Setting::Id(Some(i)), name);
            }
            Inputs(i) => {
                let mut menu = Menu::new("Event input · JSON");
                menu.parent = Parent::Trigger(i);
                menu.add('x', "None · use samples", act(Connect(i, None)));
                for (index, node) in self.graph().nodes.iter().enumerate() {
                    if matches!(node.task, Task::Primitive(Primitive::JsonInput { .. })) {
                        menu.add(' ', node.id.clone(), act(Connect(i, Some(index))));
                    }
                }
                if menu.items.len() == 1 {
                    self.notice("Add JSON input · aij");
                }
                menu
            }
            Connect(i, index) => {
                let mut next = self.graph().clone();
                let name = index.map(|index| next.nodes[index].id.clone());
                next.triggers[i].set_input(name);
                return self.commit_trigger(next, i);
            }
            Review(i) => {
                let t = &triggers[i];
                let view = t.preview(minute_now())?;
                let (source, detail, fields) = match t {
                    Trigger::Schedule { cron, .. } => (
                        view.next_utc[0].clone(),
                        format!(
                            "UTC {cron}\nNext three\n{}\nSkips missed times.",
                            view.next_utc.join("\n")
                        ),
                        "scheduled_at, unix_minute",
                    ),
                    Trigger::Webhook { .. } => (
                        format!("POST {}", view.route.unwrap()),
                        "Loopback only\nBearer from stdin\nIdempotency-Key\nJSON up to 64 KiB"
                            .to_owned(),
                        "delivery_id, body",
                    ),
                };
                let input = t.input().map_or_else(
                    || "No event passed".to_owned(),
                    |id| format!("Event → {id}"),
                );
                let status = if self.dirty() { "Draft" } else { "Saved" };
                let command = preview_command(self.doc.path(), t.id());
                let hint = command.as_deref().unwrap_or("weave listen FILE ID\nOpen a named workflow under the working directory to copy its preview command.");
                let saving = if self.dirty() {
                    "Back ×3 then Save\n"
                } else {
                    ""
                };
                let event = if t.input().is_some() {
                    format!(
                        "Editor Run uses the current sample.\nCLI run reads the file.\n\nEvent fields\nkind, trigger, {fields}\n"
                    )
                } else {
                    String::new()
                };
                let text = format!(
                    "{status} · foreground\n{source}\n{input}\nTrigger · {}\n{saving}Preview only\n{hint}\n\n{event}{detail}\nOnly arm trusted tasks. Add --confirm to review and start in the terminal.",
                    t.id()
                );
                self.review("Trigger preview", text, None);
                if let Mode::Review(panel) = &mut self.mode {
                    panel.back = Parent::Trigger(i);
                    panel.command = command;
                }
                return Ok(());
            }
            Remove(i) => {
                let id = triggers[i].id();
                self.review(
                    "Remove trigger?",
                    format!(
                        "Remove {id}?\nKeeps the nodes and their samples. Save to write the change."
                    ),
                    Some(runs::Decision::RemoveTrigger(i)),
                );
                if let Mode::Review(panel) = &mut self.mode {
                    panel.back = Parent::Trigger(i);
                }
                return Ok(());
            }
        };
        self.menu(menu);
        Ok(())
    }

    fn trigger_field(&mut self, setting: Setting, value: String) -> Result<()> {
        self.mode = Mode::Edit(Field::Trigger(setting), Input::new(value));
        Ok(())
    }

    pub(super) fn apply_trigger(&mut self, setting: Setting, value: String) -> Result<()> {
        let mut next = self.graph().clone();
        let i = match setting {
            Setting::Id(index) => {
                ensure!(
                    identifier(&value).is_ok(),
                    "ID · A-Z a-z _ first, then letters, digits, _ or -. Max 64"
                );
                ensure!(
                    !next
                        .triggers
                        .iter()
                        .enumerate()
                        .any(|(i, t)| Some(i) != index && t.id() == value),
                    "Trigger ID in use"
                );
                if let Some(i) = index {
                    match &mut next.triggers[i] {
                        Trigger::Webhook { id, .. } | Trigger::Schedule { id, .. } => *id = value,
                    }
                    i
                } else {
                    next.triggers.push(Trigger::Webhook {
                        id: value,
                        input: None,
                    });
                    next.triggers.len() - 1
                }
            }
            Setting::Cron(index) => {
                Schedule::parse(&value)?;
                if let Some(i) = index {
                    if let Trigger::Schedule { cron, .. } = &mut next.triggers[i] {
                        *cron = value;
                    }
                    i
                } else {
                    let id =
                        edit::unique("schedule", |id| next.triggers.iter().any(|t| t.id() == id));
                    next.triggers.push(Trigger::Schedule {
                        id,
                        cron: value,
                        input: None,
                    });
                    next.triggers.len() - 1
                }
            }
        };
        self.commit_trigger(next, i)
    }

    fn commit_trigger(&mut self, next: Workflow, i: usize) -> Result<()> {
        self.commit(next, self.selected)?;
        self.triggers(Command::Edit(i))?;
        self.notice(if self.dirty() {
            "Draft · Back twice, s"
        } else {
            "Saved · no change"
        });
        Ok(())
    }

    pub(super) fn remove_trigger(&mut self, i: usize) -> Result<()> {
        let mut next = self.graph().clone();
        next.triggers.remove(i);
        self.commit(next, self.selected)?;
        self.notice("Removed · z undo");
        Ok(())
    }
}

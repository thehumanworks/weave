//! Typed editors for routing, limits and structured results. Menus identify
//! arms by declaration index. Only the stable port ID is stored in a wire.
use super::{edit::unique, *};
use anyhow::bail;
use weave::{
    model::{Arm, DataType, Decision, Primitive, Probability},
    plan::identifier,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Setting {
    Pointer,
    Rounds,
    Steps,
    Example,
    TopK,
    AddArm,
    Arm(usize, Attribute),
    Input {
        previous: Option<String>,
        format: DataType,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Attribute {
    Id,
    Name,
    Description,
    Threshold,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Control {
    UseModel,
    ConfirmIf,
    UseIf,
    Arms,
    Arm(usize),
    RemoveArm(usize),
    Fallback,
    Select(Option<usize>),
    Inputs,
    Input(String),
    RemoveInput(String),
}

fn edit(setting: Setting) -> Action {
    Action::Field(Field::Setting(setting))
}

fn number<T: ToString>(value: Option<T>, default: &str) -> String {
    value.map_or_else(|| default.to_string(), |n| n.to_string())
}

pub(super) fn step_limit(m: &mut Menu, steps: Option<u32>) {
    m.add(
        'l',
        format!("Max steps · {}", number(steps, "off")),
        edit(Setting::Steps),
    );
}

pub(super) fn settings(m: &mut Menu, p: &Primitive) {
    match p {
        Primitive::Decision(Decision::If { pointer }) => {
            let test = if pointer.is_empty() { "root" } else { pointer };
            m.add('e', format!("If boolean · {test}"), edit(Setting::Pointer));
            m.add(
                'm',
                "Use model · sends input to OpenAI",
                Action::Control(Control::UseModel),
            );
        }
        Primitive::Decision(Decision::Model {
            arms,
            top_k,
            fallback,
            ..
        }) => {
            m.add(
                'e',
                format!("Model arms · {} ›", arms.len()),
                Action::Control(Control::Arms),
            );
            m.add(
                'K',
                format!("Top K · {}", number(*top_k, "all")),
                edit(Setting::TopK),
            );
            m.add(
                'a',
                format!("Fallback · {} ›", fallback.as_deref().unwrap_or("none")),
                Action::Control(Control::Fallback),
            );
            m.add(
                'm',
                "Switch to local If ›",
                Action::Control(Control::ConfirmIf),
            );
        }
        Primitive::Loop { max_iterations, .. } => {
            m.add(
                'e',
                format!("Max rounds · {max_iterations}"),
                edit(Setting::Rounds),
            );
        }
        Primitive::Join { inputs } => {
            m.add(
                'e',
                format!("Join inputs · {} ›", inputs.len()),
                Action::Control(Control::Inputs),
            );
            m.add('i', "All inputs · JSON", Action::Field(Field::Inputs));
        }
        _ => m.add(
            'o',
            format!("JSON example · {}", p.output().name()),
            edit(Setting::Example),
        ),
    }
    if matches!(
        p,
        Primitive::Decision(Decision::Model { .. }) | Primitive::Loop { .. }
    ) {
        m.add(
            'f',
            format!("Format · {} ›", p.output().name()),
            Action::Format,
        );
    }
}

fn digit(i: usize) -> char {
    char::from_digit((i + 1) as u32, 10).unwrap_or(' ')
}

impl Editor {
    pub(super) fn control(&mut self, control: Control) -> Result<()> {
        use Control::*;
        let Task::Primitive(p) = &self.selected()?.task else {
            bail!("Detach before editing");
        };
        let mut menu = match (control, p) {
            (ConfirmIf, _) => {
                let mut m = Menu::new("Replace model arms?");
                m.add('n', "Keep model", Action::Back);
                m.add('i', "Reset to If · discard rules", Action::Control(UseIf));
                m
            }
            (Arms, Primitive::Decision(Decision::Model { arms, .. })) => {
                let mut m = Menu::new("Model · tie order");
                for (i, arm) in arms.iter().enumerate() {
                    m.add(
                        digit(i),
                        format!("{} ≥ {} · {}", arm.id, arm.threshold, arm.name),
                        Action::Control(Arm(i)),
                    );
                }
                m.add('a', "Add arm", edit(Setting::AddArm));
                m
            }
            (Arm(i), Primitive::Decision(Decision::Model { arms, .. })) => {
                let arm = &arms[i];
                let mut m = Menu::new(format!("Arm {} · {}", i + 1, arm.id));
                for (key, label, attr) in [
                    ('n', format!("Name · {}", arm.name), Attribute::Name),
                    (
                        'e',
                        format!("Description · {}", arm.description),
                        Attribute::Description,
                    ),
                    (
                        't',
                        format!("Threshold · {}", arm.threshold),
                        Attribute::Threshold,
                    ),
                    ('i', format!("Port ID · {}", arm.id), Attribute::Id),
                ] {
                    m.add(key, label, edit(Setting::Arm(i, attr)));
                }
                m.add('d', "Remove arm", Action::Control(RemoveArm(i)));
                m.add('a', "All arms", Action::Control(Arms));
                m
            }
            (Fallback, Primitive::Decision(Decision::Model { arms, .. })) => {
                let mut m = Menu::new("If none qualify");
                m.add('0', "No selection", Action::Control(Select(None)));
                for (i, arm) in arms.iter().enumerate() {
                    m.add(
                        digit(i),
                        format!("{} · {}", arm.id, arm.name),
                        Action::Control(Select(Some(i))),
                    );
                }
                m
            }
            (Inputs, Primitive::Join { inputs }) => {
                let mut m = Menu::new("Named Join inputs");
                for (i, (name, format)) in inputs.iter().enumerate() {
                    m.add(
                        digit(i),
                        format!("{name} · {} ›", format.name()),
                        Action::Control(Input(name.clone())),
                    );
                }
                m.add(
                    't',
                    "Add text input",
                    edit(Setting::Input {
                        previous: None,
                        format: DataType::Text,
                    }),
                );
                m.add(
                    'j',
                    "Add JSON input",
                    edit(Setting::Input {
                        previous: None,
                        format: DataType::Json,
                    }),
                );
                m
            }
            (Input(name), Primitive::Join { inputs }) => {
                let mut m = Menu::new(format!("Join · {name}"));
                m.add(
                    'n',
                    "Rename input",
                    edit(Setting::Input {
                        format: inputs[&name],
                        previous: Some(name.clone()),
                    }),
                );
                m.add('d', "Remove input", Action::Control(RemoveInput(name)));
                m.add('a', "All inputs", Action::Control(Inputs));
                m
            }
            (op, _) => {
                let mut next = self.graph().clone();
                let message = op.change(&mut next, self.selected)?;
                self.commit(next, self.selected)?;
                match op {
                    RemoveArm(_) => self.control(Arms)?,
                    RemoveInput(_) => self.control(Inputs)?,
                    _ => (),
                }
                self.notice(message);
                return Ok(());
            }
        };
        menu.add('b', "Node settings", Action::Edit);
        self.menu(menu);
        Ok(())
    }
}

impl Control {
    fn change(&self, next: &mut Workflow, index: usize) -> Result<&'static str> {
        let node = &mut next.nodes[index];
        let Task::Primitive(p) = &mut node.task else {
            bail!("Detach before editing")
        };
        Ok(match (self, p) {
            (Self::UseModel, Primitive::Decision(d)) => {
                let Decision::If { pointer } = d else {
                    bail!("Already using model")
                };
                let test = if pointer.is_empty() {
                    "the input"
                } else {
                    pointer.as_str()
                };
                let half = Probability::new(0.5)?;
                let arms = ["true", "false"]
                    .map(|id| Arm {
                        id: id.into(),
                        name: id.into(),
                        description: format!("The value of {test} is {id}."),
                        threshold: half,
                    })
                    .into();
                *d = Decision::Model {
                    format: DataType::Json,
                    arms,
                    top_k: Some(1),
                    fallback: None,
                    timeout_ms: None,
                };
                "Model · e e edit arms"
            }
            (Self::UseIf, Primitive::Decision(d)) => {
                let local = Decision::default();
                if d.format() != DataType::Json {
                    ensure!(
                        !next.edges.iter().any(|e| e.touches(&node.id)),
                        "Disconnect text first"
                    );
                }
                for edge in &next.edges {
                    if let Some((id, port)) = edge.from.split_once('.')
                        && id == node.id
                    {
                        ensure!(
                            local.output_names().contains(&port),
                            "Disconnect {port} first"
                        );
                    }
                }
                *d = local;
                "Local If · e e field"
            }
            (Self::Select(choice), Primitive::Decision(Decision::Model { arms, fallback, .. })) => {
                *fallback = choice.map(|i| arms[i].id.clone());
                "Updated fallback"
            }
            (
                Self::RemoveArm(i),
                Primitive::Decision(Decision::Model {
                    arms,
                    fallback,
                    top_k,
                    ..
                }),
            ) => {
                let id = &arms[*i].id;
                ensure!(arms.len() > 1, "Keep at least one arm");
                ensure!(
                    !next
                        .edges
                        .iter()
                        .any(|e| e.from == format!("{}.{id}", node.id)),
                    "Disconnect first (x)"
                );
                ensure!(fallback.as_ref() != Some(id), "Change fallback first");
                ensure!(top_k.is_none_or(|k| k < arms.len()), "Lower Top K first");
                arms.remove(*i);
                "Arm removed · z undo"
            }
            (Self::RemoveInput(name), Primitive::Join { inputs }) => {
                ensure!(
                    !next
                        .edges
                        .iter()
                        .any(|e| e.to == format!("{}.{name}", node.id)),
                    "Disconnect first (x)"
                );
                inputs.remove(name);
                "Input removed"
            }
            _ => bail!("Choose a matching node"),
        })
    }
}

impl Setting {
    pub(super) fn title(&self) -> &'static str {
        match self {
            Self::Pointer => "If · field or /path",
            Self::Rounds => "Max rounds ≥ 1",
            Self::Steps => "Max steps per run",
            Self::Example => "JSON example / field",
            Self::TopK => "Top K · blank = all",
            Self::AddArm => "Name for new arm",
            Self::Arm(_, Attribute::Id) => "Output port ID",
            Self::Arm(_, Attribute::Name) => "Arm name",
            Self::Arm(_, Attribute::Description) => "Arm description",
            Self::Arm(_, Attribute::Threshold) => "Threshold · 0 to 1",
            Self::Input { .. } => "Join input name",
        }
    }

    pub(super) fn hint(&self) -> &'static str {
        match self {
            Self::Pointer => "approved · blank=root",
            Self::Rounds => "Includes first round",
            Self::Steps => "Blank = no step limit",
            Self::Example => "approved or {…} · blank = text",
            Self::TopK => "1 for exclusive route",
            Self::Arm(_, Attribute::Id) => "Wires follow this ID",
            Self::Arm(_, Attribute::Threshold) => "Select at or above",
            Self::Arm(_, Attribute::Description) => "When does this apply?",
            Self::Arm(_, Attribute::Name) | Self::AddArm => "Label only · ID separate",
            Self::Input { .. } => "Also the JSON key",
        }
    }

    pub(super) fn value(&self, node: &Node) -> Result<String> {
        use Primitive::{Claude, Codex, Loop, Pi};
        Ok(match (self, &node.task) {
            (Self::Steps, _) => number(node.max_steps, ""),
            (Self::Input { previous, .. }, _) => previous.clone().unwrap_or_default(),
            (Self::AddArm, _) => String::new(),
            (Self::Example, Task::Primitive(Claude(a) | Codex(a) | Pi(a))) => a
                .output_example
                .as_ref()
                .map_or("", |obj| obj.as_str())
                .to_owned(),
            (Self::Rounds, Task::Primitive(Loop { max_iterations, .. })) => {
                max_iterations.to_string()
            }
            (Self::Pointer, Task::Primitive(Primitive::Decision(Decision::If { pointer }))) => {
                pointer.clone()
            }
            (Self::TopK, Task::Primitive(Primitive::Decision(Decision::Model { top_k, .. }))) => {
                number(*top_k, "")
            }
            (
                Self::Arm(i, attr),
                Task::Primitive(Primitive::Decision(Decision::Model { arms, .. })),
            ) => {
                let arm = &arms[*i];
                match attr {
                    Attribute::Id => arm.id.clone(),
                    Attribute::Name => arm.name.clone(),
                    Attribute::Description => arm.description.clone(),
                    Attribute::Threshold => arm.threshold.to_string(),
                }
            }
            _ => bail!("Choose a matching node"),
        })
    }

    pub(super) fn apply(
        &self,
        next: &mut Workflow,
        index: usize,
        value: &str,
    ) -> Result<&'static str> {
        let node = &mut next.nodes[index];
        if *self == Self::Steps {
            node.max_steps = if value.is_empty() {
                None
            } else {
                Some(positive(value)?)
            };
            return Ok("Updated step limit");
        }
        let Task::Primitive(p) = &mut node.task else {
            bail!("Detach before editing")
        };
        Ok(match (self, p) {
            (Self::Pointer, Primitive::Decision(Decision::If { pointer })) => {
                *pointer = if value.is_empty() || value.starts_with('/') {
                    value.to_owned()
                } else {
                    // A bare field denotes one literal key, including '/' and '~'.
                    format!("/{}", value.replace('~', "~0").replace('/', "~1"))
                };
                if pointer.is_empty() {
                    "If · root boolean"
                } else {
                    "If · field updated"
                }
            }
            (Self::Rounds, Primitive::Loop { max_iterations, .. }) => {
                *max_iterations = positive(value)?;
                "Updated round limit"
            }
            (Self::Example, Primitive::Claude(a) | Primitive::Codex(a) | Primitive::Pi(a)) => {
                let value = value.trim();
                ensure!(
                    value.is_empty() == a.output_example.is_none()
                        || !next
                            .edges
                            .iter()
                            .any(|e| e.from == format!("{}.out", node.id)),
                    "Disconnect output (x)"
                );
                a.output_example = if value.is_empty() {
                    None
                } else if identifier(value).is_ok() {
                    let example = serde_json::json!({(value):true});
                    Some(serde_json::from_value(example)?)
                } else {
                    Some(serde_json::from_str(value)?)
                };
                if value.is_empty() {
                    "Text output"
                } else {
                    "JSON output · e o edit"
                }
            }
            (Self::TopK, Primitive::Decision(Decision::Model { top_k, arms, .. })) => {
                *top_k = if value.is_empty() {
                    None
                } else {
                    let k = positive(value)? as usize;
                    ensure!(k <= arms.len(), "Top K · 1 to {}", arms.len());
                    Some(k)
                };
                "Updated Top K"
            }
            (Self::AddArm, Primitive::Decision(Decision::Model { arms, .. })) => {
                let base = if identifier(value).is_ok() {
                    value
                } else {
                    "arm"
                };
                let id = unique(base, |id| arms.iter().any(|a| a.id == id));
                arms.push(Arm {
                    id,
                    name: value.to_owned(),
                    description: value.to_owned(),
                    threshold: Probability::new(0.5)?,
                });
                "e to set description"
            }
            (Self::Arm(i, attr), Primitive::Decision(Decision::Model { arms, fallback, .. })) => {
                let arm = &mut arms[*i];
                match attr {
                    Attribute::Id => {
                        identifier(value)?;
                        if fallback.as_ref() == Some(&arm.id) {
                            *fallback = Some(value.into());
                        }
                        let old = format!("{}.{}", node.id, arm.id);
                        for edge in &mut next.edges {
                            if edge.from == old {
                                edge.from = format!("{}.{value}", node.id);
                            }
                        }
                        arm.id = value.into();
                    }
                    Attribute::Name => arm.name = value.into(),
                    Attribute::Description => arm.description = value.into(),
                    Attribute::Threshold => arm.threshold = Probability::new(value.parse()?)?,
                }
                "Updated arm"
            }
            (Self::Input { previous, format }, Primitive::Join { inputs }) => {
                identifier(value)?;
                if let Some(old) = previous {
                    inputs.remove(old);
                    let old = format!("{}.{old}", node.id);
                    for edge in &mut next.edges {
                        if edge.to == old {
                            edge.to = format!("{}.{value}", node.id);
                        }
                    }
                }
                ensure!(
                    inputs.insert(value.into(), *format).is_none(),
                    "Name already used"
                );
                "Updated Join input"
            }
            _ => bail!("Choose a matching node"),
        })
    }

    pub(super) fn resume(&self, editor: &mut Editor) -> Result<()> {
        match self {
            Self::Arm(i, _) => editor.control(Control::Arm(*i)),
            Self::AddArm => {
                let count = editor.graph().output_names(&editor.selected()?.task).len();
                editor.control(Control::Arm(count - 1))
            }
            Self::Input { .. } => editor.control(Control::Inputs),
            _ => Ok(()),
        }
    }
}

fn positive(value: &str) -> Result<u32> {
    value
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| anyhow::anyhow!("Use a whole number ≥1"))
}

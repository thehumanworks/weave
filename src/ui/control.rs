//! Typed editors for routing, limits and structured results. Menus identify
//! arms by declaration index. Only the stable port ID is stored in a wire.
use super::{edit::unique, *};
use anyhow::bail;
use weave::{
    model::{Arm, DataType, Decision, Primitive, Probability, ServiceTier},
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
    Effort,
    SetEffort(Option<&'static str>),
    Tier,
    SetTier(Option<ServiceTier>),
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
    ToggleInput(String),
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
                "Use OpenAI model · sends input",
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
        _ => {
            m.add(
                'o',
                format!("JSON example · {}", p.output().name()),
                edit(Setting::Example),
            );
            m.add(
                'r',
                format!("Reasoning effort · {} ›", p.effort().unwrap_or("default")),
                Action::Control(Control::Effort),
            );
            if let Primitive::Codex(agent) = p
                && p.supports_service_tier()
            {
                let label = agent.service_tier.map_or("default", ServiceTier::label);
                m.add(
                    's',
                    format!("Service tier · {label} ›"),
                    Action::Control(Control::Tier),
                );
            }
        }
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
            (Tier, Primitive::Codex(agent)) if p.supports_service_tier() => {
                let mut m = Menu::new("Codex · service tier");
                m.add(
                    'd',
                    "Default · use Codex settings",
                    Action::Control(SetTier(None)),
                );
                for (key, tier) in [('s', ServiceTier::Standard), ('f', ServiceTier::Fast)] {
                    if agent.service_tier == Some(tier) {
                        m.focus = m.items.len();
                    }
                    m.add(key, tier.label(), Action::Control(SetTier(Some(tier))));
                }
                m
            }
            (Effort, _) => {
                let mut m = Menu::new(format!("{} · reasoning effort", p.kind()));
                m.add(
                    'd',
                    "Default · use agent settings",
                    Action::Control(SetEffort(None)),
                );
                for (i, &level) in p.effort_levels().iter().enumerate() {
                    if p.effort() == Some(level) {
                        m.focus = i + 1;
                    }
                    m.add(digit(i), level, Action::Control(SetEffort(Some(level))));
                }
                m
            }
            (ConfirmIf, _) => {
                let mut m = Menu::new("Replace model arms?");
                m.add('n', "Keep model", Action::Back);
                m.add('i', "Reset to If · discard rules", Action::Control(UseIf));
                m
            }
            (Arms, Primitive::Decision(Decision::Model { arms, .. })) => {
                let mut m = Menu::new("Arms · ties in order");
                for (i, arm) in arms.iter().enumerate() {
                    let mut label = format!("{} ≥ {}", arm.id, arm.threshold);
                    if arm.name != arm.id {
                        label.push_str(" · ");
                        label.push_str(&arm.name);
                    }
                    m.add(digit(i), label, Action::Control(Arm(i)));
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
                let change = if inputs[&name] == DataType::Text {
                    "Switch to JSON"
                } else {
                    "Switch to text"
                };
                m.add('f', change, Action::Control(ToggleInput(name.clone())));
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
                    RemoveInput(_) | ToggleInput(_) => self.control(Inputs)?,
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
            (Self::SetTier(tier), Primitive::Codex(agent)) => {
                agent.service_tier = *tier;
                "Updated service tier"
            }
            (
                Self::SetEffort(level),
                Primitive::Claude(a) | Primitive::Codex(a) | Primitive::Pi(a),
            ) => {
                a.effort = level.map(str::to_owned);
                "Updated reasoning effort"
            }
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
                "Arm removed"
            }
            (Self::RemoveInput(name) | Self::ToggleInput(name), Primitive::Join { inputs }) => {
                ensure!(
                    !next
                        .edges
                        .iter()
                        .any(|e| e.to == format!("{}.{name}", node.id)),
                    "Disconnect first (x)"
                );
                if matches!(self, Self::ToggleInput(_)) {
                    let format = inputs.get_mut(name).unwrap();
                    *format = if *format == DataType::Text {
                        DataType::Json
                    } else {
                        DataType::Text
                    };
                    "Input format updated"
                } else {
                    inputs.remove(name);
                    "Input removed"
                }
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
            Self::Example => "approved · blank=text",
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use weave::document::{encode, parse};

    fn tiny() -> View {
        View::new(Size {
            cols: 22,
            rows: 9,
            pixel_width: 0,
            pixel_height: 0,
        })
    }

    fn editor(graph: Workflow) -> Editor {
        Editor::load(Document::create(Path::new("unused.json"), graph), 1).unwrap()
    }

    fn keys(e: &mut Editor, s: &str) {
        for c in s.chars() {
            let key = match c {
                '\n' => Key::Enter,
                '\t' => Key::Tab,
                '\x15' => Key::Ctrl('u'),
                '\x1b' => Key::Esc,
                _ => Key::Char(c),
            };
            e.event(Event::Key(key), tiny()).unwrap();
        }
    }

    fn task(e: &Editor) -> Value {
        serde_json::to_value(&e.selected().unwrap().task).unwrap()
    }

    #[test]
    fn local_by_default_and_model_offline_round_trip() {
        let mut e = editor(Workflow::default());
        keys(&mut e, "ab\n");
        assert_eq!(task(&e), json!({"kind":"decision","mode":"if"}));
        keys(&mut e, "eea/b~c\n");
        assert_eq!(task(&e)["pointer"], "/a~1b~0c");
        keys(&mut e, "ee\x15/review/approved\n");
        assert_eq!(task(&e)["pointer"], "/review/approved");
        keys(
            &mut e,
            "emefteK\x15\net\x155000\neeaInspect\ne\x15Needs review\nt\x150.75\ni\x15review\n\x1bea3",
        );
        let result = task(&e);
        assert_eq!(result["mode"], "model");
        assert!(result.get("format").is_none());
        assert!(result.get("top_k").is_none());
        assert_eq!(result["timeout_ms"], 5000);
        assert_eq!(result["fallback"], "review");
        assert_eq!(
            result["arms"][2],
            json!({"id":"review","name":"Inspect","description":"Needs review","threshold":0.75})
        );
        let mut reopened = editor(parse(&encode(e.graph()).unwrap()).unwrap());
        assert_eq!(task(&reopened), result);
        keys(&mut reopened, "ee3");
        assert!(reopened.event(Event::Key(Key::Char('d')), tiny()).is_err());
        keys(&mut reopened, "\x1bea0ee3d\x1b");
        assert_eq!(task(&reopened)["arms"].as_array().unwrap().len(), 2);
        keys(&mut reopened, "emi");
        assert_eq!(task(&reopened)["mode"], "if");
        keys(&mut reopened, "zzz");
        assert_eq!(task(&reopened), result);
    }

    #[test]
    fn invalid_values_keep_the_field_and_do_not_consume_undo() {
        let mut e = editor(Workflow::default());
        keys(&mut e, "ab\nem");
        let original = e.current.clone();
        for input in [
            "ee1t\x15NaN",
            "ee1t\x151.01",
            "eK\x153",
            "el0",
            "ee1i\x15bad id",
            "ee1i\x15false",
            "ee1e\x15",
        ] {
            keys(&mut e, input);
            assert!(e.event(Event::Key(Key::Enter), tiny()).is_err(), "{input}");
            assert!(matches!(e.mode, Mode::Edit(..)));
            assert_eq!(e.current, original);
            keys(&mut e, "\x1b");
        }
        keys(&mut e, "z");
        assert_eq!(task(&e)["mode"], "if");
    }

    #[test]
    fn structured_examples_loop_limits_and_preset_instance_limits() {
        let mut e = editor(Workflow::default());
        keys(&mut e, "ax\neoapproved\n");
        assert_eq!(task(&e)["output_example"], json!({"approved":true}));
        keys(&mut e, "eo\x15{\"tags\":[\"ok\"]}\n");
        assert_eq!(task(&e)["output_example"], json!({"tags":["ok"]}));
        keys(&mut e, "eo\x15\n");
        assert!(task(&e).get("output_example").is_none());
        keys(&mut e, "al\nee\x157\neftel5\n");
        assert_eq!(task(&e)["max_iterations"], 7);
        assert_eq!(e.selected().unwrap().max_steps, Some(5));
        assert_eq!(
            e.graph().inputs(&e.selected().unwrap().task).unwrap()["again"],
            DataType::Text
        );
        keys(&mut e, "el\x15\n");
        assert!(e.selected().unwrap().max_steps.is_none());
        keys(&mut e, "as\nep\n");
        e.action(Action::Create("@shell_preset".into()), tiny())
            .unwrap();
        keys(&mut e, "\nel2\n");
        assert_eq!(e.selected().unwrap().max_steps, Some(2));
        assert!(matches!(e.selected().unwrap().task, Task::Use { .. }));
    }

    #[test]
    fn connected_edits_follow_port_ids_and_preserve_opposite_endpoints() {
        let data = json!({"version":1, "nodes":[
            {"id":"choose","task":{"kind":"decision","mode":"if"}},
            {"id":"collect","task":{"kind":"join","inputs":{"true":"json","false":"json"}}}
        ],"edges":[
            {"from":"choose.true","to":"collect.true"},
            {"from":"choose.false","to":"collect.false"}
        ]});
        let mut e = editor(parse(&serde_json::to_vec(&data).unwrap()).unwrap());
        keys(&mut e, "emea1ee1n\x15Accept\n");
        assert_eq!(e.graph().edges[0].from, "choose.true");
        assert_eq!(task(&e)["arms"][0]["name"], "Accept");
        keys(&mut e, "i\x15approved\n");
        assert_eq!(task(&e)["fallback"], "approved");
        assert_eq!(e.graph().edges[0].from, "choose.approved");
        assert!(e.event(Event::Key(Key::Char('d')), tiny()).is_err());
        keys(&mut e, "\x1b\tee2n\x15chosen\n");
        assert_eq!(e.graph().edges[0].to, "collect.chosen");
        assert_eq!(e.graph().edges[1].from, "choose.false");
        assert_eq!(e.graph().edges[1].to, "collect.false");
        keys(&mut e, "1");
        for key in ['f', 'd'] {
            assert!(e.event(Event::Key(Key::Char(key)), tiny()).is_err());
        }
        keys(&mut e, "\x1bzz");
        assert_eq!(e.graph().edges[0].from, "choose.true");
        assert_eq!(e.graph().edges[0].to, "collect.true");
        assert_eq!(task(&e)["fallback"], "true");
    }

    // Reach a real button through its on-screen cells, paging by touch only.
    fn tap(e: &mut Editor, action: Action) {
        let v = tiny();
        for _ in 0..32 {
            let target = (0..i32::from(v.rows)).find_map(|y| {
                (0..i32::from(v.cols)).find_map(|x| {
                    (v.button_at(e, (x, y)).as_ref() == Some(&action)).then_some((x, y))
                })
            });
            let pos = target.unwrap_or((20, 7));
            if target.is_none() {
                assert!(matches!(v.button_at(e, pos), Some(Action::Page(1))));
            }
            e.mouse(Mouse::Down, pos, v).unwrap();
            e.mouse(Mouse::Up, pos, v).unwrap();
            if target.is_some() {
                return;
            }
        }
        panic!("Button unreachable");
    }

    #[test]
    fn tiny_touch_path_to_controls_and_join_fields() {
        let mut e = editor(Workflow::default());
        for kind in ["decision", "loop", "join"] {
            tap(&mut e, Action::Add);
            tap(&mut e, Action::Create(kind.into()));
            tap(&mut e, Action::Place);
            assert_eq!(task(&e)["kind"], kind);
        }
        tap(&mut e, Action::Menu);
        tap(&mut e, Action::Edit);
        tap(&mut e, Action::Control(Control::Inputs));
        tap(
            &mut e,
            edit(Setting::Input {
                previous: None,
                format: DataType::Json,
            }),
        );
        e.event(Event::Paste("left".into()), tiny()).unwrap();
        tap(&mut e, Action::Apply);
        tap(&mut e, Action::Control(Control::Input("left".into())));
        tap(
            &mut e,
            edit(Setting::Input {
                previous: Some("left".into()),
                format: DataType::Json,
            }),
        );
        tap(&mut e, Action::Clear);
        e.event(Event::Paste("review".into()), tiny()).unwrap();
        tap(&mut e, Action::Apply);
        assert_eq!(task(&e)["inputs"], json!({"review":"json"}));
        keys(&mut e, "1f");
        assert_eq!(task(&e)["inputs"], json!({"review":"text"}));
        keys(&mut e, "1ftsecond\n2d");
        assert_eq!(task(&e)["inputs"], json!({"review":"json"}));
    }
}

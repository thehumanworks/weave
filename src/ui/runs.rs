//! Run selection never changes the draft. A review is a read-only snapshot.
//! Only an explicit Apply can dispatch its operation, at that exact revision.
use super::*;
use std::fmt::Write;
use weave::{
    engine::State,
    model::OnFailure,
    recovery::{self, Action as Op, ReviewedAction, Status},
};

pub(super) const REFRESH: &str = "Run changed · u runs";

pub(super) struct Review {
    pub title: &'static str,
    pub body: String,
    pub command: Option<String>,
    pub combine: Option<Box<compare::Changes>>,
    pub literal: bool,
    pub decision: Option<Decision>,
    pub back: Parent,
}

pub(super) enum Decision {
    Execute(Box<ReviewedAction>),
    Combine(Box<compare::Changes>),
    Resolve(String, Check),
    RemoveTrigger(usize),
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Check {
    Forward,
    Rollback,
    FailedHook,
}

impl Editor {
    fn inspected_occurrence(&self) -> Option<&str> {
        if let Some((_, step)) = &self.cause {
            return Some(step);
        }
        self.live.focus(&self.selected().ok()?.id)
    }

    pub(super) fn inspected_steps<'a>(
        &'a self,
        id: &'a str,
    ) -> Vec<(&'a str, &'a weave::engine::Record)> {
        if let Some((_, step)) = &self.cause
            && let Some((name, record)) = self.live.records.get_key_value(step)
        {
            // A drilled-in inspector and its Retry button refer to exactly
            // one occurrence, even if the same package failed elsewhere.
            return vec![(name, record)];
        }
        self.live.details(id)
    }

    pub(super) fn inspector_action(&self) -> Option<(char, Action)> {
        let id = self.inspected_occurrence()?;
        if self.live.causes.contains_key(id) {
            Some(('f', Action::Causes(id.into())))
        } else if self.cause.is_none() && self.failed_members().any(|member| member != id) {
            Some(('s', Action::FailedSteps))
        } else if self.live.retryable.contains(id) {
            Some(('s', Action::Plan(Op::Retry(Some(id.into())))))
        } else {
            None
        }
    }

    fn failed_members(&self) -> impl Iterator<Item = &str> {
        let card = self.selected().ok().map(|n| n.id.as_str());
        self.live
            .retryable
            .iter()
            .map(String::as_str)
            .filter(move |name| name.split('/').next() == card)
    }

    pub(super) fn failed_steps(&mut self) {
        let menu = failures("Failed steps", self.failed_members().collect());
        self.menu(menu);
    }

    pub(super) fn causes(&mut self, id: &str, view: View) -> Result<()> {
        let Some(sources) = self.live.causes.get(id) else {
            return Ok(());
        };
        if let [step] = sources.as_slice() {
            return self.inspect_cause(step.to_string(), view);
        }
        let menu = failures("Failed inputs", sources.iter().map(AsRef::as_ref).collect());
        self.menu(menu);
        Ok(())
    }

    pub(super) fn inspect_cause(&mut self, step: String, view: View) -> Result<()> {
        let card = step.split('/').next().unwrap();
        let index = self
            .graph()
            .nodes
            .iter()
            .position(|n| n.id == card)
            .ok_or_else(|| anyhow::anyhow!("Missing step in this workflow"))?;
        let from = self.selected;
        self.pick(index, view);
        self.cause = Some((from, step));
        self.mode = Mode::Inspect;
        Ok(())
    }

    pub(super) fn runs(&mut self, all: bool) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        let mut menu = Menu::new(if all {
            "All runs · newest"
        } else {
            "Saved runs · newest"
        });
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        for run in recovery::list((!all).then_some(self.doc.path()))? {
            let secs = now.saturating_sub(run.created).max(0);
            let age = match secs {
                0..60 => format!("{secs}s"),
                60..3600 => format!("{}m", secs / 60),
                3600..86400 => format!("{}h", secs / 3600),
                _ => format!("{}d", secs / 86400),
            };
            let id = &run.run_id;
            let short = id.get(id.len().saturating_sub(8)..).unwrap_or(id);
            menu.add(
                ' ',
                if let Some(origin) = &run.trigger {
                    if all {
                        format!(
                            "{} · {} · {} · {short}",
                            browser::label(Path::new(run.source.file_name().unwrap_or_default())),
                            origin.id,
                            run.status.label()
                        )
                    } else {
                        format!("{} · {} · {age} · {short}", run.status.label(), origin.id)
                    }
                } else if all {
                    format!(
                        "{} · {} · {id}",
                        browser::label(Path::new(run.source.file_name().unwrap_or_default())),
                        run.status.label()
                    )
                } else {
                    format!("{} · {age} ago · {short}", run.status.label())
                },
                Action::OpenRun(run.run_id),
            );
        }
        if !all {
            menu.add('a', "All runs", Action::AllRuns);
        } else {
            ensure!(!menu.items.is_empty(), "No saved runs");
        }
        self.menu(menu);
        Ok(())
    }

    fn clear_activity(&mut self) {
        let mut menu = Menu::new("Activity · refresh");
        menu.kind = MenuKind::Activity;
        self.menu(menu);
    }

    pub(super) fn activity(&mut self) -> Result<()> {
        ensure!(!self.live.running(), "Stop the run first");
        // Retire all prior targets even if refresh fails.
        self.clear_activity();
        let history = recovery::RunScope::new(self.doc.path())
            .and_then(|scope| scope.activity())
            .map_err(|_| anyhow::anyhow!("Unavailable · retry A"))?;
        let mut menu = Menu::new(if history.blocker.is_some() {
            "Activity · blocked"
        } else if history.recent.is_empty() {
            "Activity · no runs"
        } else {
            "Activity · recent"
        });
        menu.kind = MenuKind::Activity;
        let blocked = history.blocker.as_ref().map(|row| row.run_id.clone());
        for row in history.blocker.into_iter().chain(history.recent) {
            let first = Some(&row.run_id) == blocked.as_ref();
            if first && !menu.items.is_empty() {
                continue;
            }
            let id = &row.trigger.id;
            let label = if first {
                format!("Blocked · {id}")
            } else if row.trigger.replay_of.is_some() {
                format!("Replay · {id}")
            } else {
                row.trigger.label()
            };
            menu.add(' ', label, Action::OpenActivity(Box::new(row)));
        }
        self.menu(menu);
        Ok(())
    }

    pub(super) fn open_activity(&mut self, row: &recovery::TriggerRun) -> Result<()> {
        // The same cells can now open Inspect, including the event body.
        self.repeat.retire("Run open · tap nearby");
        self.clear_activity();
        let saved = recovery::RunScope::new(self.doc.path())
            .and_then(|scope| scope.open_activity(row))
            .map_err(|err| {
                if err.is::<recovery::StaleRevision>() {
                    anyhow::anyhow!("Changed · A refresh")
                } else {
                    anyhow::anyhow!("Unavailable · retry A")
                }
            })?;
        self.run_actions(saved)
    }

    pub(super) fn open_run(&mut self, id: &str) -> Result<()> {
        self.run_actions(recovery::show(id)?)
    }

    fn run_actions(&mut self, saved: recovery::Saved) -> Result<()> {
        let id = &saved.info.run_id;
        let status = saved.info.status;
        let details = format!(
            "Run {id}\n{} · revision {}{}\nWorkflow\n{}\nDirectory\n{}",
            status.label(),
            saved.info.revision,
            saved
                .info
                .trigger
                .as_ref()
                .map_or_else(String::new, |origin| format!("\n{}", origin.label())),
            browser::label(&saved.info.source),
            browser::label(&saved.info.cwd)
        );
        let mismatch = if !saved.matches_workflow(self.graph()) {
            Some("Workflow changed")
        } else if saved.info.check_directory().is_err() {
            Some("Directory changed")
        } else {
            None
        };
        if let Some(title) = mismatch {
            self.review(title, format!(
                "Read only. Restore the same workflow and directory to recover here.\n\n{details}\n\nInspect results\nweave show {id}\n\nView saved workflow\nweave show {id} --workflow"), None);
            return Ok(());
        }

        let can_rollback = saved.can_rollback();
        let valid_inputs = saved.plan.check_inputs().is_ok();
        let can_retry = saved.can_retry(None);
        let selected = self
            .selected()
            .ok()
            .map(|n| &n.id)
            .filter(|id| saved.can_retry(Some(id)))
            .cloned();
        let failed_hook = saved.failed_hook().map(str::to_owned);
        self.live.load(saved)?;
        let mut menu = Menu::new(format!(
            "Run · {} · r{}",
            status.label(),
            self.live.revision
        ));
        menu.short_title = Some(format!("r{} · {}", self.live.revision, status.label()));
        menu.add('i', "Inspect results", Action::Inspect);
        if self
            .live
            .records
            .values()
            .chain(self.live.rollback.values())
            .any(|r| matches!(r.state, State::Unknown))
        {
            menu.add('x', "Resolve unknown", Action::Unknown);
        } else if !matches!(status, Status::Running | Status::RollingBack) {
            if !valid_inputs {
                menu.title = "Invalid inputs · inspect or undo".into();
                menu.short_title = None;
            } else if can_retry {
                let label = if status == Status::Cancelled {
                    "Retry cancelled"
                } else {
                    "Retry failed"
                };
                menu.add('t', label, Action::Plan(Op::Retry(None)));
                if let Some(node) = selected {
                    menu.add(
                        's',
                        format!("Retry selected · {node}"),
                        Action::Plan(Op::Retry(Some(node))),
                    );
                }
            } else if matches!(status, Status::Failed | Status::Cancelled) {
                menu.title = "Limit reached · edit cap and run again".into();
                menu.short_title = None;
            }
            if valid_inputs && status == Status::Interrupted {
                menu.add('m', "Resume pending", Action::Plan(Op::Resume));
            }
            if let Some(step) = failed_hook {
                menu.add(
                    'x',
                    "Verify failed undo",
                    Action::ReviewOutcome(step, Check::FailedHook),
                );
            }
            if can_rollback {
                menu.add('b', "Rollback", Action::Plan(Op::Rollback));
            }
            if valid_inputs {
                menu.add('f', "Fresh run", Action::Plan(Op::Fresh));
            }
        }
        menu.add('p', "Source & run ID", Action::RunSource(details));
        self.menu(menu);
        Ok(())
    }

    pub(super) fn review(&mut self, title: &'static str, body: String, decision: Option<Decision>) {
        self.mode = Mode::Review(Review {
            title,
            body,
            command: None,
            combine: None,
            literal: false,
            decision,
            back: if matches!(self.mode, Mode::Inspect) {
                Parent::Inspector
            } else {
                Parent::Canvas
            },
        });
        self.scroll = 0;
    }

    fn check_current_path(&self, op: &Op) -> Result<()> {
        // Recovery separately guards the original source. After a rename,
        // a native output could point at the open workflow instead.
        if !matches!(op, Op::Rollback) {
            self.graph().validate()?.check_at(Some(self.doc.path()))?;
        }
        Ok(())
    }

    pub(super) fn review_plan(&mut self, op: Op) -> Result<()> {
        self.check_current_path(&op)?;
        let reviewed = self.live.inspection()?.preview(op.clone())?;
        let plan = reviewed.plan();
        let title = match &op {
            Op::Retry(None) => "Retry unfinished",
            Op::Retry(Some(_)) => "Retry selected",
            Op::Fresh => "Fresh run",
            Op::Resume => "Resume pending",
            Op::Rollback => "Rollback",
        };
        let undo = matches!(op, Op::Rollback);
        let verb = if plan.conditional.is_empty() {
            "Run"
        } else {
            "May run"
        };
        let mut body = if undo {
            format!(
                "Undo {} · {} no hook\n",
                plan.execute.len(),
                plan.uncompensated.len()
            )
        } else {
            format!("{verb} {} · {} kept\n", plan.execute.len(), plan.kept.len())
        };
        // For a small repair put both lists above the fold. Long paths or
        // large scopes must never push the repeat-effects warning off screen.
        let affected = format!("{verb} · {}", plan.execute.join(", "));
        let kept = format!("Kept · {}", plan.kept.join(", "));
        let compact = matches!(op, Op::Retry(_))
            && affected.chars().count() <= 20
            && kept.chars().count() <= 20;
        if compact {
            writeln!(body, "{affected}")?;
            if !plan.kept.is_empty() {
                writeln!(body, "{kept}")?;
            }
        }
        match &op {
            Op::Rollback => {
                if plan.retrying_undo.is_some() {
                    body.push_str("Repeats a failed undo. If its effect already happened, cancel and choose Verify failed undo.\n");
                }
                body.push_str("Ends forward retries. Failed steps may have left effects.\n")
            }
            Op::Fresh if plan.trigger.as_ref().is_some_and(|t| t.input.is_some()) => {
                body.push_str("Saved event\nRepeats all steps\nand their effects.\n");
            }
            Op::Fresh => body.push_str("New run. Repeats every step and its effects.\n"),
            Op::Resume => body.push_str("Starts pending steps using saved results.\n"),
            Op::Retry(scope) => {
                body.push_str("May repeat effects. Uses saved results.\n");
                if let Some(node) = scope {
                    writeln!(body, "From {node} and downstream")?;
                }
            }
        }
        if let Some(origin) = &plan.trigger {
            writeln!(body, "{}", origin.label())?;
            if let Some(input) = &origin.input {
                writeln!(body, "Saved event → {input}")?;
            }
        }
        if !matches!(op, Op::Rollback) && plan.on_failure == OnFailure::Rollback {
            body.push_str("Only a new failure triggers automatic rollback.\n");
        }
        if matches!(op, Op::Retry(_)) && !compact {
            writeln!(body, "{affected}")?;
        }
        for (name, steps) in [
            ("Conditional", &plan.conditional),
            (if undo { "Stop pending" } else { "Skipped" }, &plan.skipped),
            ("No hook", &plan.uncompensated),
            ("Still failed", &plan.retained_failures),
            ("Blocked", &plan.blocked),
        ] {
            if !steps.is_empty() {
                writeln!(body, "{name} · {}", steps.join(", "))?;
            }
        }
        if !compact && !plan.kept.is_empty() {
            writeln!(body, "{kept}")?;
        }
        writeln!(body, "Run {} · revision {}", plan.run_id, plan.revision)?;
        for step in &plan.execute {
            let command = &plan.commands[step];
            writeln!(body, "\n{}\n{}", command.heading(step), command.instruction)?;
        }
        if !plan.undo_if_failed.is_empty() {
            body.push_str("\nPossible undo commands for successful steps\n");
            for (step, hook) in &plan.undo_if_failed {
                writeln!(body, "\n{step}\n{hook}")?;
            }
        }
        writeln!(
            body,
            "\nWorkflow\n{}\nWorking directory\n{}",
            browser::label(&plan.source),
            browser::label(&plan.cwd)
        )?;
        self.review(title, body, Some(Decision::Execute(Box::new(reviewed))));
        Ok(())
    }

    pub(super) fn unknown_steps(&mut self) {
        let mut menu = Menu::new("Unknown outcomes");
        for (check, phase, records) in [
            (Check::Forward, "Forward", &self.live.records),
            (Check::Rollback, "Rollback", &self.live.rollback),
        ] {
            for (step, record) in records {
                if matches!(record.state, State::Unknown) {
                    menu.add(
                        ' ',
                        format!("{phase} · {step}"),
                        Action::ReviewOutcome(step.clone(), check),
                    );
                }
            }
        }
        self.menu(menu);
    }

    pub(super) fn review_outcome(&mut self, step: String, check: Check) {
        let id = &self.live.run_id;
        let revision = self.live.revision;
        let mut body = format!(
            "{step} · revision {revision}\nCheck the process and its children have stopped. Verify effects first.\n\nRun {id}\nThis records a decision without launching work.\n"
        );
        let title = match check {
            Check::Forward => {
                body.push_str(&format!("If the attempt failed, apply then type failed. If it succeeded, supply its exact output instead\nweave resolve {id} {step} --revision {revision} --output FILE"));
                "Forward unknown"
            }
            Check::Rollback => {
                body.push_str(
                    "Apply then type failed if the rollback failed, or undone if it succeeded.",
                );
                "Rollback unknown"
            }
            Check::FailedHook => {
                body.push_str("The undo command reported failure. If you verified that it completed its effect, apply then type undone. This skips that hook on the next rollback.");
                "Verify failed undo"
            }
        };
        self.review(title, body, Some(Decision::Resolve(step, check)));
    }

    pub(super) fn confirm(&mut self, view: View) -> Result<()> {
        if let Mode::Review(Review {
            decision: Some(Decision::Execute(reviewed)),
            ..
        }) = &self.mode
        {
            self.check_current_path(reviewed.action())?;
        }
        if let Mode::Review(review) = &mut self.mode {
            match review.decision.take() {
                Some(Decision::Combine(changes)) => self.apply_combine(*changes, view)?,
                Some(Decision::Delete) => self.delete_workflow()?,
                Some(Decision::RemoveTrigger(i)) => self.remove_trigger(i)?,
                Some(Decision::Execute(reviewed)) => {
                    self.escape();
                    self.live.recover(*reviewed, self.jobs)?;
                }
                Some(Decision::Resolve(step, check)) => {
                    self.mode =
                        Mode::Edit(Field::Resolve { step, check }, Input::new(String::new()));
                }
                None => (),
            }
        }
        Ok(())
    }
}

// The narrowest menu has two lines of 17 cells per item. Highlight
// differences hidden in a run of common package names. The action and the
// following inspector always carry the full ASCII occurrence ID.
fn failures(title: &str, names: Vec<&str>) -> Menu {
    let mut menu = Menu::new(title);
    menu.parent = Parent::Inspector;
    let mut sorted = names.clone();
    sorted.sort_unstable();
    for name in names {
        let mut label = name.to_owned();
        if name.len() > 34 {
            let i = sorted.binary_search(&name).unwrap();
            let difference = [
                i.checked_sub(1).and_then(|i| sorted.get(i)),
                sorted.get(i + 1),
            ]
            .into_iter()
            .flatten()
            .map(|other| {
                name.bytes()
                    .zip(other.bytes())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(0);
            if difference >= 17 {
                label = format!("{}…{}", &name[..10], &name[difference - 1..]);
            } else if sorted.len() == 1
                && let Some((_, leaf)) = name.rsplit_once('/')
            {
                label = format!("…/{leaf}");
            }
        }
        menu.add(' ', label, Action::InspectCause(name.into()));
    }
    menu
}

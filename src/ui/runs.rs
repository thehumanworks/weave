//! Run selection never changes the draft. A review is a read-only snapshot.
//! Only an explicit Apply can dispatch its operation, at that exact revision.
use super::*;
use std::fmt::Write;
use weave::{
    engine::State,
    model::OnFailure,
    recovery::{self, Action as Op, Preview, Status},
};

pub(super) struct Review {
    pub title: &'static str,
    pub body: String,
    pub decision: Option<Decision>,
}

pub(super) enum Decision {
    Execute(Op, Box<Preview>),
    Resolve(String, Check),
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Check {
    Forward,
    Rollback,
    FailedHook,
}

impl Editor {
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
                if all {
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

    pub(super) fn open_run(&mut self, id: &str) -> Result<()> {
        let saved = recovery::show(id)?;
        let status = saved.info.status;
        let details = format!(
            "Run {id}\n{} · revision {}\nWorkflow\n{}\nDirectory\n{}",
            status.label(),
            saved.info.revision,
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
        self.live.load(saved);
        let mut menu = Menu::new(format!(
            "Run · {} · r{}",
            status.label(),
            self.live.revision
        ));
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
            decision,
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
        let plan = recovery::preview(&self.live.run_id, Some(self.live.revision), &op)?;
        let title = match &op {
            Op::Retry(None) => "Retry unfinished",
            Op::Retry(Some(_)) => "Retry selected",
            Op::Fresh => "Fresh run",
            Op::Resume => "Resume pending",
            Op::Rollback => "Rollback",
        };
        let mut body = if matches!(op, Op::Rollback) {
            format!(
                "Undo {} · {} no hook\n",
                plan.execute.len(),
                plan.uncompensated.len()
            )
        } else {
            format!("Run {} · {} kept\n", plan.execute.len(), plan.kept.len())
        };
        match &op {
            Op::Rollback => {
                if plan.retrying_undo.is_some() {
                    body.push_str("Repeats a failed undo. If its effect already happened, cancel and choose Verify failed undo.\n");
                }
                body.push_str("Ends forward retries. Failed steps may have left effects.\n")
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
        if !matches!(op, Op::Rollback) && plan.on_failure == OnFailure::Rollback {
            body.push_str("Only a new failure triggers automatic rollback.\n");
        }
        for (name, steps) in [
            ("Stop pending", &plan.skipped),
            ("No hook", &plan.uncompensated),
            ("Still failed", &plan.retained_failures),
            ("Blocked", &plan.blocked),
            ("Kept", &plan.kept),
        ] {
            if !steps.is_empty() {
                writeln!(body, "{name} · {}", steps.join(", "))?;
            }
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
        self.review(title, body, Some(Decision::Execute(op, Box::new(plan))));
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
            "Check the process and its children have stopped. Verify effects first.\n\n{step}\nRun {id} · revision {revision}\n\nThis records a decision without launching work.\n"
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

    pub(super) fn confirm(&mut self) -> Result<()> {
        if let Mode::Review(review) = &self.mode {
            match &review.decision {
                Some(Decision::Delete) => self.delete_workflow()?,
                Some(Decision::Execute(op, plan)) => {
                    self.check_current_path(op)?;
                    self.live.recover(plan, op.clone(), self.jobs)?;
                    self.escape();
                }
                Some(Decision::Resolve(step, check)) => {
                    self.mode = Mode::Edit(
                        Field::Resolve {
                            step: step.clone(),
                            check: *check,
                        },
                        Input::new(String::new()),
                    );
                }
                None => (),
            }
        }
        Ok(())
    }
}

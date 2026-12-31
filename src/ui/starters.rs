//! A starter is one draft edit on a blank canvas. Keep the document and
//! its original bytes so a subsequent save still detects outside changes.
use super::*;
use weave::document::parse;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Starter {
    Report,
    AgentReview,
}

impl Starter {
    pub(super) fn description(self, width: u16) -> &'static str {
        match self {
            Self::Report if width >= 32 => "Offline · schedule and webhook",
            Self::Report => "Offline UTC+POST",
            Self::AgentReview if width >= 39 => "Run may share code and incur charges",
            Self::AgentReview if width >= 23 => "Shares diff · may cost",
            Self::AgentReview => "Shares diff · $",
        }
    }
}

impl Editor {
    pub(super) fn can_start(&self) -> bool {
        // Zero cards can still carry triggers, presets or a rollback policy.
        self.graph().nodes.is_empty()
            && !self.live.running()
            && self.graph().same_tasks_and_wiring(&Workflow::default())
    }

    pub(super) fn starters(&mut self) -> Result<()> {
        ensure!(self.can_start(), "Use a blank workflow");
        let mut menu = Menu::new("Starters · insert");
        menu.add('1', "Event report", Action::StartWith(Starter::Report));
        menu.add('2', "Agent review", Action::StartWith(Starter::AgentReview));
        self.menu(menu);
        Ok(())
    }

    pub(super) fn start_with(&mut self, starter: Starter, view: View) -> Result<()> {
        ensure!(self.can_start(), "Use a blank workflow");
        let (data, hint) = match starter {
            Starter::Report => (
                &include_bytes!("../../examples/triggers.json")[..],
                "r sample · T triggers",
            ),
            Starter::AgentReview => (
                &include_bytes!("../../examples/review.json")[..],
                "Run shares diff · $",
            ),
        };
        let mut graph = parse(data)?;
        graph.schema.clone_from(&self.graph().schema);
        layout::place_missing(&mut graph);
        self.commit(graph, 0)?;
        self.mobile_first = 0;
        if self.phone {
            self.fit(view);
        } else {
            self.frame_graph(view);
        }
        self.notice(hint);
        Ok(())
    }
}

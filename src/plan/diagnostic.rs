//! Typed locations at the compiler boundary. The terminal keeps its detailed
//! error chains. Remote callers only receive bounded, safe identifiers.
use super::{DataType, MAX_STEPS, identifier};
use std::fmt;

#[derive(Debug)]
pub enum Issue {
    ReservedInput,
    UnknownInput(String),
    UnknownSource(String),
    UnknownDefinition(String),
    InvalidLimit(String),
    PlanLimit,
    UnknownOutput(String),
    UnknownDestination(String),
    MultipleSources(String),
    Incompatible {
        source: String,
        actual: DataType,
        target: String,
        expected: DataType,
        feedback: bool,
    },
    Cycle(Vec<String>),
    Duplicate(String),
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReservedInput => write!(f, "the node name 'input' is reserved"),
            Self::UnknownSource(p) => write!(f, "unknown source for output {p}"),
            Self::UnknownDefinition(n) => write!(f, "{n} uses an unknown definition"),
            Self::InvalidLimit(n) => write!(f, "{n} max_steps must be positive"),
            Self::PlanLimit => write!(
                f,
                "expanded workflow exceeds {MAX_STEPS} steps or 8 MiB of instructions"
            ),
            Self::UnknownInput(p) => write!(f, "unknown input {p}"),
            Self::UnknownOutput(p) => write!(f, "unknown output {p}"),
            Self::UnknownDestination(p) => write!(f, "unknown destination {p}"),
            Self::MultipleSources(p) => write!(f, "multiple sources for {p}"),
            Self::Incompatible {
                source,
                actual,
                target,
                expected,
                feedback,
            } => write!(
                f,
                "incompatible {}{source} ({actual:?}) → {target} ({expected:?})",
                if *feedback { "feedback " } else { "" }
            ),
            Self::Cycle(names) => write!(f, "dependency cycle involving {}", names.join(", ")),
            Self::Duplicate(name) => write!(f, "duplicate node {name}"),
        }
    }
}

impl std::error::Error for Issue {}

impl Issue {
    /// Report only legal identifiers. A malformed endpoint can be arbitrary text.
    pub fn location(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Self::ReservedInput => (Some("input"), None),
            Self::UnknownInput(p)
            | Self::UnknownSource(p)
            | Self::UnknownOutput(p)
            | Self::UnknownDestination(p)
            | Self::MultipleSources(p)
            | Self::Incompatible { target: p, .. } => {
                let (node, port) = p.split_once('.').unwrap_or((p, ""));
                (
                    identifier(node).is_ok().then_some(node),
                    identifier(port).is_ok().then_some(port),
                )
            }
            Self::Cycle(names) => (names.first().map(String::as_str), None),
            Self::Duplicate(name) | Self::UnknownDefinition(name) | Self::InvalidLimit(name) => {
                (Some(name), None)
            }
            Self::PlanLimit => (None, None),
        }
    }
}

// Distinct from Issue so a node context cannot hide a more specific cause.
#[derive(Debug)]
pub struct NodeSite(pub String);

impl fmt::Display for NodeSite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node {}", self.0)
    }
}

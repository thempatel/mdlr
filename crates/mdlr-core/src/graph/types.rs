use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Span {
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum UnitKind {
    Function, // Standalone functions
    Method,   // Functions attached to structs (have parent)
    Struct, // Rust structs, TS/JS and Python classes, Go struct and interface types, Swift types
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    pub id: String,
    pub kind: UnitKind,
    pub file: PathBuf,
    pub span: Span,
    /// Calls as the source names them, or as unit ids where the extractor
    /// could resolve them. The graph builder matches them to units.
    pub calls: Vec<String>,
    /// Parent unit ID (for methods: the struct ID)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Cognitive complexity (SonarSource formulation) — penalizes nesting depth
    #[serde(default)]
    pub cognitive_complexity: usize,
    /// True when the unit contains a syntax error, so its metrics come from a
    /// partly recovered parse tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// True for a constructor whose only statement calls the parent class's
    /// constructor, and for a UIKit `init(coder:)` that only calls
    /// `fatalError`. Such constructors repeat from class to class but cannot
    /// be shared, so `duplication_pct` does not report them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forwards_to_super: bool,
}

/// `from` calls `to`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Graph {
    pub units: Vec<Unit>,
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_unit(&mut self, unit: Unit) {
        self.units.push(unit);
    }

    pub fn add_edge(&mut self, edge: Edge) {
        self.edges.push(edge);
    }

    pub fn merge(&mut self, other: Graph) {
        self.units.extend(other.units);
        self.edges.extend(other.edges);
    }

    pub fn clear(&mut self) {
        self.units.clear();
        self.edges.clear();
    }
}

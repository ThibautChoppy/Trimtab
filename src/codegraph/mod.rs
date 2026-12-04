use serde::{Deserialize, Serialize};

/// Langages gérés par l'indexeur AST `tree-sitter` (D007, D014).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeLanguage {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Go,
    C,
    Cpp,
    Java,
    CSharp,
}

impl CodeLanguage {
    /// Langages livrés en priorité au Lot 3a avant extension (D014).
    pub fn is_priority_v1(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::JavaScript | Self::TypeScript | Self::Python
        )
    }
}

/// Types de symboles stockés dans `code_symbols` (D007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Module,
    Struct,
    Class,
    Trait,
    Interface,
    Enum,
    Function,
    Method,
    Const,
    Type,
}

/// Types d'arêtes orientées stockées dans `code_edges` (D007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Imports,
    Calls,
    Implements,
    Extends,
    UsesType,
    Defines,
    Tests,
}

#[cfg(test)]
mod tests {
    use super::{CodeLanguage, EdgeKind, SymbolKind};

    #[test]
    fn codegraph_enums_roundtrip() {
        assert!(CodeLanguage::Rust.is_priority_v1());
        assert!(CodeLanguage::TypeScript.is_priority_v1());
        assert!(CodeLanguage::Python.is_priority_v1());
        assert!(!CodeLanguage::Go.is_priority_v1());
        assert_eq!(
            serde_json::to_string(&SymbolKind::Function).expect("ser"),
            "\"function\""
        );
        assert_eq!(
            serde_json::to_string(&EdgeKind::UsesType).expect("ser"),
            "\"uses_type\""
        );
    }
}

//! Parseur AST `tree-sitter` couvrant les 9 langages (Rust, JS, TS/TSX, Python, Go, C, C++, Java, C# — D014).
//! Conçu pour matériel contraint (D015) : traversée itérative bornée sans récursion profonde.

use std::path::Path;

use tree_sitter::{Node, Parser};

use crate::codegraph::parser_ext::{
    handle_c_cpp_node, handle_csharp_node, handle_go_node, handle_java_node,
};
use crate::codegraph::{
    CodeGraphError, CodeLanguage, EdgeKind, ExtractedEdge, ExtractedSymbol, ParsedFile, SymbolKind,
};

pub(crate) const MAX_SIGNATURE_LEN: usize = 200;
const MAX_DOC_LEN: usize = 400;

/// Analyse un fichier source et extrait ses symboles et arêtes structurelles.
pub fn parse_source(
    rel_path: &str,
    source: &str,
    language: CodeLanguage,
) -> Result<ParsedFile, CodeGraphError> {
    let mut parser = Parser::new();
    let ts_lang = select_language(rel_path, language)?;
    parser
        .set_language(&ts_lang)
        .map_err(|e| CodeGraphError::Parse {
            language: language.as_str(),
            reason: e.to_string(),
        })?;

    let tree = parser
        .parse(source, None)
        .ok_or_else(|| CodeGraphError::Parse {
            language: language.as_str(),
            reason: "arbre syntaxique vide".to_string(),
        })?;

    let module_qname = module_name_from_path(rel_path);
    let mut out = ParsedFile::default();
    let total_lines = source.lines().count().max(1);

    // Nœud racine représentant le module/fichier pour rattacher les imports et définitions.
    out.symbols.push(ExtractedSymbol {
        kind: SymbolKind::Module,
        name: module_qname.clone(),
        qualified_name: module_qname.clone(),
        signature: format!("module {rel_path}"),
        visibility: "public".to_string(),
        start_line: 1,
        end_line: total_lines,
        doc_comment: None,
        is_test: is_test_path(rel_path),
    });

    let bytes = source.as_bytes();
    let ctx = WalkContext {
        bytes,
        language,
        module_qname: &module_qname,
    };
    walk_iterative(tree.root_node(), &ctx, &mut out);

    Ok(out)
}

fn select_language(
    rel_path: &str,
    language: CodeLanguage,
) -> Result<tree_sitter::Language, CodeGraphError> {
    match language {
        CodeLanguage::Rust => Ok(tree_sitter_rust::LANGUAGE.into()),
        CodeLanguage::JavaScript => Ok(tree_sitter_javascript::LANGUAGE.into()),
        CodeLanguage::TypeScript => {
            let is_tsx = Path::new(rel_path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("tsx"));
            if is_tsx {
                Ok(tree_sitter_typescript::LANGUAGE_TSX.into())
            } else {
                Ok(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            }
        }
        CodeLanguage::Python => Ok(tree_sitter_python::LANGUAGE.into()),
        CodeLanguage::Go => Ok(tree_sitter_go::LANGUAGE.into()),
        CodeLanguage::C => Ok(tree_sitter_c::LANGUAGE.into()),
        CodeLanguage::Cpp => Ok(tree_sitter_cpp::LANGUAGE.into()),
        CodeLanguage::Java => Ok(tree_sitter_java::LANGUAGE.into()),
        CodeLanguage::CSharp => Ok(tree_sitter_c_sharp::LANGUAGE.into()),
    }
}

struct WalkContext<'a> {
    bytes: &'a [u8],
    language: CodeLanguage,
    module_qname: &'a str,
}

/// Traversée itérative avec pile explicite `(node, container_qname)` pour éviter tout stack overflow.
fn walk_iterative(root: Node<'_>, ctx: &WalkContext<'_>, out: &mut ParsedFile) {
    let mut stack: Vec<(Node<'_>, String)> = vec![(root, ctx.module_qname.to_string())];

    while let Some((node, scope)) = stack.pop() {
        let next_scope = match ctx.language {
            CodeLanguage::Rust => handle_rust_node(node, &scope, ctx.bytes, out),
            CodeLanguage::JavaScript | CodeLanguage::TypeScript => {
                handle_js_ts_node(node, &scope, ctx.bytes, out)
            }
            CodeLanguage::Python => handle_python_node(node, &scope, ctx.bytes, out),
            CodeLanguage::Go => handle_go_node(node, &scope, ctx.bytes, out),
            CodeLanguage::C | CodeLanguage::Cpp => handle_c_cpp_node(node, &scope, ctx.bytes, out),
            CodeLanguage::Java => handle_java_node(node, &scope, ctx.bytes, out),
            CodeLanguage::CSharp => handle_csharp_node(node, &scope, ctx.bytes, out),
        };

        let child_scope = next_scope.unwrap_or(scope);
        let child_count = node.child_count();
        for idx in (0..child_count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push((child, child_scope.clone()));
            }
        }
    }
}

fn handle_rust_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "use_declaration" => {
            let raw = node_text(node, bytes)
                .trim_start_matches("pub ")
                .trim_start_matches("use ")
                .trim_end_matches(';')
                .trim();
            if !raw.is_empty() {
                out.edges.push(ExtractedEdge {
                    src_qualified_name: scope.to_string(),
                    dst_target: truncate_str(raw, MAX_SIGNATURE_LEN),
                    kind: EdgeKind::Imports,
                    line: node.start_position().row + 1,
                });
            }
            None
        }
        "struct_item" | "enum_item" | "trait_item" | "type_item" | "const_item" | "mod_item" => {
            let kind = match node.kind() {
                "struct_item" => SymbolKind::Struct,
                "enum_item" => SymbolKind::Enum,
                "trait_item" => SymbolKind::Trait,
                "type_item" => SymbolKind::Type,
                "const_item" => SymbolKind::Const,
                _ => SymbolKind::Module,
            };
            let name = field_text(node, "name", bytes)?;
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind,
                    name,
                    qualified_name: qname.clone(),
                    is_test: false,
                },
                out,
            );
            out.edges.push(ExtractedEdge {
                src_qualified_name: scope.to_string(),
                dst_target: qname.clone(),
                kind: EdgeKind::Defines,
                line: node.start_position().row + 1,
            });
            Some(qname)
        }
        "impl_item" => {
            let ty = field_text(node, "type", bytes)?;
            let ty_clean = simplify_type_name(&ty);
            let qname = format!("{scope}::{ty_clean}");
            if let Some(trait_name) = field_text(node, "trait", bytes) {
                out.edges.push(ExtractedEdge {
                    src_qualified_name: qname.clone(),
                    dst_target: simplify_type_name(&trait_name),
                    kind: EdgeKind::Implements,
                    line: node.start_position().row + 1,
                });
            }
            Some(qname)
        }
        "function_item" => {
            let name = field_text(node, "name", bytes)?;
            let is_method = scope.contains("::") && has_self_param(node, bytes);
            let kind = if is_method {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = has_rust_test_attr(node, bytes) || name.starts_with("test_");
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind,
                    name,
                    qualified_name: qname.clone(),
                    is_test,
                },
                out,
            );
            Some(qname)
        }
        "call_expression" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let target = extract_call_target(func_node, bytes);
                if !target.is_empty() {
                    let edge_kind = if is_test_scope(scope, out) {
                        EdgeKind::Tests
                    } else {
                        EdgeKind::Calls
                    };
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: target,
                        kind: edge_kind,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        _ => None,
    }
}

fn handle_js_ts_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "import_statement" => {
            if let Some(src) = field_text(node, "source", bytes) {
                let clean = src.trim_matches(&['"', '\''][..]);
                if !clean.is_empty() {
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: clean.to_string(),
                        kind: EdgeKind::Imports,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        "class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration" => {
            let kind = match node.kind() {
                "class_declaration" => SymbolKind::Class,
                "interface_declaration" => SymbolKind::Interface,
                "enum_declaration" => SymbolKind::Enum,
                _ => SymbolKind::Type,
            };
            let name = field_text(node, "name", bytes)?;
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind,
                    name,
                    qualified_name: qname.clone(),
                    is_test: false,
                },
                out,
            );
            extract_js_ts_heritage(node, &qname, bytes, out);
            Some(qname)
        }
        "function_declaration" | "method_definition" => {
            let name = field_text(node, "name", bytes)?;
            let kind = if node.kind() == "method_definition" {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = name.starts_with("test") || name.starts_with("spec");
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind,
                    name,
                    qualified_name: qname.clone(),
                    is_test,
                },
                out,
            );
            Some(qname)
        }
        "call_expression" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let target = extract_call_target(func_node, bytes);
                if !target.is_empty() {
                    let edge_kind = if is_test_scope(scope, out) {
                        EdgeKind::Tests
                    } else {
                        EdgeKind::Calls
                    };
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: target,
                        kind: edge_kind,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        _ => None,
    }
}

fn handle_python_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "import_statement" | "import_from_statement" => {
            let raw = node_text(node, bytes)
                .trim_start_matches("from ")
                .trim_start_matches("import ")
                .trim();
            if !raw.is_empty() {
                out.edges.push(ExtractedEdge {
                    src_qualified_name: scope.to_string(),
                    dst_target: truncate_str(raw, MAX_SIGNATURE_LEN),
                    kind: EdgeKind::Imports,
                    line: node.start_position().row + 1,
                });
            }
            None
        }
        "class_definition" => {
            let name = field_text(node, "name", bytes)?;
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind: SymbolKind::Class,
                    name,
                    qualified_name: qname.clone(),
                    is_test: false,
                },
                out,
            );
            if let Some(supers) = node.child_by_field_name("superclasses") {
                for idx in 0..supers.named_child_count() {
                    if let Some(base) = supers.named_child(idx) {
                        let base_name = simplify_type_name(node_text(base, bytes));
                        if !base_name.is_empty() {
                            out.edges.push(ExtractedEdge {
                                src_qualified_name: qname.clone(),
                                dst_target: base_name,
                                kind: EdgeKind::Extends,
                                line: node.start_position().row + 1,
                            });
                        }
                    }
                }
            }
            Some(qname)
        }
        "function_definition" => {
            let name = field_text(node, "name", bytes)?;
            let kind = if scope.contains("::") {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = name.starts_with("test_");
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind,
                    name,
                    qualified_name: qname.clone(),
                    is_test,
                },
                out,
            );
            Some(qname)
        }
        "call" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                let target = extract_call_target(func_node, bytes);
                if !target.is_empty() {
                    let edge_kind = if is_test_scope(scope, out) {
                        EdgeKind::Tests
                    } else {
                        EdgeKind::Calls
                    };
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: target,
                        kind: edge_kind,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_js_ts_heritage(node: Node<'_>, qname: &str, bytes: &[u8], out: &mut ParsedFile) {
    for idx in 0..node.named_child_count() {
        let Some(child) = node.named_child(idx) else {
            continue;
        };
        if child.kind() == "class_heritage" {
            let text = node_text(child, bytes);
            if let Some(rest) = text.split("extends").nth(1) {
                if let Some(base) = rest.split("implements").next() {
                    let clean = simplify_type_name(base);
                    if !clean.is_empty() {
                        out.edges.push(ExtractedEdge {
                            src_qualified_name: qname.to_string(),
                            dst_target: clean,
                            kind: EdgeKind::Extends,
                            line: child.start_position().row + 1,
                        });
                    }
                }
            }
            if let Some(rest) = text.split("implements").nth(1) {
                for iface in rest.split(',') {
                    let clean = simplify_type_name(iface);
                    if !clean.is_empty() {
                        out.edges.push(ExtractedEdge {
                            src_qualified_name: qname.to_string(),
                            dst_target: clean,
                            kind: EdgeKind::Implements,
                            line: child.start_position().row + 1,
                        });
                    }
                }
            }
        }
    }
}

pub(crate) struct SymbolDraft {
    pub(crate) kind: SymbolKind,
    pub(crate) name: String,
    pub(crate) qualified_name: String,
    pub(crate) is_test: bool,
}

pub(crate) fn push_symbol(node: Node<'_>, bytes: &[u8], draft: SymbolDraft, out: &mut ParsedFile) {
    let raw_text = node_text(node, bytes);
    let first_line = raw_text.lines().next().unwrap_or("").trim();
    let signature = truncate_str(first_line, MAX_SIGNATURE_LEN);
    let visibility = if first_line.starts_with("pub") || first_line.starts_with("export") {
        "public".to_string()
    } else if draft.name.starts_with('_') {
        "private".to_string()
    } else {
        "internal".to_string()
    };
    let doc_comment = preceding_doc_comment(node, bytes);

    out.symbols.push(ExtractedSymbol {
        kind: draft.kind,
        name: draft.name,
        qualified_name: draft.qualified_name,
        signature,
        visibility,
        start_line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        doc_comment,
        is_test: draft.is_test,
    });
}

fn preceding_doc_comment(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        let kind = sib.kind();
        if kind.contains("attribute") || kind == "decorator" {
            prev = sib.prev_sibling();
            continue;
        }
        if kind.contains("comment") {
            let text = node_text(sib, bytes).trim();
            if !text.is_empty() {
                return Some(truncate_str(text, MAX_DOC_LEN));
            }
        }
        break;
    }
    None
}

fn has_rust_test_attr(node: Node<'_>, bytes: &[u8]) -> bool {
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            let text = node_text(sib, bytes);
            if text.contains("test") {
                return true;
            }
            prev = sib.prev_sibling();
            continue;
        }
        break;
    }
    false
}

fn has_self_param(node: Node<'_>, bytes: &[u8]) -> bool {
    node.child_by_field_name("parameters")
        .is_some_and(|p| node_text(p, bytes).contains("self"))
}

pub(crate) fn is_test_scope(scope: &str, out: &ParsedFile) -> bool {
    out.symbols
        .iter()
        .rev()
        .find(|s| s.qualified_name == scope)
        .is_some_and(|s| s.is_test)
}

fn is_test_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.contains("_test.")
        || lower.contains(".test.")
        || lower.contains(".spec.")
}

pub(crate) fn extract_call_target(func_node: Node<'_>, bytes: &[u8]) -> String {
    let raw = node_text(func_node, bytes).trim();
    // Conserve le dernier identifiant significatif (ex. `engine.create_task` -> `create_task`)
    let last_segment = raw
        .rsplit(['.', ':', '>'])
        .find(|seg| !seg.trim().is_empty())
        .unwrap_or(raw);
    let clean: String = last_segment
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    clean
}

pub(crate) fn simplify_type_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_generics = trimmed.split('<').next().unwrap_or(trimmed).trim();
    without_generics
        .rsplit("::")
        .next()
        .unwrap_or(without_generics)
        .trim()
        .to_string()
}

fn module_name_from_path(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    let without_ext = Path::new(&normalized)
        .with_extension("")
        .to_string_lossy()
        .replace('/', "::");
    if without_ext.is_empty() {
        normalized
    } else {
        without_ext
    }
}

pub(crate) fn field_text(node: Node<'_>, field: &str, bytes: &[u8]) -> Option<String> {
    node.child_by_field_name(field)
        .map(|n| node_text(n, bytes).trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn node_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

pub(crate) fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::codegraph::{CodeLanguage, EdgeKind, SymbolKind};

    use super::parse_source;

    #[test]
    fn parses_rust_symbols_calls_implements_and_tests() {
        let src = r#"
use crate::storage::Database;

/// Moteur principal
pub struct Engine;
pub trait Runner { fn run(&self); }

impl Runner for Engine {
    fn run(&self) {
        helper();
    }
}

pub fn helper() {}

#[test]
fn verifies_helper() {
    helper();
}
"#;
        let parsed = parse_source("src/engine.rs", src, CodeLanguage::Rust).expect("parse rust");
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.kind == SymbolKind::Struct && s.name == "Engine"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.kind == SymbolKind::Function && s.name == "verifies_helper" && s.is_test));
        assert!(parsed
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Implements && e.dst_target == "Runner"));
        assert!(parsed
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "helper"));
        assert!(parsed
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Tests && e.dst_target == "helper"));
    }

    #[test]
    fn parses_typescript_javascript_and_python() {
        let ts = r#"
import { Base } from "./base";
export class Service extends Base implements Disposable {
    execute() { compute(); }
}
export function compute() { return 1; }
"#;
        let parsed_ts =
            parse_source("src/service.ts", ts, CodeLanguage::TypeScript).expect("parse ts");
        assert!(parsed_ts
            .symbols
            .iter()
            .any(|s| s.kind == SymbolKind::Class && s.name == "Service"));
        assert!(parsed_ts
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Extends && e.dst_target == "Base"));
        assert!(parsed_ts
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Implements && e.dst_target == "Disposable"));
        assert!(parsed_ts
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Calls && e.dst_target == "compute"));

        let py = r#"
import os
class Worker(BaseWorker):
    def process(self):
        return helper_fn()
def test_process():
    helper_fn()
"#;
        let parsed_py = parse_source("pkg/worker.py", py, CodeLanguage::Python).expect("parse py");
        assert!(parsed_py
            .symbols
            .iter()
            .any(|s| s.kind == SymbolKind::Class && s.name == "Worker"));
        assert!(parsed_py
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Extends && e.dst_target == "BaseWorker"));
        assert!(parsed_py
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Tests && e.dst_target == "helper_fn"));
    }
}

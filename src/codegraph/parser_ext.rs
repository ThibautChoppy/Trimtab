//! Extracteurs AST `tree-sitter` complémentaires (D014) : Go, C, C++, Java et C#.
//! Conçus pour matériel contraint (D015) : appelés par la traversée itérative sans récursion profonde.

use tree_sitter::Node;

use crate::codegraph::parser::{
    extract_call_target, field_text, is_test_scope, node_text, push_symbol, simplify_type_name,
    truncate_str, SymbolDraft, MAX_SIGNATURE_LEN,
};
use crate::codegraph::{EdgeKind, ExtractedEdge, ParsedFile, SymbolKind};

pub(crate) fn handle_go_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "import_spec" => {
            if let Some(path) = field_text(node, "path", bytes) {
                let clean = path.trim_matches(&['"', '`'][..]);
                if !clean.is_empty() {
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: truncate_str(clean, MAX_SIGNATURE_LEN),
                        kind: EdgeKind::Imports,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        "type_spec" => {
            let name = field_text(node, "name", bytes)?;
            let kind = match node.child_by_field_name("type").map(|n| n.kind()) {
                Some("struct_type") => SymbolKind::Struct,
                Some("interface_type") => SymbolKind::Interface,
                _ => SymbolKind::Type,
            };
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
        "function_declaration" | "method_declaration" => {
            let name = field_text(node, "name", bytes)?;
            let kind = if node.kind() == "method_declaration" {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = name.starts_with("Test") || name.starts_with("Benchmark");
            let qname = if let Some(recv) = go_receiver_type(node, bytes) {
                format!("{scope}::{recv}::{name}")
            } else {
                format!("{scope}::{name}")
            };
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
                push_call_edge(func_node, node, scope, bytes, out);
            }
            None
        }
        _ => None,
    }
}

fn go_receiver_type(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let recv = node.child_by_field_name("receiver")?;
    let raw = node_text(recv, bytes);
    let cleaned = raw.trim_matches(&['(', ')'][..]).trim();
    let ty = cleaned.split_whitespace().last()?;
    let stripped = ty.trim_start_matches('*');
    if stripped.is_empty() {
        None
    } else {
        Some(simplify_type_name(stripped))
    }
}

pub(crate) fn handle_c_cpp_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "preproc_include" => {
            if let Some(path) = field_text(node, "path", bytes) {
                let clean = path.trim_matches(&['"', '<', '>'][..]);
                if !clean.is_empty() {
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: scope.to_string(),
                        dst_target: truncate_str(clean, MAX_SIGNATURE_LEN),
                        kind: EdgeKind::Imports,
                        line: node.start_position().row + 1,
                    });
                }
            }
            None
        }
        "namespace_definition" => {
            let name = field_text(node, "name", bytes)?;
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind: SymbolKind::Module,
                    name,
                    qualified_name: qname.clone(),
                    is_test: false,
                },
                out,
            );
            Some(qname)
        }
        "struct_specifier" | "class_specifier" | "enum_specifier" => {
            // Ne retient que les définitions dotées d'un corps (`body`) et d'un nom.
            node.child_by_field_name("body")?;
            let name = field_text(node, "name", bytes)?;
            let kind = match node.kind() {
                "class_specifier" => SymbolKind::Class,
                "enum_specifier" => SymbolKind::Enum,
                _ => SymbolKind::Struct,
            };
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
            extract_cpp_base_classes(node, &qname, bytes, out);
            Some(qname)
        }
        "function_definition" => {
            let decl = node.child_by_field_name("declarator")?;
            let name = extract_c_declarator_name(decl, bytes)?;
            let is_method = matches!(
                node.parent().map(|p| p.kind()),
                Some("field_declaration_list" | "class_specifier" | "struct_specifier")
            );
            let kind = if is_method {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let is_test = name.starts_with("test_") || name.starts_with("Test");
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
                push_call_edge(func_node, node, scope, bytes, out);
            }
            None
        }
        _ => None,
    }
}

fn extract_c_declarator_name(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut current = node;
    for _ in 0..8 {
        match current.kind() {
            "identifier" | "field_identifier" | "destructor_name" => {
                let text = node_text(current, bytes).trim();
                if !text.is_empty() {
                    return Some(text.to_string());
                }
                return None;
            }
            "qualified_identifier" => {
                let raw = node_text(current, bytes).trim();
                let last = raw.rsplit("::").next().unwrap_or(raw).trim();
                if !last.is_empty() {
                    return Some(last.to_string());
                }
                return None;
            }
            _ => {
                if let Some(inner) = current.child_by_field_name("declarator") {
                    current = inner;
                } else {
                    break;
                }
            }
        }
    }
    None
}

fn extract_cpp_base_classes(node: Node<'_>, qname: &str, bytes: &[u8], out: &mut ParsedFile) {
    for idx in 0..node.named_child_count() {
        let Some(child) = node.named_child(idx) else {
            continue;
        };
        if child.kind() == "base_class_clause" {
            let text = node_text(child, bytes).trim_start_matches(':');
            for entry in text.split(',') {
                let candidate = entry
                    .split_whitespace()
                    .rfind(|w| !matches!(*w, "public" | "private" | "protected" | "virtual"))
                    .unwrap_or("");
                let clean = simplify_type_name(candidate);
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
    }
}

pub(crate) fn handle_java_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "import_declaration" => {
            let raw = node_text(node, bytes)
                .trim_start_matches("import ")
                .trim_start_matches("static ")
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
        "class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration" => {
            let kind = match node.kind() {
                "interface_declaration" => SymbolKind::Interface,
                "enum_declaration" => SymbolKind::Enum,
                _ => SymbolKind::Class,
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
            extract_java_heritage(node, &qname, bytes, out);
            Some(qname)
        }
        "method_declaration" | "constructor_declaration" => {
            let name = field_text(node, "name", bytes)?;
            let is_test = has_java_test_annotation(node, bytes) || name.starts_with("test");
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind: SymbolKind::Method,
                    name,
                    qualified_name: qname.clone(),
                    is_test,
                },
                out,
            );
            Some(qname)
        }
        "method_invocation" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                push_call_edge(name_node, node, scope, bytes, out);
            }
            None
        }
        _ => None,
    }
}

fn extract_java_heritage(node: Node<'_>, qname: &str, bytes: &[u8], out: &mut ParsedFile) {
    if let Some(superclass) = node.child_by_field_name("superclass") {
        let raw = node_text(superclass, bytes)
            .trim_start_matches("extends")
            .trim();
        let clean = simplify_type_name(raw);
        if !clean.is_empty() {
            out.edges.push(ExtractedEdge {
                src_qualified_name: qname.to_string(),
                dst_target: clean,
                kind: EdgeKind::Extends,
                line: superclass.start_position().row + 1,
            });
        }
    }
    if let Some(ifaces) = node.child_by_field_name("interfaces") {
        let raw = node_text(ifaces, bytes)
            .trim_start_matches("implements")
            .trim_start_matches("extends")
            .trim();
        for entry in raw.split(',') {
            let clean = simplify_type_name(entry);
            if !clean.is_empty() {
                out.edges.push(ExtractedEdge {
                    src_qualified_name: qname.to_string(),
                    dst_target: clean,
                    kind: EdgeKind::Implements,
                    line: ifaces.start_position().row + 1,
                });
            }
        }
    }
}

fn has_java_test_annotation(node: Node<'_>, bytes: &[u8]) -> bool {
    for idx in 0..node.named_child_count() {
        let Some(child) = node.named_child(idx) else {
            continue;
        };
        if child.kind() == "modifiers" && node_text(child, bytes).contains("@Test") {
            return true;
        }
    }
    false
}

pub(crate) fn handle_csharp_node(
    node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) -> Option<String> {
    match node.kind() {
        "using_directive" => {
            let raw = node_text(node, bytes)
                .trim_start_matches("global ")
                .trim_start_matches("using ")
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
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            let name = field_text(node, "name", bytes)?;
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind: SymbolKind::Module,
                    name,
                    qualified_name: qname.clone(),
                    is_test: false,
                },
                out,
            );
            Some(qname)
        }
        "class_declaration"
        | "interface_declaration"
        | "struct_declaration"
        | "enum_declaration"
        | "record_declaration" => {
            let kind = match node.kind() {
                "interface_declaration" => SymbolKind::Interface,
                "struct_declaration" => SymbolKind::Struct,
                "enum_declaration" => SymbolKind::Enum,
                _ => SymbolKind::Class,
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
            extract_csharp_base_list(node, &qname, bytes, out);
            Some(qname)
        }
        "method_declaration" => {
            let name = field_text(node, "name", bytes)?;
            let is_test = has_csharp_test_attribute(node, bytes) || name.starts_with("Test");
            let qname = format!("{scope}::{name}");
            push_symbol(
                node,
                bytes,
                SymbolDraft {
                    kind: SymbolKind::Method,
                    name,
                    qualified_name: qname.clone(),
                    is_test,
                },
                out,
            );
            Some(qname)
        }
        "invocation_expression" => {
            if let Some(func_node) = node.child_by_field_name("function") {
                push_call_edge(func_node, node, scope, bytes, out);
            }
            None
        }
        _ => None,
    }
}

fn extract_csharp_base_list(node: Node<'_>, qname: &str, bytes: &[u8], out: &mut ParsedFile) {
    for idx in 0..node.named_child_count() {
        let Some(child) = node.named_child(idx) else {
            continue;
        };
        if child.kind() == "base_list" {
            let raw = node_text(child, bytes).trim_start_matches(':');
            for entry in raw.split(',') {
                let clean = simplify_type_name(entry);
                if !clean.is_empty() {
                    let kind = if clean.starts_with('I')
                        && clean.chars().nth(1).is_some_and(|c| c.is_ascii_uppercase())
                    {
                        EdgeKind::Implements
                    } else {
                        EdgeKind::Extends
                    };
                    out.edges.push(ExtractedEdge {
                        src_qualified_name: qname.to_string(),
                        dst_target: clean,
                        kind,
                        line: child.start_position().row + 1,
                    });
                }
            }
        }
    }
}

fn has_csharp_test_attribute(node: Node<'_>, bytes: &[u8]) -> bool {
    for idx in 0..node.named_child_count() {
        let Some(child) = node.named_child(idx) else {
            continue;
        };
        if child.kind() == "attribute_list" {
            let text = node_text(child, bytes);
            if text.contains("Fact")
                || text.contains("Theory")
                || text.contains("Test")
                || text.contains("TestMethod")
            {
                return true;
            }
        }
    }
    false
}

fn push_call_edge(
    target_node: Node<'_>,
    call_node: Node<'_>,
    scope: &str,
    bytes: &[u8],
    out: &mut ParsedFile,
) {
    let target = extract_call_target(target_node, bytes);
    if target.is_empty() {
        return;
    }
    let edge_kind = if is_test_scope(scope, out) {
        EdgeKind::Tests
    } else {
        EdgeKind::Calls
    };
    out.edges.push(ExtractedEdge {
        src_qualified_name: scope.to_string(),
        dst_target: target,
        kind: edge_kind,
        line: call_node.start_position().row + 1,
    });
}

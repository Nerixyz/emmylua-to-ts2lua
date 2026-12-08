use std::fmt::Write;

use crate::ir::{
    TsDecl, TsEnum, TsEnumValue, TsField, TsFile, TsFunction, TsGenericParam, TsInterface,
    TsMethod, TsModule, TsModuleExportItem, TsNamespace, TsObjectKey, TsParam, TsType, TsTypeAlias,
    TsVar,
};

#[must_use]
pub fn emit_ts_file(ts_file: &TsFile) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "/** @noSelfInFile */");

    for decl in &ts_file.global_decls {
        let _ = writeln!(out);
        emit_decl(&mut out, decl, 0, true, None);
    }

    for ns in ts_file.namespaces.values() {
        let _ = writeln!(out);
        emit_namespace(&mut out, ns, 0, true, "");
    }

    for module in &ts_file.modules {
        let _ = writeln!(out);
        emit_module(&mut out, module);
    }

    out
}

fn emit_namespace(
    out: &mut String,
    ns: &TsNamespace,
    indent: usize,
    is_top_level: bool,
    parent_path: &str,
) {
    let pad = "    ".repeat(indent);
    let prefix = if is_top_level { "declare " } else { "" };
    let current_path = if parent_path.is_empty() {
        ns.name.clone()
    } else {
        format!("{parent_path}.{}", ns.name)
    };
    let _ = writeln!(out, "{pad}{prefix}namespace {} {{", ns.name);

    for (idx, decl) in ns.decls.iter().enumerate() {
        if idx > 0 {
            let _ = writeln!(out);
        }
        emit_decl(out, decl, indent + 1, false, Some(&current_path));
    }

    for nested in ns.nested.values() {
        if !ns.decls.is_empty() {
            let _ = writeln!(out);
        }
        emit_namespace(out, nested, indent + 1, false, &current_path);
    }

    let _ = writeln!(out, "{pad}}}");
}

fn emit_module(out: &mut String, module: &TsModule) {
    let _ = writeln!(out, "/** @noResolution */");
    let _ = writeln!(out, "declare module {:?} {{", module.name);

    if module.needs_dummy_class {
        let _ = writeln!(out, "    class _Dummy {{}}");
        let _ = writeln!(out);
    }

    for decl in &module.decls {
        emit_decl(out, decl, 1, false, None);
        let _ = writeln!(out);
    }

    if !module.exports.is_empty() {
        let _ = writeln!(out, "    let exports: {{");
        for item in &module.exports {
            match item {
                TsModuleExportItem::Typeof { name } => {
                    let _ = writeln!(out, "        {name}: typeof {name};");
                }
                TsModuleExportItem::Typed { name, ty } => {
                    let key = format_member_name(name);
                    let _ = writeln!(out, "        {key}: {};", render_type(ty, None));
                }
            }
        }
        let _ = writeln!(out, "    }};");
        let _ = writeln!(out, "    export = exports;");
    }

    let _ = writeln!(out, "}}");
}

fn emit_decl(
    out: &mut String,
    decl: &TsDecl,
    indent: usize,
    is_top_level: bool,
    current_ns: Option<&str>,
) {
    let pad = "    ".repeat(indent);
    let declare_prefix = if is_top_level { "declare " } else { "" };

    match decl {
        TsDecl::Interface(iface) => emit_interface(out, iface, indent, is_top_level, current_ns),
        TsDecl::Enum(enm) => emit_enum(out, enm, indent, is_top_level),
        TsDecl::TypeAlias(alias) => emit_type_alias(out, alias, indent, is_top_level, current_ns),
        TsDecl::Function(func) => emit_function(out, func, &pad, declare_prefix, current_ns),
        TsDecl::Var(var) => emit_var(out, var, &pad, declare_prefix, current_ns),
    }
}

fn emit_interface(
    out: &mut String,
    iface: &TsInterface,
    indent: usize,
    is_top_level: bool,
    current_ns: Option<&str>,
) {
    let pad = "    ".repeat(indent);
    let inner_pad = "    ".repeat(indent + 1);
    let prefix = if is_top_level { "declare " } else { "" };
    let generics = render_generic_params(&iface.generics, current_ns);

    let extends = if iface.extends.is_empty() {
        String::new()
    } else {
        let bases: Vec<String> = iface
            .extends
            .iter()
            .map(|b| render_type(b, current_ns))
            .collect();
        format!(" extends {}", bases.join(", "))
    };

    let _ = writeln!(
        out,
        "{pad}{prefix}interface {}{generics}{extends} {{",
        iface.name
    );

    for field in &iface.fields {
        emit_field(out, field, &inner_pad, current_ns);
    }

    for method in &iface.methods {
        emit_method(out, method, &inner_pad, current_ns);
    }

    let _ = writeln!(out, "{pad}}}");
}

fn emit_field(out: &mut String, field: &TsField, pad: &str, current_ns: Option<&str>) {
    let ro = if field.readonly { "readonly " } else { "" };
    let opt = if field.optional { "?" } else { "" };
    let ty = render_type(&field.ty, current_ns);
    let key = format_member_name(&field.name);
    let _ = writeln!(out, "{pad}{ro}{key}{opt}: {ty};");
}

fn emit_method(out: &mut String, method: &TsMethod, pad: &str, current_ns: Option<&str>) {
    let generics = render_generic_params(&method.generics, current_ns);
    let params = render_params(&method.params, current_ns);
    let ret = render_type(&method.return_type, current_ns);
    let key = format_member_name(&method.name);
    let _ = writeln!(out, "{pad}{key}{generics}({params}): {ret};");
}

fn emit_enum(out: &mut String, enm: &TsEnum, indent: usize, is_top_level: bool) {
    let pad = "    ".repeat(indent);
    let inner_pad = "    ".repeat(indent + 1);
    let prefix = if is_top_level { "declare " } else { "" };

    let _ = writeln!(out, "{pad}{prefix}enum {} {{", enm.name);
    for member in &enm.members {
        let key = if is_valid_ts_ident(&member.name) {
            member.name.clone()
        } else {
            format!("{:?}", member.name)
        };
        match &member.value {
            Some(TsEnumValue::Number(n)) => {
                let _ = writeln!(out, "{inner_pad}{key} = {n},");
            }
            Some(TsEnumValue::String(s)) => {
                let _ = writeln!(out, "{inner_pad}{key} = {s:?},");
            }
            None => {
                let _ = writeln!(out, "{inner_pad}{key},");
            }
        }
    }
    let _ = writeln!(out, "{pad}}}");
}

fn emit_type_alias(
    out: &mut String,
    alias: &TsTypeAlias,
    indent: usize,
    is_top_level: bool,
    current_ns: Option<&str>,
) {
    let pad = "    ".repeat(indent);
    let prefix = if is_top_level { "declare " } else { "" };
    let generics = render_generic_params(&alias.generics, current_ns);
    let ty = render_type(&alias.ty, current_ns);
    let _ = writeln!(out, "{pad}{prefix}type {}{generics} = {ty};", alias.name);
}

fn emit_function(
    out: &mut String,
    func: &TsFunction,
    pad: &str,
    declare_prefix: &str,
    current_ns: Option<&str>,
) {
    let generics = render_generic_params(&func.generics, current_ns);
    let params = render_params(&func.params, current_ns);
    let ret = render_type(&func.return_type, current_ns);
    let _ = writeln!(
        out,
        "{pad}{declare_prefix}function {}{generics}({params}): {ret};",
        func.name
    );
}

fn emit_var(
    out: &mut String,
    var: &TsVar,
    pad: &str,
    declare_prefix: &str,
    current_ns: Option<&str>,
) {
    let ty = render_type(&var.ty, current_ns);
    let _ = writeln!(out, "{pad}{declare_prefix}var {}: {ty};", var.name);
}

fn render_generic_params(params: &[TsGenericParam], current_ns: Option<&str>) -> String {
    if params.is_empty() {
        return String::new();
    }
    let rendered: Vec<String> = params
        .iter()
        .map(|p| {
            let mut s = p.name.clone();
            if let Some(c) = &p.constraint {
                s.push_str(" extends ");
                s.push_str(&render_type(c, current_ns));
            }
            if let Some(d) = &p.default {
                s.push_str(" = ");
                s.push_str(&render_type(d, current_ns));
            }
            s
        })
        .collect();
    format!("<{}>", rendered.join(", "))
}

fn render_params(params: &[TsParam], current_ns: Option<&str>) -> String {
    params
        .iter()
        .map(|p| {
            let ty = render_type(&p.ty, current_ns);
            if p.is_rest {
                format!("...{}: {ty}", p.name)
            } else if p.optional {
                format!("{}?: {ty}", p.name)
            } else {
                format!("{}: {ty}", p.name)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[must_use]
pub fn render_type(ty: &TsType, current_ns: Option<&str>) -> String {
    match ty {
        TsType::Keyword(k) => (*k).to_owned(),
        TsType::Named {
            full_name,
            type_args,
        } => {
            let name = qualify_for_ns(full_name, current_ns);
            if type_args.is_empty() {
                name
            } else {
                let args: Vec<String> = type_args
                    .iter()
                    .map(|a| render_type(a, current_ns))
                    .collect();
                format!("{name}<{}>", args.join(", "))
            }
        }
        TsType::StringLiteral(s) => format!("{s:?}"),
        TsType::NumberLiteral(n) => n.clone(),
        TsType::BooleanLiteral(b) => b.to_string(),
        TsType::Array(inner) => {
            let rendered = render_type(inner, current_ns);
            if needs_parens_in_array(inner) {
                format!("({rendered})[]")
            } else {
                format!("{rendered}[]")
            }
        }
        TsType::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(|e| render_type(e, current_ns)).collect();
            format!("[{}]", parts.join(", "))
        }
        TsType::Union(parts) => parts
            .iter()
            .map(|p| {
                let rendered = render_type(p, current_ns);
                if matches!(p, TsType::Function { .. } | TsType::Intersection(_)) {
                    format!("({rendered})")
                } else {
                    rendered
                }
            })
            .collect::<Vec<_>>()
            .join(" | "),
        TsType::Intersection(parts) => parts
            .iter()
            .map(|p| {
                let rendered = render_type(p, current_ns);
                if matches!(p, TsType::Union(_) | TsType::Function { .. }) {
                    format!("({rendered})")
                } else {
                    rendered
                }
            })
            .collect::<Vec<_>>()
            .join(" & "),
        TsType::Function {
            generics,
            params,
            return_type,
        } => {
            let g = render_generic_params(generics, current_ns);
            let p = render_params(params, current_ns);
            let r = render_type(return_type, current_ns);
            format!("{g}({p}) => {r}")
        }
        TsType::Object {
            fields,
            index_signatures,
        } => {
            if fields.is_empty() && index_signatures.is_empty() {
                // A completely empty interface would be equivalent to `any`.
                return "Record<never, unknown>".to_string();
            }
            let mut entries = Vec::new();
            for f in fields {
                let key = match &f.key {
                    TsObjectKey::Ident(id) => {
                        if is_valid_ts_ident(id) {
                            id.clone()
                        } else {
                            format!("{id:?}")
                        }
                    }
                    TsObjectKey::String(s) => format!("{s:?}"),
                    TsObjectKey::Number(n) => format!("[{n}]"),
                };
                let ro = if f.readonly { "readonly " } else { "" };
                let opt = if f.optional { "?" } else { "" };
                let v = render_type(&f.ty, current_ns);
                entries.push(format!("{ro}{key}{opt}: {v}"));
            }
            for (k, v) in index_signatures {
                entries.push(format!(
                    "[key: {}]: {}",
                    render_type(k, current_ns),
                    render_type(v, current_ns)
                ));
            }
            format!("{{ {} }}", entries.join("; "))
        }
        TsType::Record(k, v) => format!(
            "Record<{}, {}>",
            render_type(k, current_ns),
            render_type(v, current_ns)
        ),
    }
}

fn qualify_for_ns(full_name: &str, current_ns: Option<&str>) -> String {
    if let Some(ns) = current_ns {
        let prefix = format!("{ns}.");
        if let Some(rest) = full_name.strip_prefix(&prefix) {
            return rest.to_string();
        }
    }
    full_name.to_string()
}

fn needs_parens_in_array(inner: &TsType) -> bool {
    matches!(
        inner,
        TsType::Union(_) | TsType::Intersection(_) | TsType::Function { .. }
    )
}

fn format_member_name(name: &str) -> String {
    if is_valid_ts_ident(name) || (name.starts_with('[') && name.ends_with(']')) {
        name.to_string()
    } else {
        format!("{name:?}")
    }
}

#[must_use]
pub fn is_ts_reserved_keyword(name: &str) -> bool {
    matches!(
        name,
        "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
    )
}

fn is_valid_ts_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::ir::{TsEnumMember, TsObjectField};

    #[test]
    fn renders_array_union_and_object_types() {
        let union_arr = TsType::Array(Box::new(TsType::Union(vec![
            TsType::Keyword("string"),
            TsType::Keyword("number"),
        ])));
        assert_eq!(render_type(&union_arr, None), "(string | number)[]");

        let obj = TsType::Object {
            fields: vec![
                TsObjectField {
                    key: TsObjectKey::Ident("allow_comments".to_string()),
                    optional: true,
                    readonly: false,
                    ty: TsType::Keyword("boolean"),
                },
                TsObjectField {
                    key: TsObjectKey::Ident("kebab-case".to_string()),
                    optional: false,
                    readonly: true,
                    ty: TsType::Keyword("string"),
                },
            ],
            index_signatures: vec![],
        };
        assert_eq!(
            render_type(&obj, None),
            "{ allow_comments?: boolean; readonly \"kebab-case\": string }"
        );
    }

    #[test]
    fn emits_namespace_module_and_enum() {
        let mut ts_file = TsFile::default();
        ts_file.global_decls.push(TsDecl::TypeAlias(TsTypeAlias {
            name: "QSize".to_string(),
            generics: vec![],
            ty: TsType::Tuple(vec![TsType::Keyword("number"), TsType::Keyword("number")]),
        }));

        let ns = TsNamespace {
            name: "c2".to_string(),
            decls: vec![
                TsDecl::Enum(TsEnum {
                    name: "LogLevel".to_string(),
                    members: vec![
                        TsEnumMember {
                            name: "Debug".to_string(),
                            value: None,
                        },
                        TsEnumMember {
                            name: "Info".to_string(),
                            value: Some(TsEnumValue::Number(1)),
                        },
                    ],
                }),
                TsDecl::Interface(TsInterface {
                    name: "Channel".to_string(),
                    generics: vec![],
                    extends: vec![],
                    fields: vec![],
                    methods: vec![TsMethod {
                        name: "is_valid".to_string(),
                        generics: vec![],
                        params: vec![],
                        return_type: TsType::Keyword("boolean"),
                    }],
                }),
            ],
            nested: BTreeMap::default(),
        };
        ts_file.namespaces.insert("c2".to_string(), ns);

        ts_file.modules.push(TsModule {
            name: "chatterino.json".to_string(),
            needs_dummy_class: true,
            decls: vec![],
            exports: vec![TsModuleExportItem::Typed {
                name: "null".to_string(),
                ty: TsType::Named {
                    full_name: "_Dummy".to_string(),
                    type_args: vec![],
                },
            }],
        });

        let out = emit_ts_file(&ts_file);
        assert!(out.starts_with("/** @noSelfInFile */\n"));
        assert!(out.contains("declare type QSize = [number, number];"));
        assert!(out.contains("declare namespace c2 {"));
        assert!(out.contains("    enum LogLevel {\n        Debug,\n        Info = 1,\n    }"));
        assert!(out.contains("/** @noResolution */\ndeclare module \"chatterino.json\" {"));
        assert!(out.contains("    class _Dummy {}"));
        assert!(out.contains("        null: _Dummy;\n    };\n    export = exports;"));
    }
}

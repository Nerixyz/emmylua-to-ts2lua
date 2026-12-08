use std::collections::HashSet;

use emmylua_code_analysis::{
    LuaFunctionType, LuaMemberKey, LuaObjectType, LuaTupleType, LuaType, LuaTypeDeclId,
    SemanticDatabase, SemanticId, SemanticModel, Signature, VariadicType,
};
use emmylua_parser::{
    LuaAstNode, LuaDocTagParam, LuaDocTagType, LuaDocType, LuaLiteralToken, LuaSyntaxId,
};

use crate::ir::{TsGenericParam, TsObjectField, TsObjectKey, TsParam, TsType};

pub struct TypeConverter<'a> {
    pub db: &'a SemanticDatabase,
    /// Optional type name used to resolve `LuaType::SelfInfer`
    pub self_type: Option<String>,
    /// Tracks active type aliases or refs to guard against recursion
    visiting: HashSet<String>,
}

impl<'a> TypeConverter<'a> {
    #[must_use]
    pub fn new(db: &'a SemanticDatabase) -> Self {
        Self {
            db,
            self_type: None,
            visiting: HashSet::new(),
        }
    }

    #[must_use]
    pub fn with_self_type(mut self, self_type: Option<String>) -> Self {
        self.self_type = self_type;
        self
    }

    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn convert(&mut self, ty: &LuaType) -> TsType {
        match ty {
            LuaType::Unknown => TsType::Keyword("unknown"),
            LuaType::Nil => TsType::Keyword("null"),
            LuaType::Never => TsType::Keyword("never"),
            LuaType::Boolean => TsType::Keyword("boolean"),
            LuaType::String => TsType::Keyword("string"),
            LuaType::Integer | LuaType::Number => TsType::Keyword("number"),
            LuaType::Table => TsType::Record(
                Box::new(TsType::Keyword("any")),
                Box::new(TsType::Keyword("any")),
            ),
            LuaType::Userdata => TsType::Named {
                full_name: "_Dummy".to_string(),
                type_args: Vec::new(),
            },
            LuaType::Function => TsType::Function {
                generics: Vec::new(),
                params: vec![TsParam {
                    name: "args".to_string(),
                    optional: false,
                    is_rest: true,
                    ty: TsType::Array(Box::new(TsType::Keyword("any"))),
                }],
                return_type: Box::new(TsType::Keyword("any")),
            },
            LuaType::Any | LuaType::Thread | LuaType::Io | LuaType::Global => {
                TsType::Keyword("any")
            }
            LuaType::SelfInfer => match &self.self_type {
                Some(name) => TsType::Named {
                    full_name: name.clone(),
                    type_args: Vec::new(),
                },
                None => TsType::Keyword("this"),
            },
            LuaType::BooleanConst(b) | LuaType::DocBooleanConst(b) => TsType::BooleanLiteral(*b),
            LuaType::StringConst(s) | LuaType::DocStringConst(s) => {
                TsType::StringLiteral(s.to_string())
            }
            LuaType::IntegerConst(i) | LuaType::DocIntegerConst(i) => {
                TsType::NumberLiteral(i.to_string())
            }
            LuaType::FloatConst(f) => TsType::NumberLiteral(format_float(*f)),
            LuaType::Language(s) => {
                if s.as_str() == "lightuserdata" {
                    TsType::Named {
                        full_name: "_Dummy".to_string(),
                        type_args: Vec::new(),
                    }
                } else {
                    TsType::Keyword("any")
                }
            }
            LuaType::Ref(id) | LuaType::Def(id) => self.convert_named_ref(id, Vec::new()),
            LuaType::Generic(generic) => {
                let type_args = generic
                    .get_params()
                    .iter()
                    .map(|p| self.convert(p))
                    .collect();
                self.convert_named_ref(&generic.get_base_type_id(), type_args)
            }
            LuaType::Array(arr) => TsType::Array(Box::new(self.convert(arr.get_base()))),
            LuaType::Tuple(tuple) => self.convert_tuple(tuple),
            LuaType::TableGeneric(params) => {
                let k = params
                    .first()
                    .map_or(TsType::Keyword("any"), |t| self.convert(t));
                let v = params
                    .get(1)
                    .map_or(TsType::Keyword("any"), |t| self.convert(t));
                TsType::Record(Box::new(k), Box::new(v))
            }
            LuaType::Object(obj) => self.convert_object(obj),
            LuaType::DocFunction(func) => {
                self.convert_doc_function(func, None, !func.is_colon_define())
            }
            LuaType::Union(union) => {
                let parts: Vec<TsType> = union.into_vec().iter().map(|t| self.convert(t)).collect();
                simplify_union(parts)
            }
            LuaType::MultiLineUnion(union) => {
                let parts: Vec<TsType> = union.iter().map(|t| self.convert(t)).collect();
                simplify_union(parts)
            }
            LuaType::Intersection(inter) => {
                let parts: Vec<TsType> =
                    inter.get_types().iter().map(|t| self.convert(t)).collect();
                TsType::Intersection(parts)
            }
            LuaType::TplRef(tpl) => TsType::Named {
                full_name: tpl.get_name().to_string(),
                type_args: Vec::new(),
            },
            LuaType::StrTplRef(tpl) => {
                if tpl.get_prefix().is_empty() && tpl.get_suffix().is_empty() {
                    TsType::Named {
                        full_name: tpl.get_name().to_string(),
                        type_args: Vec::new(),
                    }
                } else {
                    TsType::Keyword("string")
                }
            }
            LuaType::Variadic(var) => self.convert_variadic_return(var),
            LuaType::Instance(inst) => self.convert(inst.get_base()),
            LuaType::Signature(sig_id) => {
                let model = SemanticModel::new(self.db, sig_id.get_file_id());
                if let Some(facts) = model.file_facts()
                    && let Some(sig) = facts
                        .signatures
                        .iter()
                        .find(|s| s.closure_syntax.get_range().start() == sig_id.get_position())
                {
                    return self.convert_signature_as_fn_type(&model, sig);
                }
                TsType::Function {
                    generics: Vec::new(),
                    params: Vec::new(),
                    return_type: Box::new(TsType::Keyword("void")),
                }
            }
            LuaType::TypeGuard(_) => {
                unimplemented!()
            }
            LuaType::TableConst(table) => {
                let owner = SemanticId::member(table.file_id, table.value);
                let model = SemanticModel::new(self.db, table.file_id);
                let members = model.members_of_owner(&owner);
                let facts = model.file_facts();
                let mut fields = Vec::new();
                for m_ref in &members {
                    if let Some(member_ty) = model.type_of_member(&m_ref.id) {
                        let member = facts.and_then(|f| f.member_by_id(&m_ref.id));
                        let key = match member.map(|m| &m.key) {
                            Some(LuaMemberKey::Name(n)) => TsObjectKey::Ident(n.to_string()),
                            Some(LuaMemberKey::Integer(i)) => TsObjectKey::Number(*i),
                            Some(LuaMemberKey::None) => continue,
                            None => TsObjectKey::Ident(m_ref.name.to_string()),
                        };
                        let (ty, optional) = split_nullable_type(&self.convert(&member_ty));
                        fields.push(TsObjectField {
                            key,
                            optional: optional || member.is_some_and(|m| m.is_nullable),
                            readonly: member.is_some_and(|m| m.readonly),
                            ty,
                        });
                    }
                }
                if fields.is_empty() {
                    TsType::Record(
                        Box::new(TsType::Keyword("any")),
                        Box::new(TsType::Keyword("any")),
                    )
                } else {
                    TsType::Object {
                        fields,
                        index_signatures: Vec::new(),
                    }
                }
            }
            LuaType::Namespace(_)
            | LuaType::Call(_)
            | LuaType::ModuleRef(_)
            | LuaType::Conditional(_)
            | LuaType::Mapped(_) => TsType::Keyword("any"),
        }
    }

    fn convert_named_ref(&mut self, id: &LuaTypeDeclId, type_args: Vec<TsType>) -> TsType {
        let name = id.get_name();
        if name == "lightuserdata" {
            return TsType::Named {
                full_name: "_Dummy".to_string(),
                type_args: Vec::new(),
            };
        }
        // Built-in stdlib / special Lua type names that don't exist in TS directly
        match name {
            "table" => {
                let mut args = type_args.into_iter();
                let (k, v) = match (args.next(), args.next()) {
                    (Some(k), Some(v)) => (k, v),
                    (Some(v), None) => (TsType::Keyword("any"), v),
                    (None, _) => (TsType::Keyword("any"), TsType::Keyword("any")),
                };
                return TsType::Record(Box::new(k), Box::new(v));
            }
            "any" => return TsType::Keyword("any"),
            "boolean" => return TsType::Keyword("boolean"),
            "never" => return TsType::Keyword("never"),
            "nil" => return TsType::Keyword("null"),
            "integer" | "number" => return TsType::Keyword("number"),
            "object" => return TsType::Keyword("object"),
            "string" => return TsType::Keyword("string"),
            "unknown" => return TsType::Keyword("unknown"),
            "void" => return TsType::Keyword("void"),
            _ => {}
        }

        let _ = self.visiting.insert(name.to_string());
        let res = TsType::Named {
            full_name: name.to_string(),
            type_args,
        };
        self.visiting.remove(name);
        res
    }

    fn convert_tuple(&mut self, tuple: &LuaTupleType) -> TsType {
        let elems = tuple.get_types().iter().map(|t| self.convert(t)).collect();
        TsType::Tuple(elems)
    }

    fn convert_object(&mut self, obj: &LuaObjectType) -> TsType {
        let mut fields = Vec::new();
        let mut sorted: Vec<_> = obj.get_fields().iter().collect();
        sorted.sort_by(|(a, _), (b, _)| format!("{a:?}").cmp(&format!("{b:?}")));

        for (key, val_ty) in sorted {
            let ts_key = match key {
                LuaMemberKey::Name(name) => TsObjectKey::Ident(name.to_string()),
                LuaMemberKey::Integer(i) => TsObjectKey::Number(*i),
                LuaMemberKey::None => continue,
            };
            let converted = self.convert(val_ty);
            let (ty, is_nullable) = split_nullable_type(&converted);
            fields.push(TsObjectField {
                key: ts_key,
                optional: is_nullable,
                readonly: false,
                ty,
            });
        }

        let index_signatures = obj
            .get_index_access()
            .iter()
            .map(|(k, v)| (self.convert(k), self.convert(v)))
            .collect();

        TsType::Object {
            fields,
            index_signatures,
        }
    }

    pub fn convert_doc_function(
        &mut self,
        func: &LuaFunctionType,
        override_generics: Option<&[TsGenericParam]>,
        prepend_this_void: bool,
    ) -> TsType {
        let generics = match override_generics {
            Some(g) => g.to_vec(),
            None => func
                .get_generic_params()
                .iter()
                .map(|g| TsGenericParam {
                    name: g.get_name().to_string(),
                    constraint: g.get_constraint().map(|c| self.convert(c)),
                    default: g.get_default_type().map(|d| self.convert(d)),
                })
                .collect(),
        };

        let mut params = Vec::new();
        if prepend_this_void {
            params.push(TsParam {
                name: "this".to_string(),
                optional: false,
                is_rest: false,
                ty: TsType::Keyword("void"),
            });
        }

        let raw_params = func.get_params();
        for (idx, (name, opt_ty)) in raw_params.iter().enumerate() {
            if func.is_colon_define() && idx == 0 && name == "self" {
                continue;
            }
            let is_vararg = name == "...";
            if is_vararg {
                let elem_ty = self.convert_vararg_element_type(opt_ty.as_ref());
                params.push(TsParam {
                    name: "args".to_string(),
                    optional: false,
                    is_rest: true,
                    ty: TsType::Array(Box::new(elem_ty)),
                });
            } else {
                let raw_ty = opt_ty
                    .as_ref()
                    .map_or(TsType::Keyword("any"), |t| self.convert(t));
                let (ty, is_nullable) = split_nullable_type(&raw_ty);
                params.push(TsParam {
                    name: sanitize_param_name(name),
                    optional: is_nullable,
                    is_rest: false,
                    ty,
                });
            }
        }

        let return_type = self.convert_return_type(func.get_ret());
        TsType::Function {
            generics,
            params,
            return_type: Box::new(return_type),
        }
    }

    pub fn convert_signature_as_fn_type(
        &mut self,
        model: &SemanticModel,
        sig: &Signature,
    ) -> TsType {
        let (params, return_type, generics) = self.extract_signature_parts(model, sig, false);
        TsType::Function {
            generics,
            params,
            return_type: Box::new(return_type),
        }
    }

    pub fn extract_signature_parts(
        &mut self,
        model: &SemanticModel,
        sig: &Signature,
        prepend_this_void: bool,
    ) -> (Vec<TsParam>, TsType, Vec<TsGenericParam>) {
        let docs = sig.docs.as_deref();
        let file_id = sig.file_id;
        let doc_generics = docs.map_or(&[][..], |d| d.generic_params.as_slice());

        let generics: Vec<TsGenericParam> = doc_generics
            .iter()
            .map(|g| TsGenericParam {
                name: g.name.to_string(),
                constraint: g.constraint.map(|syntax| {
                    let lua_ty = model.project_doc_type(file_id, syntax, doc_generics);
                    self.convert(&lua_ty)
                }),
                default: None,
            })
            .collect();

        let mut params = Vec::new();
        if prepend_this_void {
            params.push(TsParam {
                name: "this".to_string(),
                optional: false,
                is_rest: false,
                ty: TsType::Keyword("void"),
            });
        }

        for (idx, param_name) in sig.param_names.iter().enumerate() {
            if sig.is_method && idx == 0 && param_name == "self" {
                continue;
            }
            let is_vararg = param_name == "...";
            let param_doc = docs.and_then(|d| {
                d.param_types
                    .iter()
                    .find(|(name, _)| name == param_name)
                    .map(|(_, syn)| *syn)
            });
            let is_nullable_tag =
                docs.is_some_and(|d| d.nullable_params.iter().any(|n| n == param_name));

            let lua_ty = if let Some(syntax) = param_doc {
                model.project_doc_type(file_id, syntax, doc_generics)
            } else {
                model
                    .param_type(sig.closure_syntax, idx)
                    .unwrap_or(LuaType::Any)
            };

            if is_vararg {
                let elem_ty = self.convert_vararg_element_type(Some(&lua_ty));
                params.push(TsParam {
                    name: "args".to_string(),
                    optional: false,
                    is_rest: true,
                    ty: TsType::Array(Box::new(elem_ty)),
                });
            } else {
                let converted = self.convert(&lua_ty);
                // Check if the doc annotation literally wrote `| nil` vs `?`
                let explicit_nil_union =
                    param_doc.is_some_and(|syn| has_explicit_nil_in_doc_type(model, file_id, syn));

                let (ty, has_null) = if is_nullable_tag && !explicit_nil_union {
                    (strip_null_from_type(&converted), true)
                } else {
                    (converted, false)
                };

                params.push(TsParam {
                    name: sanitize_param_name(param_name),
                    optional: is_nullable_tag || has_null,
                    is_rest: false,
                    ty,
                });
            }
        }

        let return_type = if let Some(docs) = docs {
            if docs.returns.is_empty() {
                TsType::Keyword("void")
            } else if docs.returns.len() == 1 {
                let ret_lua = model.project_doc_type(file_id, docs.returns[0], doc_generics);
                self.convert_return_type(&ret_lua)
            } else {
                let ret_tys: Vec<TsType> = docs
                    .returns
                    .iter()
                    .map(|syn| {
                        let lua_ty = model.project_doc_type(file_id, *syn, doc_generics);
                        self.convert(&lua_ty)
                    })
                    .collect();
                TsType::Named {
                    full_name: "LuaMultiReturn".to_string(),
                    type_args: vec![TsType::Tuple(ret_tys)],
                }
            }
        } else if let Some(ret_lua) = model.return_type(sig.closure_syntax) {
            self.convert_return_type(&ret_lua)
        } else {
            TsType::Keyword("void")
        };

        (params, return_type, generics)
    }

    fn convert_vararg_element_type(&mut self, opt_ty: Option<&LuaType>) -> TsType {
        match opt_ty {
            None | Some(LuaType::Unknown) => TsType::Keyword("any"),
            Some(LuaType::Variadic(var)) => match var.as_ref() {
                VariadicType::Base(inner) | VariadicType::Repeat(inner) => self.convert(inner),
                VariadicType::Multi(elems) => {
                    if elems.is_empty() {
                        TsType::Keyword("any")
                    } else {
                        let parts = elems.iter().map(|t| self.convert(t)).collect();
                        simplify_union(parts)
                    }
                }
            },
            Some(LuaType::Array(arr)) => self.convert(arr.get_base()),
            Some(other) => self.convert(other),
        }
    }

    pub fn convert_return_type(&mut self, ret: &LuaType) -> TsType {
        match ret {
            LuaType::Nil | LuaType::Unknown | LuaType::Never => TsType::Keyword("void"),
            LuaType::Variadic(var) => self.convert_variadic_return(var),
            other => self.convert(other),
        }
    }

    fn convert_variadic_return(&mut self, var: &VariadicType) -> TsType {
        match var {
            VariadicType::Multi(types) => {
                if types.is_empty() {
                    TsType::Keyword("void")
                } else if types.len() == 1 {
                    self.convert_return_type(&types[0])
                } else {
                    let elems = types.iter().map(|t| self.convert(t)).collect();
                    TsType::Named {
                        full_name: "LuaMultiReturn".to_string(),
                        type_args: vec![TsType::Tuple(elems)],
                    }
                }
            }
            VariadicType::Base(inner) | VariadicType::Repeat(inner) => TsType::Named {
                full_name: "LuaMultiReturn".to_string(),
                type_args: vec![TsType::Array(Box::new(self.convert(inner)))],
            },
        }
    }
}

/// Checks whether a `LuaDocTagField` is written as `---@field name? Type` vs `---@field name Type | nil`
pub fn is_field_tag_optional(
    model: &SemanticModel,
    file_id: emmylua_code_analysis::FileId,
    value_syntax: LuaSyntaxId,
) -> bool {
    let Some(tree) = model.syntax_tree_of(file_id) else {
        return false;
    };
    let Some(node) = value_syntax.to_node_from_root(&tree.get_red_root()) else {
        return false;
    };
    node.ancestors()
        .find_map(emmylua_parser::LuaDocTagField::cast)
        .is_some_and(|tag| tag.is_nullable())
}

/// Inspects a `---@type`, `---@field`, or `---@param` type syntax node to see if `nil` was explicitly included in the type itself.
#[must_use]
pub fn has_explicit_nil_in_doc_type(
    model: &SemanticModel,
    file_id: emmylua_code_analysis::FileId,
    syntax: LuaSyntaxId,
) -> bool {
    let Some(tree) = model.syntax_tree_of(file_id) else {
        return false;
    };
    let Some(node) = syntax.to_node_from_root(&tree.get_red_root()) else {
        return false;
    };
    let _ = (
        LuaDocTagParam::cast(node.clone()),
        LuaDocTagType::cast(node.clone()),
    );
    if let Some(doc_ty) = LuaDocType::cast(node) {
        doc_type_has_explicit_nil(&doc_ty)
    } else {
        false
    }
}

fn doc_type_has_explicit_nil(doc_ty: &LuaDocType) -> bool {
    match doc_ty {
        LuaDocType::Literal(lit) => matches!(lit.get_literal(), Some(LuaLiteralToken::Nil(_))),
        LuaDocType::Name(name) => name.get_name_text().is_some_and(|t| t == "nil"),
        LuaDocType::Nullable(_) => true,
        LuaDocType::Union(u) => u.get_types().any(|t| doc_type_has_explicit_nil(&t)),
        LuaDocType::MultiLineUnion(u) => u
            .get_fields()
            .any(|f| f.get_type().is_some_and(|t| doc_type_has_explicit_nil(&t))),
        _ => false,
    }
}

/// Returns the type and whether it is nullable.
#[must_use]
#[expect(clippy::missing_panics_doc, reason = ".expect with checked size")]
pub fn split_nullable_type(ty: &TsType) -> (TsType, bool) {
    match ty {
        TsType::Union(parts) => {
            let has_null = parts.iter().any(|p| matches!(p, TsType::Keyword("null")));
            if !has_null {
                return (ty.clone(), false);
            }
            let remaining: Vec<TsType> = parts
                .iter()
                .filter(|p| !matches!(p, TsType::Keyword("null")))
                .cloned()
                .collect();
            let non_null = match remaining.len() {
                0 => TsType::Keyword("null"),
                1 => remaining.into_iter().next().expect("checked"),
                _ => TsType::Union(remaining),
            };
            (non_null, true)
        }
        _ => (ty.clone(), false),
    }
}

#[must_use]
pub fn strip_null_from_type(ty: &TsType) -> TsType {
    split_nullable_type(ty).0
}

#[must_use]
#[expect(clippy::missing_panics_doc, reason = ".expect with checked size")]
pub fn simplify_union(parts: Vec<TsType>) -> TsType {
    let mut flat = Vec::new();
    for p in parts {
        match p {
            TsType::Union(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    let mut deduped = Vec::new();
    let mut has_null = false;
    for p in flat {
        if matches!(p, TsType::Keyword("null")) {
            has_null = true;
            continue;
        }
        if !deduped.contains(&p) {
            deduped.push(p);
        }
    }
    if has_null {
        deduped.push(TsType::Keyword("null"));
    }
    match deduped.len() {
        0 => TsType::Keyword("never"),
        1 => deduped.into_iter().next().expect("checked"),
        _ => TsType::Union(deduped),
    }
}

#[must_use]
pub fn sanitize_param_name(name: &str) -> String {
    match name {
        "function" => "func".to_string(),
        "var" => "var_".to_string(),
        "let" => "let_".to_string(),
        "const" => "const_".to_string(),
        "class" => "cls".to_string(),
        "interface" => "iface".to_string(),
        "type" => "typ".to_string(),
        "default" => "default_".to_string(),
        "in" => "in_".to_string(),
        "for" => "for_".to_string(),
        "if" => "if_".to_string(),
        "else" => "else_".to_string(),
        "return" => "ret".to_string(),
        "new" => "new_".to_string(),
        "export" => "export_".to_string(),
        "import" => "import_".to_string(),
        "switch" => "switch_".to_string(),
        "case" => "case_".to_string(),
        "break" => "break_".to_string(),
        "continue" => "continue_".to_string(),
        "delete" => "delete_".to_string(),
        "typeof" => "typeof_".to_string(),
        "void" => "void_".to_string(),
        "this" => "this_".to_string(),
        "super" => "super_".to_string(),
        "extends" => "extends_".to_string(),
        "implements" => "implements_".to_string(),
        "enum" => "enum_".to_string(),
        "null" => "null_".to_string(),
        "true" => "true_".to_string(),
        "false" => "false_".to_string(),
        _ => name.to_string(),
    }
}

fn format_float(v: f64) -> String {
    let s = v.to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emmylua_code_analysis::{LuaArrayType, LuaTupleStatus};

    #[test]
    fn converts_primitives_and_special_types() {
        let db = SemanticDatabase::new();
        let mut conv = TypeConverter::new(&db);

        assert_eq!(conv.convert(&LuaType::Integer), TsType::Keyword("number"));
        assert_eq!(conv.convert(&LuaType::Number), TsType::Keyword("number"));
        assert_eq!(conv.convert(&LuaType::String), TsType::Keyword("string"));
        assert_eq!(conv.convert(&LuaType::Boolean), TsType::Keyword("boolean"));
        assert_eq!(conv.convert(&LuaType::Nil), TsType::Keyword("null"));
        assert_eq!(conv.convert(&LuaType::Any), TsType::Keyword("any"));
        assert_eq!(conv.convert(&LuaType::Unknown), TsType::Keyword("unknown"));
        assert_eq!(conv.convert(&LuaType::Never), TsType::Keyword("never"));
        assert_eq!(
            conv.convert(&LuaType::Language(
                smol_str::SmolStr::new("lightuserdata").into()
            )),
            TsType::Named {
                full_name: "_Dummy".to_string(),
                type_args: Vec::new(),
            }
        );
    }

    #[test]
    fn converts_arrays_tuples_and_unions() {
        let db = SemanticDatabase::new();
        let mut conv = TypeConverter::new(&db);

        let arr = LuaType::Array(LuaArrayType::from_base_type(LuaType::String).into());
        assert_eq!(
            conv.convert(&arr),
            TsType::Array(Box::new(TsType::Keyword("string")))
        );

        let tup = LuaType::Tuple(
            LuaTupleType::new(
                vec![LuaType::Integer, LuaType::Number],
                LuaTupleStatus::DocResolve,
            )
            .into(),
        );
        assert_eq!(
            conv.convert(&tup),
            TsType::Tuple(vec![TsType::Keyword("number"), TsType::Keyword("number")])
        );

        let union = LuaType::from_vec(vec![LuaType::Nil, LuaType::Integer, LuaType::Number]);
        assert_eq!(
            conv.convert(&union),
            TsType::Union(vec![TsType::Keyword("number"), TsType::Keyword("null")])
        );
    }

    #[test]
    fn converts_variadic_return_and_vararg_element() {
        let db = SemanticDatabase::new();
        let mut conv = TypeConverter::new(&db);

        let multi =
            LuaType::Variadic(VariadicType::Multi(vec![LuaType::Integer, LuaType::String]).into());
        assert_eq!(
            conv.convert_return_type(&multi),
            TsType::Named {
                full_name: "LuaMultiReturn".to_string(),
                type_args: vec![TsType::Tuple(vec![
                    TsType::Keyword("number"),
                    TsType::Keyword("string"),
                ])],
            }
        );

        let var_str = LuaType::Variadic(VariadicType::Base(LuaType::String).into());
        assert_eq!(
            conv.convert_vararg_element_type(Some(&var_str)),
            TsType::Keyword("string")
        );
    }

    #[test]
    fn resolves_self_infer() {
        let db = SemanticDatabase::new();
        let mut conv = TypeConverter::new(&db).with_self_type(Some("c2.Channel".to_string()));
        assert_eq!(
            conv.convert(&LuaType::SelfInfer),
            TsType::Named {
                full_name: "c2.Channel".to_string(),
                type_args: Vec::new(),
            }
        );
    }
}

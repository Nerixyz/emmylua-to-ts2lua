use std::collections::{BTreeMap, HashMap, HashSet};

use emmylua_code_analysis::{
    Decl, DeclKind, EmmyLuaAnalysis, FileId, LuaMemberKey, LuaType, Member, MemberSource,
    ModuleExport, SemanticDatabase, SemanticId, SemanticModel, Signature, TypeDef, TypeDefKind,
};
use emmylua_parser::{
    LuaAstNode, LuaDocTagMeta, LuaExpr, LuaLiteralExpr, LuaLiteralToken, LuaSyntaxId, LuaTableExpr,
    LuaTableField, VisibilityKind,
};

use crate::ir::{
    TsDecl, TsEnum, TsEnumMember, TsEnumValue, TsField, TsFile, TsFunction, TsGenericParam,
    TsInterface, TsMethod, TsModule, TsModuleExportItem, TsNamespace, TsType, TsTypeAlias, TsVar,
};
use crate::types::{
    TypeConverter, has_explicit_nil_in_doc_type, is_field_tag_optional, strip_null_from_type,
};

pub fn extract_ts_file(analysis: &EmmyLuaAnalysis) -> TsFile {
    let db = &analysis.db;
    let mut file_ids = db.file_ids();
    file_ids.sort();

    let mut main_file_ids: HashSet<FileId> = db.main_workspace_file_ids().into_iter().collect();
    if db.main_root().is_none() {
        main_file_ids.extend(file_ids.iter().copied());
    }
    main_file_ids.retain(|id| !db.is_std_file(*id));

    let mut ts_file = TsFile::default();

    // Collect workspace declarations across all main workspace files.
    let mut type_defs_by_name: BTreeMap<String, Vec<TypeDef>> = BTreeMap::new();
    let mut member_sources: HashMap<SemanticId, Vec<(FileId, Member)>> = HashMap::new();
    let mut signature_sources: HashMap<LuaSyntaxId, (FileId, Signature)> = HashMap::new();
    let mut global_decls: Vec<(FileId, Decl)> = Vec::new();
    let mut decls_by_owner_syntax: HashMap<LuaSyntaxId, Vec<(FileId, Decl)>> = HashMap::new();
    let mut meta_modules: Vec<(FileId, String, ModuleExport)> = Vec::new();

    for &file_id in &file_ids {
        if !main_file_ids.contains(&file_id) {
            continue;
        }
        let model = SemanticModel::new(db, file_id);
        let Some(facts) = model.file_facts() else {
            continue;
        };

        let meta_name = extract_meta_module_name(&model, file_id);
        let is_named_module = meta_name
            .as_deref()
            .is_some_and(|n| n != "_" && n != "no-require")
            && !matches!(facts.module_export, ModuleExport::None);

        for member in &facts.members {
            member_sources
                .entry(member.owner.clone())
                .or_default()
                .push((file_id, member.clone()));
        }

        for sig in &facts.signatures {
            signature_sources.insert(sig.closure_syntax, (file_id, sig.clone()));
        }

        if is_named_module {
            if let Some(mod_name) = meta_name {
                meta_modules.push((file_id, mod_name, facts.module_export.clone()));
            }
            // Named modules keep their declarations scoped to `declare module "..."`
            // unless they explicitly define global types.
            for def in &facts.type_defs {
                type_defs_by_name
                    .entry(def.full_name.to_string())
                    .or_default()
                    .push(def.clone());
            }
            continue;
        }

        for def in &facts.type_defs {
            type_defs_by_name
                .entry(def.full_name.to_string())
                .or_default()
                .push(def.clone());
        }

        for decl in &facts.decls {
            if let Some(owner_syntax) = decl.owner_syntax {
                decls_by_owner_syntax
                    .entry(owner_syntax)
                    .or_default()
                    .push((file_id, decl.clone()));
            }
            if matches!(decl.kind, DeclKind::Global) {
                global_decls.push((file_id, decl.clone()));
            }
        }
    }

    // Track type full names so global table declarations backing a class/enum/namespace aren't duplicated as vars.
    let type_names: HashSet<String> = type_defs_by_name.keys().cloned().collect();

    // Also identify namespace-root globals (e.g. `c2` for `c2.Channel`, `c2.log`, ...).
    let mut namespace_roots: HashSet<String> = HashSet::new();
    for name in &type_names {
        if let Some((ns, _)) = name.split_once('.') {
            namespace_roots.insert(ns.to_string());
        }
    }
    for (_, decl) in &global_decls {
        if member_sources.contains_key(&SemanticId::name(decl.name.clone())) {
            // If members live on `decl.name` and it is not itself a typed global var (like `c2`), treat as namespace if not a class
            if !type_names.contains(decl.name.as_str()) {
                let model = SemanticModel::new(db, decl.file_id);
                let decl_ty = model.type_of_decl(&decl.id).unwrap_or(LuaType::Unknown);
                if matches!(
                    decl_ty,
                    LuaType::TableConst(_) | LuaType::Table | LuaType::Unknown
                ) {
                    namespace_roots.insert(decl.name.to_string());
                }
            }
        }
    }

    // Build declarations for each TypeDef
    let mut constructor_vars: Vec<(String, TsVar)> = Vec::new();
    for (full_name, defs) in &type_defs_by_name {
        let first = &defs[0];
        let model = SemanticModel::new(db, first.file_id);

        match first.kind {
            TypeDefKind::Class => {
                let (iface, opt_ctor_var) = build_class_interface(
                    db,
                    &model,
                    defs,
                    &member_sources,
                    &signature_sources,
                    &decls_by_owner_syntax,
                );
                insert_decl(&mut ts_file, full_name, TsDecl::Interface(iface));
                if let Some((ctor_iface, var_decl)) = opt_ctor_var {
                    let (ns_prefix, _) = split_namespace(full_name);
                    let ctor_full_name = match ns_prefix {
                        Some(ns) => format!("{ns}.{}", ctor_iface.name),
                        None => ctor_iface.name.clone(),
                    };
                    insert_decl(&mut ts_file, &ctor_full_name, TsDecl::Interface(ctor_iface));
                    constructor_vars.push((full_name.clone(), var_decl));
                }
            }
            TypeDefKind::Enum => {
                let ts_enum = build_enum(db, &model, defs, &member_sources);
                insert_decl(&mut ts_file, full_name, TsDecl::Enum(ts_enum));
            }
            TypeDefKind::Alias => {
                let ts_alias = build_alias(db, &model, first);
                insert_decl(&mut ts_file, full_name, TsDecl::TypeAlias(ts_alias));
            }
        }
    }

    for (full_name, var_decl) in constructor_vars {
        insert_decl(&mut ts_file, &full_name, TsDecl::Var(var_decl));
    }

    // Collect top-level global functions/vars and namespace members (e.g. `c2.register_command`, `c2.windows`)
    for (file_id, decl) in &global_decls {
        let name = decl.name.to_string();
        if type_names.contains(&name) {
            continue;
        }
        let model = SemanticModel::new(db, *file_id);
        let decl_ty = model.type_of_decl(&decl.id).unwrap_or(LuaType::Unknown);

        if namespace_roots.contains(&name) {
            // Collect members attached to this namespace table (either by Decl id or SemanticId::Name)
            let mut ns_members: Vec<(FileId, Member)> = Vec::new();
            if let Some(list) = member_sources.get(&decl.id) {
                ns_members.extend(list.iter().cloned());
            }
            if let Some(list) = member_sources.get(&SemanticId::name(decl.name.clone())) {
                ns_members.extend(list.iter().cloned());
            }
            // Deduplicate identical member IDs
            let mut seen_ids = HashSet::new();
            ns_members.retain(|(_, m)| seen_ids.insert(m.id.clone()));

            // Group overloads for namespace functions
            emit_namespace_members(
                db,
                &mut ts_file,
                &name,
                &ns_members,
                &signature_sources,
                &type_names,
            );
            continue;
        }

        // Non-namespace global function or variable
        let full_name = name;
        emit_global_decl(
            db,
            &mut ts_file,
            &model,
            decl,
            &decl_ty,
            &full_name,
            &signature_sources,
        );
    }

    // Also emit members attached solely via `SemanticId::Name(ns)` if `ns` wasn't in `global_decls`
    for ns in &namespace_roots {
        let already_had_global = global_decls.iter().any(|(_, d)| d.name.as_str() == ns);
        if !already_had_global
            && let Some(list) = member_sources.get(&SemanticId::name(ns.as_str().into()))
        {
            emit_namespace_members(db, &mut ts_file, ns, list, &signature_sources, &type_names);
        }
    }

    // Extract named modules (`---@meta chatterino.json` -> `declare module "chatterino.json"`)
    for (file_id, mod_name, export) in meta_modules {
        let model = SemanticModel::new(db, file_id);
        let ts_mod = build_module(
            db,
            &model,
            file_id,
            mod_name,
            &export,
            &member_sources,
            &signature_sources,
        );
        ts_file.modules.push(ts_mod);
    }

    resolve_interface_omits(&mut ts_file);

    ts_file
}

fn extract_meta_module_name(model: &SemanticModel, file_id: FileId) -> Option<String> {
    let tree = model.syntax_tree_of(file_id)?;
    for node in tree.get_red_root().descendants() {
        if let Some(meta_tag) = LuaDocTagMeta::cast(node) {
            return meta_tag
                .get_name_token()
                .map(|t| t.get_name_text().to_string());
        }
    }
    None
}

fn build_class_interface(
    db: &SemanticDatabase,
    model: &SemanticModel,
    defs: &[TypeDef],
    member_sources: &HashMap<SemanticId, Vec<(FileId, Member)>>,
    signature_sources: &HashMap<LuaSyntaxId, (FileId, Signature)>,
    decls_by_owner_syntax: &HashMap<LuaSyntaxId, Vec<(FileId, Decl)>>,
) -> (TsInterface, Option<(TsInterface, TsVar)>) {
    let first = &defs[0];
    let bare_name = strip_ns(&first.full_name).to_string();
    let mut converter = TypeConverter::new(db).with_self_type(Some(first.full_name.to_string()));

    let generics: Vec<TsGenericParam> = first
        .generic_params
        .iter()
        .map(|g| TsGenericParam {
            name: g.name.to_string(),
            constraint: g.constraint.map(|syn| {
                let lua_ty = model.project_doc_type(first.file_id, syn, &first.generic_params);
                converter.convert(&lua_ty)
            }),
            default: None,
        })
        .collect();

    let extends: Vec<TsType> = model
        .base_types(&first.type_decl_id())
        .into_iter()
        .map(|b| converter.convert(&b))
        .collect();

    // Gather all member owners associated with this class
    let mut owners: Vec<SemanticId> = defs.iter().map(|d| d.id.clone()).collect();
    for def in defs {
        if let Some(owner_syn) = def.owner_syntax
            && let Some(decls) = decls_by_owner_syntax.get(&owner_syn)
        {
            for (_, decl) in decls {
                if !owners.contains(&decl.id) {
                    owners.push(decl.id.clone());
                }
            }
        }
    }
    // Global name owner (`c2.Channel` -> `SemanticId::name("c2.Channel")` if any)
    let name_owner = SemanticId::name(first.full_name.clone());
    if !owners.contains(&name_owner) {
        owners.push(name_owner);
    }

    let mut raw_members: Vec<(FileId, Member)> = Vec::new();
    let mut seen_member_ids = HashSet::new();
    for owner in &owners {
        if let Some(list) = member_sources.get(owner) {
            for (fid, m) in list {
                if seen_member_ids.insert(m.id.clone()) {
                    raw_members.push((*fid, m.clone()));
                }
            }
        }
    }

    // Also include runtime members attached via the global table declaration path (e.g. `function c2.Channel:is_valid()`).
    // In `emmylua_code_analysis`, `function c2.Channel:is_valid()` may be owned by the `TypeDef` id OR by `Member` of `c2.Channel`.
    // Check `model.members_of_owner(&first.id)` as well.
    let mut fields = Vec::new();
    let mut instance_methods = Vec::new();
    let mut static_methods: Vec<(String, TsMethod)> = Vec::new();
    let mut static_fields: Vec<TsField> = Vec::new();

    for (fid, member) in &raw_members {
        if matches!(
            member.visibility,
            VisibilityKind::Private | VisibilityKind::Protected
        ) {
            continue;
        }
        let m_model = SemanticModel::new(db, *fid);
        let member_name = match &member.key {
            LuaMemberKey::Name(n) => n.to_string(),
            LuaMemberKey::Integer(i) => format!("[{i}]"),
            LuaMemberKey::None => continue,
        };

        let member_ty = m_model
            .type_of_member(&member.id)
            .unwrap_or(LuaType::Unknown);

        let sig = member
            .value_syntax
            .and_then(|syn| signature_sources.get(&syn).map(|(_, s)| s));

        if let Some(sig) = sig {
            if sig.is_method || member.is_method {
                emit_signature_methods(
                    &m_model,
                    &mut converter,
                    &member_name,
                    sig,
                    false,
                    &mut instance_methods,
                );
            } else {
                let mut tmp = Vec::new();
                emit_signature_methods(&m_model, &mut converter, &member_name, sig, true, &mut tmp);
                for m in tmp {
                    static_methods.push((member_name.clone(), m));
                }
            }
            continue;
        }

        if let LuaType::DocFunction(doc_fn) = &member_ty {
            if member.is_method || doc_fn.is_colon_define() {
                let ts_fn = converter.convert_doc_function(doc_fn, None, false);
                if let TsType::Function {
                    generics,
                    params,
                    return_type,
                } = ts_fn
                {
                    instance_methods.push(TsMethod {
                        name: member_name,
                        generics,
                        params,
                        return_type: *return_type,
                    });
                }
                continue;
            }
            // `@field cb fun(...)` is an instance property on the interface
            if matches!(member.source, MemberSource::DocField) {
                let (ty, is_nullable) =
                    field_type_and_optional(&m_model, &mut converter, *fid, member, &member_ty);
                fields.push(TsField {
                    name: member_name,
                    optional: is_nullable,
                    readonly: member.readonly,
                    ty,
                });
                continue;
            }
        }

        // Non-function `@field` or runtime field
        if matches!(
            member.source,
            MemberSource::DocField | MemberSource::TableField { .. }
        ) {
            let (ty, is_nullable) =
                field_type_and_optional(&m_model, &mut converter, *fid, member, &member_ty);
            fields.push(TsField {
                name: member_name,
                optional: is_nullable,
                readonly: member.readonly,
                ty,
            });
        } else {
            let (ty, is_nullable) =
                field_type_and_optional(&m_model, &mut converter, *fid, member, &member_ty);
            static_fields.push(TsField {
                name: member_name,
                optional: is_nullable,
                readonly: member.readonly,
                ty,
            });
        }
    }

    let iface = TsInterface {
        name: bare_name.clone(),
        generics,
        extends,
        fields,
        methods: instance_methods,
    };

    if static_methods.is_empty() && static_fields.is_empty() {
        (iface, None)
    } else {
        let mut ctor_fields = static_fields;
        let mut ctor_methods = Vec::new();
        for (name, method) in static_methods {
            if name == "new" {
                // `new: (this: void, ...) => X` as a property signature on XConstructor
                let fn_ty = TsType::Function {
                    generics: method.generics,
                    params: method.params,
                    return_type: Box::new(method.return_type),
                };
                ctor_fields.push(TsField {
                    name: "new".to_string(),
                    optional: false,
                    readonly: false,
                    ty: fn_ty,
                });
            } else {
                ctor_methods.push(method);
            }
        }
        let ctor_name = format!("{bare_name}Constructor");
        let ctor_iface = TsInterface {
            name: ctor_name.clone(),
            generics: Vec::new(),
            extends: Vec::new(),
            fields: ctor_fields,
            methods: ctor_methods,
        };
        let var_decl = TsVar {
            name: bare_name,
            ty: TsType::Named {
                full_name: ctor_name,
                type_args: Vec::new(),
            },
        };
        (iface, Some((ctor_iface, var_decl)))
    }
}

fn field_type_and_optional(
    model: &SemanticModel,
    converter: &mut TypeConverter,
    file_id: FileId,
    member: &Member,
    member_ty: &LuaType,
) -> (TsType, bool) {
    let raw_ts = converter.convert(member_ty);
    let field_tag_opt = member
        .value_syntax
        .is_some_and(|syn| is_field_tag_optional(model, file_id, syn));
    let explicit_nil = member
        .value_syntax
        .is_some_and(|syn| has_explicit_nil_in_doc_type(model, file_id, syn));

    let is_optional = member.is_nullable || field_tag_opt;
    if is_optional && !explicit_nil {
        (strip_null_from_type(&raw_ts), true)
    } else {
        (raw_ts, is_optional)
    }
}

fn emit_signature_methods(
    model: &SemanticModel,
    converter: &mut TypeConverter,
    name: &str,
    sig: &Signature,
    prepend_this_void: bool,
    out: &mut Vec<TsMethod>,
) {
    let (params, return_type, generics) =
        converter.extract_signature_parts(model, sig, prepend_this_void);
    out.push(TsMethod {
        name: name.to_string(),
        generics: generics.clone(),
        params,
        return_type,
    });

    if let Some(docs) = sig.docs.as_deref() {
        let doc_generics = &docs.generic_params;
        for &ov_syn in &docs.overloads {
            let ov_ty = model.project_doc_type(sig.file_id, ov_syn, doc_generics);
            if let LuaType::DocFunction(doc_fn) = ov_ty {
                let override_gens = if doc_fn.get_generic_params().is_empty() {
                    Some(generics.as_slice())
                } else {
                    None
                };
                if let TsType::Function {
                    generics: ov_gens,
                    mut params,
                    return_type,
                } = converter.convert_doc_function(&doc_fn, override_gens, prepend_this_void)
                {
                    if !prepend_this_void && params.first().is_some_and(|p| p.name == "self") {
                        params.remove(0);
                    }
                    out.push(TsMethod {
                        name: name.to_string(),
                        generics: ov_gens,
                        params,
                        return_type: *return_type,
                    });
                }
            }
        }
    }
}

fn build_enum(
    db: &SemanticDatabase,
    _model: &SemanticModel,
    defs: &[TypeDef],
    member_sources: &HashMap<SemanticId, Vec<(FileId, Member)>>,
) -> TsEnum {
    let first = &defs[0];
    let bare_name = strip_ns(&first.full_name).to_string();
    let mut members = Vec::new();
    let mut seen = HashSet::new();

    for def in defs {
        let m_model = SemanticModel::new(db, def.file_id);
        let mut table_members: Vec<Member> = Vec::new();
        if let Some(table_owner) = enum_table_owner(&m_model, def)
            && let Some(list) = member_sources.get(&table_owner)
        {
            table_members.extend(list.iter().map(|(_, m)| m.clone()));
        }
        if let Some(list) = member_sources.get(&def.id) {
            table_members.extend(list.iter().map(|(_, m)| m.clone()));
        }

        for m in table_members {
            let LuaMemberKey::Name(name) = &m.key else {
                continue;
            };
            if !seen.insert(name.to_string()) {
                continue;
            }
            let value = extract_enum_member_value(&m_model, def.file_id, &m);
            members.push(TsEnumMember {
                name: name.to_string(),
                value,
            });
        }
    }

    TsEnum {
        name: bare_name,
        members,
    }
}

fn enum_table_owner(model: &SemanticModel, def: &TypeDef) -> Option<SemanticId> {
    let tree = model.syntax_tree_of(def.file_id)?;
    let owner = def.owner_syntax?.to_node_from_root(&tree.get_red_root())?;
    let table = owner.children().find_map(LuaTableExpr::cast)?;
    Some(SemanticId::member(def.file_id, table.get_range()))
}

fn extract_enum_member_value(
    model: &SemanticModel,
    file_id: FileId,
    member: &Member,
) -> Option<TsEnumValue> {
    // Check literal AST initializer (`= 0`, `= "foo"`, vs `= {}`)
    if let Some(value_syn) = member.value_syntax
        && let Some(tree) = model.syntax_tree_of(file_id)
        && let Some(node) = value_syn.to_node_from_root(&tree.get_red_root())
    {
        if let Some(expr) = LuaExpr::cast(node.clone()) {
            match expr {
                LuaExpr::LiteralExpr(lit) => {
                    return literal_to_enum_value(&lit);
                }
                LuaExpr::TableExpr(_) => return None,
                _ => {}
            }
        }
        if let Some(field) = LuaTableField::cast(node)
            && let Some(LuaExpr::LiteralExpr(lit)) = field.get_value_expr()
        {
            return literal_to_enum_value(&lit);
        }
    }

    match model.type_of_member(&member.id) {
        Some(LuaType::IntegerConst(i) | LuaType::DocIntegerConst(i)) => {
            Some(TsEnumValue::Number(i))
        }
        Some(LuaType::StringConst(s) | LuaType::DocStringConst(s)) => {
            Some(TsEnumValue::String(s.to_string()))
        }
        _ => None,
    }
}

fn literal_to_enum_value(lit: &LuaLiteralExpr) -> Option<TsEnumValue> {
    match lit.get_literal()? {
        LuaLiteralToken::Number(num) => match num.get_number_value() {
            emmylua_parser::NumberResult::Int(i) => Some(TsEnumValue::Number(i)),
            _ => None,
        },
        LuaLiteralToken::String(s) => Some(TsEnumValue::String(s.get_value().to_string())),
        _ => None,
    }
}

fn build_alias(db: &SemanticDatabase, model: &SemanticModel, def: &TypeDef) -> TsTypeAlias {
    let bare_name = strip_ns(&def.full_name).to_string();
    let (ns_prefix, _) = split_namespace(&def.full_name);
    let mut converter = TypeConverter::new(db);

    let generics: Vec<TsGenericParam> = def
        .generic_params
        .iter()
        .map(|g| TsGenericParam {
            name: g.name.to_string(),
            constraint: g.constraint.map(|syn| {
                let lua_ty = model.project_doc_type(def.file_id, syn, &def.generic_params);
                converter.convert(&lua_ty)
            }),
            default: None,
        })
        .collect();

    let ty = def
        .alias_type
        .map(|syn| {
            let lua_ty = model.project_doc_type(def.file_id, syn, &def.generic_params);
            converter.convert(&lua_ty)
        })
        .unwrap_or(TsType::Keyword("any"));

    let _ = ns_prefix;

    TsTypeAlias {
        name: bare_name,
        generics,
        ty,
    }
}

fn emit_namespace_members(
    db: &SemanticDatabase,
    ts_file: &mut TsFile,
    ns_name: &str,
    members: &[(FileId, Member)],
    signature_sources: &HashMap<LuaSyntaxId, (FileId, Signature)>,
    type_names: &HashSet<String>,
) {
    let mut converter = TypeConverter::new(db);
    for (fid, member) in members {
        if matches!(
            member.visibility,
            VisibilityKind::Private | VisibilityKind::Protected
        ) {
            continue;
        }
        let LuaMemberKey::Name(member_name) = &member.key else {
            continue;
        };
        let full_name = format!("{ns_name}.{member_name}");
        if type_names.contains(&full_name) {
            continue;
        }

        let model = SemanticModel::new(db, *fid);
        if let Some(sig) = member
            .value_syntax
            .and_then(|syn| signature_sources.get(&syn).map(|(_, s)| s))
        {
            let mut methods = Vec::new();
            emit_signature_methods(
                &model,
                &mut converter,
                member_name.as_str(),
                sig,
                false,
                &mut methods,
            );
            for m in methods {
                insert_decl(
                    ts_file,
                    &full_name,
                    TsDecl::Function(TsFunction {
                        name: m.name,
                        generics: m.generics,
                        params: m.params,
                        return_type: m.return_type,
                    }),
                );
            }
            continue;
        }

        let ty = model.type_of_member(&member.id).unwrap_or(LuaType::Unknown);
        if let LuaType::DocFunction(doc_fn) = &ty {
            if let TsType::Function {
                generics,
                params,
                return_type,
            } = converter.convert_doc_function(doc_fn, None, false)
            {
                insert_decl(
                    ts_file,
                    &full_name,
                    TsDecl::Function(TsFunction {
                        name: member_name.to_string(),
                        generics,
                        params,
                        return_type: *return_type,
                    }),
                );
            }
        } else {
            let ts_ty = converter.convert(&ty);
            insert_decl(
                ts_file,
                &full_name,
                TsDecl::Var(TsVar {
                    name: member_name.to_string(),
                    ty: ts_ty,
                }),
            );
        }
    }
}

fn emit_global_decl(
    db: &SemanticDatabase,
    ts_file: &mut TsFile,
    model: &SemanticModel,
    decl: &Decl,
    decl_ty: &LuaType,
    full_name: &str,
    signature_sources: &HashMap<LuaSyntaxId, (FileId, Signature)>,
) {
    let mut converter = TypeConverter::new(db);
    let bare_name = strip_ns(full_name).to_string();

    if let Some(sig) = decl
        .value_expr_syntax
        .and_then(|syn| signature_sources.get(&syn).map(|(_, s)| s))
    {
        let mut methods = Vec::new();
        emit_signature_methods(model, &mut converter, &bare_name, sig, false, &mut methods);
        for m in methods {
            insert_decl(
                ts_file,
                full_name,
                TsDecl::Function(TsFunction {
                    name: m.name,
                    generics: m.generics,
                    params: m.params,
                    return_type: m.return_type,
                }),
            );
        }
        return;
    }

    if let LuaType::DocFunction(doc_fn) = decl_ty
        && let TsType::Function {
            generics,
            params,
            return_type,
        } = converter.convert_doc_function(doc_fn, None, false)
    {
        insert_decl(
            ts_file,
            full_name,
            TsDecl::Function(TsFunction {
                name: bare_name,
                generics,
                params,
                return_type: *return_type,
            }),
        );
        return;
    }

    let ts_ty = converter.convert(decl_ty);
    insert_decl(
        ts_file,
        full_name,
        TsDecl::Var(TsVar {
            name: bare_name,
            ty: ts_ty,
        }),
    );
}

fn build_module(
    db: &SemanticDatabase,
    model: &SemanticModel,
    file_id: FileId,
    mod_name: String,
    export: &ModuleExport,
    member_sources: &HashMap<SemanticId, Vec<(FileId, Member)>>,
    signature_sources: &HashMap<LuaSyntaxId, (FileId, Signature)>,
) -> TsModule {
    let owner = match export {
        ModuleExport::Decl { decl, .. } => Some(decl.clone()),
        ModuleExport::Global { name } => Some(SemanticId::name(name.clone())),
        ModuleExport::Expr { value_syntax } => {
            Some(SemanticId::member(file_id, value_syntax.get_range()))
        }
        ModuleExport::None => None,
    };

    let mut decls = Vec::new();
    let mut exports = Vec::new();
    let mut exported_names = HashSet::new();
    let mut needs_dummy_class = false;
    let mut converter = TypeConverter::new(db);

    if let Some(owner_id) = owner
        && let Some(members) = member_sources.get(&owner_id)
    {
        for (fid, member) in members {
            let LuaMemberKey::Name(name) = &member.key else {
                continue;
            };
            let m_model = SemanticModel::new(db, *fid);

            if let Some(sig) = member
                .value_syntax
                .and_then(|syn| signature_sources.get(&syn).map(|(_, s)| s))
            {
                let mut methods = Vec::new();
                emit_signature_methods(
                    &m_model,
                    &mut converter,
                    name.as_str(),
                    sig,
                    false,
                    &mut methods,
                );
                if crate::emitter::is_ts_reserved_keyword(name.as_str()) {
                    if let Some(first) = methods.into_iter().next() {
                        let fn_ty = TsType::Function {
                            generics: first.generics,
                            params: first.params,
                            return_type: Box::new(first.return_type),
                        };
                        if type_uses_dummy(&fn_ty) {
                            needs_dummy_class = true;
                        }
                        if exported_names.insert(name.to_string()) {
                            exports.push(TsModuleExportItem::Typed {
                                name: name.to_string(),
                                ty: fn_ty,
                            });
                        }
                    }
                } else {
                    for m in methods {
                        let fn_decl = TsFunction {
                            name: m.name,
                            generics: m.generics,
                            params: m.params,
                            return_type: m.return_type,
                        };
                        if fn_decl.params.iter().any(|p| type_uses_dummy(&p.ty))
                            || type_uses_dummy(&fn_decl.return_type)
                        {
                            needs_dummy_class = true;
                        }
                        decls.push(TsDecl::Function(fn_decl));
                    }
                    if exported_names.insert(name.to_string()) {
                        exports.push(TsModuleExportItem::Typeof {
                            name: name.to_string(),
                        });
                    }
                }
                continue;
            }

            let member_ty = m_model
                .type_of_member(&member.id)
                .unwrap_or(LuaType::Unknown);
            let ts_ty = converter.convert(&member_ty);
            if type_uses_dummy(&ts_ty) {
                needs_dummy_class = true;
            }
            if exported_names.insert(name.to_string()) {
                exports.push(TsModuleExportItem::Typed {
                    name: name.to_string(),
                    ty: ts_ty,
                });
            }
        }
    }

    let _ = model;
    TsModule {
        name: mod_name,
        needs_dummy_class,
        decls,
        exports,
    }
}

fn type_uses_dummy(ty: &TsType) -> bool {
    match ty {
        TsType::Named {
            full_name,
            type_args,
        } => full_name == "_Dummy" || type_args.iter().any(type_uses_dummy),
        TsType::Array(inner) => type_uses_dummy(inner),
        TsType::Tuple(elems) | TsType::Union(elems) | TsType::Intersection(elems) => {
            elems.iter().any(type_uses_dummy)
        }
        TsType::Function {
            params,
            return_type,
            ..
        } => params.iter().any(|p| type_uses_dummy(&p.ty)) || type_uses_dummy(return_type),
        TsType::Object {
            fields,
            index_signatures,
        } => {
            fields.iter().any(|f| type_uses_dummy(&f.ty))
                || index_signatures
                    .iter()
                    .any(|(k, v)| type_uses_dummy(k) || type_uses_dummy(v))
        }
        TsType::Record(k, v) => type_uses_dummy(k) || type_uses_dummy(v),
        _ => false,
    }
}

fn split_namespace(full_name: &str) -> (Option<&str>, &str) {
    match full_name.rsplit_once('.') {
        Some((ns, name)) => (Some(ns), name),
        None => (None, full_name),
    }
}

fn strip_ns(full_name: &str) -> &str {
    split_namespace(full_name).1
}

fn insert_decl(ts_file: &mut TsFile, full_name: &str, decl: TsDecl) {
    let (Some(ns_path), _) = split_namespace(full_name) else {
        ts_file.global_decls.push(decl);
        return;
    };

    let mut segments = ns_path.split('.');
    let first = segments.next().expect("non-empty ns_path");
    let mut current = ts_file
        .namespaces
        .entry(first.to_string())
        .or_insert_with(|| TsNamespace {
            name: first.to_string(),
            decls: Vec::new(),
            nested: BTreeMap::new(),
        });
    for seg in segments {
        current = current
            .nested
            .entry(seg.to_string())
            .or_insert_with(|| TsNamespace {
                name: seg.to_string(),
                decls: Vec::new(),
                nested: BTreeMap::new(),
            });
    }
    current.decls.push(decl);
}

fn resolve_interface_omits(ts_file: &mut TsFile) {
    let mut iface_map: HashMap<String, (Vec<TsType>, Vec<TsField>)> = HashMap::new();
    collect_interfaces_from_decls(&ts_file.global_decls, None, &mut iface_map);
    for ns in ts_file.namespaces.values() {
        collect_interfaces_from_ns(ns, None, &mut iface_map);
    }

    rewrite_omits_in_decls(&mut ts_file.global_decls, &iface_map);
    for ns in ts_file.namespaces.values_mut() {
        rewrite_omits_in_ns(ns, &iface_map);
    }
}

fn collect_interfaces_from_decls(
    decls: &[TsDecl],
    ns_prefix: Option<&str>,
    out: &mut HashMap<String, (Vec<TsType>, Vec<TsField>)>,
) {
    for decl in decls {
        if let TsDecl::Interface(iface) = decl {
            let full_name = match ns_prefix {
                Some(ns) => format!("{ns}.{}", iface.name),
                None => iface.name.clone(),
            };
            out.insert(full_name, (iface.extends.clone(), iface.fields.clone()));
        }
    }
}

fn collect_interfaces_from_ns(
    ns: &TsNamespace,
    parent_ns: Option<&str>,
    out: &mut HashMap<String, (Vec<TsType>, Vec<TsField>)>,
) {
    let current_ns = match parent_ns {
        Some(p) => format!("{p}.{}", ns.name),
        None => ns.name.clone(),
    };
    collect_interfaces_from_decls(&ns.decls, Some(&current_ns), out);
    for nested in ns.nested.values() {
        collect_interfaces_from_ns(nested, Some(&current_ns), out);
    }
}

fn collect_inherited_fields(
    base_name: &str,
    iface_map: &HashMap<String, (Vec<TsType>, Vec<TsField>)>,
    visited: &mut HashSet<String>,
    out: &mut HashMap<String, TsField>,
) {
    if !visited.insert(base_name.to_string()) {
        return;
    }
    let Some((extends, fields)) = iface_map.get(base_name) else {
        return;
    };
    for base in extends {
        if let TsType::Named { full_name, .. } = base {
            collect_inherited_fields(full_name, iface_map, visited, out);
        }
    }
    for field in fields {
        out.insert(field.name.clone(), field.clone());
    }
}

fn rewrite_omits_in_decls(
    decls: &mut [TsDecl],
    iface_map: &HashMap<String, (Vec<TsType>, Vec<TsField>)>,
) {
    for decl in decls {
        if let TsDecl::Interface(iface) = decl {
            for base in &mut iface.extends {
                if let TsType::Named { full_name, .. } = base {
                    let mut inherited = HashMap::new();
                    let mut visited = HashSet::new();
                    collect_inherited_fields(full_name, iface_map, &mut visited, &mut inherited);
                    let mut overridden = Vec::new();
                    for field in &iface.fields {
                        if let Some(base_field) = inherited.get(&field.name)
                            && (base_field.ty != field.ty
                                || (field.optional && !base_field.optional))
                        {
                            overridden.push(field.name.clone());
                        }
                    }
                    if !overridden.is_empty() {
                        let key_ty = if overridden.len() == 1 {
                            TsType::StringLiteral(overridden.into_iter().next().expect("checked"))
                        } else {
                            TsType::Union(
                                overridden.into_iter().map(TsType::StringLiteral).collect(),
                            )
                        };
                        *base = TsType::Named {
                            full_name: "Omit".to_string(),
                            type_args: vec![base.clone(), key_ty],
                        };
                    }
                }
            }
        }
    }
}

fn rewrite_omits_in_ns(
    ns: &mut TsNamespace,
    iface_map: &HashMap<String, (Vec<TsType>, Vec<TsField>)>,
) {
    rewrite_omits_in_decls(&mut ns.decls, iface_map);
    for nested in ns.nested.values_mut() {
        rewrite_omits_in_ns(nested, iface_map);
    }
}

use std::collections::BTreeMap;

/// Top-level output unit for a TypeScript declaration file.
#[derive(Debug, Default)]
pub struct TsFile {
    pub global_decls: Vec<TsDecl>,
    pub namespaces: BTreeMap<String, TsNamespace>,
    pub modules: Vec<TsModule>,
}

#[derive(Debug, Default)]
pub struct TsNamespace {
    pub name: String,
    pub decls: Vec<TsDecl>,
    pub nested: BTreeMap<String, TsNamespace>,
}

#[derive(Debug)]
pub struct TsModule {
    pub name: String,
    pub needs_dummy_class: bool,
    pub decls: Vec<TsDecl>,
    pub exports: Vec<TsModuleExportItem>,
}

#[derive(Debug)]
pub enum TsModuleExportItem {
    /// Export an identifier declared in the module (e.g., `parse: typeof parse`).
    Typeof { name: String },
    /// Export a field with an explicit type (e.g., `null: _Dummy`).
    Typed { name: String, ty: TsType },
}

#[derive(Debug)]
pub enum TsDecl {
    Interface(TsInterface),
    Enum(TsEnum),
    TypeAlias(TsTypeAlias),
    Function(TsFunction),
    Var(TsVar),
}

#[derive(Debug)]
pub struct TsInterface {
    pub name: String,
    pub generics: Vec<TsGenericParam>,
    pub extends: Vec<TsType>,
    pub fields: Vec<TsField>,
    pub methods: Vec<TsMethod>,
}

#[derive(Debug, Clone)]
pub struct TsField {
    pub name: String,
    pub optional: bool,
    pub readonly: bool,
    pub ty: TsType,
}

#[derive(Debug)]
pub struct TsMethod {
    pub name: String,
    pub generics: Vec<TsGenericParam>,
    pub params: Vec<TsParam>,
    pub return_type: TsType,
}

#[derive(Debug)]
pub struct TsEnum {
    pub name: String,
    pub members: Vec<TsEnumMember>,
}

#[derive(Debug)]
pub struct TsEnumMember {
    pub name: String,
    pub value: Option<TsEnumValue>,
}

#[derive(Debug)]
pub enum TsEnumValue {
    Number(i64),
    String(String),
}

#[derive(Debug)]
pub struct TsTypeAlias {
    pub name: String,
    pub generics: Vec<TsGenericParam>,
    pub ty: TsType,
}

#[derive(Debug)]
pub struct TsFunction {
    pub name: String,
    pub generics: Vec<TsGenericParam>,
    pub params: Vec<TsParam>,
    pub return_type: TsType,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TsVar {
    pub name: String,
    pub ty: TsType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsGenericParam {
    pub name: String,
    pub constraint: Option<TsType>,
    pub default: Option<TsType>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsParam {
    pub name: String,
    pub optional: bool,
    pub is_rest: bool,
    pub ty: TsType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsType {
    /// Primitive or keyword type (`string`, `number`, `boolean`, `any`, `unknown`, `void`, `null`, `never`, `object`)
    Keyword(&'static str),
    /// Named reference (potentially qualified like `c2.Channel` or `EventType.CompletionRequested`)
    Named {
        full_name: String,
        type_args: Vec<TsType>,
    },
    /// Literal types (`"text"`, `0`, `true`)
    StringLiteral(String),
    NumberLiteral(String),
    BooleanLiteral(bool),
    /// `T[]`
    Array(Box<TsType>),
    /// `[A, B]`
    Tuple(Vec<TsType>),
    /// `A | B`
    Union(Vec<TsType>),
    /// `A & B`
    Intersection(Vec<TsType>),
    /// `(a: A, b?: B) => R`
    Function {
        generics: Vec<TsGenericParam>,
        params: Vec<TsParam>,
        return_type: Box<TsType>,
    },
    /// `{ a?: boolean; [key: string]: number }`
    Object {
        fields: Vec<TsObjectField>,
        index_signatures: Vec<(TsType, TsType)>,
    },
    /// `Record<K, V>`
    Record(Box<TsType>, Box<TsType>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsObjectField {
    pub key: TsObjectKey,
    pub optional: bool,
    pub readonly: bool,
    pub ty: TsType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsObjectKey {
    Ident(String),
    String(String),
    Number(i64),
}

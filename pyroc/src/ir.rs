use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::{
    ConstDef, EnumDef, FnDef, ImplDef, ImportItem, Item, Program, StructDef, TraitDef,
    TypeAliasDef,
};
use crate::cache::SourceKind;
use crate::span::Span;

/// Resolved Stage-1 Intermediate Representation ready for Rust codegen.
#[derive(Debug, Clone)]
pub struct IrProgram {
    pub root_module: IrModule,
    pub imported_modules: Vec<IrModule>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct IrModule {
    pub name: String,
    pub path: PathBuf,
    pub file_id: usize,
    pub source_kind: SourceKind,
    pub items: Vec<Item>,
    pub symbols: SymbolTable,
    pub inferred_mut_bindings: HashSet<BindingKey>,
}

/// Unique key identifying a local variable declaration inside a module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BindingKey {
    pub file_id: usize,
    pub start: usize,
    pub end: usize,
}

impl BindingKey {
    pub fn from_span(span: Span) -> Self {
        Self {
            file_id: span.file_id,
            start: span.start,
            end: span.end,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SymbolTable {
    pub structs: HashMap<String, Vec<String>>,
    pub enums: HashMap<String, HashSet<String>>,
    pub traits: HashSet<String>,
    pub functions: HashSet<String>,
    pub mut_methods: HashMap<String, HashSet<String>>,
    pub imported_names: HashMap<String, String>,
    pub imports: Vec<ImportItem>,
}

impl SymbolTable {
    pub fn register_item(&mut self, item: &Item) {
        match item {
            Item::Struct(StructDef { name, fields, .. }) => {
                self.structs
                    .insert(name.clone(), fields.iter().map(|f| f.name.clone()).collect());
            }
            Item::Enum(EnumDef { name, variants, .. }) => {
                self.enums.insert(
                    name.clone(),
                    variants.iter().map(|v| v.name.clone()).collect(),
                );
            }
            Item::Trait(TraitDef { name, .. }) => {
                self.traits.insert(name.clone());
            }
            Item::Function(FnDef { name, .. }) => {
                self.functions.insert(name.clone());
            }
            Item::Impl(ImplDef {
                target, methods, ..
            }) => {
                let target_name = match target {
                    crate::ast::TypeExpr::Named { path, .. } => {
                        path.last().cloned().unwrap_or_default()
                    }
                    _ => String::new(),
                };
                if !target_name.is_empty() {
                    let entry = self.mut_methods.entry(target_name).or_default();
                    for method in methods {
                        if let Some(first) = method.params.first()
                            && matches!(
                                first.self_kind,
                                Some(
                                    crate::ast::SelfKind::MutRef | crate::ast::SelfKind::MutValue
                                )
                            )
                        {
                            entry.insert(method.name.clone());
                        }
                    }
                }
            }
            Item::Import(imp) => {
                self.imports.push(imp.clone());
            }
            Item::Const(ConstDef { .. }) | Item::TypeAlias(TypeAliasDef { .. }) => {}
        }
    }

    pub fn is_enum_variant(&self, enum_name: &str, variant: &str) -> bool {
        self.enums
            .get(enum_name)
            .is_some_and(|variants| variants.contains(variant))
    }

    pub fn is_struct(&self, name: &str) -> bool {
        self.structs.contains_key(name)
    }

    pub fn is_mutating_method(&self, method: &str) -> bool {
        if matches!(
            method,
            "push"
                | "append"
                | "pop"
                | "insert"
                | "remove"
                | "clear"
                | "extend"
                | "sort"
                | "sort_by"
                | "reverse"
                | "retain"
                | "swap"
                | "push_str"
                | "truncate"
                | "drain"
                | "dedup"
                | "resize"
        ) {
            return true;
        }
        self.mut_methods
            .values()
            .any(|methods| methods.contains(method))
    }
}

impl IrModule {
    pub fn from_program(
        name: String,
        path: PathBuf,
        file_id: usize,
        program: Program,
    ) -> Self {
        let source_kind = SourceKind::from_path(&path).unwrap_or(SourceKind::Oxp);
        let mut symbols = SymbolTable::default();
        for item in &program.items {
            symbols.register_item(item);
        }
        Self {
            name,
            path,
            file_id,
            source_kind,
            items: program.items,
            symbols,
            inferred_mut_bindings: HashSet::new(),
        }
    }
}

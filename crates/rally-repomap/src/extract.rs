//! Per-language symbol extraction. Rust is parsed with `syn`; every other
//! language is an explicit unsupported result (no tree-sitter grammar is a
//! dependency of this workspace).

use std::collections::BTreeSet;

use quote::ToTokens;
use serde::{Deserialize, Serialize};
use syn::visit::{self, Visit};

use crate::language::Language;

/// What kind of definition a map line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
    Module,
    Constant,
    Static,
    TypeAlias,
    Macro,
    Union,
}

/// One displayed definition: its name and a one-line signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub name: String,
    /// Whitespace-normalised token rendering, e.g. `pub fn add(a: i32) -> i32`.
    pub signature: String,
}

/// Everything the map needs from one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extracted {
    /// Definitions the map may display, in source order.
    pub symbols: Vec<Symbol>,
    /// Every defined name, including ones not displayed (methods), sorted and
    /// deduplicated. The ranking resolves references against this.
    pub definitions: Vec<String>,
    /// Every referenced name, sorted and deduplicated.
    pub references: Vec<String>,
}

/// Why a file produced no extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    /// The language has no extractor in this build.
    Unsupported { language: Language },
    /// The file is in a supported language but did not parse.
    Parse(String),
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtractError::Unsupported { language } => {
                write!(f, "no extractor for {} in this build", language.name())
            }
            ExtractError::Parse(message) => write!(f, "could not parse: {message}"),
        }
    }
}

impl std::error::Error for ExtractError {}

/// Extract one file's symbols, definitions and references.
pub fn extract(language: Language, source: &str) -> Result<Extracted, ExtractError> {
    match language {
        Language::Rust => rust(source),
        other => Err(ExtractError::Unsupported { language: other }),
    }
}

/// Whether this build can parse `language` at all.
pub fn supported(language: Language) -> bool {
    matches!(language, Language::Rust)
}

fn rust(source: &str) -> Result<Extracted, ExtractError> {
    let file = syn::parse_file(source).map_err(|error| ExtractError::Parse(error.to_string()))?;
    let mut collector = Collector::default();
    collector.visit_file(&file);
    Ok(Extracted {
        symbols: collector.symbols,
        definitions: collector.definitions.into_iter().collect(),
        references: collector.references.into_iter().collect(),
    })
}

#[derive(Default)]
struct Collector {
    symbols: Vec<Symbol>,
    definitions: BTreeSet<String>,
    references: BTreeSet<String>,
    /// Inside an `impl`: methods are indexed but not displayed.
    impl_depth: usize,
}

impl Collector {
    fn define(&mut self, name: String) {
        if !name.is_empty() {
            self.definitions.insert(name);
        }
    }

    fn symbol(&mut self, kind: SymbolKind, name: &str, signature: impl ToTokens) {
        self.symbols.push(Symbol {
            kind,
            name: name.to_string(),
            signature: normalize(signature.to_token_stream().to_string()),
        });
    }

    fn reference(&mut self, ident: &syn::Ident) {
        let name = ident.to_string();
        // The module keywords are not symbols of the repository.
        if !matches!(name.as_str(), "self" | "Self" | "super" | "crate") {
            self.references.insert(name);
        }
    }
}

fn normalize(tokens: String) -> String {
    let mut text = tokens.split_whitespace().collect::<Vec<_>>().join(" ");
    for (from, to) in [
        (" (", "("),
        ("( ", "("),
        (" )", ")"),
        (" : ", ": "),
        (" ,", ","),
        (" ;", ";"),
        (" :: ", "::"),
        ("< ", "<"),
        (" <", "<"),
        (" >", ">"),
        ("& ", "&"),
    ] {
        text = text.replace(from, to);
    }
    text
}

impl<'ast> Visit<'ast> for Collector {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        let name = node.sig.ident.to_string();
        self.define(name.clone());
        if self.impl_depth == 0 {
            let (vis, sig) = (&node.vis, &node.sig);
            self.symbol(SymbolKind::Function, &name, quote::quote!(#vis #sig));
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let self_ty = node.self_ty.to_token_stream().to_string();
        let ty = &node.self_ty;
        let header = match &node.trait_ {
            Some((_, path, _)) => quote::quote!(impl #path for #ty),
            None => quote::quote!(impl #ty),
        };
        self.symbol(SymbolKind::Impl, &normalize(self_ty.clone()), header);
        self.impl_depth += 1;
        visit::visit_item_impl(self, node);
        self.impl_depth -= 1;
    }

    /// Methods are their own syn node kind: index the name (references resolve to
    /// it) but do not display it.
    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.define(node.sig.ident.to_string());
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        self.define(node.sig.ident.to_string());
        visit::visit_trait_item_fn(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Struct, &name, {
            let (vis, ident, generics) = (&node.vis, &node.ident, &node.generics);
            quote::quote!(#vis struct #ident #generics)
        });
        visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Enum, &name, {
            let (vis, ident, generics) = (&node.vis, &node.ident, &node.generics);
            quote::quote!(#vis enum #ident #generics)
        });
        visit::visit_item_enum(self, node);
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Trait, &name, {
            let (vis, ident, generics) = (&node.vis, &node.ident, &node.generics);
            quote::quote!(#vis trait #ident #generics)
        });
        visit::visit_item_trait(self, node);
    }

    fn visit_item_union(&mut self, node: &'ast syn::ItemUnion) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Union, &name, {
            let (vis, ident, generics) = (&node.vis, &node.ident, &node.generics);
            quote::quote!(#vis union #ident #generics)
        });
        visit::visit_item_union(self, node);
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Module, &name, {
            let (vis, ident) = (&node.vis, &node.ident);
            quote::quote!(#vis mod #ident)
        });
        visit::visit_item_mod(self, node);
    }

    fn visit_item_type(&mut self, node: &'ast syn::ItemType) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::TypeAlias, &name, {
            let (vis, ident) = (&node.vis, &node.ident);
            quote::quote!(#vis type #ident)
        });
        visit::visit_item_type(self, node);
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Constant, &name, {
            let (vis, ident, ty) = (&node.vis, &node.ident, &node.ty);
            quote::quote!(#vis const #ident: #ty)
        });
        visit::visit_item_const(self, node);
    }

    fn visit_item_static(&mut self, node: &'ast syn::ItemStatic) {
        let name = node.ident.to_string();
        self.define(name.clone());
        self.symbol(SymbolKind::Static, &name, {
            let (vis, ident, ty) = (&node.vis, &node.ident, &node.ty);
            quote::quote!(#vis static #ident: #ty)
        });
        visit::visit_item_static(self, node);
    }

    fn visit_item_macro(&mut self, node: &'ast syn::ItemMacro) {
        if let Some(ident) = &node.ident {
            let name = ident.to_string();
            self.define(name.clone());
            self.symbol(SymbolKind::Macro, &name, quote::quote!(macro_rules! #ident));
        }
        visit::visit_item_macro(self, node);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        for segment in &path.segments {
            self.reference(&segment.ident);
        }
        visit::visit_path(self, path);
    }

    fn visit_use_tree(&mut self, node: &'ast syn::UseTree) {
        match node {
            syn::UseTree::Path(path) => self.reference(&path.ident),
            syn::UseTree::Name(name) => self.reference(&name.ident),
            syn::UseTree::Rename(rename) => self.reference(&rename.ident),
            syn::UseTree::Glob(_) | syn::UseTree::Group(_) => {}
        }
        visit::visit_use_tree(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extracted(source: &str) -> Extracted {
        extract(Language::Rust, source).unwrap()
    }

    #[test]
    fn extracts_definitions_and_signatures() {
        let out = extracted(
            r#"
            pub fn add(a: i32, b: i32) -> i32 { a + b }
            struct Point { x: i32 }
            impl Point {
                fn norm(&self) -> i32 { self.x }
            }
            "#,
        );
        let signatures: Vec<&str> = out.symbols.iter().map(|s| s.signature.as_str()).collect();
        assert_eq!(
            signatures,
            [
                "pub fn add(a: i32, b: i32) -> i32",
                "struct Point",
                "impl Point"
            ]
        );
        // A method is defined (it can be referenced) but not displayed.
        assert!(out.definitions.contains(&"norm".to_string()));
        assert!(!out.symbols.iter().any(|s| s.name == "norm"));
    }

    #[test]
    fn collects_use_paths_and_type_references() {
        let out = extracted("use crate::storage::Database;\nfn f(db: Database) {}\n");
        for name in ["storage", "Database"] {
            assert!(
                out.references.contains(&name.to_string()),
                "{name}: {:?}",
                out.references
            );
        }
        assert_eq!(out.definitions, ["f"]);
    }

    #[test]
    fn a_parse_error_is_named_not_panicked() {
        let error = extract(Language::Rust, "fn broken( {").unwrap_err();
        assert!(matches!(error, ExtractError::Parse(_)), "{error:?}");
    }

    #[test]
    fn another_language_is_unsupported_explicitly() {
        let error = extract(Language::Python, "def f(): pass").unwrap_err();
        assert_eq!(
            error,
            ExtractError::Unsupported {
                language: Language::Python
            }
        );
        assert!(!supported(Language::Python));
        assert!(supported(Language::Rust));
    }

    #[test]
    fn normalizes_token_spacing() {
        assert_eq!(
            normalize("fn foo (x : Vec < String >) -> & str".into()),
            "fn foo(x: Vec<String>) -> &str"
        );
    }
}

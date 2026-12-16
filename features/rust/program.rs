//! A crate as a set of definitions: modules, functions, types, impls, traits and constants, and the
//! rules for finding what a path names.

// The tree and the types keep more than the translator reads so far.
#![allow(dead_code)]

use crate::ast::*;
use std::collections::HashMap;

pub struct FnDef {
    pub name: String,
    pub decl: FnDecl,
    pub module: usize,
    pub impl_id: Option<usize>,
    pub trait_id: Option<usize>,
    pub line: u32,
    pub public: bool,
}

pub struct Variant {
    pub name: String,
    pub fields: Fields,
    pub disc: Option<i64>,
}

pub enum AdtBody {
    Struct(Fields),
    Enum(Vec<Variant>),
}

pub struct AdtDef {
    pub name: String,
    pub module: usize,
    pub generics: Vec<String>,
    pub body: AdtBody,
    pub derives: Vec<String>,
    pub line: u32,
}

pub struct ConstDef {
    pub name: String,
    pub ty: Type,
    pub value: Expr,
    pub module: usize,
    pub line: u32,
}

pub struct ImplDef {
    pub module: usize,
    pub generics: Generics,
    pub trait_path: Option<Path>,
    pub target: Type,
    pub fns: HashMap<String, usize>,
    pub consts: HashMap<String, usize>,
    pub assoc_types: HashMap<String, Type>,
    pub line: u32,
}

pub struct TraitDef {
    pub name: String,
    pub module: usize,
    pub fns: HashMap<String, usize>,
    pub consts: HashMap<String, usize>,
    pub line: u32,
}

pub struct AliasDef {
    pub generics: Generics,
    pub ty: Type,
    pub module: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Res {
    Mod(usize),
    Adt(usize),
    Trait(usize),
    Alias(usize),
    Fn(usize),
    Const(usize),
    /// The constructor of a tuple or unit struct.
    Ctor(usize),
    Variant(usize, usize),
}

#[derive(Default)]
pub struct Module {
    pub name: String,
    pub parent: Option<usize>,
    /// The root module of the crate this is part of: what `crate::` means.
    pub root: usize,
    /// On a crate's root: the crates it depends on, by the name it uses for each.
    pub externs: HashMap<String, usize>,
    pub types: HashMap<String, Res>,
    pub values: HashMap<String, Res>,
    /// `use` declarations: the name they bind, and the path it comes from.
    pub uses: Vec<(String, Vec<String>)>,
    pub globs: Vec<Vec<String>>,
}

#[derive(Default)]
pub struct Program {
    pub mods: Vec<Module>,
    pub fns: Vec<FnDef>,
    pub adts: Vec<AdtDef>,
    pub consts: Vec<ConstDef>,
    pub impls: Vec<ImplDef>,
    pub traits: Vec<TraitDef>,
    pub aliases: Vec<AliasDef>,
}

/// What a path resolved to.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Item(Res),
    /// Something the standard library supplies, by its path as written (`HashMap`, `std::cmp::max`).
    Std(Vec<String>),
    /// An item followed by more segments: a type's associated function, `Type::name`.
    Assoc(Res, Vec<String>),
    Nothing,
}

impl Program {
    /// A type declared in `prelude.rs`.
    pub fn std_adt(&self, name: &str) -> Option<usize> {
        let Some(Res::Mod(m)) = self.mods.first()?.types.get("__std") else { return None };
        match self.mods[*m].types.get(name) {
            Some(Res::Adt(a)) => Some(*a),
            _ => None,
        }
    }

    /// Adds a dependency's crate and returns its root module.
    pub fn add_crate(&mut self, name: &str, items: &[Item]) -> usize {
        let id = self.mods.len();
        self.mods.push(Module { name: name.into(), root: id, ..Default::default() });
        self.collect(items, id, false);
        id
    }

    pub fn build(items: &[Item], tests: bool) -> Program {
        let mut p = Program::default();
        p.mods.push(Module { name: "crate".into(), ..Default::default() });
        p.collect(items, 0, tests);
        p
    }

    fn collect(&mut self, items: &[Item], m: usize, tests: bool) {
        for item in items {
            if !tests && item.attrs.iter().any(|a| a.name == "test") {
                continue;
            }
            match &item.kind {
                ItemKind::Fn(f) => {
                    let id = self.add_fn(f.clone(), m, None, None, item.line, item.public);
                    self.mods[m].values.insert(f.name.clone(), Res::Fn(id));
                }
                ItemKind::Struct(s) => {
                    let id = self.adts.len();
                    self.adts.push(AdtDef {
                        name: s.name.clone(),
                        module: m,
                        generics: s.generics.params.iter().map(|(n, _)| n.clone()).collect(),
                        body: AdtBody::Struct(s.fields.clone()),
                        derives: derives(&item.attrs),
                        line: item.line,
                    });
                    self.mods[m].types.insert(s.name.clone(), Res::Adt(id));
                    if !matches!(s.fields, Fields::Named(_)) {
                        self.mods[m].values.insert(s.name.clone(), Res::Ctor(id));
                    }
                }
                ItemKind::Enum(e) => {
                    let id = self.adts.len();
                    let mut next = 0i64;
                    let variants = e
                        .variants
                        .iter()
                        .map(|(n, f, d)| {
                            let disc = match d {
                                Some(Expr { kind: ExprKind::Lit(Lit::Int(v, _)), .. }) => v.parse().ok(),
                                Some(Expr { kind: ExprKind::Unary("-", inner), .. }) => match &inner.kind {
                                    ExprKind::Lit(Lit::Int(v, _)) => v.parse::<i64>().ok().map(|v| -v),
                                    _ => None,
                                },
                                _ => None,
                            }
                            .unwrap_or(next);
                            next = disc + 1;
                            Variant { name: n.clone(), fields: f.clone(), disc: Some(disc) }
                        })
                        .collect();
                    self.adts.push(AdtDef {
                        name: e.name.clone(),
                        module: m,
                        generics: e.generics.params.iter().map(|(n, _)| n.clone()).collect(),
                        body: AdtBody::Enum(variants),
                        derives: derives(&item.attrs),
                        line: item.line,
                    });
                    self.mods[m].types.insert(e.name.clone(), Res::Adt(id));
                }
                ItemKind::Impl(im) => {
                    let id = self.impls.len();
                    self.impls.push(ImplDef {
                        module: m,
                        generics: im.generics.clone(),
                        trait_path: im.trait_path.clone(),
                        target: im.target.clone(),
                        fns: HashMap::new(),
                        consts: HashMap::new(),
                        assoc_types: HashMap::new(),
                        line: item.line,
                    });
                    for it in &im.items {
                        match &it.kind {
                            ItemKind::Fn(f) => {
                                let fid = self.add_fn(f.clone(), m, Some(id), None, it.line, it.public);
                                self.impls[id].fns.insert(f.name.clone(), fid);
                            }
                            ItemKind::Const { name, ty, value } => {
                                let cid = self.consts.len();
                                self.consts.push(ConstDef { name: name.clone(), ty: ty.clone(), value: value.clone(), module: m, line: it.line });
                                self.impls[id].consts.insert(name.clone(), cid);
                            }
                            ItemKind::TypeAlias { name, ty, .. } => {
                                self.impls[id].assoc_types.insert(name.clone(), ty.clone());
                            }
                            _ => {}
                        }
                    }
                }
                ItemKind::Trait(t) => {
                    let id = self.traits.len();
                    self.traits.push(TraitDef { name: t.name.clone(), module: m, fns: HashMap::new(), consts: HashMap::new(), line: item.line });
                    for it in &t.items {
                        match &it.kind {
                            ItemKind::Fn(f) => {
                                let fid = self.add_fn(f.clone(), m, None, Some(id), it.line, true);
                                self.traits[id].fns.insert(f.name.clone(), fid);
                            }
                            ItemKind::Const { name, ty, value } => {
                                let cid = self.consts.len();
                                self.consts.push(ConstDef { name: name.clone(), ty: ty.clone(), value: value.clone(), module: m, line: it.line });
                                self.traits[id].consts.insert(name.clone(), cid);
                            }
                            _ => {}
                        }
                    }
                    self.mods[m].types.insert(t.name.clone(), Res::Trait(id));
                }
                ItemKind::Const { name, ty, value } => {
                    let id = self.consts.len();
                    self.consts.push(ConstDef { name: name.clone(), ty: ty.clone(), value: value.clone(), module: m, line: item.line });
                    self.mods[m].values.insert(name.clone(), Res::Const(id));
                }
                ItemKind::Mod { name, items } if name.ends_with('!') => self.collect(items, m, tests),
                ItemKind::Mod { name, items } => {
                    let id = self.mods.len();
                    let root = self.mods[m].root;
                    self.mods.push(Module { name: name.clone(), parent: Some(m), root, ..Default::default() });
                    self.mods[m].types.insert(name.clone(), Res::Mod(id));
                    self.collect(items, id, tests);
                }
                ItemKind::Use(entries) => {
                    for e in entries {
                        if e.alias == "*" {
                            self.mods[m].globs.push(e.path.clone());
                        } else if e.alias != "_" {
                            self.mods[m].uses.push((e.alias.clone(), e.path.clone()));
                        }
                    }
                }
                ItemKind::TypeAlias { name, generics, ty } => {
                    let id = self.aliases.len();
                    self.aliases.push(AliasDef { generics: generics.clone(), ty: ty.clone(), module: m });
                    self.mods[m].types.insert(name.clone(), Res::Alias(id));
                }
                ItemKind::MacroRules { .. } => {}
            }
            // Items inside function bodies live in the module around them.
            self.collect_inner(item, m, tests);
        }
    }

    fn collect_inner(&mut self, item: &Item, m: usize, tests: bool) {
        let mut inner: Vec<Item> = Vec::new();
        match &item.kind {
            ItemKind::Fn(f) => {
                if let Some(b) = &f.body {
                    items_in_block(b, &mut inner);
                }
            }
            ItemKind::Impl(im) => {
                for it in &im.items {
                    if let ItemKind::Fn(f) = &it.kind
                        && let Some(b) = &f.body
                    {
                        items_in_block(b, &mut inner);
                    }
                }
            }
            _ => {}
        }
        if !inner.is_empty() {
            self.collect(&inner, m, tests);
        }
    }

    fn add_fn(&mut self, decl: FnDecl, module: usize, impl_id: Option<usize>, trait_id: Option<usize>, line: u32, public: bool) -> usize {
        self.fns.push(FnDef { name: decl.name.clone(), decl, module, impl_id, trait_id, line, public });
        self.fns.len() - 1
    }

    // ---- resolution ----

    fn lookup_in(&self, m: usize, name: &str, values: bool, depth: u32) -> Option<Res> {
        if depth > 16 {
            return None;
        }
        let module = &self.mods[m];
        let table = if values { &module.values } else { &module.types };
        if let Some(r) = table.get(name) {
            return Some(*r);
        }
        for (alias, path) in &module.uses {
            if alias == name {
                // The same name may be imported as a type and as a value.
                if let Found::Item(r) = self.resolve_from(m, path, values, depth + 1) {
                    return Some(r);
                }
            }
        }
        for path in &module.globs {
            if let Found::Item(target) = self.resolve_from(m, path, false, depth + 1) {
                match target {
                    Res::Mod(g) if g != m => {
                        if let Some(r) = self.lookup_in(g, name, values, depth + 1) {
                            return Some(r);
                        }
                    }
                    Res::Adt(id) => {
                        if let AdtBody::Enum(vs) = &self.adts[id].body
                            && let Some(i) = vs.iter().position(|v| v.name == name)
                            && values
                        {
                            return Some(Res::Variant(id, i));
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// Resolves a path whose first segment is looked up from module `m`.
    pub fn resolve_from(&self, m: usize, segs: &[String], values: bool, depth: u32) -> Found {
        if segs.is_empty() {
            return Found::Item(Res::Mod(m));
        }
        let mut cur: Option<Res> = None;
        let mut i = 0;
        // The root of the path.
        match segs[0].as_str() {
            "crate" => {
                cur = Some(Res::Mod(self.mods[m].root));
                i = 1;
            }
            "self" => {
                cur = Some(Res::Mod(m));
                i = 1;
            }
            "super" => {
                let mut at = m;
                while i < segs.len() && segs[i] == "super" {
                    at = self.mods[at].parent.unwrap_or(0);
                    i += 1;
                }
                cur = Some(Res::Mod(at));
            }
            _ => {}
        }
        while i < segs.len() {
            let name = &segs[i];
            let last = i + 1 == segs.len();
            let want_values = values && last;
            let next = match cur {
                None => {
                    let found = self.lookup_in(m, name, want_values, depth).or_else(|| if want_values { None } else { self.lookup_in(m, name, false, depth) });
                    // A path like `Shape::Circle` starts at a type; `foo()` at a value.
                    found
                        .or_else(|| if !last { self.lookup_in(m, name, false, depth) } else { self.lookup_in(m, name, !values, depth) })
                        // Then the crates this one depends on.
                        .or_else(|| self.mods[self.mods[m].root].externs.get(name).map(|r| Res::Mod(*r)))
                }
                Some(Res::Mod(g)) => self.lookup_in(g, name, want_values, depth).or_else(|| self.lookup_in(g, name, !want_values, depth)),
                Some(Res::Adt(id)) => {
                    if let AdtBody::Enum(vs) = &self.adts[id].body
                        && let Some(v) = vs.iter().position(|v| &v.name == name)
                    {
                        Some(Res::Variant(id, v))
                    } else {
                        return Found::Assoc(Res::Adt(id), segs[i..].to_vec());
                    }
                }
                Some(other) => return Found::Assoc(other, segs[i..].to_vec()),
            };
            match next {
                Some(r) => cur = Some(r),
                None => {
                    return if cur.is_none() || matches!(cur, Some(Res::Mod(0)) if segs[0] == "crate" && false) {
                        Found::Std(segs[i..].to_vec())
                    } else {
                        Found::Nothing
                    };
                }
            }
            i += 1;
        }
        match cur {
            Some(r) => Found::Item(r),
            None => Found::Nothing,
        }
    }

    pub fn resolve(&self, m: usize, path: &Path, values: bool) -> Found {
        let segs: Vec<String> = path.segs.iter().map(|s| s.name.clone()).collect();
        self.resolve_from(m, &segs, values, 0)
    }
}

fn derives(attrs: &[Attr]) -> Vec<String> {
    attrs.iter().filter(|a| a.name == "derive").flat_map(|a| a.args.iter().cloned()).collect()
}

fn items_in_block(b: &Block, out: &mut Vec<Item>) {
    for s in &b.stmts {
        match s {
            Stmt::Item(i) => out.push(i.clone()),
            Stmt::Expr(e) => items_in_expr(e, out),
            Stmt::Let { init: Some(e), .. } => items_in_expr(e, out),
            _ => {}
        }
    }
    if let Some(t) = &b.tail {
        items_in_expr(t, out);
    }
}

fn items_in_expr(e: &Expr, out: &mut Vec<Item>) {
    match &e.kind {
        ExprKind::Block(b, _) | ExprKind::Loop(b, _) | ExprKind::While(_, b, _) | ExprKind::For(_, _, b, _) => items_in_block(b, out),
        ExprKind::If(_, t, o) => {
            items_in_block(t, out);
            if let Some(o) = o {
                items_in_expr(o, out);
            }
        }
        ExprKind::Match(_, arms) => arms.iter().for_each(|a| items_in_expr(&a.body, out)),
        _ => {}
    }
}

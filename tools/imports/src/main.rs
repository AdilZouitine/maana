#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};
use syn::{ItemMod, UseTree, visit::Visit};

type Graph = BTreeMap<String, BTreeSet<String>>;

#[derive(Default)]
struct Paths {
    modules: Vec<String>,
    imports: Vec<(String, Vec<String>)>,
}

fn ident(id: &syn::Ident) -> String {
    id.to_string().trim_start_matches("r#").to_owned()
}

impl Paths {
    fn emit(&mut self, path: &[String]) {
        self.imports.push((self.modules.join("::"), path.to_vec()));
    }
    fn import(&mut self, path: &mut Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Group(group) => {
                for item in &group.items {
                    self.import(path, item);
                }
                return;
            }
            UseTree::Path(p) => {
                path.push(ident(&p.ident));
                self.import(path, &p.tree);
                path.pop();
                return;
            }
            UseTree::Name(n) => path.push(ident(&n.ident)),
            UseTree::Rename(r) => path.push(ident(&r.ident)),
            UseTree::Glob(_) => path.push("*".into()),
        }
        self.emit(path);
        path.pop();
    }
}

impl<'ast> Visit<'ast> for Paths {
    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        self.modules.push(ident(&item.ident));
        self.emit(&[]);
        syn::visit::visit_item_mod(self, item);
        self.modules.pop();
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.import(&mut Vec::new(), &item.tree);
    }

    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        self.emit(&[ident(&item.ident)]);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.segments.len() > 1 {
            self.emit(
                &path
                    .segments
                    .iter()
                    .map(|s| ident(&s.ident))
                    .collect::<Vec<_>>(),
            );
        }
        syn::visit::visit_path(self, path);
    }
}

fn collect(dir: &Path, paths: &mut Paths) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.path();
        ensure!(
            !entry.file_type()?.is_symlink(),
            "unexpected link {}",
            file.display()
        );
        let name = file
            .file_stem()
            .and_then(|n| n.to_str())
            .context("invalid source path")?;
        if file.is_dir() {
            paths.modules.push(name.into());
            collect(&file, paths)?;
            paths.modules.pop();
        } else if file.extension().is_some_and(|s| s == "rs") {
            let depth = paths.modules.len();
            if !matches!(name, "main" | "lib" | "mod") {
                paths.modules.push(name.into());
            }
            let tree = syn::parse_file(&fs::read_to_string(&file)?)
                .with_context(|| file.display().to_string())?;
            paths.visit_file(&tree);
            paths.modules.truncate(depth);
        }
    }
    Ok(())
}

fn edges(paths: Paths) -> Graph {
    let mut graph = Graph::new();
    for (origin, mut parts) in paths.imports {
        let mut scope: Vec<_> = origin.split("::").collect();
        if parts.is_empty() {
            continue;
        }
        match parts[0].as_str() {
            "crate" => {
                scope.truncate(1);
                parts.remove(0);
            }
            "self" => {
                parts.remove(0);
            }
            "super" => {
                while parts.first().is_some_and(|s| s == "super") {
                    scope.pop();
                    parts.remove(0);
                }
            }
            _ => scope.clear(),
        }
        let target = scope
            .into_iter()
            .chain(parts.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("::");
        graph.entry(origin).or_default().insert(target);
    }
    graph
}

fn check(graph: &Graph) -> Result<()> {
    for origin in graph.keys() {
        let mut seen = BTreeSet::new();
        let mut pending = vec![origin.as_str()];
        while let Some(node) = pending.pop() {
            if !seen.insert(node) {
                continue;
            }
            let mut source = origin.split("::");
            let package = source.next().context("missing source")?;
            let group = source.next();
            let mut dest = node.split("::");
            let dep = dest.next().context("missing dependency")?;
            let module = dest.next();
            let cross = matches!(dep, "maana-cli" | "maana-server") && dep != package;
            let restricted = package == "maana-core" || group == Some("application");
            let system = dep == "std"
                && matches!(
                    module,
                    Some("fs" | "net" | "env" | "io" | "os" | "thread" | "process")
                );
            let infra = matches!(
                dep,
                "sqlx" | "axum" | "rmcp" | "postgres" | "reqwest" | "tokio" | "hyper" | "diesel"
            ) || dep.starts_with("sqlx-")
                || module == Some("adapters");
            let sibling =
                group == Some("adapters") && module == group && source.next() != dest.next();
            ensure!(
                !(cross || sibling || restricted && (infra || system)),
                "forbidden import from {origin} to {node}"
            );
            let mut key = node;
            loop {
                if let Some(deps) = graph.get(key) {
                    pending.extend(deps.iter().map(String::as_str));
                    break;
                }
                let Some((parent, _)) = key.rsplit_once("::") else {
                    break;
                };
                key = parent;
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--format-version=1",
            "--locked",
            "--all-features",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let data: Value = serde_json::from_slice(&output.stdout)?;
    let names: BTreeMap<_, _> = data["packages"]
        .as_array()
        .context("packages")?
        .iter()
        .map(|p| {
            Ok((
                p["id"].as_str().context("package ID")?,
                p["name"].as_str().context("package name")?,
            ))
        })
        .collect::<Result<_>>()?;
    let mut graph = Graph::new();
    for node in data["resolve"]["nodes"].as_array().context("nodes")? {
        let name = names[node["id"].as_str().context("node")?];
        for dep in node["deps"].as_array().context("deps")? {
            if dep["dep_kinds"]
                .as_array()
                .context("dependency kind")?
                .iter()
                .any(|k| k["kind"].is_null())
            {
                graph
                    .entry(name.into())
                    .or_default()
                    .insert(names[dep["pkg"].as_str().context("dependency")?].into());
            }
        }
    }
    check(&graph)?;
    for package in ["maana-core", "maana-cli", "maana-server"] {
        let mut paths = Paths {
            modules: vec![package.into()],
            ..Default::default()
        };
        collect(
            Path::new("crates").join(package).join("src").as_path(),
            &mut paths,
        )?;
        check(&edges(paths))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_direct_and_indirect_dependencies() {
        for src in [
            "use std::{fs as files, net};",
            "mod helper {use sqlx::Pool;}",
        ] {
            let mut paths = Paths {
                modules: vec!["maana-core".into()],
                ..Default::default()
            };
            paths.visit_file(&syn::parse_file(src).unwrap());
            assert!(check(&edges(paths)).is_err());
        }
        for (start, end) in [
            ("maana-core", "sqlx"),
            ("maana-server", "maana-cli"),
            ("maana-cli", "maana-server"),
        ] {
            let graph = Graph::from([
                (start.into(), BTreeSet::from(["bridge".into()])),
                ("bridge".into(), BTreeSet::from([end.into()])),
            ]);
            assert!(check(&graph).is_err());
        }
    }
    #[test]
    fn checks_inline_and_transitive_module_paths() {
        for (src, ok) in [
            (
                "mod application { use crate::helper::f; } mod helper {use crate::adapters::http;}",
                false,
            ),
            ("mod adapters {mod a { use super::b::Thing; }}", false),
            (
                "mod adapters {mod a { use crate::application::Thing; }}",
                true,
            ),
            ("mod a {use crate::b;} mod b {use crate::a;}", true),
        ] {
            let mut paths = Paths {
                modules: vec!["maana-cli".into()],
                ..Default::default()
            };
            paths.visit_file(&syn::parse_file(src).unwrap());
            assert_eq!(check(&edges(paths)).is_ok(), ok, "{src}");
        }
    }
}

#![forbid(unsafe_code)]
//! Emit tab-separated file, inline module and Rust path triples.
use std::{env, fs, process::ExitCode};
use syn::{ItemMod, UseTree, visit::Visit};

struct Paths {
    file: String,
    modules: Vec<String>,
}

fn ident(id: &syn::Ident) -> String {
    id.to_string().trim_start_matches("r#").to_owned()
}

impl Paths {
    fn emit(&self, path: &[String]) {
        println!(
            "{}\t{}\t{}",
            self.file,
            self.modules.join("::"),
            path.join("::")
        );
    }

    fn import(&self, path: &mut Vec<String>, tree: &UseTree) {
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

fn main() -> ExitCode {
    for file in env::args().skip(1) {
        let body = match fs::read_to_string(&file) {
            Ok(body) => body,
            Err(error) => {
                eprintln!("{file}: {error}");
                return ExitCode::FAILURE;
            }
        };
        match syn::parse_file(&body) {
            Ok(tree) => Paths {
                file,
                modules: vec![],
            }
            .visit_file(&tree),
            Err(error) => {
                eprintln!("{file}: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::{ExportKind, ProjectIndex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InheritedMember {
    pub name: String,
    pub kind: String,
    pub origin: Option<PathBuf>,
    pub overridden: bool,
}

fn declaration_name(line: &str) -> Option<(&str, String)> {
    let line = line.trim();
    for keyword in ["attr", "event", "const", "alias", "func"] {
        if let Some(rest) = line.strip_prefix(keyword) {
            let rest = rest.trim_start();
            let name = rest
                .split(|ch: char| ch == ':' || ch == '=' || ch.is_whitespace() || ch == '(')
                .next()?;
            if !name.is_empty() {
                return Some((keyword, name.to_string()));
            }
        }
    }
    if let Some(rest) = line.strip_prefix("def ") {
        let name = rest
            .split(|ch: char| ch == '(' || ch.is_whitespace())
            .next()?;
        if !name.is_empty() {
            return Some(("def", name.to_string()));
        }
    }
    None
}

fn declaration_base(line: &str) -> Option<String> {
    let line = line.trim();
    if let Some(rest) = line
        .strip_prefix("enamldef ")
        .or_else(|| line.strip_prefix("class "))
    {
        let rest = rest.trim();
        let open = rest.find('(')?;
        let close = rest.find(')')?;
        let base = rest[open + 1..close].split(',').next()?.trim();
        if !base.is_empty() {
            return Some(base.to_string());
        }
    }
    None
}

fn find_type_path(
    index: &ProjectIndex,
    name: &str,
) -> Option<(PathBuf, u32, u32)> {
    let mut candidates = Vec::new();
    for (path, file) in index.entries() {
        for export in &file.exports {
            if export.name == name
                && matches!(
                    export.kind,
                    ExportKind::EnamlDef
                        | ExportKind::PythonClass
                        | ExportKind::Template
                )
            {
                candidates.push((
                    PathBuf::from(path),
                    export.start,
                    export.end,
                ));
            }
        }
    }
    if candidates.len() == 1 {
        Some(candidates[0].clone())
    } else {
        None
    }
}

fn member_map_for_source(
    path: &Path,
    text: &str,
) -> BTreeMap<String, InheritedMember> {
    let mut result = BTreeMap::new();
    for line in text.lines() {
        if let Some((kind, name)) = declaration_name(line) {
            result.insert(
                name.clone(),
                InheritedMember {
                    name,
                    kind: kind.to_string(),
                    origin: Some(path.to_path_buf()),
                    overridden: false,
                },
            );
        }
    }
    result
}

pub fn inherited_members(
    index: &ProjectIndex,
    file: &Path,
    type_name: &str,
) -> Vec<InheritedMember> {
    let mut seen = BTreeSet::new();
    let mut members = BTreeMap::new();

    fn visit(
        index: &ProjectIndex,
        name: &str,
        seen: &mut BTreeSet<String>,
        members: &mut BTreeMap<String, InheritedMember>,
    ) {
        if !seen.insert(name.to_string()) {
            return;
        }
        let Some((path, _, _)) = find_type_path(index, name) else {
            return;
        };
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };

        let mut bases = Vec::new();
        for line in text.lines() {
            if let Some(base) = declaration_base(line) {
                bases.push(base);
                break;
            }
        }

        for base in bases {
            visit(index, &base, seen, members);
        }

        let local = member_map_for_source(&path, &text);
        for (name, mut member) in local {
            member.overridden = members.contains_key(&name);
            if member.overridden {
                member.kind = format!("override {}", member.kind);
            }
            members.insert(name, member);
        }
    }

    visit(index, type_name, &mut seen, &mut members);

    if let Ok(text) = fs::read_to_string(file) {
        let _ = text;
    }
    members
        .into_iter()
        .map(|(_, member)| member)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::inherited_members;
    use crate::ProjectIndex;
    use std::fs;

    #[test]
    fn inherited_member_lookup_handles_overrides_missing_bases_and_cycles() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-inheritance-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let base = root.join("base.enaml");
        let child = root.join("child.enaml");
        let python = root.join("model.py");
        fs::write(
            &base,
            "enamldef BaseWindow(Window):\n    attr title: str\n    func update(self):\n        pass\n",
        )
        .unwrap();
        fs::write(
            &child,
            "enamldef ChildWindow(BaseWindow):\n    attr title: str\n",
        )
        .unwrap();
        fs::write(&python, "class Model(Base):\n    def update(self):\n        pass\n").unwrap();

        let mut index = ProjectIndex::new();
        index.reindex_paths(&[base.clone(), child.clone(), python.clone()]);

        let members = inherited_members(&index, &child, "ChildWindow");
        assert!(members.iter().any(|member| member.name == "title"));
        assert!(members.iter().any(|member| member.name == "update"));
        assert!(members.iter().any(|member| member.overridden));

        let missing = inherited_members(&index, &python, "Model");
        assert!(missing.iter().any(|member| member.name == "update"));

        fs::write(
            &child,
            "enamldef ChildWindow(ChildWindow):\n    attr title: str\n",
        )
        .unwrap();
        let mut index = ProjectIndex::new();
        index.reindex_paths(&[child.clone()]);
        let cyc = inherited_members(&index, &child, "ChildWindow");
        assert!(cyc.iter().any(|member| member.name == "title"));

        let _ = fs::remove_dir_all(root);
    }
}

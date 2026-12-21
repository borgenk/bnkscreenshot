//! The layer direction. Rust checks no direction between modules of one
//! crate, so these tests read the sources: every crate:: path under the
//! platform layer names the platform, and every one under the render layer
//! names the render layer or the platform. A grouped import names each of its
//! members, and subfolders are read too.

use std::path::{Path, PathBuf};

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The name s starts with, or its first character when it starts with none,
/// so a glob reads as *.
fn leading_name(s: &str) -> String {
    let name: String = s.chars().take_while(|&c| is_ident(c)).collect();
    if name.is_empty() {
        s.chars().take(1).collect()
    } else {
        name
    }
}

/// The first segment of each member of the group whose body follows its
/// opening brace: a, b::c and d::{e, f} give a, b and d.
fn group_members(body: &str) -> Vec<String> {
    let mut depth = 1;
    let mut top = String::new();
    for c in body.chars() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ if depth == 1 => top.push(c),
            _ => {}
        }
    }
    top.split(',')
        .map(str::trim)
        .filter(|member| !member.is_empty())
        .map(leading_name)
        .collect()
}

/// The first segment of every crate:: path in src, with the line it starts
/// on. Lines that start with // are skipped, so comments may name any module.
fn crate_paths(src: &str) -> Vec<(usize, String)> {
    let code: Vec<&str> = src
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("//") {
                ""
            } else {
                line
            }
        })
        .collect();
    let code = code.join("\n");
    let mut found = Vec::new();
    for (at, _) in code.match_indices("crate::") {
        // The keyword, not the end of a longer name. $crate counts.
        if code[..at].chars().next_back().is_some_and(is_ident) {
            continue;
        }
        let line = code[..at].matches('\n').count() + 1;
        let rest = code[at + "crate::".len()..].trim_start();
        match rest.strip_prefix('{') {
            Some(body) => found.extend(group_members(body).into_iter().map(|name| (line, name))),
            None => found.push((line, leading_name(rest))),
        }
    }
    found
}

/// Every .rs file under dir, subfolders included.
fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("read a layer folder") {
            let path = entry.expect("a layer folder entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Every crate:: path under src/layer whose first segment is not in allowed,
/// as file:line: crate::name.
fn reaches_outside(layer: &str, allowed: &[&str]) -> Vec<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for path in sources(&src.join(layer)) {
        let text = std::fs::read_to_string(&path).expect("read a layer source");
        let file = path
            .strip_prefix(&src)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (line, name) in crate_paths(&text) {
            if !allowed.contains(&name.as_str()) {
                offenders.push(format!("{file}:{line}: crate::{name}"));
            }
        }
    }
    offenders
}

#[cfg(test)]
mod tests {
    use crate::dev::layers::*;

    #[test]
    fn platform_only_depends_on_itself() {
        let offenders = reaches_outside("platform", &["platform"]);
        assert!(
            offenders.is_empty(),
            "platform modules must not reach outside the layer:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn render_only_depends_on_platform_and_itself() {
        let offenders = reaches_outside("render", &["render", "platform"]);
        assert!(
            offenders.is_empty(),
            "render must depend only on itself and platform:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn every_member_of_a_group_and_a_glob_count_and_comments_do_not() {
        let src = "\
use crate::platform::wire;
use crate::{app, platform::{conn, ffi}};
use crate::{
    // crate::commented
    session,
    style::Tool,
};
use crate::*;
let x = othercrate::y;
// crate::commented
$crate::render::text
";
        let found = crate_paths(src);
        let found: Vec<(usize, &str)> = found
            .iter()
            .map(|(line, name)| (*line, name.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (1, "platform"),
                (2, "app"),
                (2, "platform"),
                (3, "session"),
                (3, "style"),
                (8, "*"),
                (11, "render"),
            ]
        );
    }
}

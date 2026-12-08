//! Exclusion rules for the directory walk.
//!
//! Patterns come from three places, in increasing priority:
//!
//! 1. built-in project directories (`node_modules`, `target`, ...),
//! 2. app-level patterns (a CLI flag or the Settings list in the GUI),
//! 3. a per-folder `.findsideignore` file.
//!
//! The syntax is a small, explicit subset of `.gitignore`:
//!
//! - blank lines and `#` comments are ignored,
//! - a leading `!` re-includes a previously excluded path,
//! - a trailing `/` matches directories only,
//! - a leading `/` anchors the pattern to the indexed folder root,
//! - a pattern without `/` matches any path component (so `*.log` matches at
//!   any depth and `node_modules` matches a directory at any depth),
//! - a pattern with `/` is relative to the indexed folder,
//! - `*` and `?` match within one component; `**` spans components.
//!
//! Directory matches prune the walk, so a negated rule cannot re-include a file
//! whose parent directory was already pruned. This is the same limitation as
//! `.gitignore` and keeps excluded trees cheap to skip.

use std::path::{Path, PathBuf};

use super::scan::describe_io_error;

/// Project directories that almost never belong in a content index.
pub const DEFAULT_PATTERNS: &[&str] = &[
    "node_modules/",
    "target/",
    "dist/",
    "DerivedData/",
    ".git/",
    ".build/",
    "~$*",
];

pub struct Loaded {
    pub excludes: Excludes,
    /// Effective patterns in priority order, for status output.
    pub patterns: Vec<String>,
    /// A `.findsideignore` that exists but could not be read.
    pub error: Option<(PathBuf, String)>,
}

pub struct Excludes {
    rules: Vec<Rule>,
}

struct Rule {
    segments: Vec<String>,
    negated: bool,
    dir_only: bool,
    anchored: bool,
    has_slash: bool,
}

impl Excludes {
    /// Read the defaults, then `extra`, then the folder's `.findsideignore`.
    /// A missing ignore file is normal; an unreadable one is reported so the
    /// caller can disable pruning for that pass.
    pub fn load(root: &Path, extra: &[String]) -> Loaded {
        let mut patterns: Vec<String> = DEFAULT_PATTERNS.iter().map(|p| (*p).to_string()).collect();
        patterns.extend(
            extra
                .iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty()),
        );
        let mut error = None;

        let ignore_path = root.join(".findsideignore");
        match std::fs::read_to_string(&ignore_path) {
            Ok(text) => {
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    patterns.push(line.to_string());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                error = Some((ignore_path, describe_io_error(&err)));
            }
        }

        let rules = patterns
            .iter()
            .filter_map(|pattern| Rule::parse(pattern))
            .collect();
        Loaded {
            excludes: Self { rules },
            patterns,
            error,
        }
    }

    /// Last matching rule wins, which lets a later `!pattern` re-include an
    /// earlier match.
    pub fn is_excluded(&self, relative: &Path, is_dir: bool) -> bool {
        if relative.as_os_str().is_empty() {
            return false;
        }
        let components: Vec<&str> = relative
            .iter()
            .filter_map(|component| component.to_str())
            .collect();
        if components.is_empty() {
            return false;
        }

        let mut excluded = false;
        for rule in &self.rules {
            if rule.matches(&components, is_dir) {
                excluded = !rule.negated;
            }
        }
        excluded
    }
}

impl Rule {
    fn parse(pattern: &str) -> Option<Self> {
        let mut pattern = pattern.trim();
        if pattern.is_empty() || pattern.starts_with('#') {
            return None;
        }

        let negated = pattern.starts_with('!');
        if negated {
            pattern = pattern[1..].trim_start();
        }
        let dir_only = pattern.ends_with('/');
        let anchored = pattern.starts_with('/');
        let pattern = pattern.trim_end_matches('/').trim_start_matches('/');
        if pattern.is_empty() {
            return None;
        }

        let segments: Vec<String> = pattern
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect();
        if segments.is_empty() {
            return None;
        }

        Some(Self {
            has_slash: segments.len() > 1,
            segments,
            negated,
            dir_only,
            anchored,
        })
    }

    fn matches(&self, components: &[&str], is_dir: bool) -> bool {
        if self.has_slash || self.anchored {
            // A folder pattern also excludes everything inside it, so test
            // every path prefix and treat all but the final component as a
            // directory. Anchored patterns always start at the folder root.
            for length in 1..=components.len() {
                if !glob_path(&self.segments, &components[..length]) {
                    continue;
                }
                let prefix_is_dir = length < components.len() || is_dir;
                if !self.dir_only || prefix_is_dir {
                    return true;
                }
            }
            false
        } else {
            // A bare pattern applies to every component, so it can match a
            // directory on the way down as well as a file directly.
            for (index, component) in components.iter().enumerate() {
                if !glob_component(&self.segments[0], component) {
                    continue;
                }
                let component_is_dir = index + 1 < components.len() || is_dir;
                if !self.dir_only || component_is_dir {
                    return true;
                }
            }
            false
        }
    }
}

/// Match pattern components against a whole relative path. `**` matches zero
/// or more components, so `**/build` also matches `build` at the root.
fn glob_path(pattern: &[String], components: &[&str]) -> bool {
    let Some((head, rest)) = pattern.split_first() else {
        return components.is_empty();
    };

    if head == "**" {
        if glob_path(rest, components) {
            return true;
        }
        return (0..components.len()).any(|index| glob_path(rest, &components[index + 1..]));
    }

    let Some((component, tail)) = components.split_first() else {
        return false;
    };
    glob_component(head, component) && glob_path(rest, tail)
}

/// Case-insensitive `*` / `?` matcher for one path component. macOS volumes are
/// usually case-insensitive, so exclusion patterns should behave that way too.
fn glob_component(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let text: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();

    let (mut p, mut t) = (0, 0);
    let (mut star, mut resume) = (None, 0);

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            resume = t;
            p += 1;
        } else if let Some(star_index) = star {
            resume += 1;
            p = star_index + 1;
            t = resume;
        } else {
            return false;
        }
    }

    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "findside-ignore-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn defaults_exclude_project_directories_at_any_depth() {
        let root = temp_dir("defaults");
        let loaded = Excludes::load(&root, &[]);
        let e = &loaded.excludes;

        assert!(e.is_excluded(Path::new("node_modules"), true));
        assert!(e.is_excluded(Path::new("app/node_modules/pkg/index.js"), false));
        assert!(e.is_excluded(Path::new("target/debug/findside"), false));
        assert!(e.is_excluded(Path::new("dist/Findside.app"), true));
        assert!(e.is_excluded(Path::new("DerivedData/Build"), true));
        assert!(e.is_excluded(Path::new(".build/checkouts"), true));

        assert!(!e.is_excluded(Path::new("src/main.rs"), false));
        assert!(!e.is_excluded(Path::new("docs/target.md"), false));
        assert!(loaded.error.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn findsideignore_supports_globs_comments_and_negation() {
        let root = temp_dir("globs");
        fs::write(
            root.join(".findsideignore"),
            "# build artefacts\n*.tmp\nprivate/\nlogs/**/*.log\n!keep.tmp\n",
        )
        .unwrap();

        let loaded = Excludes::load(&root, &[]);
        let e = &loaded.excludes;

        assert!(e.is_excluded(Path::new("notes.tmp"), false));
        assert!(e.is_excluded(Path::new("nested/notes.tmp"), false));
        assert!(e.is_excluded(Path::new("private/secret.txt"), false));
        assert!(e.is_excluded(Path::new("logs/a/b/c.log"), false));
        // `**` also matches zero components.
        assert!(e.is_excluded(Path::new("logs/c.log"), false));
        assert!(!e.is_excluded(Path::new("other/c.log"), false));
        assert!(!e.is_excluded(Path::new("README.md"), false));

        // The later negation wins for the exact file, but not for others.
        assert!(!e.is_excluded(Path::new("keep.tmp"), false));
        assert!(e.is_excluded(Path::new("other.tmp"), false));

        assert!(loaded.patterns.iter().any(|p| p == "*.tmp"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn app_patterns_can_target_folders_and_extensions() {
        let root = temp_dir("app");
        let loaded = Excludes::load(
            &root,
            &[
                "*.log".to_string(),
                "Archive/2020".to_string(),
                "/build".to_string(),
            ],
        );
        let e = &loaded.excludes;

        assert!(e.is_excluded(Path::new("server.log"), false));
        assert!(e.is_excluded(Path::new("Archive/2020/report.pdf"), false));
        assert!(!e.is_excluded(Path::new("Archive/2021/report.pdf"), false));
        assert!(!e.is_excluded(Path::new("server.txt"), false));

        // A leading slash anchors to the indexed folder.
        assert!(e.is_excluded(Path::new("build/output.bin"), false));
        assert!(!e.is_excluded(Path::new("nested/build/output.bin"), false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn glob_component_is_case_insensitive_and_handles_double_star() {
        assert!(glob_component("*.PDF", "Report.pdf"));
        assert!(glob_component("a?c", "abc"));
        assert!(!glob_component("a?c", "abbc"));

        let pattern = vec!["**".to_string(), "build".to_string()];
        assert!(glob_path(&pattern, &["build"]));
        assert!(glob_path(&pattern, &["a", "b", "build"]));
        assert!(!glob_path(&pattern, &["build", "a"]));
    }
}

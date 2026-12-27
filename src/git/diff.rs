use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use similar::{ChangeTag, DiffOp, InlineChangeOptions, TextDiff};

use super::hunk::diff_fingerprint;
use super::runner::run_git_read;
use super::{
    DiffDocument, DiffLineKind, DiffRow, DiffSideLine, DiffSource, InlineRow, InlineSpan,
    resolve_repo_path,
};
use crate::media;

pub const MAX_AUTO_DIFF_BYTES: usize = 2 * 1024 * 1024;
const BINARY_PROBE_BYTES: usize = 8192;

#[derive(Debug)]
pub struct LoadedDiff {
    pub doc: DiffDocument,
    pub left_raw: String,
    pub right_raw: String,
    pub editor_seed: Option<String>,
    /// What git has of a working file; None when it is new, outside a repo or not text.
    pub base: Option<String>,
    /// Raw (before, after) bytes when the file is an image to preview.
    pub image_bytes: Option<(Vec<u8>, Vec<u8>)>,
}

pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    let limit = bytes.len().min(BINARY_PROBE_BYTES);
    bytes[..limit].contains(&0)
}

fn is_missing_git_object_err(err: &str) -> bool {
    let lower = err.to_lowercase();
    lower.contains("does not exist")
        || lower.contains("exists on disk")
        || lower.contains("path '")
        || lower.contains("not in '")
        || lower.contains("invalid object name")
        || lower.contains("bad file")
        || lower.contains("not a valid object name")
}

fn git_object_size(repo: &Path, spec: &str) -> Result<Option<u64>, String> {
    match run_git_read(repo, &["cat-file", "-s", spec]) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).trim().to_owned();
            Ok(text.parse::<u64>().ok())
        }
        Err(err) if is_missing_git_object_err(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_git_object_optional(repo: &Path, spec: &str) -> Result<Option<Vec<u8>>, String> {
    match run_git_read(repo, &["show", spec]) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if is_missing_git_object_err(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn working_file_size(repo: &Path, rel_path: &str) -> Result<Option<u64>, String> {
    let full = resolve_repo_path(repo, rel_path, false)?;
    match fs::symlink_metadata(&full) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("Failed to stat {}: {err}", full.display())),
    }
}

fn probe_working_file_binary(repo: &Path, rel_path: &str) -> bool {
    resolve_repo_path(repo, rel_path, false).is_ok_and(|full| is_binary_file(&full))
}

pub fn is_binary_file(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut buf = Vec::with_capacity(BINARY_PROBE_BYTES);
    let _ = file.take(BINARY_PROBE_BYTES as u64).read_to_end(&mut buf);
    is_binary_bytes(&buf)
}

fn read_working_file_optional(repo: &Path, rel_path: &str) -> Result<Vec<u8>, String> {
    let full = resolve_repo_path(repo, rel_path, false)?;
    match fs::read(&full) {
        Ok(bytes) => Ok(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(format!("Failed to read {}: {err}", full.display())),
    }
}

fn estimate_source_sizes(
    repo: &Path,
    source: &DiffSource,
) -> Result<(u64, Option<&'static str>), String> {
    let max_size = match source {
        DiffSource::Unstaged { path } | DiffSource::WorkingFile { path } => {
            let idx_size = git_object_size(repo, &format!(":0:{path}"))?;
            let left_size = match idx_size {
                Some(s) => s,
                None => git_object_size(repo, &format!("HEAD:{path}"))?.unwrap_or(0),
            };
            let right_size = working_file_size(repo, path)?.unwrap_or(0);
            left_size.max(right_size)
        }
        DiffSource::Staged { path, orig_path } => {
            let old_p = orig_path.as_deref().unwrap_or(path.as_str());
            let left_size = git_object_size(repo, &format!("HEAD:{old_p}"))?.unwrap_or(0);
            let right_size = git_object_size(repo, &format!(":0:{path}"))?.unwrap_or(0);
            left_size.max(right_size)
        }
        DiffSource::Untracked { path } | DiffSource::LooseFile { path } => {
            working_file_size(repo, path)?.unwrap_or(0)
        }
        DiffSource::CommitFile {
            hash,
            parent_hash,
            path,
            orig_path,
        } => {
            let old_p = orig_path.as_deref().unwrap_or(path.as_str());
            let left_size = match parent_hash {
                Some(p) => git_object_size(repo, &format!("{p}:{old_p}"))?.unwrap_or(0),
                None => 0,
            };
            let right_size = git_object_size(repo, &format!("{hash}:{path}"))?.unwrap_or(0);
            left_size.max(right_size)
        }
    };
    Ok((max_size, None))
}

pub fn load_diff(repo: &Path, source: DiffSource, force_large: bool) -> Result<LoadedDiff, String> {
    let file_path = source.file_path().to_owned();
    let (title, subtitle) = source_labels(&source);
    let is_image = media::is_image_path(&file_path);
    let auto_load_limit = if is_image {
        media::MAX_IMAGE_BYTES
    } else {
        MAX_AUTO_DIFF_BYTES
    };

    if !force_large {
        let (estimated_bytes, _) = estimate_source_sizes(repo, &source)?;
        if estimated_bytes > auto_load_limit as u64 {
            let is_binary = is_image
                || source
                    .working_path()
                    .is_some_and(|path| probe_working_file_binary(repo, path));
            return Ok(LoadedDiff {
                doc: DiffDocument {
                    title,
                    subtitle,
                    repo_root: repo.to_path_buf(),
                    file_path,
                    source,
                    rows: Vec::new(),
                    inline_rows: Vec::new(),
                    hunk_starts: Vec::new(),
                    inline_hunk_starts: Vec::new(),
                    additions: 0,
                    deletions: 0,
                    is_binary,
                    is_too_large: !is_binary,
                    is_valid_utf8: false,
                    file_size_bytes: estimated_bytes,
                    fingerprint: 0,
                },
                left_raw: String::new(),
                right_raw: String::new(),
                editor_seed: None,
                base: None,
                image_bytes: None,
            });
        }
    }

    let mut in_git = false;
    let (left_bytes, right_bytes) = match &source {
        DiffSource::Unstaged { path } | DiffSource::WorkingFile { path } => {
            let left = match read_git_object_optional(repo, &format!(":0:{path}"))? {
                Some(b) => Some(b),
                None => read_git_object_optional(repo, &format!("HEAD:{path}"))?,
            };
            in_git = left.is_some();
            let left = left.unwrap_or_default();
            let right = read_working_file_optional(repo, path)?;
            (left, right)
        }
        DiffSource::Staged { path, orig_path } => {
            let old_path = orig_path.as_deref().unwrap_or(path.as_str());
            let left =
                read_git_object_optional(repo, &format!("HEAD:{old_path}"))?.unwrap_or_default();
            let right = read_git_object_optional(repo, &format!(":0:{path}"))?.unwrap_or_default();
            (left, right)
        }
        DiffSource::Untracked { path } => {
            let right = read_working_file_optional(repo, path)?;
            (Vec::new(), right)
        }
        // No history to compare against: both sides are the file, so it shows unchanged.
        DiffSource::LooseFile { path } => {
            let right = read_working_file_optional(repo, path)?;
            (right.clone(), right)
        }
        DiffSource::CommitFile {
            hash,
            parent_hash,
            path,
            orig_path,
        } => {
            let old_path = orig_path.as_deref().unwrap_or(path.as_str());
            let left = match parent_hash {
                Some(parent) => read_git_object_optional(repo, &format!("{parent}:{old_path}"))?
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let right =
                read_git_object_optional(repo, &format!("{hash}:{path}"))?.unwrap_or_default();
            (left, right)
        }
    };

    let file_size_bytes = left_bytes.len().max(right_bytes.len()) as u64;
    let is_binary = is_image || is_binary_bytes(&left_bytes) || is_binary_bytes(&right_bytes);
    let is_too_large = !force_large && (file_size_bytes as usize > auto_load_limit);
    let right_is_utf8 = std::str::from_utf8(&right_bytes).is_ok();
    let left_is_utf8 = std::str::from_utf8(&left_bytes).is_ok();
    let is_valid_utf8 = left_is_utf8 && right_is_utf8;

    if is_binary || is_too_large {
        return Ok(LoadedDiff {
            doc: DiffDocument {
                title,
                subtitle,
                repo_root: repo.to_path_buf(),
                file_path,
                source,
                rows: Vec::new(),
                inline_rows: Vec::new(),
                hunk_starts: Vec::new(),
                inline_hunk_starts: Vec::new(),
                additions: 0,
                deletions: 0,
                is_binary,
                is_too_large,
                is_valid_utf8,
                file_size_bytes,
                fingerprint: 0,
            },
            left_raw: String::new(),
            right_raw: String::new(),
            editor_seed: None,
            base: None,
            image_bytes: (is_image && !is_too_large).then_some((left_bytes, right_bytes)),
        });
    }

    let left = String::from_utf8_lossy(&left_bytes).into_owned();
    let right = String::from_utf8_lossy(&right_bytes).into_owned();
    let editor_seed = if source.is_working_tree_editable() && right_is_utf8 {
        Some(right.clone())
    } else {
        None
    };

    let base = (in_git && left_is_utf8).then(|| left.clone());

    let doc = build_diff_document(
        title,
        subtitle,
        repo.to_path_buf(),
        file_path,
        source,
        &left,
        &right,
        file_size_bytes,
        is_valid_utf8,
    );

    Ok(LoadedDiff {
        doc,
        left_raw: left,
        right_raw: right,
        editor_seed,
        base,
        image_bytes: None,
    })
}

fn source_labels(source: &DiffSource) -> (String, String) {
    match source {
        DiffSource::Unstaged { path } => {
            (file_name_or_path(path), "Index <-> Working Tree".to_owned())
        }
        DiffSource::Staged { path, .. } => (
            format!("{} (Staged)", file_name_or_path(path)),
            "HEAD <-> Staged Index".to_owned(),
        ),
        DiffSource::Untracked { path } => (file_name_or_path(path), "Untracked File".to_owned()),
        DiffSource::WorkingFile { path } => {
            (file_name_or_path(path), "Working Tree File".to_owned())
        }
        DiffSource::LooseFile { path } => (file_name_or_path(path), "Workspace File".to_owned()),
        DiffSource::CommitFile {
            hash,
            parent_hash,
            path,
            ..
        } => {
            let short_hash: String = hash.chars().take(7).collect();
            let subtitle = match parent_hash {
                Some(p) => {
                    let short_p: String = p.chars().take(7).collect();
                    format!("{short_p}..{short_hash}")
                }
                None => format!("root..{short_hash}"),
            };
            (
                format!("{} ({short_hash})", file_name_or_path(path)),
                subtitle,
            )
        }
    }
}

fn file_name_or_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_owned()
}

fn strip_line_ending(s: &str) -> String {
    s.trim_end_matches(['\r', '\n']).to_owned()
}

fn clean_spans(iter: impl Iterator<Item = (bool, String)>) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    for (emphasized, raw) in iter {
        let cleaned = raw.trim_end_matches(['\r', '\n']).to_owned();
        if !cleaned.is_empty() {
            out.push(InlineSpan {
                text: cleaned,
                emphasized,
            });
        }
    }
    if out.is_empty() {
        out.push(InlineSpan {
            text: String::new(),
            emphasized: false,
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn build_diff_document(
    title: String,
    subtitle: String,
    repo_root: PathBuf,
    file_path: String,
    source: DiffSource,
    left_raw: &str,
    right_raw: &str,
    file_size_bytes: u64,
    is_valid_utf8: bool,
) -> DiffDocument {
    let diff = TextDiff::from_lines(left_raw, right_raw);

    let mut rows: Vec<DiffRow> = Vec::new();
    let mut inline_rows: Vec<InlineRow> = Vec::new();
    let mut hunk_starts: Vec<usize> = Vec::new();
    let mut inline_hunk_starts: Vec<usize> = Vec::new();
    let mut additions: usize = 0;
    let mut deletions: usize = 0;

    let mut inline_opts = InlineChangeOptions::new();
    inline_opts.semantic_cleanup(true);

    let mut in_hunk = false;

    for op in diff.ops() {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                in_hunk = false;
                for offset in 0..len {
                    let old_ln = old_index + offset + 1;
                    let new_ln = new_index + offset + 1;
                    let text =
                        strip_line_ending(diff.old_slice(old_index + offset).unwrap_or_default());
                    let span = InlineSpan {
                        text,
                        emphasized: false,
                    };
                    rows.push(DiffRow {
                        left: Some(DiffSideLine {
                            line_no: Some(old_ln),
                            spans: vec![span.clone()],
                            kind: DiffLineKind::Context,
                        }),
                        right: Some(DiffSideLine {
                            line_no: Some(new_ln),
                            spans: vec![span.clone()],
                            kind: DiffLineKind::Context,
                        }),
                    });
                    inline_rows.push(InlineRow {
                        old_line: Some(old_ln),
                        new_line: Some(new_ln),
                        spans: vec![span],
                        kind: DiffLineKind::Context,
                    });
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                if !in_hunk {
                    hunk_starts.push(rows.len());
                    inline_hunk_starts.push(inline_rows.len());
                    in_hunk = true;
                }
                for offset in 0..old_len {
                    let old_ln = old_index + offset + 1;
                    let text =
                        strip_line_ending(diff.old_slice(old_index + offset).unwrap_or_default());
                    let span = InlineSpan {
                        text,
                        emphasized: false,
                    };
                    deletions += 1;
                    rows.push(DiffRow {
                        left: Some(DiffSideLine {
                            line_no: Some(old_ln),
                            spans: vec![span.clone()],
                            kind: DiffLineKind::Removed,
                        }),
                        right: None,
                    });
                    inline_rows.push(InlineRow {
                        old_line: Some(old_ln),
                        new_line: None,
                        spans: vec![span],
                        kind: DiffLineKind::Removed,
                    });
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                if !in_hunk {
                    hunk_starts.push(rows.len());
                    inline_hunk_starts.push(inline_rows.len());
                    in_hunk = true;
                }
                for offset in 0..new_len {
                    let new_ln = new_index + offset + 1;
                    let text =
                        strip_line_ending(diff.new_slice(new_index + offset).unwrap_or_default());
                    let span = InlineSpan {
                        text,
                        emphasized: false,
                    };
                    additions += 1;
                    rows.push(DiffRow {
                        left: None,
                        right: Some(DiffSideLine {
                            line_no: Some(new_ln),
                            spans: vec![span.clone()],
                            kind: DiffLineKind::Added,
                        }),
                    });
                    inline_rows.push(InlineRow {
                        old_line: None,
                        new_line: Some(new_ln),
                        spans: vec![span],
                        kind: DiffLineKind::Added,
                    });
                }
            }
            DiffOp::Replace { .. } => {
                if !in_hunk {
                    hunk_starts.push(rows.len());
                    inline_hunk_starts.push(inline_rows.len());
                    in_hunk = true;
                }
                let mut left_lines: Vec<DiffSideLine> = Vec::new();
                let mut right_lines: Vec<DiffSideLine> = Vec::new();

                for change in diff.iter_inline_changes_with_options(op, inline_opts) {
                    let spans = clean_spans(
                        change
                            .iter_strings_lossy()
                            .map(|(emph, s)| (emph, s.into_owned())),
                    );
                    match change.tag() {
                        ChangeTag::Delete => {
                            deletions += 1;
                            left_lines.push(DiffSideLine {
                                line_no: change.old_index().map(|i| i + 1),
                                spans,
                                kind: DiffLineKind::Removed,
                            });
                        }
                        ChangeTag::Insert => {
                            additions += 1;
                            right_lines.push(DiffSideLine {
                                line_no: change.new_index().map(|i| i + 1),
                                spans,
                                kind: DiffLineKind::Added,
                            });
                        }
                        ChangeTag::Equal => {
                            let ln_old = change.old_index().map(|i| i + 1);
                            let ln_new = change.new_index().map(|i| i + 1);
                            left_lines.push(DiffSideLine {
                                line_no: ln_old,
                                spans: spans.clone(),
                                kind: DiffLineKind::Context,
                            });
                            right_lines.push(DiffSideLine {
                                line_no: ln_new,
                                spans,
                                kind: DiffLineKind::Context,
                            });
                        }
                    }
                }

                for l in &left_lines {
                    inline_rows.push(InlineRow {
                        old_line: l.line_no,
                        new_line: None,
                        spans: l.spans.clone(),
                        kind: l.kind,
                    });
                }
                for r in &right_lines {
                    inline_rows.push(InlineRow {
                        old_line: None,
                        new_line: r.line_no,
                        spans: r.spans.clone(),
                        kind: r.kind,
                    });
                }

                let max_len = left_lines.len().max(right_lines.len());
                let mut left_iter = left_lines.into_iter();
                let mut right_iter = right_lines.into_iter();
                for _ in 0..max_len {
                    rows.push(DiffRow {
                        left: left_iter.next(),
                        right: right_iter.next(),
                    });
                }
            }
        }
    }

    DiffDocument {
        title,
        subtitle,
        repo_root,
        file_path,
        source,
        rows,
        inline_rows,
        hunk_starts,
        inline_hunk_starts,
        additions,
        deletions,
        is_binary: false,
        is_too_large: false,
        is_valid_utf8,
        file_size_bytes,
        fingerprint: diff_fingerprint(left_raw, right_raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_git_repo(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitdeck_diff_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        let init = Command::new("git")
            .args(["init", "-b", "main"])
            .arg(&dir)
            .output()
            .unwrap();
        assert!(init.status.success());
        for args in [
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@local"],
            vec!["config", "commit.gpgsign", "false"],
        ] {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        dir
    }

    #[test]
    fn builds_split_rows_with_spacers_inline_highlights_and_hunks() {
        let left = "line1\nlet count = 1;\nremoved line\nline4\n";
        let right = "line1\nlet count = 2;\nline4\nadded line\n";
        let doc = build_diff_document(
            "test.ts".into(),
            "Index <-> Working Tree".into(),
            PathBuf::from("/tmp/repo"),
            "test.ts".into(),
            DiffSource::Unstaged {
                path: "test.ts".into(),
            },
            left,
            right,
            right.len() as u64,
            true,
        );

        assert!(!doc.is_binary);
        assert!(doc.is_valid_utf8);
        assert_eq!(doc.additions, 2);
        assert_eq!(doc.deletions, 2);
        assert_eq!(doc.hunk_starts, vec![1, 4]);
        assert_eq!(doc.rows.len(), 5);

        let r1_left = doc.rows[1].left.as_ref().unwrap();
        let r1_right = doc.rows[1].right.as_ref().unwrap();
        assert_eq!(r1_left.kind, DiffLineKind::Removed);
        assert_eq!(r1_right.kind, DiffLineKind::Added);
        assert!(r1_left.spans.iter().any(|s| s.emphasized));
        assert!(r1_right.spans.iter().any(|s| s.emphasized));

        assert!(doc.rows[2].left.is_some());
        assert!(doc.rows[2].right.is_none());
        assert!(doc.rows[4].left.is_none());
        assert!(doc.rows[4].right.is_some());
    }

    #[test]
    fn detects_binary_content() {
        assert!(is_binary_bytes(b"PNG\x00\x01\x02"));
        assert!(!is_binary_bytes(b"export const x = 42;\n"));
    }

    #[test]
    fn load_diff_handles_empty_staged_file_staged_rename_oversized_and_latin1() {
        let repo = make_temp_git_repo("edges");

        // Commit initial non-empty file and Latin-1 file
        fs::write(repo.join("old.txt"), "hello world\n").unwrap();
        fs::write(repo.join("latin1.txt"), b"caf\xe9\n").unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["add", "-A"])
            .output()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["commit", "-m", "init"])
            .output()
            .unwrap();

        // 1) Empty 0-byte file staged, then modified in working tree -> unstaged diff must compare against empty index (not HEAD)
        fs::write(repo.join("old.txt"), "").unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["add", "old.txt"])
            .output()
            .unwrap();
        fs::write(repo.join("old.txt"), "new line\n").unwrap();
        let unstaged = load_diff(
            &repo,
            DiffSource::Unstaged {
                path: "old.txt".into(),
            },
            false,
        )
        .unwrap();
        assert_eq!(unstaged.doc.additions, 1);
        assert_eq!(unstaged.doc.deletions, 0);
        assert_eq!(unstaged.base.as_deref(), Some(""), "what is staged");

        // 2) Staged rename diffs against HEAD:orig_path
        fs::write(repo.join("old.txt"), "hello world\n").unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["add", "old.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["mv", "old.txt", "renamed.txt"])
            .output()
            .unwrap();
        let staged_rename = load_diff(
            &repo,
            DiffSource::Staged {
                path: "renamed.txt".into(),
                orig_path: Some("old.txt".into()),
            },
            false,
        )
        .unwrap();
        assert_eq!(staged_rename.doc.additions, 0);
        assert_eq!(staged_rename.doc.deletions, 0);

        // 3) Oversized file is caught before loading diff
        let big = vec![b'a'; MAX_AUTO_DIFF_BYTES + 128];
        fs::write(repo.join("big.txt"), &big).unwrap();
        let big_res = load_diff(
            &repo,
            DiffSource::Untracked {
                path: "big.txt".into(),
            },
            false,
        )
        .unwrap();
        assert!(big_res.doc.is_too_large);
        assert!(big_res.editor_seed.is_none());

        fs::write(repo.join("new.txt"), "new\n").unwrap();
        for source in [
            DiffSource::Untracked {
                path: "new.txt".into(),
            },
            DiffSource::WorkingFile {
                path: "new.txt".into(),
            },
        ] {
            assert_eq!(load_diff(&repo, source, false).unwrap().base, None);
        }

        // 4) Non-UTF-8 Latin-1 file marks is_valid_utf8=false and forbids editor_seed
        let latin1_res = load_diff(
            &repo,
            DiffSource::Unstaged {
                path: "latin1.txt".into(),
            },
            false,
        )
        .unwrap();
        assert!(!latin1_res.doc.is_valid_utf8);
        assert!(latin1_res.editor_seed.is_none());

        let _ = fs::remove_dir_all(&repo);
    }
}

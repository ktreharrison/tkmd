use std::fs;
use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("read directory");
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

type CommentRun = (usize, Vec<String>);
type CommentLine = (usize, String);

fn scan_comments(src: &str) -> (Vec<CommentRun>, Vec<CommentLine>) {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut line_no = 1usize;
    let mut in_str = false;
    let mut in_raw_hashes: Option<usize> = None;

    let mut line_has_code = false;
    let mut standalone_comments: Vec<(usize, String)> = Vec::new();
    let mut all_comments: Vec<(usize, String)> = Vec::new();
    let mut block_comments: Vec<(usize, Vec<String>)> = Vec::new();

    while i < n {
        let b = bytes[i];

        if let Some(target_hashes) = in_raw_hashes {
            if b == b'"' {
                let mut hashes = 0usize;
                let mut j = i + 1;
                while j < n && bytes[j] == b'#' && hashes < target_hashes {
                    hashes += 1;
                    j += 1;
                }
                if hashes == target_hashes {
                    i = j;
                    in_raw_hashes = None;
                    continue;
                }
            }
            if b == b'\n' {
                line_no += 1;
                line_has_code = false;
            }
            i += 1;
            continue;
        }

        if in_str {
            if b == b'\\' && i + 1 < n {
                if bytes[i + 1] == b'\n' {
                    line_no += 1;
                    line_has_code = false;
                }
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            if b == b'\n' {
                line_no += 1;
                line_has_code = false;
            }
            i += 1;
            continue;
        }

        if b == b'r' && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut j = i + 1;
            while j < n && bytes[j] == b'#' {
                j += 1;
            }
            if j < n && bytes[j] == b'"' {
                in_raw_hashes = Some(j - (i + 1));
                line_has_code = true;
                i = j + 1;
                continue;
            }
        }

        if b == b'"' {
            in_str = true;
            line_has_code = true;
            i += 1;
            continue;
        }

        if b == b'\'' {
            if i + 3 < n && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
                line_has_code = true;
                i += 4;
                continue;
            }
            if i + 2 < n && bytes[i + 2] == b'\'' {
                line_has_code = true;
                i += 3;
                continue;
            }
            if i + 1 < n
                && bytes[i + 1] == b'\\'
                && let Some(rel) = src[i + 2..].find('\'')
                && rel <= 10
                && !src[i + 2..i + 2 + rel].contains('\n')
            {
                line_has_code = true;
                i = i + 2 + rel + 1;
                continue;
            }
        }

        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            let end = src[i..].find('\n').map_or(n, |rel| i + rel);
            let comment = src[i..end].trim().to_string();
            all_comments.push((line_no, comment.clone()));
            if !line_has_code {
                standalone_comments.push((line_no, comment));
            }
            i = end;
            continue;
        }

        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let start_line = line_no;
            let mut j = i + 2;
            let mut depth = 1usize;
            while j + 1 < n && depth > 0 {
                if bytes[j] == b'/' && bytes[j + 1] == b'*' {
                    depth += 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b'*' && bytes[j + 1] == b'/' {
                    depth -= 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b'\n' {
                    line_no += 1;
                }
                j += 1;
            }
            let text = src[i..j.min(n)].to_string();
            let lines: Vec<String> = text.lines().map(str::to_string).collect();
            for (offset, l) in lines.iter().enumerate() {
                all_comments.push((start_line + offset, l.trim().to_string()));
            }
            block_comments.push((start_line, lines));
            i = j;
            continue;
        }

        if b == b'\n' {
            line_no += 1;
            line_has_code = false;
        } else if !b.is_ascii_whitespace() {
            line_has_code = true;
        }
        i += 1;
    }

    let mut runs: Vec<(usize, Vec<String>)> = block_comments;
    let mut idx = 0;
    while idx < standalone_comments.len() {
        let start_line = standalone_comments[idx].0;
        let mut group = vec![standalone_comments[idx].1.clone()];
        let mut last_line = start_line;
        idx += 1;
        while idx < standalone_comments.len() && standalone_comments[idx].0 == last_line + 1 {
            last_line = standalone_comments[idx].0;
            group.push(standalone_comments[idx].1.clone());
            idx += 1;
        }
        runs.push((start_line, group));
    }
    (runs, all_comments)
}

#[test]
fn no_comment_block_exceeds_two_lines() {
    let mut files = Vec::new();
    collect_rs_files(Path::new("src"), &mut files);
    collect_rs_files(Path::new("tests"), &mut files);
    files.sort();

    let mut violations = Vec::new();
    for path in files {
        let src = fs::read_to_string(&path).expect("read rs file");
        let (runs, _) = scan_comments(&src);
        for (start_line, lines) in runs {
            if lines.len() > 2 || lines.first().is_some_and(|l| l.starts_with("/*")) {
                violations.push(format!(
                    "{}:{} ({} lines): {}",
                    path.display(),
                    start_line,
                    lines.len(),
                    lines[0]
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "comment block invariant violated:\n{}",
        violations.join("\n")
    );
}

#[test]
fn no_review_archaeology_comments() {
    const MARKERS: &[&str] = &[
        "red (", "red:", "sourcery", "codex f", "issue #", "pr #", "round 8", "bug-bash",
    ];
    let mut files = Vec::new();
    collect_rs_files(Path::new("src"), &mut files);
    collect_rs_files(Path::new("tests"), &mut files);
    files.sort();

    let mut violations = Vec::new();
    for path in files {
        let src = fs::read_to_string(&path).expect("read rs file");
        let (_, comments) = scan_comments(&src);
        for (line_no, text) in comments {
            let lower = text.to_lowercase();
            if let Some(marker) = MARKERS.iter().find(|m| lower.contains(*m)) {
                violations.push(format!(
                    "{}:{} (matched `{marker}`): {text}",
                    path.display(),
                    line_no
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "review archaeology comment invariant violated:\n{}",
        violations.join("\n")
    );
}

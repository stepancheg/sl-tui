/// Commit message taken from a `git log -1 -p` / `sl log --patch` preamble.
/// Git indents the message with four spaces; sl emits a `description:`
/// block. Trailing blank lines are dropped. Empty if the preamble is
/// not a commit header.
pub(crate) fn commit_description_lines(preamble: &[String]) -> Vec<String> {
    if preamble.is_empty() {
        return Vec::new();
    }
    let head = preamble[0].as_str();
    let sl_header = head.starts_with("commit:");
    let git_header = head.starts_with("commit ");
    if !sl_header {
        if !git_header {
            return Vec::new();
        }
    }
    if sl_header {
        for (i, line) in preamble.iter().enumerate() {
            let trimmed = line.trim_end();
            if trimmed == "description:" {
                let mut body = preamble[i + 1..].to_vec();
                trim_trailing_blank_lines(&mut body);
                return body;
            }
            if let Some(rest) = trimmed.strip_prefix("description:") {
                let mut body = Vec::new();
                let rest = rest.trim_start();
                if !rest.is_empty() {
                    body.push(rest.to_owned());
                }
                body.extend(preamble[i + 1..].iter().cloned());
                trim_trailing_blank_lines(&mut body);
                return body;
            }
        }
        return Vec::new();
    }
    // git show: the message is the 4-space-indented block.
    let mut start = None;
    for (i, line) in preamble.iter().enumerate() {
        if line.starts_with("    ") {
            start = Some(i);
            break;
        }
    }
    let Some(start) = start else {
        return Vec::new();
    };
    let mut body = Vec::new();
    let mut i = start;
    while i < preamble.len() {
        if let Some(rest) = preamble[i].strip_prefix("    ") {
            body.push(rest.to_owned());
            i += 1;
        } else {
            break;
        }
    }
    trim_trailing_blank_lines(&mut body);
    let mut extra: Vec<String> = preamble[i..]
        .iter()
        .skip_while(|line| line.is_empty())
        .cloned()
        .collect();
    trim_trailing_blank_lines(&mut extra);
    if !extra.is_empty() {
        if !body.is_empty() {
            body.push(String::new());
        }
        body.extend(extra);
    }
    body
}

fn trim_trailing_blank_lines(lines: &mut Vec<String>) {
    while let Some(last) = lines.last() {
        if !last.is_empty() {
            break;
        }
        lines.pop();
    }
}

/// Commit header metadata (`commit:`, `user:`/`Author:`, `date:`/`Date:`)
/// and description taken from a `git log -1 -p` / `sl log --patch` preamble.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CommitPreamble {
    pub(crate) header: Vec<String>,
    pub(crate) description: Vec<String>,
}

impl CommitPreamble {
    pub(crate) fn empty() -> CommitPreamble {
        CommitPreamble {
            header: Vec::new(),
            description: Vec::new(),
        }
    }

    pub(crate) fn from_preamble(preamble: &[String]) -> CommitPreamble {
        CommitPreamble {
            header: commit_header_lines(preamble),
            description: commit_description_lines(preamble),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.header.is_empty() && self.description.is_empty()
    }

    /// How many list rows `file_list_lines` prepends before the first file row.
    pub(crate) fn row_count(&self) -> usize {
        if self.is_empty() {
            return 0;
        }
        let mut count = self.header.len().saturating_add(self.description.len());
        if !self.header.is_empty() && !self.description.is_empty() {
            count = count.saturating_add(1);
        }
        count.saturating_add(1)
    }
}

/// Commit header lines (`commit:`, `user:`/`Author:`, `date:`/`Date:`)
/// taken from a `git log -1 -p` / `sl log --patch` preamble.
/// Drops `files:` lines and trailing blanks.
fn commit_header_lines(preamble: &[String]) -> Vec<String> {
    if preamble.is_empty() {
        return Vec::new();
    }
    let head = preamble[0].as_str();
    let sl_header = head.starts_with("commit:");
    let git_header = head.starts_with("commit ");
    if !sl_header && !git_header {
        return Vec::new();
    }
    let mut header = Vec::new();
    if sl_header {
        for line in preamble {
            let trimmed = line.trim_end();
            if trimmed == "description:" || trimmed.starts_with("description:") {
                break;
            }
            if trimmed.starts_with("files:") {
                continue;
            }
            header.push(trimmed.to_owned());
        }
    } else {
        for line in preamble {
            if line.starts_with("    ") {
                break;
            }
            header.push(line.trim_end().to_owned());
        }
    }
    trim_trailing_blank_lines(&mut header);
    header
}

#[cfg(test)]
mod tests {
    use crate::diff::preamble::commit_description_lines;

    fn owned_lines(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| String::from(*line)).collect()
    }

    #[test]
    fn test_commit_description_from_git_show_preamble() {
        let preamble = owned_lines(&[
            "commit 03446b88a53d3a3aa3ddf57bbc69db3e7c442967",
            "Author: T <t@e>",
            "Date:   Wed Jan 1 00:00:00 2020 +0000",
            "",
            "    subject line",
            "    ",
            "    body paragraph",
            "    second body",
            "",
        ]);
        assert_eq!(
            owned_lines(&["subject line", "", "body paragraph", "second body"]),
            commit_description_lines(&preamble)
        );
    }

    #[test]
    fn test_commit_description_from_sl_show_preamble() {
        let preamble = owned_lines(&[
            "commit:      c4f82db4495f",
            "user:        T <t@e>",
            "date:        Tue Nov 17 20:17:16 2026 +0000",
            "files:       a",
            "description:",
            "subject line",
            "",
            "body paragraph",
            "second body",
            "",
            "",
        ]);
        assert_eq!(
            owned_lines(&["subject line", "", "body paragraph", "second body"]),
            commit_description_lines(&preamble)
        );
    }
}

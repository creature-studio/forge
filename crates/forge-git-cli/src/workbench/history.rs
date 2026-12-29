use super::*;
use tokio::io::{AsyncBufReadExt, BufReader};

const PAGE: usize = 200;

#[derive(Clone, Debug, Default)]
pub struct HistorySearch {
    original_path: Option<String>,
    input: String,
    path: Option<String>,
    sha: String,
    author: String,
    message: String,
    since: Option<String>,
    until: Option<String>,
    skip: usize,
}

impl GitQuery {
    pub fn history(&self) -> Option<HistorySearch> {
        let (path, skip) = match self {
            Self::History(path) => (path, 0),
            Self::HistoryPage { path, skip } => (path, *skip),
            Self::SearchHistory(search) => return Some((**search).clone()),
            _ => return None,
        };
        Some(HistorySearch {
            original_path: path.clone(),
            path: path.clone(),
            skip,
            ..Default::default()
        })
    }
}

fn valid_date(date: &str) -> bool {
    if date.len() != 10 || !date.is_ascii() || &date[4..5] != "-" || &date[7..8] != "-" {
        return false;
    }
    let Ok(year) = date[..4].parse::<u32>() else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match &date[5..7] {
        "02" if leap => 29,
        "02" => 28,
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return false,
    };
    year >= 1970
        && date[8..].bytes().all(|b| b.is_ascii_digit())
        && date[8..]
            .parse::<u32>()
            .is_ok_and(|d| (1..=days).contains(&d))
}

impl HistorySearch {
    pub fn input(&self) -> &str {
        &self.input
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn filtered(&self, input: &str) -> Result<GitQuery, String> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(GitQuery::History(self.original_path.clone()));
        }
        let mut next = Self {
            original_path: self.original_path.clone(),
            path: self.original_path.clone(),
            input: input.into(),
            ..Default::default()
        };
        let mut message = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let words = shell_words::split(input).map_err(|_| "Close the unmatched quote")?;
        for word in &words {
            let Some((key, value)) = word.split_once(':') else {
                message.push(word.as_str());
                continue;
            };
            if !matches!(
                key,
                "author" | "since" | "until" | "path" | "sha" | "message"
            ) {
                message.push(word.as_str());
                continue;
            }
            if value.is_empty() || !seen.insert(key) {
                return Err(format!("Provide one nonempty {key}: value"));
            }
            match key {
                "author" => next.author = value.to_lowercase(),
                "since" | "until" if !valid_date(value) => {
                    return Err(format!("Use {key}:YYYY-MM-DD"))
                }
                "since" => next.since = Some(value.to_owned()),
                "until" => next.until = Some(value.to_owned()),
                "path" => {
                    if Path::new(value).components().any(|c| {
                        !matches!(
                            c,
                            std::path::Component::Normal(_) | std::path::Component::CurDir
                        )
                    }) {
                        return Err("Use a repository-relative path".into());
                    }
                    next.path = Some(value.to_owned());
                }
                "sha" => {
                    if !(4..=64).contains(&value.len())
                        || !value.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Err("Use a SHA prefix of 4–64 hexadecimal digits".into());
                    }
                    next.sha = value.to_ascii_lowercase();
                }
                _ => message.push(value),
            }
        }
        if matches!((&next.since, &next.until), (Some(a), Some(b)) if a > b) {
            return Err("since must not be later than until".into());
        }
        next.message = message.join(" ").to_lowercase();
        Ok(GitQuery::SearchHistory(Box::new(next)))
    }

    pub fn page(mut self, older: bool) -> Option<GitQuery> {
        self.skip = if older {
            self.skip.checked_add(PAGE)?
        } else if self.skip == 0 {
            return None;
        } else {
            self.skip.saturating_sub(PAGE)
        };
        Some(if self.input.is_empty() {
            GitQuery::HistoryPage {
                path: self.path,
                skip: self.skip,
            }
        } else {
            GitQuery::SearchHistory(Box::new(self))
        })
    }

    pub fn description(&self, count: usize, older: bool) -> String {
        let range = if count == 0 {
            "No commits found".into()
        } else {
            format!("Commits {}–{}", self.skip + 1, self.skip + count)
        };
        let mut detail = format!(
            "{range} · / filter · {} · {}",
            if self.skip == 0 {
                "First page"
            } else {
                "[ newer"
            },
            if older { "] older" } else { "Last page" }
        );
        if self.path.is_none() && self.skip == 0 {
            detail.push_str(" · I interactive rebase");
        }
        detail.push_str("\nEnter details · Space pin version · D compare pinned → selected · C cherry-pick · R revert");
        detail
    }
}

impl CliWriteBackend {
    pub async fn history_page(
        &self,
        repo: &Path,
        search: &HistorySearch,
    ) -> Result<(Vec<GitItem>, bool), GitWriteError> {
        let mut cmd = git_command(repo);
        // Filtering inside git log can remove a rename before --follow
        // sees it. Walk first, then count matches in one bounded stream.
        let mut format = String::from("--format=%x00%H%x00%h  %as  %s  — %an");
        let dates = search.since.is_some() || search.until.is_some();
        if dates {
            format.push_str("%x00%cd");
        }
        if !search.author.is_empty() {
            format.push_str("%x00%an <%ae>");
        }
        if !search.message.is_empty() {
            format.push_str("%x00%B");
        }
        cmd.args([
            "--no-optional-locks",
            "--literal-pathspecs",
            "log",
            "-z",
            "--date=format-local:%Y-%m-%d",
            "--no-show-signature",
            "--no-color",
            &format,
        ]);
        let mut skip = search.skip;
        if search.input.is_empty() && search.path.is_none() {
            cmd.arg(format!("--skip={skip}"))
                .arg(format!("-{}", PAGE + 1));
            skip = 0;
        }
        if let Some(path) = &search.path {
            cmd.args(["--follow", "--name-only", "--", path]);
        }
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = child.stdout.take().expect("piped history");
        let mut stderr = child.stderr.take().expect("piped history errors");
        let mut errors = Vec::new();
        let read = async {
            let mut fields = BufReader::new(stdout).split(0);
            let mut rows = Vec::new();
            let mut selected = false;
            while let Some(field) = fields.next_segment().await? {
                if !field.is_empty() {
                    if selected {
                        if let Some(GitItem { path, .. }) = rows.last_mut() {
                            let name = String::from_utf8_lossy(
                                field.strip_prefix(b"\n").unwrap_or(&field),
                            );
                            if !path.as_ref().is_some_and(|scope: &String| {
                                Path::new(name.as_ref()).starts_with(scope)
                            }) {
                                *path = Some(name.into_owned());
                            }
                        }
                        selected = false;
                    }
                    continue;
                }
                let Some(oid) = fields.next_segment().await? else {
                    break;
                };
                let Some(label) = fields.next_segment().await? else {
                    break;
                };
                selected = false;
                let mut matches = oid.starts_with(search.sha.as_bytes());
                if dates {
                    let Some(date) = fields.next_segment().await? else {
                        break;
                    };
                    matches &= search
                        .since
                        .as_ref()
                        .is_none_or(|s| date.as_slice() >= s.as_bytes())
                        && search
                            .until
                            .as_ref()
                            .is_none_or(|s| date.as_slice() <= s.as_bytes());
                }
                for needle in [&search.author, &search.message] {
                    if !needle.is_empty() {
                        let field = fields.next_segment().await?.unwrap_or_default();
                        matches = matches
                            && String::from_utf8_lossy(&field)
                                .to_lowercase()
                                .contains(needle);
                    }
                }
                if !matches {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                rows.push(GitItem {
                    id: String::from_utf8_lossy(&oid).into_owned(),
                    label: String::from_utf8_lossy(&label).into_owned(),
                    path: search.path.clone(),
                    plan: None,
                });
                selected = search.path.is_some();
                if rows.len() > PAGE {
                    let _ = child.start_kill();
                    break;
                }
            }
            Ok::<_, std::io::Error>(rows)
        };
        let (mut rows, _) = tokio::try_join!(read, stderr.read_to_end(&mut errors))?;
        let status = child.wait().await?;
        if !status.success() && rows.len() <= PAGE {
            return Err(GitWriteError::Command {
                op: "history",
                code: status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&errors).trim().into(),
            });
        }
        let older = rows.len() > PAGE;
        rows.truncate(PAGE);
        Ok((rows, older))
    }
}

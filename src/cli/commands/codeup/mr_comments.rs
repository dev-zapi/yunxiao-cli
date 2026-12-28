//! Comment thread operations on a Codeup merge request.

mod deep_json;

use deep_json::DeepJson;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use crate::client::{ApiClient, ResponseContext};
use crate::config::types::OutputFormat;
use crate::error::{CliError, Result};
use crate::output;

use super::{require_non_empty_text, MrCommentsReplyArgs};

async fn list(client: &ApiClient, path: &str, ids: &[&str]) -> Result<(ResponseContext, DeepJson)> {
    let body = if ids.is_empty() {
        json!({})
    } else {
        json!({"comment_biz_id_list": ids})
    };
    let (response, text) = client
        .post_text_with_context(&format!("{path}/comments/list"), &body)
        .await?;
    let data = DeepJson::parse(&text)
        .map_err(|error| response.error(format!("Failed to parse comment JSON: {error}")))?;
    if !data.0.is_array() {
        return Err(
            response.error("Could not read merge request comments: expected a comment array")
        );
    }
    Ok((response, data))
}

async fn with_thread_lookup<T>(
    client: &ApiClient,
    path: &str,
    id: &str,
    prepare: impl Fn(&CommentThreads<'_>) -> LookupResult<T>,
) -> Result<T> {
    let (response, data) = list(client, path, &[]).await?;
    let mut threads = CommentThreads::default();
    threads.extend(&data.0);
    let error = match prepare(&threads) {
        Ok(prepared) => return Ok(prepared),
        Err(error) => error,
    };

    let (filtered_response, filtered) =
        list(client, path, &[id]).await.map_err(|lookup_error| {
            response.error(format!(
                "{error}. Filtered comment lookup failed: {lookup_error}"
            ))
        })?;
    threads.extend(&filtered.0);
    let error = match prepare(&threads) {
        Ok(prepared) => return Ok(prepared),
        Err(error) => error,
    };
    let Some(root_id) = threads.missing_declared_root(id) else {
        return Err(filtered_response.error(error));
    };
    let (root_response, root_data) =
        list(client, path, &[root_id])
            .await
            .map_err(|lookup_error| {
                filtered_response.error(format!(
                    "{error}. Root comment lookup failed: {lookup_error}"
                ))
            })?;
    threads.extend(&root_data.0);
    prepare(&threads).map_err(|error| root_response.error(error))
}

pub(super) async fn print_list(
    client: &ApiClient,
    path: &str,
    format: &OutputFormat,
) -> Result<()> {
    let (_, data) = list(client, path, &[]).await?;
    if *format == OutputFormat::Json {
        return output::print_deep_json(&data.0);
    }
    let mut responses = vec![data];
    let mut requested = HashSet::new();
    loop {
        let mut threads = CommentThreads::default();
        for response in &responses {
            threads.extend(&response.0);
        }
        let incomplete: Vec<_> = threads
            .incomplete_ids()
            .filter(|&id| !requested.contains(id))
            .collect();
        if incomplete.is_empty() {
            return print_rows(&threads, format);
        }
        requested.extend(incomplete.iter().map(|&id| id.to_owned()));
        match list(client, path, &incomplete).await {
            Ok((_, data)) => responses.push(data),
            Err(error) => {
                log::debug!("Filtered comment lookup failed: {error}");
                return print_rows(&threads, format);
            }
        }
    }
}

fn print_rows(threads: &CommentThreads<'_>, format: &OutputFormat) -> Result<()> {
    let mut lines = Vec::new();
    let mut table = Vec::new();
    for row in threads.rows() {
        let id = row_cell(row.id, format);
        let author = row_cell(row.comment.author().unwrap_or("-"), format);
        let content = row_cell(row.comment.content().unwrap_or(""), format);
        let resolved = match row.resolved {
            Some(true) => "true",
            Some(false) => "false",
            None => "unknown",
        };
        if *format == OutputFormat::Text {
            lines.push(format!(
                "{}\t{id}\t{resolved}\t{author}\t{content}",
                row.depth
            ));
        } else {
            table.push(json!({
                "depth": row.depth,
                "comment_id": id,
                "resolved": resolved,
                "author": author,
                "content": content,
            }));
        }
    }
    if *format == OutputFormat::Text {
        return if lines.is_empty() {
            Ok(())
        } else {
            output::print_output(&Value::String(lines.join("\n")), format)
        };
    }
    output::print_output(&Value::Array(table), format)
}

fn row_cell(value: &str, format: &OutputFormat) -> String {
    let value = if *format == OutputFormat::Markdown {
        value.replace('\\', "\\\\").replace('|', "\\|")
    } else {
        value.to_owned()
    };
    value
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "\\n")
        .replace('\t', "\\t")
}

pub(super) async fn resolve(client: &ApiClient, path: &str, id: &str) -> Result<Value> {
    update(client, path, id, None, Some(true)).await
}

pub(super) async fn reply(
    client: &ApiClient,
    path: &str,
    args: &MrCommentsReplyArgs,
) -> Result<Value> {
    validate_new_content(&args.content)?;
    require_non_empty_text(&args.parent_comment_id, "--parent-comment-id")?;
    let parent_id = args.parent_comment_id.as_str();
    let (mut body, reopen) = with_thread_lookup(client, path, parent_id, |threads| {
        let parent = threads.comment(parent_id)?.1;
        let (root_id, root) = threads.root(parent_id)?;
        let resolved = root
            .read(|data| data["resolved"].as_bool())
            .ok_or_else(|| format!("Could not read resolution state of root comment {root_id}"))?;
        let mut body = reply_context(parent_id, parent)?;
        body["resolved"] = json!(resolved && args.keep_resolved);
        let reopen = if resolved && !args.keep_resolved {
            Some((
                root_id.to_owned(),
                json!({"content": root_content(root, root_id)?, "resolved": false}),
            ))
        } else {
            None
        };
        Ok((body, reopen))
    })
    .await?;

    body["parent_comment_biz_id"] = json!(parent_id);
    body["content"] = json!(args.content);
    body["draft"] = json!(false);
    let reopen = match reopen {
        Some((root_id, body)) => Some((comment_path(path, &root_id)?, root_id, body)),
        None => None,
    };

    let created = client
        .post_requiring_id(&format!("{path}/comments"), &body, "comment_biz_id")
        .await?;
    if let Some((root_path, root_id, reopen_body)) = reopen {
        client
            .put_checking_result(&root_path, &reopen_body)
            .await
            .map_err(|error| {
                let id = &created["comment_biz_id"];
                CliError::Api(format!(
                    "Created reply {id}. Failed to reopen thread rooted at {root_id}: {error}"
                ))
            })?;
    }
    Ok(created)
}

pub(super) fn validate_new_content(content: &str) -> Result<()> {
    require_non_empty_text(content, "--content")?;
    if content.chars().count() > 65_535 {
        return Err(CliError::Config(
            "--content cannot exceed 65535 characters".into(),
        ));
    }
    Ok(())
}

fn reply_context(id: &str, parent: &Comment<'_>) -> LookupResult<Value> {
    let comment_type = match parent.read(|data| nonempty_string(&data["comment_type"])) {
        Some(kind @ ("GLOBAL_COMMENT" | "INLINE_COMMENT")) => kind,
        _ => {
            return Err(format!(
                "Parent comment {id} has an unsupported or missing comment type"
            ))
        }
    };
    let patchset = parent
        .read(|data| {
            nonempty_string(&data["related_patchset"]["patchSetBizId"])
                .or_else(|| nonempty_string(&data["patchset_biz_id"]))
        })
        .ok_or_else(|| format!("Parent comment {id} has no patchset ID"))?;
    let mut body = json!({"comment_type": comment_type, "patchset_biz_id": patchset});
    if comment_type == "INLINE_COMMENT" {
        let missing_location = || {
            format!("Parent comment {id} has incomplete inline context (file, line, or comparison patchsets)")
        };
        let file = parent
            .read(|data| {
                nonempty_string(&data["filePath"]).or_else(|| nonempty_string(&data["file_path"]))
            })
            .ok_or_else(missing_location)?;
        let line = parent
            .read(|data| data["line_number"].as_u64().filter(|&line| line > 0))
            .ok_or_else(missing_location)?;
        let from = parent
            .read(|data| nonempty_string(&data["from_patchset_biz_id"]))
            .ok_or_else(missing_location)?;
        let to = parent
            .read(|data| nonempty_string(&data["to_patchset_biz_id"]))
            .ok_or_else(missing_location)?;
        if patchset != from && patchset != to {
            return Err(format!(
                "Parent comment {id} has a patchset ID outside its inline comparison"
            ));
        }
        body["file_path"] = json!(file);
        body["line_number"] = json!(line);
        body["from_patchset_biz_id"] = json!(from);
        body["to_patchset_biz_id"] = json!(to);
    }
    Ok(body)
}

pub(super) async fn update(
    client: &ApiClient,
    path: &str,
    id: &str,
    content: Option<&str>,
    resolved: Option<bool>,
) -> Result<Value> {
    if let Some(content) = content {
        require_non_empty_text(content, "--content")?;
    }
    let Some(resolved) = resolved else {
        let content = content.ok_or_else(|| {
            CliError::Config(
                "comments update requires at least one of --content or --resolved".into(),
            )
        })?;
        return client
            .put_checking_result(&comment_path(path, id)?, &json!({"content": content}))
            .await;
    };
    let (root_id, root_body) = with_thread_lookup(client, path, id, |threads| {
        let (root_id, root) = threads.root(id)?;
        let content = match content.filter(|_| id == root_id) {
            Some(content) => content,
            None => root_content(root, root_id)?,
        };
        Ok((
            root_id.to_owned(),
            json!({"content": content, "resolved": resolved}),
        ))
    })
    .await?;
    let root_path = comment_path(path, &root_id)?;
    if let Some(content) = content.filter(|_| id != root_id) {
        let edited = client
            .put_checking_result(&comment_path(path, id)?, &json!({"content": content}))
            .await?;
        client
            .put_checking_result(&root_path, &root_body)
            .await
            .map_err(|error| {
                CliError::Api(format!(
                    "Updated content of comment {id}. Failed to change resolution of thread rooted at {root_id}: {error}"
                ))
            })?;
        return Ok(edited);
    }
    client.put_checking_result(&root_path, &root_body).await
}

type LookupResult<T> = std::result::Result<T, String>;

#[derive(Default)]
struct CommentThreads<'a> {
    comments: HashMap<&'a str, Comment<'a>>,
    enclosing_parents: HashMap<&'a str, &'a str>,
    order: Vec<&'a str>,
}

#[derive(Default)]
struct Comment<'a> {
    // A flat list entry can include fields absent from its embedded copy.
    objects: Vec<(bool, &'a Value)>,
}

impl<'a> Comment<'a> {
    fn read<T>(&self, read: impl Fn(&'a Value) -> Option<T>) -> Option<T> {
        self.objects.iter().find_map(|&(_, data)| read(data))
    }

    fn author(&self) -> Option<&'a str> {
        self.read(|data| {
            nonempty_string(&data["author"]["name"])
                .or_else(|| nonempty_string(&data["author"]["username"]))
        })
    }

    fn content(&self) -> Option<&'a str> {
        self.read(|data| data["content"].as_str())
    }
}

struct CommentRow<'a, 'b> {
    id: &'a str,
    comment: &'b Comment<'a>,
    depth: usize,
    resolved: Option<bool>,
}

impl<'a> CommentThreads<'a> {
    fn extend(&mut self, data: &'a Value) {
        let items = data.as_array().expect("validated comment array");
        let mut pending: Vec<_> = items.iter().rev().map(|item| (item, None)).collect();
        while let Some((item, enclosing)) = pending.pop() {
            let Some(id) = nonempty_string(&item["comment_biz_id"])
                .or_else(|| enclosing.and_then(|_| nonempty_string(item)))
            else {
                continue;
            };
            let comment = self.comments.entry(id).or_insert_with(|| {
                self.order.push(id);
                Comment::default()
            });
            if let Some(parent) = enclosing {
                self.enclosing_parents.entry(id).or_insert(parent);
            }
            if item.is_object() {
                comment.objects.push((enclosing.is_none(), item));
            }
            if let Some(children) = item["child_comments_list"].as_array() {
                pending.extend(children.iter().rev().map(|child| (child, Some(id))));
            }
        }
        for comment in self.comments.values_mut() {
            comment.objects.sort_by_key(|&(top_level, _)| !top_level);
        }
    }

    fn incomplete_ids(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.order.iter().copied().filter(|id| {
            let comment = &self.comments[id];
            self.enclosing_parents.contains_key(id)
                && (comment.content().is_none() || comment.author().is_none())
        })
    }

    fn comment(&self, id: &str) -> LookupResult<(&'a str, &Comment<'a>)> {
        self.comments
            .get_key_value(id)
            .map(|(&id, comment)| (id, comment))
            .ok_or_else(|| format!("Comment {id} was not found on the merge request"))
    }

    fn parent(&self, id: &str) -> Option<&'a str> {
        let comment = &self.comments[id];
        let parent = comment
            .read(|data| nonempty_string(&data["parent_comment_biz_id"]))
            .or_else(|| self.enclosing_parents.get(id).copied());
        // Preserve the immediate comment hierarchy whenever its parent is present.
        parent
            .filter(|id| self.comments.contains_key(id))
            .or_else(|| self.declared_root(id))
            .or(parent)
    }

    fn declared_root(&self, id: &str) -> Option<&'a str> {
        self.comments
            .get(id)?
            .read(|data| nonempty_string(&data["root_comment_biz_id"]))
            .filter(|root| *root != id)
    }

    fn missing_declared_root(&self, id: &str) -> Option<&'a str> {
        let root = self.declared_root(id)?;
        (self.parent(id) == Some(root) && !self.comments.contains_key(root)).then_some(root)
    }

    fn root(&self, id: &str) -> LookupResult<(&'a str, &Comment<'a>)> {
        let (mut current, mut comment) = self.comment(id)?;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(current) {
                return Err(format!(
                    "Could not find the thread root for comment {id}: cyclic comment references"
                ));
            }
            let Some(next) = self.parent(current) else {
                return Ok((current, comment));
            };
            (current, comment) = self.comment(next).map_err(|error| {
                format!("Could not find the thread root for comment {id}: {error}")
            })?;
        }
    }

    fn rows(&self) -> Vec<CommentRow<'a, '_>> {
        let mut roots = Vec::new();
        let mut children = HashMap::<_, Vec<_>>::new();
        for &id in &self.order {
            if let Some(parent) = self
                .parent(id)
                .filter(|parent| self.comments.contains_key(parent))
            {
                children.entry(parent).or_default().push(id);
            } else {
                roots.push(id);
            }
        }

        let mut rows = Vec::new();
        let mut visited = HashSet::new();
        let mut pending = Vec::new();
        // Include any comments in disconnected cycles once, with the first one as their display root.
        for root in roots.into_iter().chain(self.order.iter().copied()) {
            let resolved = if self.parent(root).is_none() {
                self.comments[root].read(|data| data["resolved"].as_bool())
            } else {
                None
            };
            pending.push((root, 0));
            while let Some((id, depth)) = pending.pop() {
                if !visited.insert(id) {
                    continue;
                }
                rows.push(CommentRow {
                    id,
                    comment: &self.comments[id],
                    depth,
                    resolved,
                });
                if let Some(children) = children.get(id) {
                    pending.extend(children.iter().rev().map(|&child| (child, depth + 1)));
                }
            }
        }
        rows
    }
}

fn nonempty_string(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

fn root_content<'a>(root: &Comment<'a>, id: &str) -> LookupResult<&'a str> {
    root.read(|data| {
        data["content"]
            .as_str()
            .filter(|content| !content.is_empty())
    })
    .ok_or_else(|| format!("Root comment {id} has no content to preserve"))
}

pub(super) async fn delete(client: &ApiClient, path: &str, id: &str) -> Result<Value> {
    client.delete(&comment_path(path, id)?, &[]).await
}

fn comment_path(path: &str, id: &str) -> Result<String> {
    require_non_empty_text(id, "--comment-id")?;
    if matches!(id, "." | "..") {
        return Err(CliError::Config(format!("Invalid comment ID {id}")));
    }
    Ok(format!("{path}/comments/{}", urlencoding::encode(id)))
}

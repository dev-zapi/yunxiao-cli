//! Comment thread operations on a Codeup merge request.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use crate::client::ApiClient;
use crate::config::types::OutputFormat;
use crate::error::{CliError, Result};
use crate::output;

use super::{require_non_empty_text, MrCommentsReplyArgs};

async fn list(client: &ApiClient, path: &str) -> Result<Value> {
    client
        .post(&format!("{path}/comments/list"), &json!({}))
        .await
}

pub(super) async fn print_list(
    client: &ApiClient,
    path: &str,
    format: &OutputFormat,
) -> Result<()> {
    let comments = list(client, path).await?;
    if *format == OutputFormat::Json {
        return output::print_output(&comments, format);
    }
    let threads = CommentThreads::new(&comments)?;
    let rows = threads.rows();
    let mut table = Vec::new();
    for row in rows {
        let author = nonempty_string(&row.comment["author"]["name"])
            .or_else(|| nonempty_string(&row.comment["author"]["username"]))
            .unwrap_or("-");
        let content = row.comment["content"].as_str().unwrap_or("");
        let id = row_cell(row.id, format);
        let author = row_cell(author, format);
        let content = row_cell(content, format);
        let resolved = match row.resolved {
            Some(true) => "true",
            Some(false) => "false",
            None => "unknown",
        };
        if *format == OutputFormat::Text {
            println!("{}\t{id}\t{resolved}\t{author}\t{content}", row.depth);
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
        return Ok(());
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
    let comments = list(client, path).await?;
    let threads = CommentThreads::new(&comments)?;
    let (parent_id, parent) = threads.comment(&args.parent_comment_id)?;
    let (root_id, root) = threads.root(parent_id)?;
    let resolved = root["resolved"].as_bool().ok_or_else(|| {
        CliError::Api(format!(
            "Could not read resolution state of root comment {root_id}"
        ))
    })?;

    let mut body = reply_context(parent_id, parent)?;
    body["parent_comment_biz_id"] = json!(parent_id);
    body["content"] = json!(args.content);
    body["draft"] = json!(false);
    body["resolved"] = json!(resolved && args.keep_resolved);
    let reopen = if resolved && !args.keep_resolved {
        Some((
            comment_path(path, root_id)?,
            json!({"content": root_content(root, root_id)?, "resolved": false}),
        ))
    } else {
        None
    };

    let created = client
        .post_requiring_id(&format!("{path}/comments"), &body, "comment_biz_id")
        .await?;
    if let Some((root_path, reopen_body)) = reopen {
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

fn reply_context(id: &str, parent: &Value) -> Result<Value> {
    let comment_type = match parent["comment_type"].as_str() {
        Some(kind @ ("GLOBAL_COMMENT" | "INLINE_COMMENT")) => kind,
        _ => {
            return Err(CliError::Api(format!(
                "Parent comment {id} has an unsupported or missing comment type"
            )));
        }
    };
    let patchset = nonempty_string(&parent["related_patchset"]["patchSetBizId"])
        .or_else(|| nonempty_string(&parent["patchset_biz_id"]))
        .ok_or_else(|| CliError::Api(format!("Parent comment {id} has no patchset ID")))?;
    let mut body = json!({"comment_type": comment_type, "patchset_biz_id": patchset});
    if comment_type == "INLINE_COMMENT" {
        let missing_location = || {
            CliError::Api(format!(
                "Parent comment {id} has incomplete inline context (file, line, or comparison patchsets)"
            ))
        };
        let file = nonempty_string(&parent["filePath"])
            .or_else(|| nonempty_string(&parent["file_path"]))
            .ok_or_else(missing_location)?;
        let line = parent["line_number"]
            .as_u64()
            .filter(|&line| line > 0)
            .ok_or_else(missing_location)?;
        let from = nonempty_string(&parent["from_patchset_biz_id"]).ok_or_else(missing_location)?;
        let to = nonempty_string(&parent["to_patchset_biz_id"]).ok_or_else(missing_location)?;
        if patchset != from && patchset != to {
            return Err(CliError::Api(format!(
                "Parent comment {id} has a patchset ID outside its inline comparison"
            )));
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
    let comments = list(client, path).await?;
    let threads = CommentThreads::new(&comments)?;
    let (root_id, root) = threads.root(id)?;
    let root_path = comment_path(path, root_id)?;

    let root_body = if let Some(content) = content.filter(|_| id == root_id) {
        json!({"content": content, "resolved": resolved})
    } else {
        json!({"content": root_content(root, root_id)?, "resolved": resolved})
    };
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

struct CommentThreads<'a> {
    comments: HashMap<&'a str, &'a Value>,
    parents: HashMap<&'a str, &'a str>,
    order: Vec<&'a str>,
}

struct CommentRow<'a> {
    id: &'a str,
    comment: &'a Value,
    depth: usize,
    resolved: Option<bool>,
}

impl<'a> CommentThreads<'a> {
    fn new(data: &'a Value) -> Result<Self> {
        let items = data.as_array().ok_or_else(|| {
            CliError::Api("Could not read merge request comments: expected a comment array".into())
        })?;
        let mut comments = HashMap::new();
        let mut parents = HashMap::new();
        let mut order = Vec::new();
        let mut pending = items.iter().rev().collect::<Vec<_>>();
        while let Some(comment) = pending.pop() {
            let Some(id) = comment_id(comment) else {
                continue;
            };
            comments.entry(id).or_insert_with(|| {
                order.push(id);
                comment
            });
            if let Some(children) = comment["child_comments_list"].as_array() {
                for child in children.iter().rev() {
                    if let Some(child_id) = nonempty_string(child).or_else(|| comment_id(child)) {
                        parents.entry(child_id).or_insert(id);
                    }
                    if child.is_object() {
                        pending.push(child);
                    }
                }
            }
        }
        Ok(Self {
            comments,
            parents,
            order,
        })
    }

    fn comment(&self, id: &str) -> Result<(&'a str, &'a Value)> {
        self.comments
            .get_key_value(id)
            .map(|(&id, &comment)| (id, comment))
            .ok_or_else(|| {
                CliError::Api(format!("Comment {id} was not found on the merge request"))
            })
    }

    fn parent(&self, id: &str, comment: &'a Value) -> Option<&'a str> {
        nonempty_string(&comment["parent_comment_biz_id"]).or_else(|| self.parents.get(id).copied())
    }

    fn root(&self, id: &str) -> Result<(&'a str, &'a Value)> {
        let (mut current, mut comment) = self.comment(id)?;
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(current) {
                return Err(CliError::Api(format!(
                    "Could not find the thread root for comment {id}: cyclic comment references"
                )));
            }
            let root = nonempty_string(&comment["root_comment_biz_id"])
                .filter(|root_id| *root_id != current);
            let Some(next) = root.or_else(|| self.parent(current, comment)) else {
                return Ok((current, comment));
            };
            (current, comment) = self.comment(next).map_err(|error| {
                CliError::Api(format!(
                    "Could not find the thread root for comment {id}: {error}"
                ))
            })?;
        }
    }

    fn rows(&self) -> Vec<CommentRow<'a>> {
        let mut roots = Vec::new();
        let mut children = HashMap::<_, Vec<_>>::new();
        for &id in &self.order {
            let comment = self.comments[id];
            let parent = self
                .parent(id, comment)
                .filter(|parent| self.comments.contains_key(parent));
            let root = nonempty_string(&comment["root_comment_biz_id"])
                .filter(|root| *root != id && self.comments.contains_key(root));
            if let Some(parent) = parent.or(root) {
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
            let resolved = self.comments[root]["resolved"].as_bool();
            pending.push((root, 0));
            while let Some((id, depth)) = pending.pop() {
                if !visited.insert(id) {
                    continue;
                }
                let comment = self.comments[id];
                rows.push(CommentRow {
                    id,
                    comment,
                    depth,
                    resolved: resolved.or_else(|| comment["resolved"].as_bool()),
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

fn comment_id(comment: &Value) -> Option<&str> {
    nonempty_string(&comment["comment_biz_id"])
}

fn root_content<'a>(root: &'a Value, id: &str) -> Result<&'a str> {
    root["content"]
        .as_str()
        .filter(|content| !content.is_empty())
        .ok_or_else(|| CliError::Api(format!("Root comment {id} has no content to preserve")))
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

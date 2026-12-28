use assert_cmd::cargo::cargo_bin_cmd;
use assert_cmd::Command;
use mockito::{Matcher, Server};
use predicates::str::contains;
use serde_json::{json, Value};

const MR_PATH: &str =
    "/oapi/v1/codeup/organizations/test-org/repositories/team%2Fdemo/changeRequests/4";
const CONTENT: &str = "## 评审\n\n- First point";

fn mr_command(server: &Server, args: &[&str]) -> Command {
    let mut command = cargo_bin_cmd!("yunxiao-cli");
    command.env_clear().args([
        "--endpoint",
        &server.url(),
        "--token",
        "test-token",
        "--org-id",
        "test-org",
        "--log-level",
        "warn",
        "--timeout",
        "2",
        "--output",
        "json",
        "codeup",
        "mr",
    ]);
    command
        .args(args)
        .args(["--repo-id", "team/demo", "--mr-id", "4"]);
    command
}

fn mock_comments(server: &mut Server, comments: Value) -> mockito::Mock {
    server
        .mock("POST", format!("{MR_PATH}/comments/list").as_str())
        .match_body(Matcher::Json(json!({})))
        .with_body(comments.to_string())
        .create()
}

fn mock_filtered_comments(server: &mut Server, ids: &[&str], comments: &Value) -> mockito::Mock {
    server
        .mock("POST", format!("{MR_PATH}/comments/list").as_str())
        .match_body(Matcher::Json(json!({"comment_biz_id_list": ids})))
        .with_status(203)
        .with_body(comments.to_string())
        .create()
}

#[test]
fn resolves_the_root_comment_without_changing_its_content() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([{
            "comment_biz_id": "root",
            "content": CONTENT,
            "resolved": false
        }]),
    );
    let update = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(json!({"content": CONTENT, "resolved": true})))
        .with_body(r#"{"resolved":true}"#)
        .create();

    mr_command(&server, &["comments", "resolve", "--comment-id", "root"])
        .assert()
        .success()
        .stdout(contains(r#""resolved": true"#));
    list.assert();
    update.assert();
}

#[test]
fn resolves_the_thread_from_a_nested_reply() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([{
            "comment_biz_id": "root",
            "content": CONTENT,
            "child_comments_list": [{
                "comment_biz_id": "reply",
                "content": "First reply",
                "child_comments_list": [{"comment_biz_id": "nested", "content": "Nested reply"}]
            }]
        }]),
    );
    let update = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(json!({"content": CONTENT, "resolved": true})))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(&server, &["comments", "resolve", "--comment-id", "nested"])
        .assert()
        .success();
    list.assert();
    update.assert();
}

#[test]
fn update_resolved_reopens_the_root_even_when_given_a_child_id() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([
            {"comment_biz_id": "child", "root_comment_biz_id": "root"},
            {"comment_biz_id": "root", "content": CONTENT, "resolved": true}
        ]),
    );
    let update = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(
            json!({"content": CONTENT, "resolved": false}),
        ))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(
        &server,
        &[
            "comments",
            "update",
            "--comment-id",
            "child",
            "--resolved",
            "false",
        ],
    )
    .assert()
    .success();
    list.assert();
    update.assert();
}

#[test]
fn update_reports_a_completed_child_edit_when_root_resolution_fails() {
    for status in [400, 200] {
        let mut server = Server::new();
        let list = mock_comments(
            &mut server,
            json!([{
                "comment_biz_id": "root",
                "content": CONTENT,
                "child_comments_list": [{"comment_biz_id": "child", "content": "Original reply"}]
            }]),
        );
        let edit = server
            .mock("PUT", format!("{MR_PATH}/comments/child").as_str())
            .match_body(Matcher::Json(json!({"content": "Edited reply"})))
            .with_body(r#"{"result":true}"#)
            .create();
        let resolve = server
            .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
            .match_body(Matcher::Json(json!({"content": CONTENT, "resolved": true})))
            .with_status(status)
            .with_body(
                r#"{"result":false,"errorCode":"RequestError","errorMessage":"update rejected"}"#,
            )
            .create();

        mr_command(
            &server,
            &[
                "comments",
                "update",
                "--comment-id",
                "child",
                "--content",
                "Edited reply",
                "--resolved",
                "true",
            ],
        )
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("Updated content of comment child"))
        .stderr(contains(
            "Failed to change resolution of thread rooted at root",
        ))
        .stderr(contains("update rejected"));
        list.assert();
        edit.assert();
        resolve.assert();
    }
}

#[test]
fn rejects_missing_thread_lookup_data_before_any_update() {
    let cases = [
        (json!([]), "Comment child was not found", 0),
        (
            json!([{"comment_biz_id": "child", "root_comment_biz_id": "missing-root"}]),
            "Could not find the thread root for comment child",
            2,
        ),
        (
            json!([{
                "comment_biz_id": "root",
                "child_comments_list": [{"comment_biz_id": "child"}]
            }]),
            "Root comment root has no content to preserve",
            0,
        ),
    ];
    for (comments, error, root_lookups) in cases {
        let mut server = Server::new();
        let filtered = mock_filtered_comments(&mut server, &["child"], &comments).expect(2);
        let root =
            mock_filtered_comments(&mut server, &["missing-root"], &json!([])).expect(root_lookups);
        let list = mock_comments(&mut server, comments).expect(2);
        let put = server.mock("PUT", Matcher::Any).expect(0).create();
        let url = format!("{}{MR_PATH}/comments/list", server.url());

        mr_command(&server, &["comments", "resolve", "--comment-id", "child"])
            .assert()
            .code(1)
            .stderr(contains(error))
            .stderr(contains("HTTP 203"))
            .stderr(contains(&url));
        mr_command(
            &server,
            &[
                "comments",
                "update",
                "--comment-id",
                "child",
                "--content",
                "Edited reply",
                "--resolved",
                "true",
            ],
        )
        .assert()
        .code(1)
        .stderr(contains(error))
        .stderr(contains("HTTP 203"))
        .stderr(contains(&url));
        list.assert();
        filtered.assert();
        root.assert();
        put.assert();
    }
}

#[test]
fn resolves_a_root_discovered_by_the_filtered_comment_lookup() {
    let mut server = Server::new();
    let list = mock_comments(&mut server, json!([]));
    let child = mock_filtered_comments(
        &mut server,
        &["child"],
        &json!([{"comment_biz_id": "child", "root_comment_biz_id": "root"}]),
    );
    let root = mock_filtered_comments(
        &mut server,
        &["root"],
        &json!([{"comment_biz_id": "root", "content": CONTENT}]),
    );
    let resolve = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(json!({"content": CONTENT, "resolved": true})))
        .with_body(r#"{"result":true}"#)
        .create();
    mr_command(&server, &["comments", "resolve", "--comment-id", "child"])
        .assert()
        .success();
    list.assert();
    child.assert();
    root.assert();
    resolve.assert();
}

#[test]
fn updates_only_the_specified_comments_content_without_looking_up_the_thread() {
    let mut server = Server::new();
    let list = server.mock("POST", Matcher::Any).expect(0).create();
    let edit = server
        .mock("PUT", format!("{MR_PATH}/comments/child").as_str())
        .match_body(Matcher::Json(json!({"content": "Edited reply"})))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(
        &server,
        &[
            "comments",
            "update",
            "--comment-id",
            "child",
            "--content",
            "Edited reply",
        ],
    )
    .assert()
    .success()
    .stdout(contains(r#""result": true"#));
    list.assert();
    edit.assert();
}

#[test]
fn replies_to_a_nested_global_comment_and_reopens_the_thread() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([{
            "comment_biz_id": "root",
            "content": CONTENT,
            "resolved": true,
            "related_patchset": {"patchSetBizId": "root-patch"},
            "child_comments_list": [{
                "comment_biz_id": "first",
                "child_comments_list": [{
                    "comment_biz_id": "parent-reply",
                    "comment_type": "GLOBAL_COMMENT",
                    "related_patchset": {"patchSetBizId": "parent-patch"}
                }]
            }]
        }]),
    );
    let reply = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "GLOBAL_COMMENT",
            "content": "Follow-up",
            "draft": false,
            "parent_comment_biz_id": "parent-reply",
            "patchset_biz_id": "parent-patch",
            "resolved": false
        })))
        .with_body(r#"{"comment_biz_id":"new-reply"}"#)
        .create();
    let reopen = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(
            json!({"content": CONTENT, "resolved": false}),
        ))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(
        &server,
        &[
            "comments",
            "reply",
            "--parent-comment-id",
            "parent-reply",
            "--content",
            "Follow-up",
        ],
    )
    .assert()
    .success()
    .stdout(contains("new-reply"));
    list.assert();
    reply.assert();
    reopen.assert();
}

#[test]
fn keeps_an_inline_thread_resolved_and_inherits_the_original_location() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([{
            "comment_biz_id": "inline-root",
            "comment_type": "INLINE_COMMENT",
            "resolved": true,
            "filePath": "/docs/guide.md",
            "line_number": 7,
            "from_patchset_biz_id": "base",
            "to_patchset_biz_id": "head",
            "related_patchset": {"patchSetBizId": "head"},
            "location": {"located_file_path": "/docs/new/guide.md", "located_line_number": 10}
        }]),
    );
    let reply = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "INLINE_COMMENT",
            "content": "Follow-up",
            "draft": false,
            "file_path": "/docs/guide.md",
            "line_number": 7,
            "from_patchset_biz_id": "base",
            "to_patchset_biz_id": "head",
            "parent_comment_biz_id": "inline-root",
            "patchset_biz_id": "head",
            "resolved": true
        })))
        .with_body(r#"{"comment_biz_id":"inline-reply"}"#)
        .create();
    let reopen = server.mock("PUT", Matcher::Any).expect(0).create();

    mr_command(
        &server,
        &[
            "comments",
            "reply",
            "--parent-comment-id",
            "inline-root",
            "--content",
            "Follow-up",
            "--keep-resolved",
        ],
    )
    .assert()
    .success()
    .stdout(contains("inline-reply"));
    list.assert();
    reply.assert();
    reopen.assert();
}

#[test]
fn reply_makes_no_writes_without_its_required_parent_or_root_data() {
    let cases = [
        (json!([]), "Comment parent was not found"),
        (
            json!([{
                "comment_biz_id": "parent",
                "comment_type": "INLINE_COMMENT",
                "resolved": false,
                "related_patchset": {"patchSetBizId": "head"}
            }]),
            "Parent comment parent has incomplete inline context",
        ),
        (
            json!([{
                "comment_biz_id": "parent",
                "comment_type": "GLOBAL_COMMENT",
                "resolved": true,
                "related_patchset": {"patchSetBizId": "head"}
            }]),
            "Root comment parent has no content to preserve",
        ),
        (
            json!([{
                "comment_biz_id": "parent",
                "comment_type": "GLOBAL_COMMENT",
                "related_patchset": {"patchSetBizId": "head"}
            }]),
            "Could not read resolution state of root comment parent",
        ),
    ];
    for (comments, error) in cases {
        let mut server = Server::new();
        let filtered = mock_filtered_comments(&mut server, &["parent"], &comments);
        let list = mock_comments(&mut server, comments);
        let create = server
            .mock("POST", format!("{MR_PATH}/comments").as_str())
            .expect(0)
            .create();
        let put = server.mock("PUT", Matcher::Any).expect(0).create();

        mr_command(
            &server,
            &[
                "comments",
                "reply",
                "--parent-comment-id",
                "parent",
                "--content",
                "Follow-up",
            ],
        )
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains(error))
        .stderr(contains("HTTP 203"))
        .stderr(contains(format!("{}{MR_PATH}/comments/list", server.url())));
        list.assert();
        filtered.assert();
        create.assert();
        put.assert();
    }
}

#[test]
fn deletes_only_the_comment_id_it_was_given() {
    let mut server = Server::new();
    let list = server.mock("POST", Matcher::Any).expect(0).create();
    let other_delete = server.mock("DELETE", Matcher::Any).expect(0).create();
    let delete = server
        .mock("DELETE", format!("{MR_PATH}/comments/root").as_str())
        .with_body(r#"{"result":true}"#)
        .create();
    mr_command(&server, &["comments", "delete", "--comment-id", "root"])
        .assert()
        .success()
        .stdout(contains(r#""result": true"#));
    list.assert();
    delete.assert();
    other_delete.assert();
}

#[test]
fn lists_comments_via_post_with_an_empty_filter() {
    let mut server = Server::new();
    let list = server
        .mock("POST", format!("{MR_PATH}/comments/list").as_str())
        .match_body(Matcher::Json(json!({})))
        .with_body("[]")
        .expect(2)
        .create();

    mr_command(&server, &["comments", "list"])
        .assert()
        .success()
        .stdout("[]\n");
    mr_command(&server, &["comments", "list"])
        .args(["--output", "text"])
        .assert()
        .success()
        .stdout("");
    list.assert();
}

#[test]
fn lists_and_resolves_id_only_replies_and_preserves_the_api_json() {
    let mut server = Server::new();
    let data = json!([
        {
            "comment_biz_id": "root",
            "content": "Root",
            "resolved": false,
            "child_comments_list": [
                "hydrated", "id-only",
                {"comment_biz_id": "needs-content", "author": {"name": "Tom"}},
                {"comment_biz_id": "needs-author", "content": "Existing body"},
                {"comment_biz_id": "flat", "author": {"name": "Stub"}}
            ]
        },
        {"comment_biz_id": "flat", "author": {"name": "Full"}, "content": "Full comment"}
    ]);
    let list = mock_comments(&mut server, data.clone()).expect(3);
    let filtered = mock_filtered_comments(
        &mut server,
        &["hydrated", "id-only", "needs-content", "needs-author"],
        &json!([
            {
                "comment_biz_id": "hydrated",
                "author": {"name": "Ada"},
                "content": "Fetched",
                "child_comments_list": ["deep-reply"]
            },
            {"comment_biz_id": "needs-content", "content": "Fetched body"},
            {"comment_biz_id": "needs-author", "author": {"name": "Lee"}}
        ]),
    );
    let nested = mock_filtered_comments(
        &mut server,
        &["deep-reply"],
        &json!([{"comment_biz_id": "deep-reply", "author": {"name": "Ivy"}, "content": "Nested"}]),
    );
    let resolve = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(json!({"content": "Root", "resolved": true})))
        .with_body(r#"{"result":true}"#)
        .create();

    let output = mr_command(&server, &["comments", "list"])
        .assert()
        .success();
    assert_eq!(
        serde_json::from_slice::<Value>(&output.get_output().stdout).unwrap(),
        data
    );

    mr_command(&server, &["comments", "list"])
        .args(["--output", "text"])
        .assert()
        .success()
        .stdout(concat!(
            "0\troot\tfalse\t-\tRoot\n",
            "1\thydrated\tfalse\tAda\tFetched\n",
            "2\tdeep-reply\tfalse\tIvy\tNested\n",
            "1\tid-only\tfalse\t-\t\n",
            "1\tneeds-content\tfalse\tTom\tFetched body\n",
            "1\tneeds-author\tfalse\tLee\tExisting body\n",
            "1\tflat\tfalse\tFull\tFull comment\n",
        ));

    mr_command(&server, &["comments", "resolve", "--comment-id", "id-only"])
        .assert()
        .success();
    list.assert();
    filtered.assert();
    nested.assert();
    resolve.assert();
}

#[test]
fn replies_to_an_id_reference_after_a_filtered_lookup_of_the_parent() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([{
            "comment_biz_id": "root",
            "content": CONTENT,
            "resolved": true,
            "child_comments_list": ["parent"]
        }]),
    );
    let filtered = mock_filtered_comments(
        &mut server,
        &["parent"],
        &json!([{
            "comment_biz_id": "parent",
            "comment_type": "GLOBAL_COMMENT",
            "related_patchset": {"patchSetBizId": "parent-patch"}
        }]),
    );
    let reply = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "GLOBAL_COMMENT",
            "content": "Follow-up",
            "draft": false,
            "parent_comment_biz_id": "parent",
            "patchset_biz_id": "parent-patch",
            "resolved": false
        })))
        .with_body(r#"{"comment_biz_id":"new-reply"}"#)
        .create();
    let reopen = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(
            json!({"content": CONTENT, "resolved": false}),
        ))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(
        &server,
        &[
            "comments",
            "reply",
            "--parent-comment-id",
            "parent",
            "--content",
            "Follow-up",
        ],
    )
    .assert()
    .success();
    list.assert();
    filtered.assert();
    reply.assert();
    reopen.assert();
}

#[test]
fn uses_one_thread_topology_for_display_and_resolution_with_conflicting_links() {
    let mut server = Server::new();
    let list = mock_comments(
        &mut server,
        json!([
            {
                "comment_biz_id": "root",
                "content": "Root without resolution state",
                "child_comments_list": [{
                    "comment_biz_id": "parent",
                "author": {"name": "Reviewer"},
                    "content": "Parent",
                    "resolved": true,
                    "root_comment_biz_id": "other-root"
                }]
            },
            {
                "comment_biz_id": "nested",
                "content": "Nested reply",
                "parent_comment_biz_id": "parent",
                "root_comment_biz_id": "other-root",
                "resolved": false
            },
            {"comment_biz_id": "other-root", "content": "Other thread", "resolved": true}
        ]),
    )
    .expect(2);
    let resolve = server
        .mock("PUT", format!("{MR_PATH}/comments/root").as_str())
        .match_body(Matcher::Json(
            json!({"content": "Root without resolution state", "resolved": true}),
        ))
        .with_body(r#"{"result":true}"#)
        .create();

    mr_command(&server, &["comments", "list"])
        .args(["--output", "text"])
        .assert()
        .success()
        .stdout(concat!(
            "0\troot\tunknown\t-\tRoot without resolution state\n",
            "1\tparent\tunknown\tReviewer\tParent\n",
            "2\tnested\tunknown\t-\tNested reply\n",
            "0\tother-root\ttrue\t-\tOther thread\n",
        ));
    mr_command(&server, &["comments", "resolve", "--comment-id", "nested"])
        .assert()
        .success();
    list.assert();
    resolve.assert();
}

#[test]
fn lists_each_comment_with_depth_author_content_and_thread_resolution() {
    let mut server = Server::new();
    let data = json!([
        {"comment_biz_id": "grandchild-id", "author": {"username":"charlie"}, "content": "Grandchild"},
        {
            "comment_biz_id": "root-id",
            "author": {"name": "Alice"},
            "content": "First line | Second column\nNext line",
            "resolved": true,
            "child_comments_list": [{
                "comment_biz_id": "child-id",
                "author": {"name": "Bob"},
                "content": "Child",
                "resolved": false,
                "child_comments_list": ["grandchild-id"]
            }]
        },
        {"comment_biz_id": "open-id", "author": {"name": "Dana"}, "content": "Still open", "resolved": false}
    ]);
    let list = mock_comments(&mut server, data.clone()).expect(4);

    let output = mr_command(&server, &["comments", "list"])
        .assert()
        .success();
    assert_eq!(
        serde_json::from_slice::<Value>(&output.get_output().stdout).unwrap(),
        data
    );

    for format in ["table", "text", "markdown"] {
        let output = mr_command(&server, &["comments", "list"])
            .args(["--output", format])
            .assert()
            .success();
        let stdout = String::from_utf8_lossy(&output.get_output().stdout);
        let expected = [
            ("root-id", "0", "true", "Alice", "First line"),
            ("child-id", "1", "true", "Bob", "Child"),
            ("grandchild-id", "2", "true", "charlie", "Grandchild"),
            ("open-id", "0", "false", "Dana", "Still open"),
        ];
        let rows: Vec<_> = stdout
            .lines()
            .filter(|line| {
                expected
                    .iter()
                    .any(|(id, ..)| line.split_whitespace().any(|cell| cell == *id))
            })
            .collect();
        assert_eq!(rows.len(), expected.len(), "{format}: {stdout}");
        for (row, expected_cells) in rows.iter().zip(expected) {
            let (id, depth, resolved, author, content) = expected_cells;
            assert!(
                row.contains(id) && row.contains(author) && row.contains(content),
                "{row}"
            );
            assert!(row.split_whitespace().any(|cell| cell == depth), "{row}");
            assert!(row.split_whitespace().any(|cell| cell == resolved), "{row}");
        }
        assert!(rows[0].contains("Next line"), "{stdout}");
        if format == "markdown" {
            assert!(rows[0].contains(r"\|"), "{stdout}");
        }
    }
    list.assert();
}

#[test]
fn lists_and_resolves_comments_beyond_the_default_json_recursion_limit() {
    let mut server = Server::new();
    let depth = 256;
    let mut body = format!(
        "[{}",
        r#"{"author":{"name":"Reviewer"},"child_comments_list":["#.repeat(depth)
    );
    body.push_str(
        r#"{"author":{"name":"Reviewer"},"comment_biz_id":"deepest","content":"Deepest-reply"}"#,
    );
    for level in (0..depth).rev() {
        body.push_str(&format!(
            r#"],"comment_biz_id":"level-{level}","content":"Preserved","resolved":false}}"#
        ));
    }
    body.push(']');
    let list = server
        .mock("POST", format!("{MR_PATH}/comments/list").as_str())
        .match_body(Matcher::Json(json!({})))
        .with_body(&body)
        .expect(3)
        .create();
    let resolve = server
        .mock("PUT", format!("{MR_PATH}/comments/level-0").as_str())
        .match_body(Matcher::Json(
            json!({"content": "Preserved", "resolved": true}),
        ))
        .with_body(r#"{"result":true}"#)
        .create();

    let output = mr_command(&server, &["comments", "list"])
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&output.get_output().stdout);
    let compact = stdout
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>();
    assert!(compact == body, "JSON changed at depth {depth}");
    mr_command(&server, &["comments", "list"])
        .args(["--output", "text"])
        .assert()
        .success()
        .stdout(contains(format!(
            "{depth}\tdeepest\tfalse\tReviewer\tDeepest-reply"
        )));
    mr_command(&server, &["comments", "resolve", "--comment-id", "deepest"])
        .assert()
        .success();
    list.assert();
    resolve.assert();
}

#[test]
fn reports_bad_list_responses_with_the_http_status_and_full_url() {
    let deep_invalid_json = format!("[{}null{},{{\"x\":}}]", "[".repeat(8000), "]".repeat(8000));
    for (body, error) in [
        ("{}", "expected a comment array"),
        (deep_invalid_json.as_str(), "Failed to parse comment JSON"),
    ] {
        let mut server = Server::new();
        let list = server
            .mock("POST", format!("{MR_PATH}/comments/list").as_str())
            .match_body(Matcher::Json(json!({})))
            .with_status(202)
            .with_body(body)
            .create();
        mr_command(&server, &["comments", "list"])
            .assert()
            .code(1)
            .stdout("")
            .stderr(contains("HTTP 202"))
            .stderr(contains(format!("{}{MR_PATH}/comments/list", server.url())))
            .stderr(contains(error));
        list.assert();
    }
}

#[test]
fn lists_patchsets_via_the_diffs_route() {
    let mut server = Server::new();
    let list = server
        .mock("GET", format!("{MR_PATH}/diffs/patches").as_str())
        .with_body(r#"[{"patchSetBizId":"source-1"}]"#)
        .create();

    mr_command(&server, &["patchsets"])
        .assert()
        .success()
        .stdout(contains("source-1"));
    list.assert();
}

fn mock_patchsets(server: &mut Server) -> mockito::Mock {
    server
        .mock("GET", format!("{MR_PATH}/diffs/patches").as_str())
        .with_body(
            json!([
                {"patchSetBizId": "source-3", "relatedMergeItemType": "MERGE_SOURCE", "versionNo": 3},
                {"patchSetBizId": "target-4", "relatedMergeItemType": "MERGE_TARGET", "versionNo": 4},
                {"patchSetBizId": "source-2", "relatedMergeItemType": "MERGE_SOURCE", "versionNo": 2}
            ])
            .to_string(),
        )
        .create()
}

#[test]
fn creates_global_comment_on_latest_source_patchset_by_default() {
    let mut server = Server::new();
    let list = mock_patchsets(&mut server);
    let create = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "GLOBAL_COMMENT",
            "content": CONTENT,
            "draft": false,
            "patchset_biz_id": "source-3",
            "resolved": false
        })))
        .with_body(r#"{"comment_biz_id":"comment-1","state":"OPENED"}"#)
        .create();

    mr_command(&server, &["comments", "create", "--content", CONTENT])
        .assert()
        .success()
        .stdout(contains("comment-1"));
    list.assert();
    create.assert();
}

#[test]
fn create_requires_a_source_patchset_or_an_explicit_id() {
    let mut server = Server::new();
    let list = server
        .mock("GET", format!("{MR_PATH}/diffs/patches").as_str())
        .with_body(
            r#"[{"patchSetBizId":"target-1","relatedMergeItemType":"MERGE_TARGET","versionNo":1}]"#,
        )
        .create();
    let args = ["comments", "create", "--content", CONTENT];

    mr_command(&server, &args)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("Could not find the latest source patchset"));

    let create = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "GLOBAL_COMMENT",
            "content": CONTENT,
            "draft": false,
            "patchset_biz_id": "explicit-patch",
            "resolved": false
        })))
        .with_body(r#"{"comment_biz_id":"comment-1"}"#)
        .create();

    mr_command(&server, &args)
        .args(["--patchset-id", "explicit-patch"])
        .assert()
        .success();
    list.assert();
    create.assert();
}

#[test]
fn creates_inline_comment_with_file_line_and_comparison_patchsets() {
    let mut server = Server::new();
    let create = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .match_body(Matcher::Json(json!({
            "comment_type": "INLINE_COMMENT",
            "content": CONTENT,
            "draft": false,
            "file_path": "/docs/guide.md",
            "line_number": 1,
            "from_patchset_biz_id": "target-1",
            "to_patchset_biz_id": "source-3",
            "patchset_biz_id": "source-3",
            "resolved": false
        })))
        .with_body(r#"{"comment_biz_id":"comment-2","state":"OPENED"}"#)
        .create();

    mr_command(&server, &["comments", "create", "--content", CONTENT])
        .args([
            "--file-path",
            "/docs/guide.md",
            "--line-number",
            "1",
            "--from-patchset",
            "target-1",
            "--to-patchset",
            "source-3",
            "--patchset-id",
            "source-3",
        ])
        .assert()
        .success()
        .stdout(contains("comment-2"));
    create.assert();
}

#[test]
fn rejects_incomplete_or_invalid_inline_location_before_sending() {
    let mut server = Server::new();
    let request = server.mock("POST", Matcher::Any).expect(0).create();
    let create_args = ["comments", "create", "--content", CONTENT];

    mr_command(&server, &create_args)
        .args(["--file-path", "/docs/guide.md"])
        .assert()
        .failure()
        .stderr(contains("--line-number"));
    mr_command(&server, &create_args)
        .args(["--line-number", "1"])
        .assert()
        .failure()
        .stderr(contains("--file-path"));
    mr_command(&server, &create_args)
        .args(["--file-path", "/docs/guide.md", "--line-number", "0"])
        .assert()
        .failure()
        .stderr(contains("invalid value '0'"));
    mr_command(&server, &create_args)
        .args([
            "--file-path",
            "/docs/guide.md",
            "--line-number",
            "1",
            "--from-patchset",
            "target-1",
            "--to-patchset",
            "source-3",
            "--patchset-id",
            "source-2",
        ])
        .assert()
        .failure()
        .stderr(contains("--patchset-id must match"));
    request.assert();
}

#[test]
fn create_fails_on_http_400_and_on_http_200_business_failure() {
    for status in [400, 200] {
        let mut server = Server::new();
        let _list = mock_patchsets(&mut server);
        let create = server
            .mock("POST", format!("{MR_PATH}/comments").as_str())
            .with_status(status)
            .with_body(
                json!({
                    "success": false,
                    "result": null,
                    "errorCode": "RequestError",
                    "errorMessage": "请检查请求体参数JSON格式、参数名、参数类型是否正确。",
                    "requestId": "test-request"
                })
                .to_string(),
            )
            .create();

        mr_command(&server, &["comments", "create", "--content", CONTENT])
            .assert()
            .code(1)
            .stdout("")
            .stderr(contains("请检查请求体参数JSON格式"))
            .stderr(contains("test-request"))
            .stderr(contains(format!("{MR_PATH}/comments")));
        create.assert();
    }
}

#[test]
fn create_fails_on_success_response_without_a_comment_id() {
    let mut server = Server::new();
    let _list = mock_patchsets(&mut server);
    let create = server
        .mock("POST", format!("{MR_PATH}/comments").as_str())
        .with_body(r#"{"success":true,"result":null}"#)
        .create();

    mr_command(&server, &["comments", "create", "--content", CONTENT])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("comment_biz_id"));
    create.assert();
}

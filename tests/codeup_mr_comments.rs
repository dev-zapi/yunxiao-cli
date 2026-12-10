use assert_cmd::cargo::cargo_bin_cmd;
use assert_cmd::Command;
use mockito::{Matcher, Server};
use predicates::str::contains;
use serde_json::json;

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

#[test]
fn lists_comments_via_post_with_an_empty_filter() {
    let mut server = Server::new();
    let list = server
        .mock("POST", format!("{MR_PATH}/comments/list").as_str())
        .match_body(Matcher::Json(json!({})))
        .with_body("[]")
        .create();

    mr_command(&server, &["comments", "list"])
        .assert()
        .success()
        .stdout("[]\n");
    list.assert();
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

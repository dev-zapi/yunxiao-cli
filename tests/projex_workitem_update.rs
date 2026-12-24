use assert_cmd::cargo::cargo_bin_cmd;
use assert_cmd::Command;
use mockito::{Matcher, Server};
use predicates::str::contains;
use serde_json::json;

const WORKITEM_PATH: &str = "/oapi/v1/projex/organizations/test-org/workitems/work-1";

fn update_command(server: &Server, args: &[&str]) -> Command {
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
        "projex",
        "workitems",
        "update",
    ]);
    command
        .args(args)
        .args(["--space-id", "space-1", "--workitem-id", "work-1"]);
    command
}

#[test]
fn update_exits_nonzero_when_type_id_names_another_type() {
    // Regression: `update --type-id <other type>` used to send an empty body and exit 0,
    // which reads as a successful conversion although the work item keeps its type.
    let mut server = Server::new();
    let detail = server
        .mock("GET", WORKITEM_PATH)
        .with_body(
            json!({
                "id": "work-1",
                "serialNumber": "MMCL-1653",
                "categoryId": "Req",
                "workitemType": {"id": "type-req", "name": "产品类需求"}
            })
            .to_string(),
        )
        .expect(1)
        .create();
    let write = server.mock("PUT", Matcher::Any).expect(0).create();

    update_command(&server, &["--type-id", "type-task"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains(
            "update cannot change the type of work item 'work-1'",
        ))
        .stderr(contains("产品类需求 (type-req)"))
        .stderr(contains("--type-id names type-task"));
    detail.assert();
    write.assert();
}

#[test]
fn update_without_any_change_exits_nonzero() {
    let mut server = Server::new();
    let write = server.mock("PUT", Matcher::Any).expect(0).create();

    update_command(&server, &[])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("Nothing to update"));
    write.assert();
}

#[test]
fn update_rejects_the_workitem_type_field_before_any_request() {
    // The API accepts an unvalidated `workitemType` key, so the CLI must never forward it.
    let mut server = Server::new();
    let read = server.mock("GET", Matcher::Any).expect(0).create();
    let write = server.mock("PUT", Matcher::Any).expect(0).create();

    update_command(&server, &["--field", "workitemType=type-task"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("--field workitemType=... is not supported"));
    read.assert();
    write.assert();
}

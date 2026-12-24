use assert_cmd::cargo::cargo_bin_cmd;
use assert_cmd::Command;
use mockito::{Matcher, Server};
use predicates::str::contains;
use serde_json::json;

const BASE: &str = "/oapi/v1/projex/organizations/test-org";
const ITEM_PATH: &str = "/oapi/v1/projex/organizations/test-org/workitems/work-1";

fn convert_command(server: &Server, args: &[&str]) -> Command {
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
        "convert",
    ]);
    command
        .args(args)
        .args(["--space-id", "space-1", "--workitem-id", "work-1"]);
    command
}

fn requirement(type_id: &str, type_name: &str) -> String {
    json!({
        "id": "work-1",
        "serialNumber": "MMCL-1653",
        "categoryId": "Req",
        "workitemType": {"id": type_id, "name": type_name},
        "status": {"id": "100005", "name": "待处理"},
        "parentId": "parent-1",
        "space": {"id": "space-1"}
    })
    .to_string()
}

fn mock_space_requirement_types(server: &mut Server, types: serde_json::Value) -> mockito::Mock {
    server
        .mock(
            "GET",
            format!("{BASE}/projects/space-1/workitemTypes").as_str(),
        )
        .match_query(Matcher::Exact("category=Req".into()))
        .with_body(types.to_string())
        .expect(1)
        .create()
}

#[test]
fn convert_exits_nonzero_for_a_type_of_another_category() {
    // The API would store the new type but keep categoryId = Req, leaving the work item in the
    // wrong lists, so the CLI refuses before sending anything.
    let mut server = Server::new();
    let _item = server
        .mock("GET", ITEM_PATH)
        .with_body(requirement("type-req", "产品类需求"))
        .expect(1)
        .create();
    let _types = mock_space_requirement_types(
        &mut server,
        json!([{"id": "type-req", "name": "产品类需求", "categoryId": "Req"}]),
    );
    let _org_types = server
        .mock("GET", format!("{BASE}/workitemTypes").as_str())
        .with_body(
            json!([
                {"id": "type-req", "name": "产品类需求", "categoryId": "Req"},
                {"id": "type-task", "name": "任务", "categoryId": "Task"}
            ])
            .to_string(),
        )
        .expect(1)
        .create();
    let write = server.mock("PUT", Matcher::Any).expect(0).create();

    convert_command(&server, &["--type-id", "type-task"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains(
            "convert only switches between types of the same category",
        ))
        .stderr(contains("would stay in the Req lists"))
        .stderr(contains("web UI"));
    write.assert();
}

#[test]
fn convert_prints_the_work_item_after_switching_to_a_same_category_type() {
    let mut server = Server::new();
    let before = server
        .mock("GET", ITEM_PATH)
        .with_body(requirement("type-req", "产品类需求"))
        .expect(1)
        .create();
    let types = mock_space_requirement_types(
        &mut server,
        json!([
            {"id": "type-req", "name": "产品类需求", "categoryId": "Req"},
            {"id": "type-tech", "name": "技术类需求", "categoryId": "Req"}
        ]),
    );
    let workflow = server
        .mock(
            "GET",
            format!("{BASE}/projects/space-1/workitemTypes/type-tech/workflows").as_str(),
        )
        .with_body(
            r#"{"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}]}"#,
        )
        .expect(1)
        .create();
    let fields = server
        .mock(
            "GET",
            format!("{BASE}/projects/space-1/workitemTypes/type-tech/fields").as_str(),
        )
        .with_body("[]")
        .expect(1)
        .create();
    let write = server
        .mock("PUT", ITEM_PATH)
        .match_body(Matcher::Json(json!({"workitemType": "type-tech"})))
        .with_status(204)
        .expect(1)
        .create();
    let after = server
        .mock("GET", ITEM_PATH)
        .with_body(requirement("type-tech", "技术类需求"))
        .expect(1)
        .create();

    let cache = tempfile::tempdir().unwrap();
    convert_command(&server, &["--type-id", "type-tech"])
        .env("XDG_CACHE_HOME", cache.path())
        .assert()
        .success()
        .stdout(contains("技术类需求"))
        .stdout(contains("MMCL-1653"));
    before.assert();
    types.assert();
    workflow.assert();
    fields.assert();
    write.assert();
    after.assert();
}

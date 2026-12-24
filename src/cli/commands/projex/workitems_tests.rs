use super::*;
use clap::Parser;
use mockito::{Matcher, Server};
use serde_json::json;

#[test]
fn resolve_search_categories_defaults_to_three_types() {
    assert_eq!(resolve_search_categories(&[]), "Req,Task,Bug");
}

#[test]
fn resolve_search_categories_joins_multiple_values() {
    let categories = vec!["Req".to_string(), "Task".to_string(), "Bug".to_string()];
    assert_eq!(resolve_search_categories(&categories), "Req,Task,Bug");
}

#[test]
fn search_args_support_repeated_short_category_flags() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from([
        "test",
        "search",
        "--space-id",
        "proj-1",
        "-c",
        "Req",
        "-c",
        "Task",
        "-k",
        "login",
        "-n",
        "MMCL-123",
        "-v",
        "ver-1",
        "-S",
        "sprint-1",
        "-p",
        "2",
        "-P",
        "50",
    ]);

    let WorkitemsCmds::Search(args) = cli.command else {
        panic!("expected search command");
    };

    assert_eq!(args.space_id, "proj-1");
    assert_eq!(args.category, vec!["Req", "Task"]);
    assert_eq!(args.keyword.as_deref(), Some("login"));
    assert_eq!(args.serial_number.as_deref(), Some("MMCL-123"));
    assert_eq!(args.version_id.as_deref(), Some("ver-1"));
    assert_eq!(args.sprint_id.as_deref(), Some("sprint-1"));
    assert_eq!(args.page, 2);
    assert_eq!(args.page_size, 50);
}

#[test]
fn search_args_default_categories_when_omitted() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from(["test", "search", "--space-id", "proj-1"]);

    let WorkitemsCmds::Search(args) = cli.command else {
        panic!("expected search command");
    };

    assert!(args.category.is_empty());
    assert_eq!(resolve_search_categories(&args.category), "Req,Task,Bug");
    assert_eq!(args.page, 1);
    assert_eq!(args.page_size, 20);
}

#[test]
fn resolve_search_categories_preserves_custom_values() {
    let categories = vec!["CustomReq".to_string(), "Spike".to_string()];
    assert_eq!(resolve_search_categories(&categories), "CustomReq,Spike");
}

#[test]
fn build_search_body_uses_default_categories_when_omitted() {
    let args = WiSearchArgs {
        space_id: "proj-1".to_string(),
        category: Vec::new(),
        keyword: None,
        serial_number: None,
        version_id: None,
        sprint_id: None,
        page_size: 20,
        page: 1,
    };

    let body = build_workitems_search_body(&args);

    assert_eq!(body["category"], "Req,Task,Bug");
    assert_eq!(body["spaceId"], "proj-1");
    assert_eq!(body["page"], 1);
    assert_eq!(body["perPage"], 20);
    assert!(body.get("conditions").is_none());
}

#[test]
fn build_search_body_joins_categories_and_includes_conditions() {
    let args = WiSearchArgs {
        space_id: "proj-1".to_string(),
        category: vec!["Req".to_string(), "Task".to_string()],
        keyword: Some("login".to_string()),
        serial_number: Some("MMCL-123".to_string()),
        version_id: Some("ver-1".to_string()),
        sprint_id: Some("sprint-1".to_string()),
        page_size: 50,
        page: 2,
    };

    let body = build_workitems_search_body(&args);

    assert_eq!(body["category"], "Req,Task");
    assert_eq!(body["spaceId"], "proj-1");
    assert_eq!(body["page"], 2);
    assert_eq!(body["perPage"], 50);

    let conditions = body["conditions"].as_str().unwrap();
    assert!(conditions.contains("\"fieldIdentifier\":\"subject\""));
    assert!(conditions.contains("\"fieldIdentifier\":\"serialNumber\""));
    assert!(conditions.contains("\"fieldIdentifier\":\"version\""));
    assert!(conditions.contains("\"fieldIdentifier\":\"sprint\""));
}

#[test]
fn fields_args_accept_space_id_and_project_id_alias() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from([
        "test",
        "fields",
        "--space-id",
        "space-1",
        "--type-id",
        "type-1",
    ]);
    let WorkitemsCmds::Fields(args) = cli.command else {
        panic!("expected fields command");
    };
    assert_eq!(resolve_fields_space_id(&args).unwrap(), "space-1");

    let cli = TestCli::parse_from([
        "test",
        "fields",
        "--project-id",
        "space-1",
        "--type-id",
        "type-1",
    ]);
    let WorkitemsCmds::Fields(args) = cli.command else {
        panic!("expected fields command");
    };
    assert_eq!(resolve_fields_space_id(&args).unwrap(), "space-1");
}

#[test]
fn fields_args_reject_conflicting_alias_values() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from([
        "test",
        "fields",
        "--space-id",
        "space-1",
        "--project-id",
        "space-2",
        "--type-id",
        "type-1",
    ]);
    let WorkitemsCmds::Fields(args) = cli.command else {
        panic!("expected fields command");
    };
    assert!(resolve_fields_space_id(&args).is_err());
}

#[test]
fn labels_cannot_be_set_through_dynamic_fields() {
    let fields = vec![("labels".to_string(), "ready".to_string())];
    let reserved = HashSet::new();
    let error = validate_dynamic_field_overrides(&fields, &reserved).unwrap_err();
    assert!(error.to_string().contains("Use --labels"));
}

#[test]
fn required_fields_ignore_values_with_defaults() {
    let configs = HashMap::from([
        (
            "assignedTo".to_string(),
            FieldConfig {
                field_id: "assignedTo".into(),
                field_identifier: "assignedTo".into(),
                field_name: "负责人".into(),
                field_format: "user".into(),
                required: true,
                default_value: None,
            },
        ),
        (
            "priority".to_string(),
            FieldConfig {
                field_id: "priority".into(),
                field_identifier: "priority".into(),
                field_name: "优先级".into(),
                field_format: "list".into(),
                required: true,
                default_value: Some(json!("medium")),
            },
        ),
    ]);
    assert!(validate_required_create_fields(&configs, &HashSet::new()).is_err());
    assert!(
        validate_required_create_fields(&configs, &HashSet::from(["assignedTo".to_string()]))
            .is_ok()
    );
}

#[test]
fn required_fields_match_field_identifiers() {
    let config = FieldConfig {
        field_id: "internal-field-id".into(),
        field_identifier: "customRequired".into(),
        field_name: "Required custom field".into(),
        field_format: "input".into(),
        required: true,
        default_value: None,
    };
    let configs = HashMap::from([(config.field_identifier.clone(), config)]);

    assert!(validate_required_create_fields(
        &configs,
        &HashSet::from(["customRequired".to_string()])
    )
    .is_ok());
    let error = validate_required_create_fields(&configs, &HashSet::new()).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("fieldIdentifier: customRequired"));
    assert!(message.contains("id: internal-field-id"));
    assert!(message.contains("--field customRequired=<value>"));
}

#[test]
fn stable_detail_requires_requested_fields() {
    let labels = vec![ResolvedLabel {
        id: "abcdef0123456789abcdef0123".into(),
        name: "ready".into(),
    }];
    let detail = json!({
        "id": "work-1",
        "subject": "subject",
        "assignedTo": {"id": "user-1"},
        "labels": [{"id": "abcdef0123456789abcdef0123"}]
    });
    assert!(
        workitem_detail_mismatches(&detail, "work-1", "subject", Some("user-1"), &labels)
            .is_empty()
    );
}

fn create_args(space_id: String, type_id: String) -> WiCreateArgs {
    WiCreateArgs {
        space_id,
        type_id,
        subject: "Reliable work item".into(),
        assignee: None,
        sprint_id: None,
        priority: None,
        labels: Some("ready-for-agent".into()),
        description: None,
        description_file: None,
        description_format: DescriptionFormat::Markdown,
        wait_timeout: 1,
        fields: Vec::new(),
    }
}

#[tokio::test]
async fn create_returns_stable_detail_after_resolving_label_name() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-{suffix}");
    let space_id = format!("space-{suffix}");
    let type_id = format!("type-{suffix}");
    let label_id = "e4995af971162ddb8faa7dc1a1";

    let fields = server
        .mock(
            "GET",
            format!(
                "/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/workitemTypes/{type_id}/fields"
            )
            .as_str(),
        )
        .with_body(json!([{
            "id": "subject",
            "name": "Title",
            "format": "string",
            "required": true,
            "defaultValue": null
        }]).to_string())
        .create_async()
        .await;
    let label_list = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/labels").as_str(),
        )
        .with_body(json!([{"id": label_id, "name": "ready-for-agent"}]).to_string())
        .create_async()
        .await;
    let create = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems").as_str(),
        )
        .match_body(Matcher::PartialJson(json!({
            "subject": "Reliable work item",
            "spaceId": space_id,
            "workitemTypeId": type_id,
            "labels": [label_id]
        })))
        .with_body(json!({"id": "work-1"}).to_string())
        .create_async()
        .await;
    let detail = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-1").as_str(),
        )
        .with_body(
            json!({
                "id": "work-1",
                "subject": "Reliable work item",
                "labels": [{"id": label_id, "name": "ready-for-agent"}]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let args = create_args(space_id, type_id);
    let result = create_workitem(&args, &client, &org_id).await.unwrap();

    assert_eq!(result["id"], "work-1");
    fields.assert_async().await;
    label_list.assert_async().await;
    create.assert_async().await;
    detail.assert_async().await;
}

#[tokio::test]
async fn create_with_zero_wait_timeout_returns_the_raw_response() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-raw-{suffix}");
    let space_id = format!("space-raw-{suffix}");
    let type_id = format!("type-raw-{suffix}");

    let fields = server
        .mock(
            "GET",
            format!(
                "/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/workitemTypes/{type_id}/fields"
            )
            .as_str(),
        )
        .with_body(json!([]).to_string())
        .create_async()
        .await;
    let create = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems").as_str(),
        )
        .with_body(json!({"id": "work-raw", "queued": true}).to_string())
        .create_async()
        .await;
    let detail = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-raw").as_str(),
        )
        .expect(0)
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let mut args = create_args(space_id, type_id);
    args.labels = None;
    args.wait_timeout = 0;
    let result = create_workitem(&args, &client, &org_id).await.unwrap();

    assert_eq!(result, json!({"id": "work-raw", "queued": true}));
    fields.assert_async().await;
    create.assert_async().await;
    detail.assert_async().await;
}

#[tokio::test]
async fn stable_wait_retries_a_not_found_detail_once() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-404-{suffix}");
    let space_id = format!("space-404-{suffix}");
    let workitem_path = format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-404");

    let not_found = server
        .mock("GET", workitem_path.as_str())
        .expect(1)
        .with_status(404)
        .with_body(json!({"errorCode": "NotFound", "errorMessage": "not ready"}).to_string())
        .create_async()
        .await;
    let detail = server
        .mock("GET", workitem_path.as_str())
        .expect(1)
        .with_body(json!({"id": "work-404", "subject": "Reliable work item"}).to_string())
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let mut args = create_args(space_id, "type-404".into());
    args.labels = None;
    args.wait_timeout = 1;
    let result = wait_for_stable_workitem(&client, &org_id, &args, "work-404", &[], Vec::new())
        .await
        .unwrap();

    assert_eq!(result["id"], "work-404");
    not_found.assert_async().await;
    detail.assert_async().await;
}

#[tokio::test]
async fn create_repairs_missing_labels_on_the_known_work_item() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-repair-{suffix}");
    let space_id = format!("space-repair-{suffix}");
    let type_id = format!("type-repair-{suffix}");
    let label_id = "e4995af971162ddb8faa7dc1a1";

    let fields = server
        .mock(
            "GET",
            format!(
                "/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/workitemTypes/{type_id}/fields"
            )
            .as_str(),
        )
        .with_body(json!([]).to_string())
        .create_async()
        .await;
    let label_list = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/labels").as_str(),
        )
        .with_body(json!([{"id": label_id, "name": "ready-for-agent"}]).to_string())
        .create_async()
        .await;
    let create = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems").as_str(),
        )
        .with_body(json!({"id": "work-2"}).to_string())
        .create_async()
        .await;
    let missing_detail = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-2").as_str(),
        )
        .expect(1)
        .with_body(
            json!({"id": "work-2", "subject": "Reliable work item", "labels": null}).to_string(),
        )
        .create_async()
        .await;
    let repaired = server
        .mock(
            "PUT",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-2").as_str(),
        )
        .match_body(Matcher::Json(json!({"labels": [label_id]})))
        .with_body(json!({"status": "ok"}).to_string())
        .create_async()
        .await;
    let stable_detail = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-2").as_str(),
        )
        .expect(1)
        .with_body(
            json!({
                "id": "work-2",
                "subject": "Reliable work item",
                "labels": [{"id": label_id, "name": "ready-for-agent"}]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let args = create_args(space_id, type_id);
    let result = create_workitem(&args, &client, &org_id).await.unwrap();

    assert_eq!(result["id"], "work-2");
    fields.assert_async().await;
    label_list.assert_async().await;
    create.assert_async().await;
    missing_detail.assert_async().await;
    repaired.assert_async().await;
    stable_detail.assert_async().await;
}

#[tokio::test]
async fn update_reloads_labels_once_after_a_label_validation_error() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-update-{suffix}");
    let space_id = format!("space-update-{suffix}");
    let old_label_id = "e4995af971162ddb8faa7dc1a1";
    let refreshed_label_id = "a9df0f9f3937055a2f6d77e198";
    let labels_path = format!("/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/labels");
    let workitem_path = format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-3");

    let initial_labels = server
        .mock("GET", labels_path.as_str())
        .expect(1)
        .with_body(json!([{"id": old_label_id, "name": "ready-for-agent"}]).to_string())
        .create_async()
        .await;
    let initial_update = server
        .mock("PUT", workitem_path.as_str())
        .expect(1)
        .match_body(Matcher::Json(json!({"labels": [old_label_id]})))
        .with_status(400)
        .with_body(
            json!({
                "errorCode": "InvaildData.Failed",
                "errorMessage": "标签未找到"
            })
            .to_string(),
        )
        .create_async()
        .await;
    let refreshed_labels = server
        .mock("GET", labels_path.as_str())
        .expect(1)
        .with_body(json!([{"id": refreshed_label_id, "name": "ready-for-agent"}]).to_string())
        .create_async()
        .await;
    let retried_update = server
        .mock("PUT", workitem_path.as_str())
        .expect(1)
        .match_body(Matcher::Json(json!({"labels": [refreshed_label_id]})))
        .with_body(json!({"status": "ok"}).to_string())
        .create_async()
        .await;

    let args = WiUpdateArgs {
        space_id,
        workitem_id: "work-3".into(),
        type_id: None,
        subject: None,
        assignee: None,
        status: None,
        priority: None,
        labels: Some("ready-for-agent".into()),
        description: None,
        description_file: None,
        description_format: DescriptionFormat::Markdown,
        fields: Vec::new(),
    };
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = update_workitem(&args, &client, &org_id).await.unwrap();

    assert_eq!(result["status"], "ok");
    initial_labels.assert_async().await;
    initial_update.assert_async().await;
    refreshed_labels.assert_async().await;
    retried_update.assert_async().await;
}

fn minimal_update_args(description_format: DescriptionFormat) -> WiUpdateArgs {
    WiUpdateArgs {
        space_id: "space-1".into(),
        workitem_id: "work-1".into(),
        type_id: None,
        subject: None,
        assignee: None,
        status: None,
        priority: None,
        labels: None,
        description: None,
        description_file: None,
        description_format,
        fields: Vec::new(),
    }
}

#[test]
fn workitem_type_cannot_be_set_through_dynamic_fields() {
    let fields = vec![("workitemType".to_string(), "type-task".to_string())];
    let error = validate_dynamic_field_overrides(&fields, &HashSet::new()).unwrap_err();
    assert!(error.to_string().contains(
        "To switch to another type of the same category, run: yunxiao projex workitems convert"
    ));
}

#[test]
fn update_type_id_must_name_the_current_type() {
    let detail = json!({"workitemType": {"id": "type-req", "name": "产品类需求"}});
    ensure_update_type_is_current(&detail, "space-1", "work-1", "type-req").unwrap();

    let error =
        ensure_update_type_is_current(&detail, "space-1", "work-1", "type-tech").unwrap_err();
    let message = error.to_string();
    assert!(message.contains("update cannot change the type of work item 'work-1'"));
    assert!(message.contains("产品类需求 (type-req)"));
    assert!(message.contains("--type-id names type-tech"));
    assert!(message.contains(
        "yunxiao projex workitems convert --space-id space-1 --workitem-id work-1 --type-id type-tech"
    ));
}

#[test]
fn update_treats_a_missing_current_type_as_a_mismatch() {
    let detail = json!({"workitemType": null});
    let error =
        ensure_update_type_is_current(&detail, "space-1", "work-1", "type-req").unwrap_err();
    assert!(error
        .to_string()
        .contains("current type: <unknown> (<unknown>)"));
}

#[test]
fn update_without_any_change_is_rejected() {
    ensure_update_has_changes(&json!({})).unwrap_err();
    ensure_update_has_changes(&json!({"subject": "x"})).unwrap();
}

#[tokio::test]
async fn update_rejects_a_type_change_without_sending_a_write() {
    let mut server = Server::new_async().await;
    let detail = server
        .mock(
            "GET",
            "/oapi/v1/projex/organizations/org-1/workitems/work-1",
        )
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
        .create_async()
        .await;
    let field_configs = server
        .mock(
            "GET",
            "/oapi/v1/projex/organizations/org-1/projects/space-1/workitemTypes/type-task/fields",
        )
        .expect(0)
        .create_async()
        .await;
    let write = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create_async()
        .await;

    let mut args = minimal_update_args(DescriptionFormat::Markdown);
    args.type_id = Some("type-task".into());
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = update_workitem(&args, &client, "org-1").await.unwrap_err();

    assert!(error.to_string().contains("update cannot change the type"));
    detail.assert_async().await;
    field_configs.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn update_with_the_current_type_sends_only_the_requested_fields() {
    let mut server = Server::new_async().await;
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let org_id = format!("org-{suffix}");
    let space_id = format!("space-{suffix}");
    let type_id = format!("type-{suffix}");
    let detail = server
        .mock(
            "GET",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-1").as_str(),
        )
        .with_body(json!({"workitemType": {"id": type_id, "name": "任务"}}).to_string())
        .expect(1)
        .create_async()
        .await;
    let field_configs = server
        .mock(
            "GET",
            format!(
                "/oapi/v1/projex/organizations/{org_id}/projects/{space_id}/workitemTypes/{type_id}/fields"
            )
            .as_str(),
        )
        .with_body("[]")
        .expect(1)
        .create_async()
        .await;
    let write = server
        .mock(
            "PUT",
            format!("/oapi/v1/projex/organizations/{org_id}/workitems/work-1").as_str(),
        )
        .match_body(Matcher::Json(json!({"subject": "实现列表"})))
        .expect(1)
        .create_async()
        .await;

    let mut args = minimal_update_args(DescriptionFormat::Markdown);
    args.space_id = space_id;
    args.type_id = Some(type_id);
    args.subject = Some("实现列表".into());
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    update_workitem(&args, &client, &org_id).await.unwrap();

    detail.assert_async().await;
    field_configs.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn update_without_changes_sends_no_write() {
    let mut server = Server::new_async().await;
    let write = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create_async()
        .await;

    let args = minimal_update_args(DescriptionFormat::Markdown);
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = update_workitem(&args, &client, "org-1").await.unwrap_err();

    assert!(error.to_string().contains("Nothing to update"));
    write.assert_async().await;
}

#[tokio::test]
async fn update_rejects_the_workitem_type_field_before_any_request() {
    let mut server = Server::new_async().await;
    let read = server
        .mock("GET", Matcher::Any)
        .expect(0)
        .create_async()
        .await;
    let write = server
        .mock("PUT", Matcher::Any)
        .expect(0)
        .create_async()
        .await;

    let mut args = minimal_update_args(DescriptionFormat::Markdown);
    args.fields = vec!["workitemType=type-task".into()];
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = update_workitem(&args, &client, "org-1").await.unwrap_err();

    assert!(error.to_string().contains(
        "To switch to another type of the same category, run: yunxiao projex workitems convert"
    ));
    read.assert_async().await;
    write.assert_async().await;
}

#[test]
fn update_body_defaults_format_to_markdown_when_description_set() {
    // Regression: an update that carries a description must always send formatType,
    // otherwise YunXiao resets the stored description to RICHTEXT.
    let args = minimal_update_args(DescriptionFormat::Markdown);
    let description = Some("# hi".to_string());
    let body = build_update_body(&args, &description, &[], &[]);
    assert_eq!(body["description"], "# hi");
    assert_eq!(body["formatType"], "MARKDOWN");
}

#[test]
fn update_body_uses_richtext_when_text_format_requested() {
    let args = minimal_update_args(DescriptionFormat::Text);
    let description = Some("plain".to_string());
    let body = build_update_body(&args, &description, &[], &[]);
    assert_eq!(body["formatType"], "RICHTEXT");
}

#[test]
fn update_body_omits_format_when_no_description() {
    let args = minimal_update_args(DescriptionFormat::Markdown);
    let body = build_update_body(&args, &None, &[], &[]);
    assert!(body.get("description").is_none());
    assert!(body.get("formatType").is_none());
}

// Tests for workitems get with serial number support

#[test]
fn get_args_accept_workitem_id_only() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from(["test", "get", "--workitem-id", "abc123"]);
    let WorkitemsCmds::Get(args) = cli.command else {
        panic!("expected get command");
    };
    assert_eq!(args.workitem_id.as_deref(), Some("abc123"));
    assert!(args.serial_number.is_none());
    assert!(args.space_id.is_none());
}

#[test]
fn get_args_accept_serial_number_only() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from(["test", "get", "-n", "MMCL-1162"]);
    let WorkitemsCmds::Get(args) = cli.command else {
        panic!("expected get command");
    };
    assert_eq!(args.serial_number.as_deref(), Some("MMCL-1162"));
    assert!(args.workitem_id.is_none());
    assert!(args.space_id.is_none());
}

#[test]
fn get_args_accept_serial_number_with_space_id() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let cli = TestCli::parse_from(["test", "get", "-n", "MMCL-1162", "--space-id", "proj-1"]);
    let WorkitemsCmds::Get(args) = cli.command else {
        panic!("expected get command");
    };
    assert_eq!(args.serial_number.as_deref(), Some("MMCL-1162"));
    assert_eq!(args.space_id.as_deref(), Some("proj-1"));
    assert!(args.workitem_id.is_none());
}

#[test]
fn get_args_reject_both_workitem_id_and_serial_number() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let result =
        TestCli::try_parse_from(["test", "get", "--workitem-id", "abc123", "-n", "MMCL-1162"]);
    assert!(result.is_err());
}

#[test]
fn get_args_require_at_least_one_identifier() {
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: WorkitemsCmds,
    }

    let result = TestCli::try_parse_from(["test", "get"]);
    assert!(result.is_err());
}

#[test]
fn parse_serial_number_prefix_simple() {
    let prefix = parse_serial_number_prefix("MMCL-1162").unwrap();
    assert_eq!(prefix, "MMCL");
}

#[test]
fn parse_serial_number_prefix_with_hyphen_in_custom_code() {
    let prefix = parse_serial_number_prefix("AB-CD-12").unwrap();
    assert_eq!(prefix, "AB-CD");
}

#[test]
fn parse_serial_number_prefix_invalid_no_hyphen() {
    assert!(parse_serial_number_prefix("MMCL1162").is_none());
}

#[test]
fn parse_serial_number_prefix_invalid_leading_hyphen() {
    assert!(parse_serial_number_prefix("-1162").is_none());
}

#[test]
fn parse_serial_number_prefix_invalid_trailing_hyphen() {
    assert!(parse_serial_number_prefix("MMCL-").is_none());
}

#[tokio::test]
async fn find_project_by_custom_code_returns_id_on_single_match() {
    let mut server = Server::new_async().await;
    let org_id = "test-org";
    let target_code = "MMCL";
    let expected_id = "space-abc123";

    let mock = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/projects:search").as_str(),
        )
        .with_body(
            json!([
                {"id": "space-other", "customCode": "OTHER"},
                {"id": expected_id, "customCode": target_code},
                {"id": "space-another", "customCode": "ANOTHER"}
            ])
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = find_project_by_custom_code(&client, org_id, target_code)
        .await
        .unwrap();
    assert_eq!(result, expected_id);
    mock.assert_async().await;
}

#[tokio::test]
async fn find_project_by_custom_code_returns_error_on_no_match() {
    let mut server = Server::new_async().await;
    let org_id = "test-org";

    let mock = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/projects:search").as_str(),
        )
        .with_body(
            json!([
                {"id": "space-1", "customCode": "PROJ1"},
                {"id": "space-2", "customCode": "PROJ2"}
            ])
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = find_project_by_custom_code(&client, org_id, "MMCL").await;
    assert!(result.is_err());
    let error_msg = result.unwrap_err().to_string();
    assert!(error_msg.contains("No project found with customCode 'MMCL'"));
    assert!(error_msg.contains("Available customCodes:"));
    mock.assert_async().await;
}

#[tokio::test]
async fn find_project_by_custom_code_returns_error_on_multiple_matches() {
    let mut server = Server::new_async().await;
    let org_id = "test-org";

    let mock = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/projects:search").as_str(),
        )
        .with_body(
            json!([
                {"id": "space-1", "customCode": "MMCL"},
                {"id": "space-2", "customCode": "MMCL"},
                {"id": "space-3", "customCode": "OTHER"}
            ])
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = find_project_by_custom_code(&client, org_id, "MMCL").await;
    assert!(result.is_err());
    let error_msg = result.unwrap_err().to_string();
    assert!(error_msg.contains("Multiple projects found with customCode 'MMCL'"));
    assert!(error_msg.contains("Matching project IDs:"));
    mock.assert_async().await;
}

#[tokio::test]
async fn find_project_by_custom_code_handles_pagination() {
    let mut server = Server::new_async().await;
    let org_id = "test-org";
    let target_code = "MMCL";
    let expected_id = "space-abc123";

    // First page with exactly 100 projects (triggers pagination)
    let first_page_projects: Vec<_> = (0..100)
        .map(|i| json!({"id": format!("space-{i}"), "customCode": format!("PROJ{i}")}))
        .collect();

    let mock1 = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/projects:search").as_str(),
        )
        .with_body(serde_json::to_string(&first_page_projects).unwrap())
        .create_async()
        .await;

    // Second page with the match
    let mock2 = server
        .mock(
            "POST",
            format!("/oapi/v1/projex/organizations/{org_id}/projects:search").as_str(),
        )
        .with_body(
            json!([
                {"id": expected_id, "customCode": target_code},
                {"id": "space-101", "customCode": "PROJ101"}
            ])
            .to_string(),
        )
        .create_async()
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = find_project_by_custom_code(&client, org_id, target_code)
        .await
        .unwrap();
    assert_eq!(result, expected_id);
    mock1.assert_async().await;
    mock2.assert_async().await;
}

#[test]
fn build_get_by_serial_number_body_includes_serial_number_condition_and_space_id() {
    let body = build_get_by_serial_number_body("MMCL-1162", "space-abc123");

    assert_eq!(body["category"], "Req,Task,Bug");
    assert_eq!(body["spaceId"], "space-abc123");
    assert_eq!(body["page"], 1);
    assert_eq!(body["perPage"], 5);

    let conditions = body["conditions"].as_str().unwrap();
    assert!(conditions.contains("\"fieldIdentifier\":\"serialNumber\""));
    assert!(conditions.contains("\"operator\":\"CONTAINS\""));
    assert!(conditions.contains("MMCL-1162"));
}

const CONVERT_CURRENT_TYPE: &str = "产品类需求";
const CONVERT_TARGET_TYPE: &str = "技术类需求";

/// IDs and paths for a `convert` run. IDs are unique per run so the field-config cache cannot
/// carry a response between runs.
struct ConvertFixture {
    org_id: String,
    space_id: String,
    base: String,
    item_path: String,
    current: String,
    target: String,
    task: String,
    disabled: String,
}

impl ConvertFixture {
    fn new() -> Self {
        let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap();
        let org_id = format!("org-{suffix}");
        let base = format!("/oapi/v1/projex/organizations/{org_id}");
        Self {
            org_id,
            space_id: format!("space-{suffix}"),
            item_path: format!("{base}/workitems/work-1"),
            base,
            current: format!("type-product-{suffix}"),
            target: format!("type-tech-{suffix}"),
            task: format!("type-task-{suffix}"),
            disabled: format!("type-biz-{suffix}"),
        }
    }

    fn detail(
        &self,
        type_id: &str,
        type_name: &str,
        status_id: &str,
        status_name: &str,
    ) -> serde_json::Value {
        json!({
            "id": "work-1",
            "serialNumber": "MMCL-1653",
            "categoryId": "Req",
            "workitemType": {"id": type_id, "name": type_name},
            "status": {"id": status_id, "name": status_name},
            "parentId": "parent-1",
            "space": {"id": self.space_id, "name": "MMCL"}
        })
    }

    fn args(&self, target: &str) -> WiConvertArgs {
        WiConvertArgs {
            space_id: self.space_id.clone(),
            workitem_id: "work-1".into(),
            type_id: target.into(),
        }
    }

    fn types_path(&self) -> String {
        format!("{}/projects/{}/workitemTypes", self.base, self.space_id)
    }

    fn listed_types(&self) -> serde_json::Value {
        json!([
            {"id": self.current, "name": CONVERT_CURRENT_TYPE, "categoryId": "Req"},
            {"id": self.target, "name": CONVERT_TARGET_TYPE, "categoryId": "Req"}
        ])
    }

    fn org_types(&self) -> serde_json::Value {
        json!([
            {"id": self.current, "name": CONVERT_CURRENT_TYPE, "categoryId": "Req"},
            {"id": self.target, "name": CONVERT_TARGET_TYPE, "categoryId": "Req"},
            {"id": self.disabled, "name": "业务类需求", "categoryId": "Req"},
            {"id": self.task, "name": "任务", "categoryId": "Task"}
        ])
    }

    async fn mock_item(&self, server: &mut Server, detail: serde_json::Value) -> mockito::Mock {
        server
            .mock("GET", self.item_path.as_str())
            .with_body(detail.to_string())
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_space_types(
        &self,
        server: &mut Server,
        types: serde_json::Value,
    ) -> mockito::Mock {
        server
            .mock("GET", self.types_path().as_str())
            .match_query(Matcher::Exact("category=Req".into()))
            .with_body(types.to_string())
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_org_types(&self, server: &mut Server, types: serde_json::Value) -> mockito::Mock {
        server
            .mock("GET", format!("{}/workitemTypes", self.base).as_str())
            .with_body(types.to_string())
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_target_workflow(&self, server: &mut Server, body: &str) -> mockito::Mock {
        server
            .mock(
                "GET",
                format!(
                    "{}/projects/{}/workitemTypes/{}/workflows",
                    self.base, self.space_id, self.target
                )
                .as_str(),
            )
            .with_body(body)
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_target_fields(&self, server: &mut Server, body: &str) -> mockito::Mock {
        server
            .mock(
                "GET",
                format!(
                    "{}/projects/{}/workitemTypes/{}/fields",
                    self.base, self.space_id, self.target
                )
                .as_str(),
            )
            .with_body(body)
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_write(&self, server: &mut Server) -> mockito::Mock {
        server
            .mock("PUT", self.item_path.as_str())
            .match_body(Matcher::Json(json!({"workitemType": self.target})))
            .with_status(204)
            .expect(1)
            .create_async()
            .await
    }

    async fn mock_no_write(server: &mut Server) -> mockito::Mock {
        server
            .mock("PUT", Matcher::Any)
            .expect(0)
            .create_async()
            .await
    }
}

#[tokio::test]
async fn convert_switches_to_another_type_of_the_same_category_and_reads_it_back() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let before = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(&mut server, fixture.listed_types())
        .await;
    let workflow = fixture
        .mock_target_workflow(
            &mut server,
            r#"{"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}, {"id": "100010", "name": "处理中"}]}"#,
        )
        .await;
    let fields = fixture.mock_target_fields(&mut server, "[]").await;
    let write = fixture.mock_write(&mut server).await;
    let after = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.target, CONVERT_TARGET_TYPE, "100005", "待处理"),
        )
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let result = convert_workitem(&fixture.args(&fixture.target), &client, &fixture.org_id)
        .await
        .unwrap();

    assert_eq!(result["workitemType"]["name"], CONVERT_TARGET_TYPE);
    before.assert_async().await;
    types.assert_async().await;
    workflow.assert_async().await;
    fields.assert_async().await;
    write.assert_async().await;
    after.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_type_of_another_category_without_writing() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(
            &mut server,
            json!([{"id": fixture.current, "name": CONVERT_CURRENT_TYPE, "categoryId": "Req"}]),
        )
        .await;
    let org_types = fixture
        .mock_org_types(&mut server, fixture.org_types())
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.task), &client, &fixture.org_id)
        .await
        .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("convert only switches between types of the same category"));
    assert!(message.contains(&format!(
        "from type '{CONVERT_CURRENT_TYPE}' (category Req) to type '任务' ({})",
        fixture.task
    )));
    assert!(message.contains("would stay in the Req lists"));
    item.assert_async().await;
    types.assert_async().await;
    org_types.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_same_category_type_the_space_has_not_enabled() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(
            &mut server,
            json!([{"id": fixture.current, "name": CONVERT_CURRENT_TYPE, "categoryId": "Req"}]),
        )
        .await;
    let org_types = fixture
        .mock_org_types(&mut server, fixture.org_types())
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.disabled), &client, &fixture.org_id)
        .await
        .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("is a Req type but is not enabled in this space"));
    assert!(message.contains("Enabled Req types: 产品类需求"));
    item.assert_async().await;
    types.assert_async().await;
    org_types.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_an_unknown_type_id() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(
            &mut server,
            json!([{"id": fixture.current, "name": CONVERT_CURRENT_TYPE, "categoryId": "Req"}]),
        )
        .await;
    let org_types = fixture
        .mock_org_types(
            &mut server,
            json!([{"id": fixture.current, "categoryId": "Req"}]),
        )
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args("type-missing"), &client, &fixture.org_id)
        .await
        .unwrap_err();

    assert!(error
        .to_string()
        .contains("Unknown work-item type ID 'type-missing'"));
    item.assert_async().await;
    types.assert_async().await;
    org_types.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_status_outside_the_target_workflow() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "156603", "设计中"),
        )
        .await;
    let types = fixture
        .mock_space_types(&mut server, fixture.listed_types())
        .await;
    let workflow = fixture
        .mock_target_workflow(
            &mut server,
            r#"{"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}, {"id": "100010", "name": "处理中"}]}"#,
        )
        .await;
    // The target's field configuration is not read once the status check fails.
    let fields = server
        .mock(
            "GET",
            format!(
                "{}/projects/{}/workitemTypes/{}/fields",
                fixture.base, fixture.space_id, fixture.target
            )
            .as_str(),
        )
        .expect(0)
        .create_async()
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.target), &client, &fixture.org_id)
        .await
        .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("is in status '设计中' (156603)"));
    assert!(message.contains("Move it to one of these statuses first, then convert again: 待处理 (100005), 处理中 (100010)"));
    item.assert_async().await;
    types.assert_async().await;
    workflow.assert_async().await;
    fields.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_target_whose_required_fields_are_missing() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(&mut server, fixture.listed_types())
        .await;
    let workflow = fixture
        .mock_target_workflow(
            &mut server,
            r#"{"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}]}"#,
        )
        .await;
    let fields = fixture
        .mock_target_fields(
            &mut server,
            r#"[{"id": "1ee3", "name": "辅助优先级", "format": "int", "required": true, "defaultValue": null}]"#,
        )
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.target), &client, &fixture.org_id)
        .await
        .unwrap_err();

    assert!(error
        .to_string()
        .contains("has no value for: 辅助优先级 (fieldIdentifier: 1ee3, id: 1ee3, format: int)"));
    item.assert_async().await;
    types.assert_async().await;
    workflow.assert_async().await;
    fields.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_fails_when_the_read_back_does_not_show_the_target_type() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let before = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let types = fixture
        .mock_space_types(&mut server, fixture.listed_types())
        .await;
    let workflow = fixture
        .mock_target_workflow(
            &mut server,
            r#"{"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}]}"#,
        )
        .await;
    let fields = fixture.mock_target_fields(&mut server, "[]").await;
    let write = fixture.mock_write(&mut server).await;
    // The API answered 204 but stored nothing: the read-back still shows the old type.
    let after = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.target), &client, &fixture.org_id)
        .await
        .unwrap_err();

    let message = error.to_string();
    assert!(message.contains("was not converted as requested"));
    assert!(message.contains(&format!(
        "type is {} (expected {})",
        fixture.current, fixture.target
    )));
    before.assert_async().await;
    types.assert_async().await;
    workflow.assert_async().await;
    fields.assert_async().await;
    write.assert_async().await;
    after.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_converting_to_the_current_type() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let nothing_else = server
        .mock("GET", Matcher::Any)
        .expect(0)
        .create_async()
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.current), &client, &fixture.org_id)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("already has type '产品类需求'"));
    item.assert_async().await;
    nothing_else.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_workitem_without_a_type() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let mut detail = fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理");
    detail["workitemType"] = json!(null);
    let item = fixture.mock_item(&mut server, detail).await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&fixture.args(&fixture.target), &client, &fixture.org_id)
        .await
        .unwrap_err();

    assert!(error
        .to_string()
        .contains("has no work-item type or category"));
    item.assert_async().await;
    write.assert_async().await;
}

#[tokio::test]
async fn convert_rejects_a_space_that_does_not_contain_the_workitem() {
    let fixture = ConvertFixture::new();
    let mut server = Server::new_async().await;
    let item = fixture
        .mock_item(
            &mut server,
            fixture.detail(&fixture.current, CONVERT_CURRENT_TYPE, "100005", "待处理"),
        )
        .await;
    let write = ConvertFixture::mock_no_write(&mut server).await;

    let mut args = fixture.args(&fixture.target);
    args.space_id = "space-other".into();
    let client = ApiClient::new("token", &server.url(), 5).unwrap();
    let error = convert_workitem(&args, &client, &fixture.org_id)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("belongs to space"));
    item.assert_async().await;
    write.assert_async().await;
}

#[test]
fn workflow_status_ids_reads_a_single_workflow_or_a_list() {
    let single =
        json!({"name": "默认需求工作流", "statuses": [{"id": "100005", "name": "待处理"}]});
    let list = json!([
        {"id": "wf-1", "name": "流程一", "statuses": [{"id": "100005", "name": "待处理"}, {"id": "100010", "name": "处理中"}]},
        {"id": "wf-2", "name": "流程二", "statuses": [{"id": "100014", "name": "已完成"}]}
    ]);

    assert_eq!(
        workflow_status_ids(&single),
        [("100005".to_string(), "待处理".to_string())]
    );
    assert_eq!(
        workflow_status_ids(&list),
        [
            ("100005".to_string(), "待处理".to_string()),
            ("100010".to_string(), "处理中".to_string()),
            ("100014".to_string(), "已完成".to_string())
        ]
    );
    assert!(workflow_status_ids(&json!(null)).is_empty());
}

#[test]
fn workitem_field_is_set_ignores_empty_values() {
    let detail = json!({
        "subject": "标题",
        "verifier": null,
        "assignedTo": {"id": "", "name": ""},
        "sprint": {"id": "sprint-1", "name": "迭代一"},
        "labels": [],
        "customFieldValues": [
            {"fieldId": "1ee3", "values": [{"identifier": "", "displayValue": ""}]},
            {"fieldId": "101586", "values": [{"identifier": "8", "displayValue": "8"}]}
        ]
    });

    assert!(workitem_field_is_set(&detail, "subject"));
    assert!(workitem_field_is_set(&detail, "sprint"));
    assert!(workitem_field_is_set(&detail, "101586"));
    assert!(!workitem_field_is_set(&detail, "verifier"));
    assert!(!workitem_field_is_set(&detail, "assignedTo"));
    assert!(!workitem_field_is_set(&detail, "labels"));
    assert!(!workitem_field_is_set(&detail, "1ee3"));
    assert!(!workitem_field_is_set(&detail, "missing"));
}

#[test]
fn conversion_read_back_must_keep_category_serial_number_and_parent() {
    let target = WorkitemTypeInfo {
        id: "type-tech",
        name: "技术类需求",
        category_id: "Req",
    };
    let before = json!({"categoryId": "Req", "serialNumber": "MMCL-1653", "parentId": "parent-1"});
    let mut after = json!({
        "categoryId": "Req",
        "serialNumber": "MMCL-1653",
        "parentId": "parent-1",
        "workitemType": {"id": "type-tech", "name": "技术类需求"}
    });
    ensure_conversion_applied(&before, &after, "work-1", target).unwrap();

    after["categoryId"] = json!("Task");
    after["serialNumber"] = json!("MMCL-1700");
    after["parentId"] = json!(null);
    let error = ensure_conversion_applied(&before, &after, "work-1", target).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("categoryId is \"Task\" (expected \"Req\")"));
    assert!(message.contains("serialNumber is \"MMCL-1700\" (expected \"MMCL-1653\")"));
    assert!(message.contains("parentId is null (expected \"parent-1\")"));
}

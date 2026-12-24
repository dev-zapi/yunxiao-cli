# 云效工作项类型转换（原地转换）调研与实验

调研日期：2026-12-24
范围：云效 OpenAPI 官方文档（项目协作 → 工作项、工作项类型两个目录），以及
`UpdateWorkitem` 接口的实测。
起因：使用反馈。`yunxiao-cli projex workitems update --type-id <目标任务类型>` 退出码为 0，
但工作项类型没有变化。

## 结论

截至调研日，**云效 OpenAPI 没有把已有工作项原地转换成其他类型的接口**。CLI 因此不提供
类型转换：`update --type-id` 传入与当前类型不一致的 ID 时直接报错，需要改类型时到网页端
操作。

网页端可以原地转换。一个「产品类需求」子项在网页端转成「任务」后，`id`、`serialNumber`、
`parentId` 都不变，`categoryId` 从 `Req` 变为 `Task`，操作历史
（`ListWorkitemActivities`）里是一条 `workitem.updated`，property 为 `workitemType`。

## 官方文档

- 「工作项」目录共 9 个接口：SearchWorkitems、GetWorkitem、CreateWorkitem、UpdateWorkitem、
  DeleteWorkitem、ListWorkitemActivities、Create/Delete/ListWorkitemExtRelationRecords。
- 「工作项类型」目录共 6 个接口：ListAllWorkitemTypes、ListWorkitemTypes、GetWorkitemType、
  ListWorkitemRelationWorkitemTypes、GetWorkitemTypeFieldConfig、GetWorkitemTypeDescriptionConfig。
- `UpdateWorkitem`（`PUT /oapi/v1/projex/organizations/{organizationId}/workitems/{id}`）的
  请求体约定为 `{"fieldId": "value"}`，`fieldId` 取自 `GetWorkitemTypeFieldConfig`。字段配置里
  没有 `workitemType`。

## 实验

在组织的示例项目里用一次性工作项实测，实验后已删除。示例项目启用的「产品类需求」（Req）
和「任务」（Task）与反馈所在项目相同。

| 请求 | 结果 |
|------|------|
| `PUT {"workitemType": "<任务类型ID>"}` | HTTP 204。`workitemType` 变为任务，`id`、`serialNumber`、`parentId`、`idPath` 不变，操作历史新增一条 `workitem.updated`（property `workitemType`） |
| 转换后回读 `categoryId` | 仍是 `Req`，5 分钟后也没有同步。工作项只出现在 `category=Req` 的搜索结果里，`category=Task` 查不到 |
| 转换后继续更新标题、状态，或重传同一个类型 | `categoryId` 始终不同步 |
| 状态不在目标工作流里时转换 | 状态原样保留，不做映射。需求的「分析中」转成任务后仍是「分析中」，任务的工作流里没有这个状态 |
| `PUT {"workitemType": "<原类型ID>"}`（转回） | HTTP 204，类型恢复。源类型特有字段（`story_points`）的值保留，转回后重新可见 |
| `PUT {"workitemType": "zzz-invalid-type-id"}` | HTTP 204。该字符串被原样写入操作历史，回读 `workitemType` 为 `null` |
| 类型为 `null` 之后再 `PUT` | 全部 HTTP 400 `工作项类型不存在！`，包括改回原类型和只改标题 |
| `DELETE /workitems/{id}`（类型为 `null` 的工作项） | HTTP 204，可以删除 |
| `PUT` 带其他未列出的 key：`categoryId`、`category`、`spaceId`、`workitemTypeId`、`parentId`、`customFieldValues` | HTTP 400 `workitem does not contains field` |
| `PUT {"workitemType": {"id": ..., "categoryId": ...}}` | HTTP 500 `unknown exception` |
| 猜测的转换路径（`/workitems/{id}/workitemType`、`/type`、`/category`、`/convert`、`/updateWorkitemType`、`/workitems/{id}:convert` 等 17 个，PUT 和 POST） | 全部 HTTP 404 `NotFound` |

也就是说，`workitemType` 是 `UpdateWorkitem` 上一个未文档化、不校验的 key。用它做跨类别转换
会留下类型和类别不一致的工作项；传错值会让工作项无法再更新。

## 对 CLI 的影响

- `update --type-id` 传入与当前类型不一致的 ID 时报错并退出 1，不再发送空请求体后静默成功。
- `update` 没有任何修改项时报错 `Nothing to update`。
- `create` 和 `update` 拒绝 `--field workitemType=...`。
- 不新增 `workitems convert` 命令。

同类别转换（例如产品类需求转技术类需求）从机制上看不会出现 `categoryId` 不一致，但同样
依赖未文档化的行为，本次没有验证：示例项目每个类别只启用了一个类型。要实现的话，需要在
启用了多个同类别类型的项目里先实测。

## 可以向阿里云反馈的问题

1. `UpdateWorkitem` 接收未文档化的 `workitemType`，并且不校验取值。无效字符串返回成功并写入
   工作项，之后该工作项的所有更新都返回 `工作项类型不存在！`。
2. `workitemType` 改成其他类别的类型后，`categoryId` 不同步，工作项停留在原类别的列表和搜索
   结果里。
3. 希望开放网页端已有的工作项类型转换能力。

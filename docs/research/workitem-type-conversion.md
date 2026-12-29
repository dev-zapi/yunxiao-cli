# 云效工作项类型转换（原地转换）调研与实验

调研日期：2026-12-24
范围：云效 OpenAPI 官方文档（项目协作 → 工作项、工作项类型两个目录），以及
`UpdateWorkitem` 接口在示例项目和一个正式项目上的实测。
起因：使用反馈。`yunxiao-cli projex workitems update --type-id <目标任务类型>` 退出码为 0，
但工作项类型没有变化。

## 结论

截至调研日，**云效 OpenAPI 没有转换工作项类型的接口**。可用的只有 `UpdateWorkitem` 上一个
未文档化、不校验的 `workitemType` key：

- **同类别转换可以用**：类型变了，`categoryId` 本来就不变，序列号、父项、状态和字段值都保留，
  可以再转回去。CLI 为此提供 `workitems convert`，并自己补上平台没做的校验（见「对 CLI 的影响」）。
- **跨类别转换不能用**：类型变了但 `categoryId` 不同步，工作项留在原类别的列表和搜索结果里。
  CLI 遇到跨类别直接报错，提示去网页端操作。

网页端两种转换都支持。一个「产品类需求」子项在网页端转成「任务」后，`id`、`serialNumber`、
`parentId` 都不变，`categoryId` 从 `Req` 变为 `Task`，操作历史（`ListWorkitemActivities`）里是
一条 `workitem.updated`，property 为 `workitemType`。

## 官方文档

- 「工作项」目录共 9 个接口：SearchWorkitems、GetWorkitem、CreateWorkitem、UpdateWorkitem、
  DeleteWorkitem、ListWorkitemActivities、Create/Delete/ListWorkitemExtRelationRecords。
- 「工作项类型」目录共 6 个接口：ListAllWorkitemTypes、ListWorkitemTypes、GetWorkitemType、
  ListWorkitemRelationWorkitemTypes、GetWorkitemTypeFieldConfig、GetWorkitemTypeDescriptionConfig。
- `UpdateWorkitem`（`PUT /oapi/v1/projex/organizations/{organizationId}/workitems/{id}`）的
  请求体约定为 `{"fieldId": "value"}`，`fieldId` 取自 `GetWorkitemTypeFieldConfig`。字段配置里
  没有 `workitemType`。

## 实验

全部用一次性工作项实测，测完已删除：跨类别的部分在组织的示例项目里做，同类别的部分在一个
启用了多个需求类型（「产品类需求」「业务类需求」「技术类需求」）的正式项目里做。

### 接口对 `workitemType` 的处理

| 请求 | 结果 |
|------|------|
| `PUT {"workitemType": "<类型ID>"}` | HTTP 204。`workitemType` 立即生效，`id`、`serialNumber`、`parentId`、`idPath` 不变，操作历史新增一条 `workitem.updated`（property `workitemType`） |
| `PUT {"workitemType": "<类型ID>", "subject": "..."}` | HTTP 204，类型和标题都更新 |
| 转回原类型 | HTTP 204，类型恢复。源类型特有字段（`story_points`）的值保留，转回后重新可见 |
| `PUT {"workitemType": "zzz-invalid-type-id"}` | HTTP 204。该字符串被原样写入操作历史，回读 `workitemType` 为 `null` |
| 类型为 `null` 之后再 `PUT` | 全部 HTTP 400 `工作项类型不存在！`，包括改回原类型和只改标题 |
| `DELETE /workitems/{id}`（类型为 `null` 的工作项） | HTTP 204，可以删除 |
| `PUT {"workitemType": "<该类别下未在此项目启用的类型>"}` | HTTP 204，照常写入。接口不检查目标类型是否在项目里启用 |
| `PUT` 带其他未列出的 key：`categoryId`、`category`、`spaceId`、`workitemTypeId`、`parentId`、`customFieldValues` | HTTP 400 `workitem does not contains field` |
| `PUT {"workitemType": {"id": ..., "categoryId": ...}}` | HTTP 500 `unknown exception` |
| 猜测的转换路径（`/workitems/{id}/workitemType`、`/type`、`/category`、`/convert`、`/updateWorkitemType`、`/workitems/{id}:convert` 等 17 个，PUT 和 POST） | 全部 HTTP 404 `NotFound` |

### 跨类别转换

| 观察点 | 结果 |
|------|------|
| `categoryId` | 不同步。需求转任务后仍是 `Req`，5 分钟后也没有变化 |
| 搜索 | 只出现在 `category=Req` 的结果里，`category=Task` 查不到 |
| 转换后再更新标题、状态，或重传同一个类型 | `categoryId` 始终不同步 |
| 状态 | 原样保留，不做映射。需求的「分析中」转成任务后仍是「分析中」，任务的工作流里没有这个状态 |

### 同类别转换

| 观察点 | 结果 |
|------|------|
| 三个需求类型之间互转（产品类需求 → 业务类需求 → 技术类需求 → 产品类需求） | 全部成功，`categoryId` 始终是 `Req`，自定义字段（含「辅助优先级」、预计工时）的值保留 |
| 状态 | 原样保留，接口不校验。状态是「设计中」时转成「技术类需求」，转换成功，但「技术类需求」的工作流里没有「设计中」 |
| 目标类型的必填字段 | 带默认值的必填字段（「业务类需求」的「辅助优先级」），工作项没有显式设置时转换照样成功。没有默认值的必填字段缺值时接口怎么处理，没有构造出场景，未验证 |
| 状态流转 | `PUT {"status": ...}` 受工作流流转规则约束，例如 `当前状态:测试中不能流转到目标状态:待处理` |
| 清空自定义字段 | `PUT {"<字段ID>": null}` 返回 400 `所填值无效`，传空串在部分状态下返回 400 `当前状态下该字段被设置为只读，不支持编辑` |
| 工作流接口的返回形状 | 实测都是单个工作流对象（`id`、`name`、`defaultStatusId`、`statuses`），CLI 同时兼容数组形式 |

同一个类别里的类型可以有不同的工作流：上例中「产品类需求」「业务类需求」有「设计中」「开发中」，
「技术类需求」没有，多一个「处理中」。

## 对 CLI 的影响

`workitems convert` 只做同类别转换。CLI 先读取工作项详情与目标配置，校验通过后发送类型更新请求。
目标类型必须在当前项目的同类别类型列表里，组织类型列表用于区分未知类型、跨类别类型和未启用类型。
详情缺少当前类型或类别、项目不匹配、目标就是当前类型时也会报错。

状态检查在详情提供 `status.id` 且目标工作流有非空状态列表时执行。目标类型标记为必填、且
`defaultValue` 缺失或为 `null` 的字段，需要在详情顶层或 `customFieldValues` 中已有值。
字段配置复用 1 小时缓存。

类型写入成功后立即回读一次，核对目标类型和 `categoryId`、`serialNumber`、`parentId`，通过后输出
回读的完整详情。回读或核对失败时命令报错，类型更新可能已经生效，重试前应查询详情并到网页端核实。
完整参数、检查条件和处理步骤见命令手册。[转换工作项类型](../../skills/yunxiao-cli/commands/projex.md#转换工作项类型)

配套改动：

- `update --type-id` 必须是当前类型，传入其他 ID 时报错并指向 `convert`。以前这种情况发送空请求体后
  退出码为 0。
- `update` 没有任何修改项时报错 `Nothing to update`，仅传当前类型的 `--type-id` 或单独传 `--description-format` 也会触发此错误。
- `create` 和 `update` 拒绝 `--field workitemType=...`，避免绕过 `convert` 的校验把工作项改坏。

已知限制：工作项当前状态不在目标类型工作流里时，用户需要先把工作项流转到两边都有的状态。状态流转
受工作流规则限制，有些状态组合走不通，这时只能去网页端转换。

## 可以向阿里云反馈的问题

1. `UpdateWorkitem` 接收未文档化的 `workitemType`，并且不校验取值。无效字符串返回成功并写入
   工作项，之后该工作项的所有更新都返回 `工作项类型不存在！`。
2. `workitemType` 不检查目标类型是否在项目里启用，也不检查当前状态是否在目标类型的工作流里。
3. `workitemType` 改成其他类别的类型后，`categoryId` 不同步，工作项停留在原类别的列表和搜索
   结果里。
4. 希望开放网页端已有的工作项类型转换能力。

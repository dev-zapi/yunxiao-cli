---
name: yunxiao-cli
description: 云效命令行工具。用于查询云效数据、管理项目、操作代码仓库、处理合并请求评论、触发流水线或查看测试结果。务必在用户提及云效、阿里云DevOps、项目管理、代码仓库、流水线、工作项、迭代、版本、测试、制品库、需求、任务、缺陷、工时、标签、合并请求、评审评论、分支等关键词时触发此技能，即使用户未明确提及"yunxiao"或"CLI"。适用于Agent编程与自动化脚本场景。
cli_version: ">=0.1.0"
---

# YunXiao CLI Skill

云效（阿里云 DevOps）平台的命令行工具，提供完整的 API 访问能力。

---

## 项目上下文配置（YUNXIAO.md + .yunxiao/local.md + global.md）

**执行任何云效命令前，必须先检查项目根目录是否存在 `YUNXIAO.md`（共享配置）和 `.yunxiao/local.md`（本地配置），以及本机是否存在 `~/.config/yunxiao-cli/global.md`（全局配置）。**

项目上下文配置分三层，可以避免重复查询 ID，显著提升效率：

| 文件 | 提交状态 | 作用域 | 内容 |
|------|---------|--------|------|
| `YUNXIAO.md` | **随仓库提交**，团队共享 | 团队 | 团队共识且稳定的项目信息 |
| `.yunxiao/local.md` | **不入库**（被 `.yunxiao/.gitignore` 忽略） | 本机·本项目 | 个人易变缓存 |
| `~/.config/yunxiao-cli/global.md` | **不入库**（本机配置目录） | 本机·跨仓库 | 用户身份与 org 级个人习惯 |

`.yunxiao/.gitignore` 内容为 `*` + `!.gitignore`，该文件本身随仓库提交，使忽略规则随克隆自动分发，不依赖每个协作者手动配置。

全局配置与技术层 `~/.config/yunxiao-cli/config.toml`（token/endpoint 等，由 `yunxiao config` 管理）同居一目录但职责不同：config.toml 管"CLI 怎么连"，global.md 管"agent 认得什么"（身份、别名、成员映射），字段互补不重叠。

### 字段归属表

判据：**配置型 ID**（由 workflow / fields 派生，space+type 维度，全员相同）归共享；**org 级个人习惯**归全局；**项目级**使用习惯或时效性字段归本地。

| 字段 | 归属 |
|------|------|
| 组织 ID、项目 ID、项目名称 | 共享 `YUNXIAO.md` |
| 主仓库 ID、默认分支 | 共享 `YUNXIAO.md` |
| 需求/任务/缺陷类型 ID | 共享 `YUNXIAO.md` |
| 状态/优先级字典（每类型 name→ID 表） | 共享 `YUNXIAO.md` |
| 当前迭代 ID | 本地 `.yunxiao/local.md` |
| 常用标签映射（名称 → label ID） | 本地 `.yunxiao/local.md` |
| 用户身份（本人显示名 / Account User userId） | 全局 `global.md` |
| org 别名映射（别名 → 组织 ID） | 全局 `global.md` |
| 常用成员映射（显示名 → Account User userId，org 级） | 全局 `global.md` |

### YUNXIAO.md 文件格式（共享）

```markdown
# 云效项目配置（共享）

## 基本信息
- 组织 ID: org-xxxxxxxx
- 项目 ID: proj-xxxxxxxx
- 项目名称: 示例项目

## 仓库信息
- 主仓库 ID: repo-xxxxxxxx
- 默认分支: main

## 工作项类型
- 需求类型 ID: type-xxx
- 任务类型 ID: type-yyy
- 缺陷类型 ID: type-zzz

## 状态与优先级字典（name → ID）

由 `workitems flow`（状态）与 `workitems fields`（优先级）按类型生成；管理员调整工作流后需刷新。

### 需求（type-xxx）
- 状态: 待处理=100005、设计中=156603、开发中=142838、测试中=100012、测试完成=100013、已完成=100014、已取消=141230
- 优先级: P0=p0-id、P1=p1-id、P2=p2-id

### 任务（type-yyy）
- 状态: （同上格式）
- 优先级: （同上格式）

### 缺陷（type-zzz）
- 状态: （同上格式）
- 优先级: （同上格式）
```

### .yunxiao/local.md 文件格式（本地）

```markdown
# 云效项目配置（本地，不入库）

## 迭代与版本
- 当前迭代 ID: sprint-xxx

## 常用标签（名称 → label ID）
- ready-for-agent: e4995af971162ddb8faa7dc1a1
```

### global.md 文件格式（全局）

```markdown
# 云效全局配置（本机，不入库）

## 用户身份
- 显示名: 张三
- Account User userId: <USER_ID>

## 组织：main
- 组织 ID: org-xxxxxxxx

### 常用成员（显示名 → Account User userId）
- 高炬: 61ca7736d6190210d82d6fdd
```

头部为用户身份（跨 org）；其余按 org 别名分节，每节含该 org 的组织 ID 与常用成员映射，天然支持多 org（单 org 即一个条目）。

这些映射可能过期。CLI 在实际使用时仍会验证；技能不得未经用户同意自动修改任一配置文件。

### 使用规则（重要）

**优先级原则**：YUNXIAO.md（共享）> .yunxiao/local.md（本地）> global.md（全局）> 实时查询

注意：这与 `.env.local` 的本地覆盖惯例**相反**，是刻意为之，理由见 [ADR-0003](../../docs/adr/0003-yunxiao-config-split.md)；新增全局层的动机与边界见 [ADR-0004](../../docs/adr/0004-global-config-layer.md)。

1. **优先使用配置文件中的值**：先查共享文件，再查本地文件，再查全局文件，都没有才用 CLI 查询
2. **冲突时共享优先**：同一字段在共享文件与其他文件中都有且值不同，向用户提示冲突（可能是配置漂移），默认使用共享值
3. **本地与全局冲突时本地优先**：两者都是个人配置，本地更具体（本项目习惯），仍应向用户提示差异
4. **可按场景反转**：用户在对话中明确要求时（如"这次用我本地的迭代"），本次以指定层的值为准；不存在持久开关
5. **可以补充文件**：查询到新的常用 ID 时，建议用户按字段归属表更新归属文件；成员映射建议存全局，跨仓库复用
6. **可选字段可能过期**：标注为"可选"或存于本地/全局文件的字段可能因云效配置变更而失效，使用时注意验证
7. **字典失效即刷新**：共享字典中的状态/优先级 ID 报错失效时，征得用户同意后用 `workitems flow` / `workitems fields` 重新生成对应类型的字典，并提示这是一次需要提交的仓库变更

**首次使用**：如项目没有这两个文件，可使用 `yunxiao-setup` 技能交互式创建；全局配置由该技能的全局模式创建或更新；存量单文件 YUNXIAO.md 也由该技能迁移。

---

## Agent Quick Reference

Agent 编写脚本或自动化任务时的关键规则：

### 0. 优先检查项目上下文配置

**在执行任何查询前，先检查项目根目录的 `YUNXIAO.md`（共享）与 `.yunxiao/local.md`（本地，如存在），以及本机 `~/.config/yunxiao-cli/global.md`（全局，如存在）。** 这些文件包含预定义的项目 ID 和配置，可以直接使用，避免重复查询。详见上方"项目上下文配置"章节。

### 1. 输出格式

**Agent 场景必须使用 `--output json`**，这是 Agent 解析结果的唯一可靠方式。

```bash
yunxiao projex projects search --org-id org-xxx --output json | jq -r '.[0].id'
```

- JSON 输出格式稳定、结构化，便于 jq 或代码解析
- table/plain 输出格式可能变化，不适合程序解析
- 人类使用时可省略，默认 table 格式更易读

### 2. 全局标志

几乎所有命令都需要以下全局标志：

| 标志 | 环境变量 | 说明 |
|------|---------|------|
| `--org-id <ID>` | `YUNXIAO_CLI_ORG_ID` | 组织 ID，**绝大多数命令必需** |
| `-o, --output json` | `YUNXIAO_CLI_OUTPUT` | 输出格式 |
| `--timeout <秒>` | `YUNXIAO_CLI_TIMEOUT` | API 超时（默认 30） |
| `--token <TOKEN>` | `YUNXIAO_CLI_TOKEN` | 个人访问令牌 |

### 3. ID 链路查询流程

Agent 查询数据时需要按以下链路逐步获取 ID：

```
org_id (组织ID)
    ↓
[projects search] → space_id (项目ID)
    ↓                      ↓
[workitems types]     [workitems search] → workitem_id
    ↓                      ↓
type_id            [workitems get] (支持 --workitem-id 或 -n 业务编号)
    ↓
[workitems flow] → status_id
    ↓
[workitems fields] → fieldIdentifier
```

**注意**：`workitems get` 现在支持两种方式：
- `--workitem-id <ID>`：使用内部 ID（原有方式）
- `-n <SERIAL_NUMBER>`：使用业务编号（如 MMCL-1162），可带 `--space-id` 加速，也可省略让 CLI 自动解析

### 4. 核心 ID 获取速查

| 需要 ID | 使用命令 |
|--------|---------|
| `project_id` (space_id) | `yunxiao projex projects search --keyword <kw>` |
| `workitem_id` | `yunxiao projex workitems search --space-id <SPACE_ID>` |
| `type_id` | `yunxiao projex workitems types --space-id <SPACE_ID> --category <CATEGORY>`（项目内已启用的类型） |
| `sprint_id` | `yunxiao projex sprints list --space-id <SPACE_ID>` |
| `version_id` | `yunxiao projex versions list --space-id <SPACE_ID>` |
| `label_id` | `yunxiao projex workitems create/update --labels <ID_OR_NAME>`（CLI 内部解析） |
| `priority_id` | `yunxiao projex workitems fields --space-id <ID> --type-id <TYPE_ID>` |
| `status_id` | `yunxiao projex workitems flow --space-id <SPACE_ID> --type-id <TYPE_ID>` |
| `user_id` | `yunxiao org members search <NAME_OR_EMAIL> --org-id <ORG_ID>`，使用返回的 `userId` |
| `repo_id` | `yunxiao codeup repos list --org-id <ORG_ID>` |
| `mr_id` | `yunxiao codeup mr list --repo-id <REPO_ID> --output json`，取仓库内的 MR 编号 `localId` |
| `comment_biz_id` | `yunxiao codeup mr comments list --repo-id <REPO_ID> --mr-id <MR_ID> --output json`，在评论树中定位目标评论 |
| `pipeline_id` | `yunxiao flow pipelines list --org-id <ORG_ID>` |

### 5. 参数风格差异

不同命令的 ID 参数风格不同（这是云效 API 的设计差异）：

| 命令 | 参数风格 | 示例 |
|------|---------|------|
| `projects get` | **位置参数** | `yunxiao projex projects get <PROJECT_ID>` |
| `workitems get` | **flag 参数** | `yunxiao projex workitems get --workitem-id <ID>` 或 `yunxiao projex workitems get -n <SERIAL_NUMBER>` |
| `sprints get` | **flag 参数** | `yunxiao projex sprints get --sprint-id <ID>` |

`workitems fields` 的规范参数是 `--space-id`；`--project-id` 保留为兼容别名。两个参数同时传入时必须相同。

Agent 必须仔细区分，避免参数传递错误。

### 6. 创建/更新前先查询

- 创建工作项前，用 `workitems types --space-id <SPACE_ID> --category <CATEGORY>` 获取项目内已启用的 type_id
- 更新状态前：优先读共享配置的状态字典；无字典或 ID 失效时，先 `workitems flow` 获取可用 status_id（注意传 ID，不传中文显示名）
- 设置字段前：先 `workitems fields --space-id` 获取 fieldIdentifier、格式类型和必填字段
- 标签直接使用 `--labels` 传 ID 或精确名称；不要使用 `--field labels=...`
- 修改工作项类型用 `workitems convert`，只支持同类别（例如产品类需求转技术类需求）。跨类别转换（例如需求转任务）CLI 不支持，到云效网页端操作
- `workitems convert` 前，先 `workitems get` 查看当前类别、类型和状态，再用 `workitems types --space-id <SPACE_ID> --category <CATEGORY>` 获取同类别已启用的目标 type_id，并查询目标类型的 `flow` 和 `fields`。转换成功后输出回读详情。状态检查条件、必填字段检查和写入后报错的处理见命令手册。[转换工作项类型](./commands/projex.md#转换工作项类型)
- `workitems update --type-id` 传入时，CLI 会先读取当前类型进行比对，传入其他类型会报错并提示使用 `convert`
- `workitems create` 和 `update` 都会拒绝 `--field workitemType=...`，创建时用 `--type-id`，已有工作项的类型转换用 `convert`
- `workitems update` 至少带一个修改项（如 `--subject`、`--status`、`--field`），否则报错 `Nothing to update`。仅传当前类型的 `--type-id` 或单独传 `--description-format` 也会触发此错误
- `workitems create` 默认返回 CLI 自动轮询后的稳定详情；仅在需要原始响应时使用 `--wait-timeout 0`

---

## 典型工作流示例

### 查询项目并获取工作项

```bash
# 1. 搜索项目
PROJECT_ID=$(yunxiao projex projects search --keyword "demo" --org-id org-xxx --output json | jq -r '.[0].id')

# 2. 获取工作项类型 ID
TYPE_ID=$(yunxiao projex workitems types --space-id $PROJECT_ID --category Req --org-id org-xxx --output json | jq -r '.[0].id')

# 3. 查询工作项
yunxiao projex workitems search --space-id $PROJECT_ID -c Req --org-id org-xxx --output json
```

### 创建工作项完整流程

```bash
# 1. 获取类型 ID
TYPE_ID=$(yunxiao projex workitems types --space-id proj-xxx --category Req --org-id org-xxx --output json | jq -r '.[0].id')

# 2. 获取可用状态（可选）
yunxiao projex workitems flow --space-id proj-xxx --type-id $TYPE_ID --org-id org-xxx --output json

# 3. 创建工作项（标签名称或 ID 均可；CLI 内部解析、校验并等待稳定详情）
yunxiao projex workitems create --space-id proj-xxx --type-id $TYPE_ID \
  --subject "新功能需求" --description "## 说明\n- 功能点1" \
  --labels "ready-for-agent" \
  --org-id org-xxx
```

创建后无需额外手工 `workitems get`。CLI 会验证返回的工作项 ID、标题、负责人和请求标签；标签暂未生效时只对该已知工作项做一次受限修复，绝不重试创建。

### 查看代码仓库并创建 MR

```bash
# 1. 列出仓库
REPO_ID=$(yunxiao codeup repos list --org-id org-xxx --output json | jq -r '.[0].id')

# 2. 创建分支
yunxiao codeup branches create --repo-id $REPO_ID --branch feature/new --ref main --org-id org-xxx

# 3. 创建合并请求
yunxiao codeup mr create --repo-id $REPO_ID --source feature/new --target main --title "新功能" --org-id org-xxx
```

---

## 详细命令手册

完整命令手册请参阅 [commands/](./commands/) 目录下的各模块文档：

| 模块 | 说明 | 文档 |
|------|------|------|
| projex | 项目、工作项、迭代、版本、工时、标签 | [projex.md](./commands/projex.md) |
| codeup | 仓库、代码组、分支、合并请求、评审评论、文件 | [codeup.md](./commands/codeup.md) · [管理合并请求评论](./commands/codeup.md#管理合并请求评论) |
| flow | 流水线、运行、日志及资源查询 | [flow.md](./commands/flow.md)；查询接口详见 [flow-query.md](./commands/flow-query.md) |
| org | 组织、成员 | [org.md](./commands/org.md) |
| appstack | 应用交付 | [appstack.md](./commands/appstack.md) |
| packages | 制品库 | [packages.md](./commands/packages.md) |
| testhub | 测试管理 | [testhub.md](./commands/testhub.md) |
| insight | 效能洞察 | [insight.md](./commands/insight.md) |
| thoughts | 知识库 | [thoughts.md](./commands/thoughts.md) |
| auth | 认证管理 | [auth.md](./commands/auth.md) |
| config | 配置管理 | [config.md](./commands/config.md) |
| completion | Shell 补全 | [completion.md](./commands/completion.md) |

---

## Help 命令

如果本手册未找到所需信息，可使用 `--help` 获取命令帮助：

```bash
yunxiao --help                    # 查看全局帮助
yunxiao <command> --help          # 查看子命令帮助
yunxiao <command> <sub> --help    # 查看更深层级的帮助
```

---

## 配置说明

详细配置项、环境变量、优先级说明请参阅 [configuration.md](./configuration.md)。

### 快速配置

```bash
# 设置组织 ID（避免每次命令重复指定）
yunxiao config set organization_id org-xxxxxxxx

# 设置令牌
yunxiao config set token pt_xxxxxxxxxxxxxxxx

# 设置输出格式
yunxiao config set default_output json
```

---

## 故障排查

### "Organization not found" 或 "org-id required"

```bash
# 查看当前配置
yunxiao config list

# 设置组织 ID
yunxiao config set organization_id org-xxx
# 或使用环境变量
export YUNXIAO_CLI_ORG_ID="org-xxx"
```

### "Token 无效" 或 "401 Unauthorized"

```bash
# 重新设置令牌
yunxiao config set token pt_xxx
# 或使用环境变量
export YUNXIAO_CLI_TOKEN="pt_xxx"
```

### "工作项类型id不能为空"

创建工作项前必须先获取类型 ID：

```bash
yunxiao projex workitems types --space-id proj-xxx --category Req --org-id org-xxx --output json
```

### "update cannot change the type of work item"

`workitems update --type-id` 传了和当前类型不一致的 ID。`update` 不修改类型：同类别转换改用 `workitems convert`，跨类别转换（例如需求转任务）到云效网页端操作：

```bash
# 查看工作项当前的类型、类别和状态
yunxiao projex workitems get --space-id proj-xxx --workitem-id <WORKITEM_ID> --org-id org-xxx --output json

# 同类别转换
yunxiao projex workitems convert --space-id proj-xxx --workitem-id <WORKITEM_ID> --type-id <TARGET_TYPE_ID> --org-id org-xxx --output json
```

### "convert only switches between types of the same category" / "Move it to one of these statuses first"

`workitems convert` 只做同类别转换，目标类型属于其他类别时，到云效网页端转换。工作项当前状态不在目标类型的工作流里时，先用 `workitems update --status <STATUS_ID>` 流转到报错信息列出的状态，再转换；状态流转走不通时同样到网页端。

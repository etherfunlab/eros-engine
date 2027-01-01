# 部署

[English](deploying.md) · [中文](deploying.zh.md)

兩條支持的路徑，按工作量排：

1. **Docker 自托管**——拉取预构建的 GHCR 镜像（或从 `docker/Dockerfile` 自己构建）；单机 VPS 自带 Postgres+pgvector。
2. **作為庫嵌入**——从 crates.io 把 `core + llm + store` 嵌进你自己的服務，不要 HTTP 層。

## 兩種方式都需要的前置

- Postgres 16+，裝了 `pgvector` extension（≥ 0.7）。
- 一個 OpenRouter 賬號（`OPENROUTER_API_KEY`）。
- 一個 Voyage AI 賬號（`VOYAGE_API_KEY`）——除非 `[tasks.embedding]` 把 read 和 write 都路由离开 Voyage，否则必需（见 [model-config.zh.md](model-config.zh.md)）；默认配置（没有 `[tasks.embedding]` 块）仍然需要它。
- 要麼 Supabase 項目（默認 JWT auth 用），要麼你自己的 JWT 簽發者（實現 `AuthValidator`）。

## 子命令

二进制文件有六种模式（按 `argv[1]` 分派）：

| 子命令 | 用途 |
|---|---|
| `serve`（默認） | 在 `BIND_ADDR` 上跑 HTTP 服務器 |
| `migrate` | 應用待處理的 sqlx migrations 然後退出 |
| `seed-personas [dir]` | 读 `[dir]` 里每个 `*.toml` 文件（默认 `/etc/eros-engine/personas`——Docker 镜像里烧的示例），upsert 为人格基因 |
| `print-openapi` | 把 OpenAPI 规范打到 stdout 后退出（不连 DB、不读 env；CI 漂移检查用） |
| `backfill-dreaming [--dry-run] [--min-rows N] [--limit N] [--instance UUID]` | 对实时扫描开始之前的历史跑一遍关系扫描（按调用计费），然后退出 |
| `backfill-views [--user UUID]... [--dry-run] [--skip-history]` | 让观念抽取读掉它还没读过的行（按调用计费，`--dry-run` 与 `--skip-history` 除外），然后退出 |

`seed-personas` 是冪等的——再跑會 update 原有行（按 `name` 匹配），保持 UUID 跟 `persona_instances` 裡的 FK 引用穩定。

`backfill-dreaming` 读取每段关系在其实时扫描起点游标之前的历史（[记忆层 → 关系记忆](memory-layers.zh.md#关系记忆)），从旧到新，每段最多 60 行，每段走一遍正常的扫描，事件行记 `kind = 'backfill'`。它和 `serve` 用同一套环境变量、数据库和模型配置，可以在服务运行时并行跑；没有任何东西会替你运行它：它从不排进计划任务，`serve` 从不启动它，它也不读 `DREAMING_DISABLED`。

- **先看计划。** `--dry-run` 每段关系打印一行（`instance_id`、`rows`、`segments`），再打印合计——`N relationships, R rows: C scan calls, about A arc rewrites`——然后退出。它只读数据库和模型配置，不需要 API key，也不发任何调用。每一段就是一次扫描调用；弧线改写约为段数除以四（按关系计，连同已在等待改写的片段）；写入了记忆或纪事的段再多一次 embedding 调用。
- **参数。** `--min-rows N` 跳过剩余行数不足的关系（默认 20；给了 `--instance` 时为 1）；`--limit N` 最多处理 `N` 段关系，行数多的优先；`--instance UUID` 只处理这一段关系。没有 `[tasks.dreaming_scan]` 时命令在构建任何客户端之前以 2 退出；未知参数也以 2 退出并打印用法。
- **写什么。** 片段、纪事和弧线改写。抽取记忆只从这样的段写入：段内有某行晚于其 session 的 `classified_at`（或 session 从未被盖戳）——其余部分已被退役的按 session 清扫器抽取过。它从不移动实时游标；它的进度是 `backfilled_through_at`，所以中断后的运行从停下的地方继续，失败的段会让这段关系停到下一次运行。
- **与线上流量并行。** 每一段都持有这段关系的扫描认领，所以实时扫描最多等一段；被实时扫描占着的关系会被跳过，计入 `relationships skipped`。正式运行以 `segments: X ok, Y empty, Z failed; relationships skipped: S` 结束。

什么时候运行它，见 [v2.6.0 迁移指南](migrating/v2-6-0-memory.md#backfill-dreaming)。

`backfill-views` 读取观念抽取还没读过的行。部署刚加上 `[tasks.view_extraction]` 时，这就是每个用户的全部历史（[洞察 → 回填](insights.zh.md#回填)）。它和 `serve` 用同一套环境变量、数据库和模型配置，可以在服务运行时并行跑；没有任何东西会替你运行它：它从不排进计划任务，`serve` 从不启动它，它也不读 `VIEW_EXTRACTION_DISABLED`。它需要当前的 schema，所以先跑 `migrate`。

- **先看计划。** `--dry-run` 只打印合计——`users: N; unread lines: N; calls: N (at most N for one user)`——然后退出。它不需要 API key，也不发任何调用。用户数同时用来核对 `only_users`：键名拼错会被忽略，结果是所有人都被读取，而启动日志不打印解析后的设置。
- **参数。** `--user UUID`（可重复）把运行限定到点名的用户；不在 `only_users` 里的会在 stderr 上点名并略过。`--skip-history` 把每个用户的游标移到当前时刻，什么都不读，打的行只读之后的；加上 `--dry-run` 时打印会移动多少个游标。这两个参数都不需要 API key。没有 `[tasks.view_extraction]` 时命令以 2 退出；未知参数也以 2 退出并打印用法。
- **写什么。** 观念及其证据。按批读取，每批一次模型调用，调用数不超过开始时计划的次数，读到剩下的不足一批为止。
- **与线上流量并行。** 它和线上抽取用同一个认领：此刻正在被读取的用户留给下一次运行，某批失败会让这个用户停到下一次运行。正式运行以 `calls: X ok, Y empty, Z failed; users skipped: S` 结束。

## 路径 1：Docker 自托管

每个 `v*` tag 都会往 GitHub Container Registry 发布 `eros-engine-server` 的多架构镜像（`linux/amd64` + `linux/arm64`；想自己构建的话 `docker/Dockerfile` 就是同一份产物）：

```bash
docker pull ghcr.io/etherfunlab/eros-engine:latest   # 或钉一个版本 tag
```

单机 VPS 部署，把 Postgres+pgvector 跟引擎放进同一个 compose stack，大致长这样（仓库不带 compose 文件——自己写一份；按需要调端口、卷、env）：

```yaml
# compose.yml（草图）
services:
  postgres:
    image: pgvector/pgvector:pg16
    environment:
      POSTGRES_PASSWORD: postgres
      POSTGRES_DB: eros_engine
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U postgres"]
      interval: 2s
    volumes:
      - eros_pg:/var/lib/postgresql/data

  engine:
    image: ghcr.io/etherfunlab/eros-engine:latest  # 生产环境钉一个版本 tag
    depends_on:
      postgres:
        condition: service_healthy
    environment:
      DATABASE_URL: postgres://postgres:postgres@postgres:5432/eros_engine
      OPENROUTER_API_KEY: ${OPENROUTER_API_KEY}
      VOYAGE_API_KEY: ${VOYAGE_API_KEY}
      SUPABASE_URL: ${SUPABASE_URL}   # JWKS 校验——2025 之后 Supabase 的默认方式
      # SUPABASE_JWT_SECRET: ${SUPABASE_JWT_SECRET}   # 旧版 HS256 备选
    ports: ["8080:8080"]

volumes:
  eros_pg:
```

没有任何东西会自动迁移——第一次 `serve` 之前、以及每次升级镜像之后，都要手动跑一次 `migrate` 子命令：

```bash
docker compose up -d postgres
docker compose run --rm engine migrate
docker compose run --rm engine seed-personas /etc/eros-engine/personas  # 可选：示例人格（手动步骤——按 name upsert）
docker compose up -d engine
```

**已有部署要跨 v1.6.x–v1.7.2 升级？** 这段是一条四个版本的链，每个迁移只对前一跳的代码安全——跳过任何一跳，rollout 期间线上流量就会出问题——有的路径丢写入，有的路径读全挂。跨版本前先读 [migrating/v1-7-2-llm-generations.md](migrating/v1-7-2-llm-generations.md)（英文；全新安装不受影响）。

**要从 v3.4.2 之前的版本升级？** 基线是 v3.4.2 的 schema，迁移历史停在 `0112`（v3.4.2 的最后一个迁移）之前的数据库会被 `migrate` 拒绝。先升到 v3.4.2 并跑完它的迁移，再升到当前版本。早于 v3.3 的数据库途中要先经过 v3.3.2：v3.3 的迁移会删表，请按[它自己的指南](migrating/v3-3-insight-3-0.md#the-upgrade-in-order)（英文）里的顺序做；早于 v3.2.1 的在那之前先经过 v3.2.2，早于 v3.1.4 的再之前先经过 v3.1.5，早于 v2.3.1 的更之前先经过 v2.3.1。见 [migrating/v3-5-migration-baseline.md](migrating/v3-5-migration-baseline.md)（英文）。

至少要接一个 auth 来源——非对称 JWKS 校验用 `SUPABASE_URL`（或 `SUPABASE_JWKS_URL`），或者一个非空的旧版 `SUPABASE_JWT_SECRET`。两者都没有时引擎会拒绝启动——这是刻意设计，让配错的部署直接报错，而不是默默拒掉每一个请求。

**模型配置：**镜像把脱敏过的 `examples/model_config.toml` 烧在 `/etc/eros-engine/model_config.toml`，并预设了 `MODEL_CONFIG_PATH` 指向它，所以容器开箱即可启动。注意烧进去的示例带有生效的 `[tasks.world_*]` section——零注册时无害（不会有 LLM 调用），但世界 sweeper 会跑起来；想让[世界系统](world-system.zh.md)完全不动就设 `WORLD_DISABLED=true`。示例同时启用了 `[tasks.group_director]`；删掉这个 section，群里的每位成员就按加入顺序依次回答（见[群聊 → 导演](group-chat.zh.md#导演)）。示例里的 `[tasks.view_extraction]` 也是生效的：用它运行的容器会从头读取每个用户的聊天历史，按调用计费，回合结束后和空闲清扫器都会触发。要避免这第一轮读取，可以在 `migrate` 之后、`serve` 之前跑 `backfill-views --skip-history`（它跳过此前打的行；按钮点击按[自己的时间窗](insights.zh.md#按钮习惯)计数），用 `only_users` 把读取限定到指定用户，或者删掉这个 section（[洞察 → 回填](insights.zh.md#回填)）。

反过来，烧进去的示例里 `[tasks.chat_image_prompt_compose]` 是注释掉的——而出图 prompt 合成器是图片能力的必需项，所以开箱状态下图片轮次不可用，图片动作会静默降级为纯文本，直到你配置好这个块。见[模型配置 → 出图 prompt 合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)。

真实部署时挂载你自己的配置并把 `MODEL_CONFIG_PATH` 指过去——或者设 `MODEL_CONFIG_DIR` 指向一个挂载目录，里面的 `.toml` 片段会在启动时合并。两者互斥，而镜像预设了 `MODEL_CONFIG_PATH`，所以走目录路线要显式清掉它（`MODEL_CONFIG_PATH=`——空值等同未设置）。见[模型配置](model-config.zh.md)。

前面放個真正的 Caddy / Traefik / Cloudflare 做 HTTPS 終止。

## 路徑 2：作為庫嵌入

如果你不需要 HTTP 層——比如你在這個基礎上搞另一個產品——直接跳過 `eros-engine-server`。三个库 crate 都发布在 crates.io 上：

```toml
[dependencies]
eros-engine-core  = "3.5"
eros-engine-llm   = "3.5"
eros-engine-store = "3.5"
```

（要跟未发布的开发进度，改用 `{ git = "https://github.com/etherfunlab/eros-engine", branch = "main" }`。）

然後構造 pool、倉儲、LLM 客戶端，寫你自己的分派層：

```rust
let pool = eros_engine_store::pool::build(&database_url).await?;
let openrouter = eros_engine_llm::openrouter::OpenRouterClient::new(or_key);
let voyage = eros_engine_llm::voyage::VoyageClient::new(voyage_key);

let affinity_repo = eros_engine_store::affinity::AffinityRepo { pool: &pool };
let mut affinity = affinity_repo
    .load_or_create(session_id, user_id, instance_id)
    .await?;

let signals = eros_engine_core::ghost::GhostSignals { … };
match eros_engine_core::ghost::decide(&affinity, signals) {
    GhostDecision::Reply  => { /* 跑 chat */ }
    GhostDecision::Ghost => { /* 保持沉默 */ }
}
```

迁移文件随 `eros-engine-store` crate 发布（`migrations/` 目录）——一份 baseline 加其后的增量。应用方式是调用 crate 的入口（引擎自己的 `migrate` 子命令也走它）：`eros_engine_store::migrate(&pool)`。它会在 sqlx 校验前把 baseline 之前的历史折叠到 baseline 上，所以把裸 `sqlx::migrate!` / `sqlx migrate run` 指向该目录在已有数据库上会失败（只有全新库能跑通），不受支持。

## 自帶 Auth

默认 JWT 验证器是 Supabase——通过 `SUPABASE_URL` / `SUPABASE_JWKS_URL` 走 JWKS 非对称校验（ES256/RS256/EdDSA），另有旧版 HS256 共享密钥回退（`SUPABASE_JWT_SECRET`）。換別的 IdP 就實現這個 trait：

```rust
use async_trait::async_trait;
use crate::auth::{AuthError, AuthValidator};
use uuid::Uuid;

pub struct MyValidator { /* … */ }

#[async_trait]
impl AuthValidator for MyValidator {
    async fn validate(&self, bearer: &str) -> Result<Uuid, AuthError> {
        // 在這裡驗你的 token，返回 user_id
    }
}
```

然後把你的實例注入 `AppState.auth: Arc<dyn AuthValidator>`。中間件（`auth::middleware::require_auth`）對你提供的任何驗證器都通用。

（`eros-engine-server` 有意不作为库发布，所以这一节是给 fork server 跑的人看的。路径 2 的嵌入方完全跳过 HTTP auth 层，自己做鉴权。）

## 自帶 Postgres

任何 sqlx Postgres 驅動兼容的都能用——Supabase、Neon、RDS、Crunchy Bridge、純自托管都行。硬要求：裝了 pgvector extension（`CREATE EXTENSION vector;`）。引擎自己建 schema（`0000_baseline.sql` 里的 `CREATE SCHEMA engine;`），所以第一次 `migrate` 之前 `engine` 不能已经存在；除此之外跟数据库里其他东西可以干净共存。

如果跟另一个服务共用一个数据库，引擎的表都在 `engine.*` 下。它在 `public` 里唯一会写的是 sqlx 的迁移记录表 `_sqlx_migrations`，所以同样用 sqlx 跑迁移的共用方需要自己的数据库。

### Supabase 部署——schema 暴露地雷

如果你的 Postgres 是 Supabase，**而且**把 `engine` 加進了項目的 Exposed Schemas 列表（Studio → Settings → API → Exposed schemas）——通常是為了讓同部署的 web 端能用 `@supabase/supabase-js` 讀 `engine.*`——那你可能同時把每張 `engine.*` 表都暴露給了可公開的 `anon` key，取決於 Studio Permissions 面板給了哪些角色什麼授權。

風險：拿到 publishable anon key 的人（這個 key 按設計就會出現在每個瀏覽器 bundle 裡）只要：

```bash
curl "https://<project>.supabase.co/rest/v1/chat_messages?select=*&limit=5" \
  -H "apikey: <publishable-anon-key>"
```

就能讀所有用戶的聊天記錄——如果 `anon` 曾經被授權對 `engine.chat_messages` 的 SELECT 的話。

迁移通过三步堵这个洞——`0000_baseline.sql` 管它建的表，之后每个迁移管它新加的表：

1. 對每張 `engine.*` 表執行 `REVOKE ALL FROM anon, authenticated`
2. 對 schema 本身執行 `REVOKE USAGE ON SCHEMA engine FROM anon, authenticated`
3. 對每張 `engine.*` 表執行 `ENABLE ROW LEVEL SECURITY`（無策略——縱深防禦；`postgres` 用戶和 `service_role` 都繞過 RLS，所以引擎本體和任何服務端的 Supabase client 都不受影響）

REVOKE 外面包了 `IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon')`，所以非 Supabase 的 Postgres 部署（Neon、RDS、自托管）会静默跳过它们，只继承无害的 RLS enable。

要独立于迁移审计你的项目，以 `postgres` 角色執行：

```sql
-- engine.* 裡哪些表沒開 RLS？
SELECT relname FROM pg_class
 WHERE relnamespace = 'engine'::regnamespace
   AND relkind = 'r' AND NOT relrowsecurity;

-- engine.* 裡哪些表給 anon / authenticated 開了權限？
SELECT grantee, table_name, privilege_type
  FROM information_schema.role_table_grants
 WHERE table_schema = 'engine'
   AND grantee IN ('anon', 'authenticated');
```

應用遷移後，兩個查詢都應返回零行。

## 運維注意事項

### Prompt 日志（调试用，可选）

设置 `PROMPT_LOG_DIR` 后，引擎会把每一轮**主回复**组装好的完整 prompt 写成一个
可读文件（头部元数据 + 按 role 分块）。默认**关闭**，**仅供运营调试**（文件含原始
聊天内容），写入为后台 fire-and-forget，绝不阻塞或拖垮回复。群聊回合里每个发言角色的
prompt 各写一个文件，头部多一行 `# speaker:`，文件名末尾带该角色的成员会话 id。
把它指向你自己挂载的卷：

```yaml
# docker-compose: 挂载卷并设置 env
services:
  engine:
    environment:
      PROMPT_LOG_DIR: /data/prompt-logs
    volumes:
      - ./prompt-logs:/data/prompt-logs
```

```toml
# fly.io: 声明卷和 env（示例）
[mounts]
source = "prompt_logs"
destination = "/data/prompt-logs"

[env]
PROMPT_LOG_DIR = "/data/prompt-logs"
```

引擎不内置轮转或保留策略——卷由你自行管理。

### 世界系统（实验特性，可选）

[世界系统](world-system.zh.md)（World Memories 模拟 + World Town 动态 +
World Stories 按实例生活模拟）默认完全关闭：模型配置里没有
`[tasks.world_director]` section 时，不会起任何 sweeper，每回合零查询。开启
它是配置 + 数据层面的决定，不需要改部署：

1. 在模型配置中加入 `[tasks.world_*]` section（见
   [`examples/model_config.toml`](../examples/model_config.toml)）。
2. 通过 `service_role` / owner 连接往 `engine.world_enrollments` 插行来注册
   owner（引擎只读这张表）；对需要动态流的 owner 把 `town_enabled` 设为
   `true`，要 World Stories 的再把 `stories_enabled` 设为 `true`。

- `engine.world_worldviews`——每 owner 可选的自定义世界观文本（1..=10000 字符）。
  下游写、引擎读。注册是唯一的开关：已注册但没有这行（或内容为空白）的 owner，
  按它的角色卡写的世界（`art_metadata.setting`）运行；有自定义文本时，它叠在这些世界之上作为框架。
  写入、修改、清空或删除这段文本，会在下一个 tick 重置该 owner 的世界（已发布的小镇贴文保留为历史）；
  卡上的 `setting` 或名单有变化，不触发重置。

运维开关，均可选：

| 变量 | 作用 |
|------|------|
| `WORLD_DISABLED=true` | 总关：不起 sweeper、不注入 prompt、零成本 |
| `WORLD_PROMPT_DISABLED=true` | 照常模拟积累，但不动聊天 prompt（灰度阀门） |
| `WORLD_TICK_SECS` | 导演 sweeper 和故事 sweeper 的 tick（默认 300；`0` 关停全部世界 sweeper） |
| `WORLD_TOWN_DISABLED=true` | 仅小镇：不生成贴文、不起小镇 sweeper；记忆照常运行 |
| `WORLD_STORIES_DISABLED=true` | 仅故事：不跑生活轮、不注入 `[world_stories]`；记忆照常运行 |
| `WORLD_STORIES_PROMPT_DISABLED=true` | 生活照常模拟，但不动聊天 prompt（灰度阀门） |

[角色之间的关系](world-system.zh.md#角色之间的关系)是唯一不需要这些的部分：每个聊天回合都会小读一次客户端写下的
文本，有内容时 prompt 才会变。角色之间长出来的关系跟随上面的开关。见
[v3.2.1 迁移指南](migrating/v3-2-1-persona-relations-and-world-rounds.md)。

成本形状：每个注册 owner 每 `interval_hours` 一次导演调用，不管有没有自定义世界观，
外加（仅小镇）按活动触发的每小时评论轮和按 owner 限额的回复，外加（仅
故事）按各自节奏跑的按实例生活轮。没人互动的世界恰好只花导演那一次调用；
在 `[tasks.world_director]` 上写了 `active_window_hours`（默认不写）的，过了窗口就一次都不花。
没有活跃角色的注册 owner 一次都不花。想让某个 owner 一直不跑，就删掉它在
`engine.world_enrollments` 里的那一行。细节、数据模型与启动校验规则见
[世界系统](world-system.zh.md)。

- **环境变量：**完整的变量清单在 [`.env.example`](../.env.example)；该文件刻意精简——细节以本指南和 [model-config.zh.md](model-config.zh.md) 为准。
- **好感度调参：**写入管线的旋钮——`AFFINITY_GRADE_UNIT_BOND`、`AFFINITY_GRADE_UNIT_CHEM`、`AFFINITY_NEG_FACTOR`、`AFFINITY_TIER_DECAY`、`AFFINITY_CROSS_PENALTY_RATIO`、`AFFINITY_CROSS_PENALTY_START`、`AFFINITY_DELTA_THRESHOLD`、`AFFINITY_DEMO_BOOST`，以及端点派生三件套 `AFFINITY_FLOOR_RATIO` / `AFFINITY_TIME_DECAY_RATE` / `AFFINITY_TIME_DECAY_FLOOR`——全部可选，回退到各自的默认值。见[好感度模型 → 写入管线](affinity-model.zh.md#写入管线仅线轴基础对从不进入)。另有四个，同样可选，定下一条线隔几个回合判一次、一次结论抵几个回合：`AFFINITY_CHEM_WINDOW_TURNS`（默认 `3`）、`AFFINITY_BOND_WINDOW_TURNS`（`5`）、`AFFINITY_CHEM_WINDOW_WEIGHT`（`2`）和 `AFFINITY_BOND_WINDOW_WEIGHT`（`1`）。见[好感度模型 → 窗口](affinity-model.zh.md#窗口)。结算[约会](activities.zh.md)另有三个，同样可选：`AFFINITY_ACTIVITY_TURN_SHARE`（默认 `0.25`，约会里一个有效回合的权重）、`AFFINITY_ACTIVITY_TURN_CAP_SHORT`（`12`）和 `AFFINITY_ACTIVITY_TURN_CAP_MID`（`32`），即 `short` 与 `mid` 约会最多计入的回合数。见[好感度模型 → 约会](affinity-model.zh.md#约会)。
- **回声消除：** 每个 text 轮会注入该 session 最近消息的一个窗口（窗口大小见下面的**噪声消除**），而模型会复读 —— 线上七个模型实测 0.57%–15.38% 的 assistant 轮命中，没有一个是零。留在窗口里的重复会推高下一份拷贝的概率，那份拷贝又被存下来、又被注入。因此在单轮注入的消息里，任何出现超过一次的非空字符串，其所有出现都不注入，唯一例外是当前轮自己的用户消息，它永远保留。被丢掉的位置不回补。比较是逐字节的，且不区分角色。`CHAT_ECHO_CANCELLATION_DISABLED=1` 可以关掉；voice 路径有自己的窗口，不受影响。有丢弃的轮次会打一行 `INFO`，只含计数，不含消息内容。设计文档：[回声消除](superpowers/specs/2026-08-19-chat-echo-cancellation-design.md)。
- **噪声消除：** 一个 text 轮注入一个以本轮用户消息收尾的会话历史窗口（不是单纯的会话最新几行——异步队列路径上它上方可能已有更新的消息）。窗口大小由 [`[tasks.chat_companion] history_rows`](model-config.zh.md#history_rows--回复的历史仅限-chat-任务) 决定：默认 3 行，`1..=60`，本轮用户消息算在内。上一轮问答（用户在本轮之前的最后一条消息及其之后的所有行）不论取值都保留，当前行之前至少两行也是如此，两者都以取出的行（`max(history_rows, 20)` 行）里有的为限，所以实际发出的行数可能超过设定值。每条注入的 assistant 行都做下面的剥离。首句剥掉 —— 首句承载的是模型模仿自己的那部分语气（`唔` / `啊` / `嗯啊`），几乎不承载信息。括号动作块（`（凑近）`这类舞台指示）也剥掉，并折叠剩下的空白 —— 动作块会自我传染：模型在自己近几条回复里看到什么，接下来就会写更多，光靠指令压不住历史示范出来的东西，所以让历史不再展示它们；自发出现的那部分由 `[output]` 行的标注禁令兜住。落库的 `content` 保留原文，剥的只是注入的副本。剥完为空的 assistant 行整行丢弃，不会以空内容送出（部分供应商会拒绝）；user 行不剥。每轮的 `[reactions]` 片段（用户上一条消息之后新点的 reaction）引用消息时做同样的剥离（首句与括号动作块，剥完为空则用原文），噪声消除关闭时不剥；不论那条消息在窗口内外，点在比窗口更早的消息上的 reaction 也会送到模型。`CHAT_NOISE_CANCELLATION_DISABLED=1` 时注入最新的 20 行，整条不剥，不看 `history_rows`；群聊座位保留自己的 20 行窗口，`emotional`、`erotic`、`drowsy` 语气的回复不带历史。剥空过行或窗口舍掉过行的轮次会打一行 `INFO`，只含计数，不含消息内容。设计文档：[噪声消除](superpowers/specs/2026-09-02-echo-cancellation-plus-design.md)。
- **后台 sweeper：**`serve` 运行七个后台循环：dreaming（关系扫描）清扫器、观念抽取清扫器、小传清扫器、[世界导演、World Stories 和 World Town](world-system.zh.md) 的清扫器，以及对话队列 worker（见下）。每个循环都有自己的开关：`DREAMING_DISABLED=1`、`VIEW_EXTRACTION_DISABLED=1`、`AUTO_BIO_DISABLED=1`、`WORLD_DISABLED=true`（三个世界清扫器一起关；只关故事的用 `WORLD_STORIES_DISABLED=true`，只关小镇的用 `WORLD_TOWN_DISABLED=true`，见[世界系统](#世界系统实验特性可选)）和 `CHAT_QUEUE_DISABLED=1`（见下）。第一个连文字轮次就地运行的扫描也一起停掉；第二个只停它的清扫器，回合之后的那次运行照旧。关系扫描和观念抽取都不在回复路径上。每个 1:1 轮次都计入所在关系的扫描，文字轮次发现已有 20 轮待扫时就地扫描这段关系。dreaming 清扫器每 `DREAMING_TICK_SECS`（默认 300）秒醒一次，先为引擎写下的、还没有向量的纪事行补上 embedding，再扫描最多 10 段待扫轮数至少 3、最后一次被计入的轮次早于 `DREAMING_IDLE_SECS`（默认 3600）秒的关系；扫描认领超过 `DREAMING_CLAIM_STALE_SECS`（默认 600）秒视为 worker 崩溃、可被重新认领。`DREAMING_DISABLED=1`（或 `DREAMING_TICK_SECS=0`）同时停掉就地扫描和清扫器；没有 `[tasks.dreaming_scan]` 时两者都不运行；轮次照样计数，引擎自己的纪事行照样写入。`DREAMING_VOICE_DISABLED=1` 让扫描不读语音 session，语音轮次也不再计入（默认通话会和同一段关系的文字行一起被扫描——见 [memory-layers.zh.md](memory-layers.zh.md#语音轮次)）。一段关系第一个被计入的轮次之前的历史，只由 `backfill-dreaming` 子命令读取（[子命令](#子命令)）。观念抽取清扫器每 `VIEW_EXTRACTION_TICK_SECS`（默认 300；`0` 同样关停）秒醒一次，挑选至多 `VIEW_EXTRACTION_BATCH`（默认 20）个用户：最近的会话活动晚于已读位置、且已超过 `idle_secs`，未读行数至少 `idle_min_lines`，空闲最久的优先，每人读一批。1:1 文字回合或群聊回合发现未读行达到 `batch_lines` 时，也会在后处理里读一批，`VIEW_EXTRACTION_DISABLED` 停不掉这次运行。没有 `[tasks.view_extraction]` 时两者都不运行，上面三个键就写在这个 section 里；要停掉全部读取，就删掉它。见[洞察 → 何时运行](insights.zh.md#何时运行)。小传清扫器每 `AUTO_BIO_TICK_SECS`（默认 300；`0` 同样关停）秒醒一次，查看至多 `AUTO_BIO_BATCH`（默认 20）个用户，每人每天最多一次；需要 `[tasks.auto_bio]` 和迁移 `0111`（[洞察 → 小传](insights.zh.md#小传)）。共用一个数据库的几个实例可以都跑，也可以只跑一个。
- **异步对话队列（可选）：**`POST /v2/comp/session/{session_id}/message/async`（见 [API 参考](api-reference.zh.md#post-v2compsessionsession_idmessageasync)）把一轮对话交给后台 worker 处理，而不是流式返回——回复落在 `engine.chat_messages`，从历史接口或 Supabase Realtime 读取。`CHAT_QUEUE_DISABLED=1` 只停 worker（跟其他 sweeper 一致）——入队照样成功，只是会一直 `pending` 到重新开启。（worker 关闭时 stream 轮次仍由请求自己驱动，但回收器也停了：崩溃遗留的 `claimed` 行不会被回收，会一直挡住该会话的异步轮次，直到重新开启。）worker 每 `CHAT_QUEUE_TICK_SECS`（默认 5）秒醒一次，外加每次入队的即时唤醒；同时最多跑 `CHAT_QUEUE_CONCURRENCY`（默认 4）轮；认领超过 `CHAT_QUEUE_GEN_TIMEOUT_SECS` + `CHAT_QUEUE_CLAIM_STALE_SECS`（默认 300 + 300）秒视为 worker 崩溃、可被重新认领——stale 窗口是生成截止线**之后**的宽限，还在跑的轮次不会被中途回收；一轮总共最多跑 `CHAT_QUEUE_MAX_ATTEMPTS`（默认 3）次，用完标记为 `failed`；收到 SIGTERM 或 SIGINT 时，worker 停止认领、中止正在跑的轮次，并把它们的认领放回 `pending`（这次尝试照常计数，停在最后一次尝试上的轮次还会再跑一次），所以多个实例共用一个数据库时，另一个实例在下一次醒来时就会接手，不用等 stale 窗口——放回只是一条语句，停机宽限留几秒就够；被直接杀掉的进程，以及由请求自己认领的轮次（stream 轮次、群聊轮次），仍然要等 stale 窗口；单次生成上限 `CHAT_QUEUE_GEN_TIMEOUT_SECS`（默认 300）秒；`CHAT_QUEUE_PENDING_CAP`（默认 20）是单会话入队深度上限，超过返回 `429 rate_limited`。这些参数填零或负值时回退默认值——只有 `CHAT_QUEUE_CONCURRENCY=0` 有含义：worker 不认领任何轮次（只做回收），等于第二个开关。一个会话同一时刻只跑一轮，最新的消息最先处理；在一轮后面攒下的普通文字消息会[合在一起回答](api-reference.zh.md#post-v2compsessionsession_idmessageasync)，在那一轮结束前每一条仍计入深度上限。stream 轮次以 born-claimed 行的形式共用这张表（单次尝试，由请求自己的 drive task 结算）；只有进程半途死亡、行被回收后，worker 才会接手。被回收器释放的群聊轮次会被结算为失败并附一条通知，不会再当作 1:1 轮次重新驱动（见[群聊](group-chat.zh.md#失败与结算)）。设计文档：[异步对话端点](superpowers/specs/2026-08-20-async-chat-endpoint-design.md)、[连发合并](superpowers/specs/2026-12-27-async-burst-merge-design.md)。
- **消息 reaction：** `CHAT_REACTION_EMOJI` 限定用户可以点哪些 emoji，逗号分隔，例如 `👍,❤️,😂,🔥`。不设置或为空时允许全部标准 emoji。按基础形匹配，列出 `👍` 就允许它的所有肤色。有一项不是恰好一个标准 emoji 时拒绝启动，并报出是哪一项。客户端从 `GET /v2/comp/reactions` 读取实际范围。配了 [`[tasks.chat_reaction]`](model-config.zh.md#taskschat_reaction--她给用户消息按表情opt-in) 时，她也会给用户的消息按 emoji，范围相同，频率由该块的 `probability` 决定。迁移 `0094` 去掉了把 reaction 限定在她的行上的那条约束；启动带它的镜像之前先跑 `migrate`，否则她的每个 reaction 都会写入失败并留一条警告。见 [v2.10.1 迁移指南](migrating/v2-10-1-chat-reaction.md)（英文）。[群](group-chat.zh.md#成员按表情)里每位入座的成员用同一个块各掷一次。迁移 `0096` 建它们的表 `engine.chat_message_reactions`；启动带它的镜像之前先跑 `migrate`：没有这张表时，不论任务开没开，群的历史路由都返回 `500`，成员的每个 reaction 也都会写入失败并留一条警告。见 [v2.10.3 迁移指南](migrating/v2-10-3-groups-of-seven-and-group-reactions.md)（英文）。
- **视频提示词合成器（可选）：** [`[tasks.chat_video_prompt_compose]`](model-config.zh.md#taskschat_video_prompt_compose--视频提示词合成器opt-in) 开启两条路由，为她发过的图写图生视频的提示词（[API 参考](api-reference.zh.md#post-v2compsessionsession_idmessagemessage_idvideocompose)）；没有这个块时它们返回 `501`。这个任务需要能看图的模型，建议开推理，写成限定到该任务的 body 规则。
  - 迁移 `0095` 建它的表 `engine.chat_video_events`。启动带它的镜像之前先跑 `migrate`：没有这张表时，不论任务开没开，抹除路由都会在提交墓碑之后失败（表建好后再调用一次即可完成抹除）；任务开着时启动路由返回 `500`。见 [v2.10.1 迁移指南](migrating/v2-10-1-video-prompt-compose.md)（英文）。
  - 任务跑在引擎进程里：重启或部署会丢掉正在跑的任务，读取路由把它们报为 `abandoned`。
- **推理与时限：** 推理由 [`[[providers.<name>.body]]` 规则](model-config.zh.md#providersnamebody--自定义-body-参数)设置，可以限定到任务、语气或模型；示例配置里只有 `group_director` 开着推理。会推理的模型耗时更长，推理还占 `max_tokens`，所以 `timeout_secs` 也要留够（[模型配置 → 时限](model-config.zh.md#时限)）。时限超出任务认领的有效期时拒绝启动：`dreaming_scan` 和 `arc_rewrite` 要小于 `DREAMING_CLAIM_STALE_SECS`，`view_extraction`、`activity_judge`、`world_director`、`world_stories_director` 各有固定上限。默认值一定能通过。
- **决策行：** 每个越过离线和好感度两种 ghost 的 1:1 回合都在 `engine.companion_decision_events` 里写一行，不论有没有判官 prompt（[模型配置 → 判官的审计](model-config.zh.md#判官的审计)）。没有任何东西清理这张表，保留期限由部署自己管理。
- **OpenRouter 归因（可选）：**在模型配置的 `[providers.openrouter]` 下声明一个 `headers` 表——`HTTP-Referer` / `X-OpenRouter-Title` / `X-OpenRouter-Categories`——给每个出站 OpenRouter 调用加归因头，让部署出现在 OpenRouter 的应用面板上；不写这个条目（或不写它的 `headers` key）就保持匿名。见 [model-config.zh.md → 通过 `[providers].openrouter` 覆盖内置端点](model-config.zh.md#通过-providersopenrouter-覆盖内置端点)。旧的 `OPENROUTER_APP_REFERER` / `OPENROUTER_APP_TITLE` / `OPENROUTER_APP_CATEGORIES` 环境变量已软废弃：仍然设置也只会被静默忽略，不是启动报错；`OPENROUTER_BASE_URL` 则彻底移除——改用 `[providers].openrouter.chat` / `.embeddings` 覆盖端点 URL。
- **场景主管与场景秘书（可选）：** 两个模型配置任务，[`[tasks.pde_scene]`](model-config.zh.md#taskspde_scene--场景主管opt-in) 和 [`[tasks.scene_extraction]`](model-config.zh.md#tasksscene_extraction--场景秘书opt-in)，记住角色在哪；各自在配置块里有非空的 `filter_prompt` 时开启。
  - 迁移 `0092` 建它们的表 `engine.chat_scene_events`。启动带它的镜像之前先跑 `migrate`，和每次升级一样：没有这张表时，开着任一任务的镜像会丢掉它的行（打一条 warning）；而且不论任务开没开，抹除路由都会在提交墓碑之后失败（表建好之后再调用一次即可把抹除做完）。
  - 迁移 `0093` 建 `engine.chat_scene_state`，每个角色实例一行，存她所在的地方和她上次的穿着。不论两个任务开没开，聊天回合都读它；画图时写入她的穿着，两个任务写入她所在的地方。启动带它的镜像之前先跑 `migrate`：没有这张表时，聊天回合照常进行，只是没有带入的地方和穿着；有地方要存的场景秘书行会丢掉；归档一段关系会失败；抹除路由会在提交墓碑之后失败（表建好之后再调用一次即可把抹除做完）。见 [v2.9.5 迁移指南](migrating/v2-9-5-turn-facts-and-scene-state.md)。
  - 回滚这个功能是一次配置部署，删掉两个 `filter_prompt` 即可；表可以留着。
- **生活事件：** 角色一天里发生的事件是 `engine.persona_events` 里的行（见[生活事件与需求](life-events-needs.zh.md)）。
- **迁移 `0117`（小镇评论的回复对象）：** 先跑 `migrate`，再启动带它的镜像：它给 `engine.world_post_comments` 加上 `reply_to_comment_id`，新镜像会读写它，在没有这一列的 schema 上，小镇会出错。见[世界系统](world-system.zh.md#小镇-sweeper)。
- **迁移 `0116`（贴文配图与点名）：** 不论用不用[贴文配图](world-system.zh.md#贴文配图)，都要先跑 `migrate`，再启动带它的镜像：它给 `engine.world_posts` 加上 `with_image` 和 `image_request` 两列，给 `engine.world_post_comments` 加上 `mention_instance_id`，新镜像会读写它们，在没有这些列的 schema 上，小镇会出错。它还让 `world_post` 成为 `engine.chat_images_events` 允许的 `source`。见[指南](migrating/v3-5-2-group-town-and-her-cycle.md)（英文）。
- **迁移 `0115`（群管理员）：** 先跑 `migrate`，再启动带它的镜像：它给 `engine.chat_session_members` 加上 `is_admin` 列，新镜像每次载入群成员都会读这一列，包括[群聊](group-chat.zh.md)的发送。见[指南](migrating/v3-5-2-group-town-and-her-cycle.md)（英文）。
- **迁移 `0114`（角色卡的 phases）：** 先跑 `migrate`，再启动带它的镜像：它给 `engine.persona_genomes` 加一个可空的列，新镜像每次载入角色都会读这一列。等没有旧镜像在服务之后，再发带 `data.phases` 或 `spec_version` 为 `"2.0"` 的卡。见[指南](migrating/v3-5-card-2-0-phases.md)（英文）。
- **迁移 `0113`（事件剧本）：** 不论用不用[事件编剧](model-config.zh.md#tasksevent_script--事件编剧opt-in)，都要先跑 `migrate`，再启动带它的镜像：没有这两张表时，归档一段关系和抹除用户都会失败。任务的分组要比代码晚一次部署再加。见[指南](migrating/v3-5-event-scriptwriter.md)（英文）。
- **自带密钥（可选）：** 让下游把终端用户的回复放到该用户自己的端点和 key 上生成；见 [byok.zh.md](byok.zh.md)。
  - `BYOK_CALLER_SECRET` 开启该功能：至少 32 字节（更短会导致启动失败），保存在下游的服务器上，以 `X-Byok-Caller-Secret` 发送。未设置 ⇒ 所有 `byok` 块都返回 `403 byok_forbidden`，除非设置了万能 secret（见下）。
  - `BYOK_ALLOW_PRIVATE_NETWORK=true` 解除地址防护并允许 `http` 端点，用于自托管网络和测试。
  - 把镜像回滚到不支持 BYOK 的版本之前，先把对话队列排空：旧引擎会忽略队列行上的 `byok` 标记，它接手恢复的 BYOK 轮次会走部署自己的链路，不管 `fallback_to_platform` 设成什么。
- **自带角色（可选）：** 让下游提供引擎从不存储的角色，每个请求带一张封装好的卡片；见 [byoc.zh.md](byoc.zh.md)。
  - `BYOC_CALLER_SECRET` 开启该功能：至少 32 字节（更短会导致启动失败），保存在下游的服务器上，以 `X-Byoc-Caller-Secret` 发送。未设置 ⇒ 两个密钥路由和所有带卡片的请求都返回 `403 byoc_forbidden`，除非设置了万能 secret（见下）。
  - prompt log（`PROMPT_LOG_DIR`）和图片审计对 BYOC 轮次的记录与任何其他轮次一样，包括卡片文本和 `appearance`，场景行也留着她的名字、性别、年龄和世界设定；见 [byoc.zh.md](byoc.zh.md#记录什么)。
- **调用方密钥闸门（可选）：** 不让持有 JWT 的终端用户绕过下游自己的服务器直接调用引擎。
  - `CALLER_SECRET` 开启该功能：一个或多个 secret，逗号分隔，每个至少 32 字节（有一个更短、值里没有任何 secret、或不是合法 UTF-8，都会导致启动失败），保存在下游的服务器上，在每个需要 bearer 鉴权的路由（`/comp/*`、`/v2/comp/*`、`/bff/v1/*`、`/world/*`、`/persona/*`）请求上以 `X-Caller-Secret` 发送。任意一个 secret 都能放行。没带对的请求在检查 JWT 之前就返回 `403 caller_forbidden`。`/healthz`、`/docs` 和 `/svc/v1/*` 不受闸门限制。BYOK 和 BYOC 请求仍要另带各自的 header。未设置 ⇒ 没有闸门。
  - 开启顺序：先部署会发这个 header 的下游（引擎未设置时会忽略它），再在引擎上设置 `CALLER_SECRET`。
  - 轮换：先在引擎上把新 secret 加在旧的旁边（`CALLER_SECRET=old,new`），再把下游切到新的，最后从引擎上删掉旧的。每一步都改了引擎的环境变量，都需要重启。
- **万能 secret（可选）：** 两把可以代替本页各功能 secret（`CALLER_SECRET`、`BYOK_CALLER_SECRET`、`BYOC_CALLER_SECRET` 和下面四个服务 secret）的钥匙。万能 secret 填在该功能自己的 header 里，代替它的 secret。
  - `SUPER_SECRET` 在任何接受功能 secret 的地方都被接受，并且单独设置它就会把这些功能全部打开：只设 `SUPER_SECRET` 时，BYOK 与 BYOC 可用，四棵服务子树全部挂载。
  - `ADMIN_SECRET` 同样如此，但不包括用户抹除：`POST /svc/v1/users/{user_id}/erase` 拒绝它，它也不会让这条路由挂载。把它交给除了抹除用户之外什么都该能做的服务器。
  - 两者各是一个至少 32 字节的值（更短会导致启动失败）。`ADMIN_SECRET` 与 `SUPER_SECRET` 或 `USER_ERASE_SECRET` 相同时拒绝启动。
  - caller secret 闸门仍然只由 `CALLER_SECRET` 决定：万能 secret 不会把它打开，闸门开着时万能 secret 可以通过。
  - BYOC 用调用方出示的那把钥匙给 init ticket 签名，所以创建实例时要用领取 ticket 的同一把钥匙。
- **服务端点（可选）：**`/svc/v1/*` 是四棵子树，各自只在设置了自己的 secret、或设置了覆盖它的万能 secret 时才挂载。每个 secret 至少 32 字节（更短会导致启动失败），保存在下游的服务器上，以下面列出的 header 发送。两者都没有 ⇒ 对应子树不挂载，这些路径与任何未知路径表现一致。契约见 [API 参考 → 服務端點](api-reference.zh.md#服務端點)。
  - `INSIGHTS_EXPORT_SECRET`（`x-insights-export-secret`）挂载 `GET /svc/v1/memories/changes`，把自某个 keyset 游标以来新写入的共享层抽取记忆交给下游服务，让它维护一份只读镜像；还挂载 `GET /svc/v1/insights/deletions`，即这种镜像必须读取的已抹除用户流。
  - `VIEWS_EXPORT_SECRET`（`x-views-export-secret`）挂载 `GET /svc/v1/views/changes`，即以 keyset 流形式交出的用户[观念](insights.zh.md)，`GET /svc/v1/views/deletions`，供观念镜像使用的同一条已抹除用户流，以及 `GET /svc/v1/bios/changes`，用户的[小传](insights.zh.md#小传)。观念里包含政治和宗教立场，所以单独用一个 secret；`SUPER_SECRET` 和 `ADMIN_SECRET` 覆盖这些路由，设了任意一个的部署不配 `VIEWS_EXPORT_SECRET` 也会提供它们。
  - 两个导出 secret 任设一个，还会挂载 `GET /svc/v1/rows/deletions`：已经消失的单条记忆与观念的 id，包括用户本人删除的、引擎淘汰或合并掉的观念，以及迁移 `0105` 移走或删除的记忆。这两种镜像也都必须读取它。任一 header 都能打开它。
  - `USER_ERASE_SECRET`（`x-user-erase-secret`）挂载 `POST /svc/v1/users/{user_id}/erase`，删除或清空引擎关于某个用户派生出的数据（[抹除留下什么](insights.zh.md#抹除留下什么)）。即使部署没有启用任何导出，它也能用。请在删除该用户的 session 之前调用。抹除是永久的：此后引擎不再为该用户写观念、记忆、关系扫描和 fame，也不存地方、穿着和语音 bootstrap，即使部署保留了聊天历史。该用户之后发来的消息照常回复。那一轮写在自己消息行上的内容属于聊天历史，例如配置了 `[tasks.chat_vision]` 时对用户所发图片的描述：抹除不碰 `chat_messages`，由你删除那条消息或那个 session 时才消失。抹除那一刻正在进行中的写入仍可能落库，再调用一次即可删掉（[洞察 → 抹除](insights.zh.md#抹除)）。
  - `GENOME_WRITE_SECRET`（`x-genome-write-secret`）挂载 `POST /svc/v1/genomes` 与 `PUT /svc/v1/genomes/{id}`，用一张 [eros-character](eros-character/eros-character-v2.0.md) 卡片创建、覆盖一个角色 genome，这样自己编写角色的下游服务器就不必直接写 `engine.persona_genomes`。这两条路由不做归属检查：请求里没有用户，归属由调用方自己负责。即使部署没有启用任何导出和抹除，它们也能用。
- **健康探針：** `GET /healthz` 返 200，響應 `{ status: "ok", service, version, timestamp }`。把這個接到平台的健康檢查上。
- **OpenAPI / Scalar：** `GET /docs` 提供實時的 Scalar 參考。原始 OpenAPI JSON 不走 HTTP——用 `print-openapi` 子命令导出。
- **给前端的好感度：** `GET /bff/v1/comp/affinity/{session_id}` 返回读时刷新过的绝对向量，`.../event` 返回逐轮 delta 加该轮结束时的状态；`GET /bff/v1/comp/affinities/{user_id}` 是第一条的列表形态 —— 一次分页往返拿到该用户所有伴侣刷新后的值，给渲染会话列表的客户端用。三条都做 JWT + ownership 检查、都常驻——`v1.3.1` 起 `EXPOSE_AFFINITY_DEBUG` 开关和它挡着的 debug 路由都已删除。见 [migrating/v1-3-1-affinity-4-0.md](migrating/v1-3-1-affinity-4-0.md)。
- **日誌：** `RUST_LOG=info` 是默認。`RUST_LOG=debug,sqlx=warn` 看到除 SQLx 查詢噪音以外的一切。
- **成本：** OSS 部署默认 chat 使用一个快速廉价的模型，后台读取（关系扫描和观念抽取）使用高质量模型（当前默认值见 `examples/model_config.toml`）。一轮典型对话花费 ≪ $0.001 美元 token 成本，约会之外、带打字内容且有回复的每个回合，再加一次记忆用的 Voyage embedding 调用（约 $0.000003）。10000 轮对话花个位数美元。

## 源碼

- `docker/Dockerfile`——多阶段构建（Rust 1.98 构建器 → debian:bookworm-slim 运行时）；`ghcr.io/etherfunlab/eros-engine` 就是用它构建的同一份产物
- `crates/eros-engine-server/src/main.rs`——子命令分派（上面那六种模式）
- `crates/eros-engine-server/src/backfill.rs`——`backfill-dreaming` 与 `backfill-views`
- [`.env.example`](../.env.example)——运维环境变量清单（细节见本指南）

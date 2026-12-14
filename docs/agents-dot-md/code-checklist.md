# 代码 checklist（强制自检）

> 工具链尚未拦截的项目特有红线；改动完成后核对。

**已机械化（不再列为文字条目）**：Crate 依赖方向、`workspace = true`、SQLite 迁移命名与不可变、启停链顺序、`/api` 鉴权与 `EXEMPT_PATHS`、`*_test.rs` 位置、新 `unsafe` 的 `SAFETY:` 注释、密钥扫描、后台卡片/按钮规范（`make lint-repo`）；Rust `fmt` 与跨 `.await` 持锁（`rust-check.yml`）；前端 `strict`、`===`、禁 `any`/`@ts-ignore`/`alert`/组件内直接 `fetch`（`eslint.config.ts`）。

## 1. 禁止循环内 1+N 查库或调 ZLM HTTP API
- 反例：遍历设备列表，逐个查库或逐个调 ZLM HTTP 接口。
- 正例：一次批量查询后在内存按 key 分组。
- 强制：无（靠自检）

## 2. 对外 HTTP API 契约变更须前后端同步
- 规则：保持 `nvr::handler::BaseResponse { code, message, data }` 与 `ApiJsonResult<T>` 语义；确需变更字段或错误码时，同步更新 `nvr-dashboard/app/src/api/*.ts` 或版本化并存。
- 反例：后端直接重命名返回字段或改写错误码语义，前端静默解析失败。
- 正例：新增可选字段向后兼容，或同步修改前端 API 类型与视图并补测试。
- 强制：后端 handler 测试 + 前端 `npm run type-check`

## 3. 新增写 ZLM / FFmpeg 的后台任务必须可取消、可 join，并接入关停链
- 规则：进程退出时 C 静态析构会立即释放 ZLM/FFmpeg，仍在写数据的线程会触发 use-after-free；新任务接收 `CancellationToken`、保留 `JoinHandle`、接入 `nvr/src/main.rs` teardown（生产者先于 `manager`），并在 `repo_invariants_test.py` 补上顺序断言。替换同 id 源前须先 `stop` 再 `join` 旧 Entry。
- 反例：`tokio::spawn` 后丢弃句柄，或新增子系统未进 `main.rs` teardown。
- 正例：参照 `program::shutdown()` / `manager/mod.rs` 操作门串行化替换。
- 强制：`repo_invariants_test::test_startup_and_teardown_order`（存量已覆；新增子系统需同步加断言）

## 4. 异步与边界安全（clippy 未全量启用的部分）
- 规则：重 CPU / 阻塞 I/O 不跑在 Tokio worker（用专用线程或 `spawn_blocking`）；热路径避免为绕过借用检查器而深拷贝大帧/大集合；外部输入转整数用 `TryFrom`、索引用 `.get()`；动可选 feature（如 `smb` / `rockchip`）时覆盖对应 feature 编译。
- 反例：在 Tokio worker 里跑同步解码，或对外部 `i64` 直接 `as usize` 后 `items[idx]` panic。
- 正例：阻塞工作交 `spawn_blocking`，外部索引走 `usize::try_from` + `.get()`。
- 强制：`clippy::await_holding_lock` + `rust-check.yml`（其余靠自检）

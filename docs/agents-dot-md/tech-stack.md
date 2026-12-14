# 技术栈与实现规范

> 构建文件与 CI 里看不出的选型约定、构建期环境变量与新增子系统参照；依赖版本以 `Cargo.toml` / `package.json` 为准，常规命令见 `Makefile` 与 `.github/workflows/`。

## 一、选型与分层约定
- 后台任务取消统一用 `tokio_util::sync::CancellationToken`。
- 错误：应用层（`nvr`）用 `anyhow`，库 crate 用 `thiserror`。
- 前端规则与 PrimeVue 主题约束见 `docs/dashboard-rules.md`。

## 二、非显然环境变量
`Makefile` 自动 `include .env`（`.env.example` 为模板；构建代理 `HTTP(S)_PROXY` 必须是 HTTP 代理，`ureq` 不支持 SOCKS5）。

| 变量 | 作用 |
|---|---|
| `FFMPEG_DIR` / `ZLM_DIR` | FFmpeg / ZLM 安装目录，默认 `./ffmpeg`、`./zlm` |
| `LD_LIBRARY_PATH` | 裸跑 `cargo` 时需含 `ffmpeg/lib`（设置 `ZLM_DIR` 时另含 `$ZLM_DIR/lib`）；`make` 自动拼 |
| `SHERPA_ONNX_LIB_DIR` | `third_party/sherpa-onnx/*/lib` 存在时 `Makefile` 自动设置 |
| `NVR_ZLM_RTSP_PORT` / `NVR_ZLM_RTMP_PORT` | 内嵌 ZLM 端口（默认 `8554` / `8555`），冲突时可改 |
| `RUST_LOG` | 日志级别，如 `info`、`ffmpeg_bus=debug` |

运行期开关（`NVR_GB_*`、`NVR_DATA_DIR`、`DETECT_MODELS_DIR`、`ASR_MODELS_DIR` 等）以源码 `std::env::var` 为准。集成测试依赖 `RTSP_TEST_URL`、`ONVIF_TEST_*`、`FTP_TEST_*`、`DETECT_TEST_*`、`ASR_SMOKE_MEDIA`、`XIAOMI_*`、`DISPLAY`（`make xvfb` 起 `:99`），未设置自动跳过。

## 三、扩展参照：新增一个子系统 HTTP 接口
1. 核心能力拆成独立 crate 放 `crates/<name>`（加进根 `Cargo.toml`），脱离 ZLM 单测。
2. `nvr/src/<name>/mod.rs` 写胶水与状态，`api.rs` 写 `<name>_router()`（返回 `ApiJsonResult<T>`）。
3. `nvr/src/api/mod.rs` 里 `.nest("/<name>", ...)`；往 ZLM 写数据则接入 `main.rs` teardown 链与 `repo_invariants_test.py`。
4. 前端放 `nvr-dashboard/app/src/api/<name>.ts` + 对应 view；手工调试可用 `rest/api.rest`。

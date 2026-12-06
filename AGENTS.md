# AGENTS.md

> 唯一自动加载的项目契约（`CLAUDE.md` 软链到此）；模块与记忆均按需读取。下方索引由 agents-dot-md skill 的 `scripts/reindex.py` 生成，勿手改标记内内容。

## 项目与入口
Rust 轻量 NVR（多源取流 → FFmpeg → ZLMediaKit，含导播/合成/混音/录像/ASR/目标检测/REST API/Vue 3 后台）：`nvr` 监听 `:18080`（`/api/*`、SPA `/nvr/`、`/media/*` 反代 ZLM）。查代码结构与调用链优先用 CodeGraph（`codegraph_explore`）。常用命令见 `Makefile`（`make run/check/test/lint-repo/lint-rust`，前端见 `nvr-dashboard/app/package.json`）；裸跑 `cargo` 需 `LD_LIBRARY_PATH` 含 `ffmpeg/lib`。

## 工作区规则
- **语言**：对用户（含进度/汇报）用简体中文；代码注释与标识符用英文；提交用英文 Conventional Commits（scope 为模块名）；后台文案沿用中文。
- **改动与安全**：最小精确改动，沿用同模块分层与风格，不顺手重构；破坏性 git / 文件操作须先获授权。
- **验证与接续**：改动后跑对应编译/测试并以真实输出作证；用户说「继续」且无上文时先走 `/agents-dot-md recall`。

## 编码行为准则（Karpathy 四条）
1. **先想后写**：列清假设，歧义摆选项；能跑出的事实自己验。
2. **简单优先**：只写当前最小代码，不提前抽象、不加无依据防御。
3. **外科手术式改动**：只动该动的，只清本次产生的孤儿。
4. **目标驱动**：修 bug 先复现再修，多步任务带验证点。

## 记忆记录（Memory）
`docs/memory/*.md` 为**纯 Markdown** 避坑区（零外部服务）：只记代码、回归测试与代码旁注释替代不了的外部黑盒怪癖与未修雷区，修完测死后删除，单文件 ≤ 10 KB / 30 条。与 mem0 分工：仓库共有写这里，跨仓个人偏好与本机环境写 mem0。细则见 agents-dot-md skill 的 `references/memory.md`，增删主题后跑 `scripts/reindex.py .`。

## 规则复盘（reflect）
同类纠正 ≥ 2 次提议 `/agents-dot-md reflect`；文档超预算跑 `/agents-dot-md reflect --audit`。重复违规须升级进类型/lint/测试并记入下表：

| 规则 | 强制手段 | 验证 |
|---|---|---|
| Crate 依赖/workspace/SQLite 迁移/启停顺序/`/api` 鉴权/`*_test.rs`/`SAFETY:`/密钥/后台卡片按钮 | `scripts/tests/repo_invariants_test.py`（`make lint-repo`） | 2026-12-06 `3b62786` |
| Rust `fmt`、跨 `.await` 持锁、`smb` 编译 | `.github/workflows/rust-check.yml` | 2026-12-06 `3b62786` |
| 前端 `strict`、禁 `any`/`@ts-ignore`/`alert`/组件 `fetch`/白底字面量 | `nvr-dashboard/app/eslint.config.ts`、`tsconfig.app.json`、`stylelint.config.mjs` | 2026-12-06 `3b62786` |

## 📇 项目 Skill 索引（全仓 SKILL.md，脚本生成）
<!-- SKILLS:START -->
- **build-nvr** — 编译 lite-nvr 工程（Rust workspace + 内嵌 Vue 后台） （`.agents/skills/build-nvr`）
- **setup-env** — 问答式准备 lite-nvr 本地开发环境（含 Rockchip 测试主机） （`.agents/skills/setup-env`）
<!-- SKILLS:END -->

## 📂 模块文档索引（docs/agents-dot-md/，脚本生成）
<!-- MODULES:START -->
- [系统架构](docs/agents-dot-md/architecture.md) — 依赖方向硬规则、启动与关停顺序的约束、关键设计决策；动结构、加模块、接外部依赖前先看本文。
- [代码 checklist（强制自检）](docs/agents-dot-md/code-checklist.md) — 工具链尚未拦截的项目特有红线；改动完成后核对。
- [鉴权设计要点](docs/agents-dot-md/design-auth.md) — 会话 token、免鉴权入口与 `?token=` 取舍；改登录/鉴权前先看。
- [目标检测设计要点](docs/agents-dot-md/design-detect.md) — 多模型 YOLO 检测与按设备配置的范围、清单语义与 API/UI 契约。
- [GB28181 设计要点](docs/agents-dot-md/design-gb28181.md) — GB28181 上级平台（SIP 信令 + 按需拉流桥，仅实时点播与 PTZ）；测试用 `make dummy`。
- [媒体管线拆分设计要点](docs/agents-dot-md/design-media-pipe.md) — `media-pipe-core` / `media-pipe-zlm` 拆分边界与调用约束；改管线输出前先看。
- [ONVIF 设计要点](docs/agents-dot-md/design-onvif.md) — ONVIF 客户端（发现、RTSP URI 解析、PTZ）；本地用 `dummy-onvif-camera` 测试。
- [录像设计要点](docs/agents-dot-md/design-recorder.md) — ZLM HLS 录像归档与 `nvr-recorder` 的分段、保留与外送约束；动录像/回放前先看。
- [技术栈与实现规范](docs/agents-dot-md/tech-stack.md) — 构建文件与 CI 里看不出的选型约定、构建期环境变量与新增子系统参照；依赖版本以 `Cargo.toml` / `package.json` 为准，常规命令见 `Makefile` 与 `.github/workflows/`。
<!-- MODULES:END -->

## 🧠 记忆索引（docs/memory/，脚本生成）
<!-- MEMORY:START -->
- [目标检测踩坑](docs/memory/detection.md) — 检测模型加载、models.json、tap 生命周期与 lease、auto-start 相关的非显然问题；设计见 `docs/agents-dot-md/design-detect.md`。
- [设备协议踩坑（GB28181 / ONVIF）](docs/memory/device-protocols.md) — GB28181 拉流、注册、PTZ 与 ONVIF 鉴权、profile 相关的非显然问题；设计见 `design-gb28181.md`、`design-onvif.md`。
- [媒体管线与录像踩坑](docs/memory/media-and-recording.md) — 外部黑盒（RK3588/RKMPP/V4L2/ALSA、FFmpeg、ZLMediaKit、浏览器）怪癖与未修复雷区；设计见 `design-media-pipe.md`、`design-recorder.md`。
- [板端大模型与语音对话踩坑](docs/memory/voice-chat.md) — RKLLM 推理、`/chat` 语音对话（ASR → LLM → TTS）在 Rockchip 板上的非显然问题；设计与验收见 `docs/voice-chat-spec.md`。
<!-- MEMORY:END -->

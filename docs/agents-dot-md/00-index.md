# docs/agents-dot-md 模块索引

> AGENTS.md 的细化模块目录（不会被 agent 自动加载，按需查阅）。本文件由 agents-dot-md skill 的 `reindex.py` 生成，勿手工编辑。

- [系统架构](architecture.md) — 依赖方向硬规则、启动与关停顺序的约束、关键设计决策；动结构、加模块、接外部依赖前先看本文。
- [代码 checklist（强制自检）](code-checklist.md) — 工具链尚未拦截的项目特有红线；改动完成后核对。
- [鉴权设计要点](design-auth.md) — 会话 token、免鉴权入口与 `?token=` 取舍；改登录/鉴权前先看。
- [目标检测设计要点](design-detect.md) — 多模型 YOLO 检测与按设备配置的范围、清单语义与 API/UI 契约。
- [GB28181 设计要点](design-gb28181.md) — GB28181 上级平台（SIP 信令 + 按需拉流桥，仅实时点播与 PTZ）；测试用 `make dummy`。
- [媒体管线拆分设计要点](design-media-pipe.md) — `media-pipe-core` / `media-pipe-zlm` 拆分边界与调用约束；改管线输出前先看。
- [ONVIF 设计要点](design-onvif.md) — ONVIF 客户端（发现、RTSP URI 解析、PTZ）；本地用 `dummy-onvif-camera` 测试。
- [录像设计要点](design-recorder.md) — ZLM HLS 录像归档与 `nvr-recorder` 的分段、保留与外送约束；动录像/回放前先看。
- [技术栈与实现规范](tech-stack.md) — 构建文件与 CI 里看不出的选型约定、构建期环境变量与新增子系统参照；依赖版本以 `Cargo.toml` / `package.json` 为准，常规命令见 `Makefile` 与 `.github/workflows/`。

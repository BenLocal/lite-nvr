# 目标检测踩坑

> 检测模型加载、models.json、tap 生命周期与 lease、auto-start 相关的非显然问题；设计见 `docs/agents-dot-md/design-detect.md`。

- 2026-07-21：单测和启动都正常，`POST /api/detect/{pipe}/start` 却在运行时加载模型失败 → usls 用 `ort-load-dynamic`（避免与 nvr-asr 的 sherpa-onnx ORT 符号冲突），运行时要自己找 `libonnxruntime.so`，版本须对应 `ort =2.0.0-rc.10`（ORT 1.22.0）→ 设 `ORT_DYLIB_PATH` 或把 `.so` 目录加进 `LD_LIBRARY_PATH`；升级 usls/ort 时同步改 `scripts/detect_e2e.sh` 的 `ORT_VER`（证据：crates/nvr-detect/Cargo.toml、scripts/detect_e2e.sh:25）
- 2026-07-21：models.json 某项不写 `version`，start 报 "No clear YOLO Version specified" 且所有模型一起失败 → usls 靠 version 选解码头；hub 首次 start 一次性构建全部模型，一个失败整批报错 → 每项都写 `version`；清单只在启动时读一次，改完要重启（证据：crates/nvr-detect/src/usls_backend.rs:44-50、nvr/src/detect/hub.rs:118-148）
- 2026-07-23：`cargo test -p nvr detect::tap_test` 显示 0 个用例，看着像全绿 → 同目录 `*_test.rs` 注册路径是 `detect::tap::tap_test::…` → 过滤用父模块路径，如 `detect::tap`（证据：nvr/src/detect/tap.rs 末尾）
- 2026-07-23：auto-start 重试期间有人手动 start 且失败（管线未就绪），之后该设备不再自动启动 → `start_tap(…, None)` 先 `cancel_auto_start` 再检查管线 → 修改或重存一次设备配置触发重新 reconcile（证据：nvr/src/detect/control.rs:100-102）

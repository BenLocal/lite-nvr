# LiteNVR 自定义 WASM 插件

LiteNVR 使用 Wasmtime 48 LTS 运行用户编译的 WebAssembly 组件。插件可从一个设备接收 RGB 图像或单声道 PCM，返回自定义事件。只读分析不改变直播和录像。管理员可按绑定单独授权 RKNN 图像分类、RKLLM 文本生成。当前版本未开放音频替换、ASR 文本和检测框订阅。

运行 `make plugin-example` 也会生成 `target/plugin-example/inference.wasm`。推理示例的安装方法、模型配置和实测范围见 [RKNN 与 RKLLM 插件接口](rockchip.md)。

## 快速试用

使用 Linux 安装包时，在「设置 → 插件管理 → 安装插件 → 插件来源」选择随包插件即可，无需编译或上传。详见[随包插件目录](../../plugins/README.md)。

自行编译时，在仓库根目录执行。构建用户组件需要 rustup 的 stable 工具链、WASM 目标和 wasm-tools。仅运行已编译插件的 NVR 主机不需要这些开发工具。

```sh
rustup target add wasm32-unknown-unknown --toolchain stable
cargo install wasm-tools --locked  # skip if installed
make plugin-example
```

1. 登录 admin 账号，在「设置 → 插件管理 → 安装插件」选取 `target/plugin-example/signal-level.wasm`。这是完成组件包装的文件。普通 Core Wasm 模块无法直接加载。
2. 选择一个正在取流的设备，选择图像或音频，示例配置保持 `{}`。点击「试跑并安装」。静音和黑帧应返回 0，试跑不会读取设备数据。
3. 点击「启用」。音频返回 `audio.rms`（均方根），图像返回 `video.mean`（全部 RGB 通道的算术平均值，范围 0 到 255）。同一文件可重复安装到其他设备或输入类型。
4. 详情每 3 秒更新一次。页面显示处理次数、订阅丢帧数、最近一次非空事件、配置和 SHA-256 摘要。若一直显示「等待设备」，检查设备是否在线、是否提供可订阅的 FFmpeg 管线。发生执行错误可先停用再启用。

## 编写自己的组件

从 [Rust 示例](../../plugins/media/src/lib.rs) 开始，将 [WIT 目录](../../plugins/wit/plugin.wit) 和 media 一起复制，保持两者相对位置。实现 `litenvr:plugin/processor@0.1.0`。调用顺序为 configure → 多次 process → flush。每次试跑、启用或重连都会创建独立实例，实例内可保留状态。异常终止时不保证调用 flush。

| 数据 | 约定 |
| --- | --- |
| settings | JSON 对象字符串，最多 8 KiB。配置错误时返回 err |
| sample | sequence 从 0 递增，time-ms 为工作进程开始处理时的 Unix 毫秒。首次采样或订阅丢帧后 discontinuity 为真 |
| video | 320 × 180，逐行紧密排列 RGB24，直接缩放，每秒最多两帧。仅有图片需求时可能只解码关键帧 |
| audio | 16 kHz 单声道 f32，每块 20 ms，即 320 个采样。订阅丢帧时清空未完成块 |
| events | name 为非空事件名，value 必须是有效 JSON 文本，例如 `0.5` 或 `{"bright":true}`。每次最多 16 个事件，名称与内容共 8 KiB |
| processed-audio | 当前必须为 none。detections 和 transcript 是保留输入类型 |

编译后使用 `wasm-tools component new` 将含有 WIT 元数据的 Core Wasm 包装成组件。完整命令见根目录 [Makefile](../../Makefile) 的 plugin-example 目标。普通插件使用 plugin world，推理插件使用 plugin-ai world。插件不得导入其他接口，包括 WASI。请勿在配置中填写密钥，admin 可以查看配置。

## 运行与存储

- 每个绑定在独立的 NVR 子进程内编译和执行。Tokio 负责控制进程、收发数据与取消任务，FFmpeg 订阅使用独立的阻塞任务。子进程与 NVR 使用同一系统账号，WASM 组件没有宿主文件系统、网络、环境变量和设备句柄。仅安装来源可信的组件。
- 最多安装 32 个绑定，同时启用 4 个。上传上限 8 MiB。每个实例最多一块 32 MiB 线性内存，初始化及每次调用各有 2000 万 fuel 预算。初始化超时 15 秒，单次处理和结束调用超时 500 毫秒。Linux 工作进程的虚拟地址空间上限取启动时已映射大小加 768 MiB 与已有上限的较小值。线性内存限制不等同于进程总内存。
- 插件保存在 SQLite 所在目录下的 `plugins/<SHA-256>.wasm`。同一文件共享存储，删除最后一个绑定时移除文件。绑定和启用状态保存在 SQLite 的 `config/wasm_plugins`，重启后恢复。备份时同时保存数据库与 plugins 目录。插件目录必须在录像清理目录之外。
- 插件失败后保留错误供排查，其他绑定独立运行。服务重启会重新尝试已启用的插件。事件仅在内存中保留，不逐帧入库。
- `signal-level.wasm` 无需模型。`inference.wasm` 通过宿主调用已授权的推理接口，模型由管理员在宿主配置。

## 验证

`make e2e-plugin` 构建示例和 NVR，用临时数据库和本地 FFmpeg 循环流验证无效组件拒绝、浏览器安装、启停、音视频事件、重启恢复与共享文件删除。需安装 FFmpeg、前端依赖、Playwright Chromium，并释放 NVR 默认端口。也可设置 PLAYWRIGHT_EXECUTABLE_PATH 使用已有 Chrome。仅执行示例时可在装有 wasmtime 51.0.0 Python 包的虚拟环境下运行以下命令。

```sh
python3 plugins/media/smoke.py target/plugin-example/signal-level.wasm
```

## 运行时选择

| 候选 | 适用场景与本项目取舍 |
| --- | --- |
| [Wasmtime](https://docs.wasmtime.dev/api/wasmtime/component/index.html) | 首选。Rust 宿主直接按 WIT 生成绑定，音视频、识别结果和错误都可显式定义类型。[Cranelift 支持 AArch64](https://docs.wasmtime.dev/stability-platform-support.html)。需实测板端编译时间、常驻内存和包大小。 |
| [WasmEdge](https://wasmedge.org/docs/embed/rust/intro/) | 可以嵌入 Rust，通过 C API 对接运行库。适合优先使用 Core Wasm 和自定义缓冲区协议的方案。[组件模型进度](https://github.com/WasmEdge/WasmEdge/issues/4236)仍需跟踪，见下方兼容性实测。 |
| [WAMR](https://github.com/wasm-micro-runtime/wasm-micro-runtime) | 对安装体积或内存敏感时再评测。支持解释和 AOT，需要单独评估 C 接口、交叉构建和插件 ABI。 |
| [Wasmi](https://github.com/wasmi-labs/wasmi) | Rust 解释器，支持执行计量。适合低频规则、小型文本处理。像素密集计算需要先测吞吐。 |
| [Extism](https://extism.org/docs/concepts/pdk/) | 多语言插件框架，可作为自建 SDK 的替代方案。适合以字节输入输出为主的插件，需约定媒体数据格式并采用其 PDK。 |

macOS ARM64 兼容性对照中，WasmEdge 0.18.1 可以执行 [Core Wasm 算例](../../plugins/media/rms.wat)。启用实验性组件模型后，早期音频 WIT 组件在校验阶段报 0x126e。此结果只适用于该版本和该组件，不能推断板端性能。

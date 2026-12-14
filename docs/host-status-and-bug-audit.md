# 测试主机运行状况与代码 Bug 审计（2026-12-02）

- **巡检日期**：2026-12-02
- **代码基线**：`70d0461`（`master`）
- **主机运行版本**：`20261124-5c9f33e`（落后 `master` 3 个提交）
- **测试主机**：`192.168.1.13`（RK3588，Linux `5.10.252-nvr-20260930-42f0545`，`aarch64`，8 核，7.5G 内存）

---

## 一、测试主机运行状况

### 1. 系统与磁盘资源
- **运行时长与负载**：连续运行 63 天，平均负载 `1.90 / 2.01 / 1.95`。
- **内存**：总计 7.5G，可用约 3.3G，未开启 Swap。
- **磁盘预警**：
  - 根分区 `/` 已用 **80%**（16G / 20G，剩余 3.9G）。
  - `/mnt/data` 已用 16%（134G / 938G，剩余 757G）。
  - Docker 共 23 个容器（14 个已退出的历史测试容器）及 11 个镜像，可回收约 **2.74 GB**（镜像约 2.27 GB + 容器约 468 MB）。

### 2. 容器与业务状态
- **在线容器**：`lite-nvr` 已连续运行 7 天 21 小时；配套测试容器 `lite-nvr-hdmiout-av`、`lite-nvr-dummy-publisher`、`lite-nvr-dummy-rtsp` 均在线。
- **业务与日志**：自 2026-11-24 14:05 E2E 测试结束后处于空闲待机状态；当前设备列表、混音总线、GB28181 设备均为空。2026-11-25 至今无业务日志，仅有 ZLM 每小时尝试连接 `report.zlmediakit.com:8888` 被拒的 Trace 日志。
- **服务与模型**：HTTP `:18080`、ZLM `:8553`、RTSP `:8556`、RTMP `:8557` 监听正常；LLM（`DeepSeek-R1-Distill-Qwen-1.5B_w8a8_g128_rk3588`）状态 `ready`。

### 3. 进程、内存与异常点
- **`nvr`（PID 1）**：59 线程、145 FD，RSS 约 **1.21 GB**（`RssAnon` 约 1.13 GB，保持稳定；包含已加载的 TTS `vits-melo-tts-zh_en` / ASR 模型）。
- **`nvr --nvr-rkllm-worker`（PID 17）**：4 线程、19 FD，RSS 约 **2.04 GB**（其中 `Pss_Shmem` 约 1.77 GB 为共享/NPU 权重内存）。
- **僵尸进程**：容器内存在 **2 个 `[ffmpeg] <defunct>` 僵尸进程**（持续约 7 天 21 小时）。原因为容器未启用 `--init`（`HostConfig.Init = <nil>`），`nvr` 直接作为 PID 1 运行，未回收孤立子进程。

### 4. 运维建议
1. 清理已退出的历史测试容器与无用镜像，缓解根分区 `/`（80%）空间压力。
2. 重建 `lite-nvr` 容器时加上 `--init` 参数，由 init 进程负责回收孤立子进程。

---

## 二、代码 Bug 审计清单

### 高危

1. **原始视频输入广播队列固定 4096 槽位，慢消费可触发 OOM**（RK3588 已复现）
   - **位置**：`crates/ffmpeg-bus/src/input.rs:34-37`（`const PACKET_CHAN_CAP: usize = 4096;`）
   - **触发条件**：`RAWVIDEO` 输入（如 1080p BGR24 V4L2 采集，约 6 MB/帧）存在慢消费或暂停读取的订阅者，同时输入线程持续向 `tokio::sync::broadcast::channel(4096)` 写入。
   - **现象/影响**：广播环在覆盖第 4097 槽位前最多保留 4096 帧未压缩图像（理论上限约 23.7 GiB；RK3588 实测仅积压 12 帧 RSS 即上涨 71.7 MiB），嵌入式设备上易导致 OOM。
   - **修复方向**：按输入类型/字节预算限制未压缩原始帧的广播深度，或为 `RAWVIDEO` 使用独立的小容量通道。

2. **硬编运行期降级软编（`libx264`）时直接重放未转换的 `DRM_PRIME` / `BGR24` 帧**（RK3588 已复现）
   - **位置**：`crates/ffmpeg-bus/src/encoder.rs:835-841, 914-938`（`Encoder::send_frame`、`Encoder::send_to_inner`）
   - **触发条件**：RKMPP 硬编（`h264_rkmpp`）在运行期对某一帧送编失败（包括 `DRM_PRIME` DMABUF 帧或经 `input_pixel_format` 直通的 `BGR24` 帧）。
   - **现象/影响**：`send_to_inner` 直接克隆未转换的 `retry` 帧，调用 `downgrade_to_software()` 重建期望 `YUV420P` 的 `libx264` 后，绕过 `Encoder::send_frame` 的格式转换/缩放路径直接送入 `self.inner.send_frame(...)`。`DRM_PRIME` 帧会报 `Input picture width (320) is greater than stride (0)` 并丢帧。
   - **修复方向**：保留降级前的原始像素帧或通过 `Encoder::send_frame` 重走软件格式转换/缩放路径后再送入软编。

3. **解码器遇到输入广播丢包（`RecvError::Lagged`）后不等待关键帧也不 flush**（RK3588 已复现）
   - **位置**：`crates/ffmpeg-bus/src/decoder.rs:735-741`（`DecoderTask::start`）
   - **触发条件**：帧间编码视频流（H.264/HEVC）因输入广播积压返回 `Err(RecvError::Lagged(n))`。
   - **现象/影响**：转发任务仅打印警告并继续把后续非关键帧（P/B 帧）送入解码器，未重置 `DemandGate` 等待下一关键帧，也未 flush 解码器，导致直到下一个关键帧前的整段 GOP 花屏/帧内容错乱（RK3588 实测 30 帧 GOP 内出现 15 帧损坏）。
   - **修复方向**：捕获 `RecvError::Lagged` 后 flush 解码器并置位等待关键帧，丢弃直到下一关键帧之前的残缺帧。

4. **ASR tap 自然退出或初始化失败后不注销，永久阻塞重启**
   - **位置**：`nvr/src/asr/api.rs:38-60`、`nvr/src/asr/tap.rs:16-64`、`nvr/src/asr/hub.rs:54-76`
   - **触发条件**：ASR tap 因 `RawFrameCmd::EOF`、`RecvError::Closed`（设备重连/重启/移除）、`AsrEngine::new` 失败或 Tokio current-thread runtime 构建失败而退出。
   - **现象/影响**：`AsrHub::running` 未像 `DetectHub` 那样通过 `TapEpoch` + `unregister_tap` 清理登记，`hub.is_running(&pipe)` 永久为 `true`。后续 `POST /api/asr/{pipe}/start` 会一直返回 `200 "already running"` 而无法重启，必须先显式调用 `/stop`。
   - **修复方向**：为 `AsrHub` 引入带代数（epoch）的注销机制，确保 `run()` 退出及 thread/runtime 启动失败路径均能安全注销自身。

5. **GB28181 TCP 主动拉流连接失败/超时时未发送 SIP `BYE`**
   - **位置**：`nvr/src/gb/bridge.rs:187-206`（`GbBridge::start_pull`）
   - **触发条件**：`Transport::TcpActive` 拉流在 `server.invite_play(...)` 成功后，出现 `session.spec.negotiated_remote` 为 `None` 或 `handle.connect(remote)` 报错/5 秒超时。
   - **现象/影响**：函数通过 `?` 提前返回并直接丢弃 `session: MediaSession`，未调用 `session.stop().await` 发送 SIP `BYE`，导致对端 GB28181 设备持续保持该路会话与推流资源直至自身超时。
   - **修复方向**：在 `negotiated_remote` 校验或 `connect` 失败分支显式调用 `session.stop().await` 关闭 SIP 对话。

---

### 中危

6. **设备状态机缺陷：重连循环遇临时错误直接退出，及非重连设备退出后卡死 `starting`**
   - **位置**：`nvr/src/manager/mod.rs:283-296`、`nvr/src/handler/device.rs:100-101`
   - **触发条件**：`spawn_reconnecting_device` 中 `device_output::outputs(...)` 返回 `Err`（如混音总线尚未就绪）；或非重连设备（`file`、`x11grab`、`lavfi`）的 `Pipe::start` 正常结束/打开失败。
   - **现象/影响**：前者直接 `break` 退出重连循环，`Entry::ReconnectingPipe`（`pipe = None`）留在 `PIPE_MANAGER`；后者 `Entry::Pipe` 也未被移除。`list_devices` 仅凭 `pipes.contains_key(&device.id)` 判定状态，导致设备永久显示 `"starting"`。
   - **修复方向**：`outputs()` 失败改为退避重试；非重连设备退出后移除表项或区分终态与连接中状态。

7. **`AvOutputStream` 在 `into_split()` 之前被 drop 会泄漏 `AVIOContext` 与缓冲区**
   - **位置**：`crates/ffmpeg-bus/src/output.rs:329-337, 498-520, 633-698`
   - **触发条件**：`AvOutputStream::new(format)` 成功分配 `av_malloc` 缓冲与 `avio_alloc_context` 并挂到 `(*output).pb` 后，若 `add_stream()` 失败或对象未调用 `into_split()` 即被 drop。
   - **现象/影响**：目前仅 `AvOutputStreamWriter` 实现了 `Drop` 释放自定义 `AVIOContext` 和最高 256 KiB 的缓冲区，`AvOutputStream` 缺少 `Drop` 实现会导致内存泄漏。
   - **修复方向**：为 `AvOutputStream` 补充 `Drop`（并在 `into_split()` 移交所有权时置空指针）。

8. **M3U8 播放列表在走 `Authorization` 头鉴权时直接回显未校验的 `?token=` 参数**
   - **位置**：`nvr/src/auth/mod.rs:122`、`nvr/src/handler/playback.rs:388-396, 425, 508-512`
   - **触发条件**：请求 `/api/playback/segment-playlist/{id}` 或 `/api/playback/playlist/{device_id}` 时同时携带合法的 `Authorization: Bearer <valid>` 请求头和任意 `?token=<injected>` 查询参数。
   - **现象/影响**：鉴权中间件优先校验 `Bearer` 头并忽略 `?token=`，但 `playback.rs` 的 `uri_suffix()` 直接将未校验的 `query.token` 拼入返回的 M3U8 文本，存在 M3U8 内容/换行指令注入风险。
   - **修复方向**：仅在确实通过 `?token=` 鉴权时回显 token（或从 `Extension<AuthUser>` 获取当前已验证的会话 token），并对拼接值做严格校验/编码。

9. **GB28181 `handle_media_no_reader` 拆流竞态**
   - **位置**：`nvr/src/gb/bridge.rs:249-255`、`nvr/src/zlm/server.rs:143-152`
   - **触发条件**：ZLM 触发 `on_media_no_reader` 后异步调度 `bridge.handle_media_no_reader(&stream)`，在任务获取 `self.operations.lock(stream_id)` 之前有新观众连接或已重建拉流。
   - **现象/影响**：拿到锁后未复查 ZLM 当前真实读者数就直接执行 `self.teardown(stream_id)`，会误杀新观众的直播流。
   - **修复方向**：在持有 `stream_id` 操作锁后，向 ZLM 查询当前流是否仍为 0 读者再决定是否 `teardown`。

10. **视频缩放每帧重新分配目标 `AVFrame` 缓冲**（RK3588 基准已验证）
    - **位置**：`crates/ffmpeg-bus/src/encoder.rs:866-867`
    - **触发条件**：转码输入与编码器输出分辨率或像素格式不一致时逐帧执行 `send_frame`。
    - **现象/影响**：每帧执行 `Video::empty()` 新分配像素缓冲而非复用持久化缓冲，RK3588 基准测试显示中位线程 CPU 耗时多出约 14%。
    - **修复方向**：在 `Encoder` 上缓存并复用可写的缩放目标 `AVFrame`。

11. **`AsrModels::load` 在 Tokio 异步工作线程同步加载 ONNX 模型**
    - **位置**：`nvr/src/asr/hub.rs:43-51`
    - **触发条件**：首次调用 `AsrHub::models()`（经由 `/api/asr/{pipe}/start` 或 `/chat` WebSocket）。
    - **现象/影响**：在 Tokio 异步工作线程上直接执行同步磁盘 I/O 与 ONNX Runtime 会话初始化，阻塞同线程的其他异步任务。
    - **修复方向**：参照 `DetectHub::detectors` / `chat::tts::get`，放入 `spawn_blocking` 执行。

---

### 低危

12. **`RawVideoFrame::pts_ms` 少乘 1000 且存在除零风险**
    - **位置**：`crates/ffmpeg-bus/src/frame.rs:266-273`
    - **触发条件**：调用 `RawVideoFrame::pts_ms(time_base)`。
    - **现象/影响**：计算为 `pts_u * num / den`（实际返回的是秒而非毫秒，与第 331 行 `VideoFrame::pts_ms` 不一致），且 `den == 0` 时直接 panic。
    - **修复方向**：改用 `pts_u.saturating_mul(num).saturating_mul(1000) / den` 并对 `den == 0` 保护返回 `None` 或 `0`。

13. **编码包 duration 忽略 `Settings::fps` 覆盖值**
    - **位置**：`crates/ffmpeg-bus/src/encoder.rs:1054-1059`
    - **触发条件**：视频转码显式设置了 `fps` 覆盖（如 60fps 降至 15fps）。
    - **现象/影响**：`receive_packet_from_inner` 仍按源流 `self.stream.rate()` 计算包时长，给 15fps 包打上 1/60s 时长。
    - **修复方向**：优先使用 `self.video_fps` 计算输出包 duration。

14. **V4L2 DMABUF 初始化中途失败泄漏已 `mmap` 的缓冲区**
    - **位置**：`crates/ffmpeg-bus/src/v4l2_dmabuf.rs:324-362`
    - **触发条件**：`DmabufCapture::open` 在 `index > 0` 处的 `QUERYBUF`、`mmap` 或 `EXPBUF` 失败。
    - **现象/影响**：`Buffer` 未实现 `Drop`（仅 `Device::drop` 调用 `munmap`），提前返回时前面 `0..index` 个已映射缓冲区不会被解除映射。
    - **修复方向**：为 `Buffer` 实现 `Drop` 或在错误路径统一清理已映射区间。

15. **直通输出 `create_demuxed_output_stream` 缺少 `Lagged` 后的关键帧重同步**
    - **位置**：`crates/ffmpeg-bus/src/bus.rs:1488-1491`
    - **触发条件**：直通输出消费慢导致 `input_receiver.recv()` 返回 `RecvError::Lagged(n)`。
    - **现象/影响**：未像 `run_mux_stream_writer` / `spawn_multi_stream_mux` 那样套用 `KeyframeGate`，会把残缺的 P/B 帧直接推给 ZLM 直至下一个关键帧。
    - **修复方向**：发生 `Lagged` 后置位等待关键帧，过滤到下一关键帧前的非关键帧包。

16. **检测 tap 取消时，若 ONNX 推理正在执行，结束后仍会写回过期 `FrameResult`**
    - **位置**：`nvr/src/detect/tap.rs:130-142`
    - **触发条件**：`fanout(...).await` 正在执行推理期间触发 `cancel`。
    - **现象/影响**：`fanout` 未与 `cancel.cancelled()` 做 `select!`，推理结束后仍向 `hub.store(&pipe, ...)` 写入过期结果。
    - **修复方向**：写入前检查 `cancel.is_cancelled()`，或用 `tokio::select!` 竞争取消信号。

---

## 三、建议修复优先级

- **第一批（媒体引擎核心稳定性）**：`#1` 原始帧广播队列防 OOM、`#2` 硬编降级软编 `DRM_PRIME`/`BGR24` 重放、`#3` 解码器 `Lagged` 后关键帧重同步、`#10` 缩放目标帧缓冲复用（4 项均已在 RK3588 实测复现）。
- **第二批（业务生命周期、协议与安全）**：`#4` ASR tap 自动注销、`#5` GB28181 TCP 主动拉流补发 `BYE`、`#6` 设备重连/状态机卡死、`#8` M3U8 `?token=` 校验回显、`#9` GB28181 `no_reader` 复查读者数。
- **第三批（资源泄漏与细节加固）**：`#7` `AvOutputStream` `Drop`、`#11` `AsrModels::load` 异步卸载，以及 `#12`–`#16` 低危项。

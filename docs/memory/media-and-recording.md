# 媒体管线与录像踩坑

> 外部黑盒（RK3588/RKMPP/V4L2/ALSA、FFmpeg、ZLMediaKit、浏览器）怪癖与未修复雷区；设计见 `design-media-pipe.md`、`design-recorder.md`。

- 2026-10-12：FFmpeg 8.0.1 对 RTSP 用 `-t 10` 采样少帧 → FFmpeg 自动调整输入起始时间导致窗口计入偏移 → 采样加 `-copyts` 再 `setpts=PTS-STARTPTS` 归零。
- 2026-10-10：Linux Chromium 154 原生 HLS 播放中途卡死 → `canPlayType('application/vnd.apple.mpegurl')` 返回 `maybe`，但多段原生回放会停在 667s → 回放优先 hls.js，仅 MSE 不支持时回退原生 HLS。
- 2026-07-15：stream-copy 开段报 `encoder not found for codec_id` → `AvOutput::add_stream` 仍用 `encoder::find(codec_id)` 建输出流 → 冷门编码须先确认 FFmpeg 构建已注册对应编码器。
- 2026-07-15：`nvr-recorder` 设有限 `max_retries` 后长跑不再重连 → `attempt` 全生命周期只增不减、成功不归零（已知行为，表示累计失败上限而非连续失败上限，`crates/nvr-recorder/src/recorder.rs:100,119`）。
- 2026-10-03：FFmpeg planar 音频帧测试不能用 `data_mut(i).fill(0)` 清零 → `Audio::new` 不初始化内存且 FFmpeg 仅设 `linesize[0]`，第 2+ 声道残留随机 float（NaN）会让 AAC 编码器偶发 EINVAL 或卡慢 → 统一用 `av_samples_set_silence`（见 `encoder_test::fill_silence`）。
- 2026-10-13：cross 打包路径与 Apple Silicon 镜像坑 → 含工作区外 git 依赖时 cross 0.2.5 挂宿主机原路径而非 `/project`，需显式挂载固定路径；Apple Silicon 上官方 cross aarch64 镜像实为 amd64，用 `CROSS_TARGET_*_IMAGE` 覆盖时必须同步设 `IMAGE_TOOLCHAIN`（见 `scripts/package-linux.sh`）。
- 2026-10-13：RK3588 Docker 下 HEVC 硬编报 `Failed to init MPP context: -1` 或无 ALSA → Docker 默认 `maskedPaths` 屏蔽 `/sys/firmware` 与 `/proc/asound` → 容器须只读挂载设备树与 `/proc/asound`、挂载 `/dev/snd` 并加 `--security-opt systempaths=unconfined`（见 `docs/rockchip.md`）。
- 2026-10-10：RK3588 RKMPP 对非 4:2:0 源（MJPEG 4:2:2、HEVC 4:4:4）能打开收包但静默 0 帧 0 报错 → 两层报错回退均不触发，因此非 4:2:0 源不走 RKMPP（`hw::rkmpp_decodes`）；验证硬解必须数输出帧数，不能只看返回码。
- 2026-10-10：RK3588 `x11grab` 缺 `libxcb` 整进程崩溃 + Buildroot BusyBox `tar` 不支持 `-z` → RK FFmpeg 通过 `dlopen`（implib-gen）加载 `libxcb.so.1`，不在 ELF `DT_NEEDED` 中，`scripts/bundle-linux-runtime.sh` 不会自动打进包，缺库会触发断言退出；Buildroot 解包须用 `gzip -dc pkg.tar.gz | tar -x`。
- 2026-10-10：`npm ci` 报 `EALLOWSCRIPTS` → npm 11.19 处理锁文件里的 `git+ssh` 依赖（`webworkify-webpack`）时会把用户级 npmrc 的 `allow-scripts` 带进子安装报错 → 构建机用户级 npmrc 勿设 `allow-scripts`，且需能 SSH 访问 GitHub。
- 2026-10-14：RK3588 `rk_hdmirx`（`/dev/video11`）`DQBUF` 报 `EINVAL` 与 NV24 协商限制 → `get_timing=false`（信号失锁）时驱动直接拒收，先查 `VIDIOC_QUERY_DV_TIMINGS` 勿误判多平面；枚举格式不等于当前信号可切换格式，NV24 需 EDID CTA-861 声明 YCbCr444。
- 2026-10-11：RK3588 MIPI（LT6911C）与 DRM HDMI-OUT 怪癖 → MIPI 默认 YU12 缓冲大小不匹配需用 NV12，`G_PARM` 不支持时 RK FFmpeg 会推断异常帧率；DRM 仅读 sysfs `modes`/`edid` 可能为空，需 `get_connector(..., true)` 强制探测并在重开前等 HPD 恢复。
- 2026-10-15：RK3588 硬转码内存峰值与 V4L2 固有拷贝（未解决）→ 编码器前队列默认压到 8 帧（`FFMPEG_BUS_ENCODER_QUEUE_FRAMES`）防止 1080p 突发撑爆 RSS；FFmpeg `v4l2.c` 在 `rk_hdmirx` 上每帧仍拷贝 DMA 缓冲（约 0.61 核），`MALLOC_MMAP_THRESHOLD_` 调大无效，根解需 V4L2 DMABUF 直通 RKMPP。
- 2026-10-15：板端多线程 `nvr` 禁止用 `gdb -p` / `strace -f -p` 排查 → 49–82 线程时 ptrace 附加/分离会无日志带走进程 → 线上性能/卡顿只用 `perf` 或 `/proc/<pid>/task/*/stat`。
- 2026-10-26：RK3588 HDMI-in 信号与音频热插拔怪癖 → `V4L2_EVENT_SOURCE_CHANGE` 断信号不触发且 `rkcif` 返回 `ENOTTY`，需靠无帧 Stall 触发重开；ALSA 先打开后才来音时 `hw_ptr` 停在 0 同样需靠 Stall（30s）重开（板端 ALSA 热来音待验收）。
- 2026-10-26：替换 `zlm/` 后裸跑 `cargo test` 仍加载旧 `libmk_api.so` → `rszlm-sys` 不感知库文件内容变更，仅 `make` 入口走 `zlm-sync` → 裸跑 cargo/CI 换库后须先 `cargo clean -p rszlm-sys` 并用 `LD_DEBUG=files` 核对实际加载路径。
- 2026-10-26：混音 API `POST /api/audiomixer/bus/stop` 会持久化 `enabled=false`，重启不恢复；`bus/start` 需完整 `id`/`profile`/`inputs` → 真机测试停总线后必须带原完整参数恢复。
- 2026-11-25：RK3588 硬编故障降级软编丢帧（待修复）→ `h264_rkmpp` 送帧失败降级 `libx264` 时传入 DRM_PRIME 帧报 `stride (0)` 导致该帧丢失，修复须从原始像素重走软编格式转换；另记录输入广播 4096 槽位大帧积压基线与缩放帧复用约降 14% CPU。

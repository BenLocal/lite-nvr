use super::{Binding, Manager, Status, digest, worker::Worker};
use crate::{
    auth::AuthUser,
    db::app_db_conn,
    handler::{ApiJsonResult, ok_json},
};
use anyhow::{Result, ensure};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use nvr_plugin::{Input, MAX_WASM};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use tokio::fs;

pub fn router(manager: Arc<Manager>) -> Router {
    Router::new()
        .route("/list", get(list))
        .route("/bundled", get(bundled))
        .route(
            "/install",
            post(install).layer(DefaultBodyLimit::max(12 << 20)),
        )
        .route("/{id}/enable", post(enable))
        .route("/{id}/remove", post(remove))
        .route_layer(middleware::from_fn(admin))
        .with_state(manager)
}

async fn admin(
    Extension(user): Extension<AuthUser>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if user.username != "admin" {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(next.run(request).await)
}

#[derive(Serialize)]
struct Item {
    #[serde(flatten)]
    binding: Binding,
    status: Option<Status>,
}

async fn list(State(manager): State<Arc<Manager>>) -> ApiJsonResult<Vec<Item>> {
    let registry = manager.registry.lock().await;
    if registry.load_failed {
        return Err(anyhow::anyhow!("插件配置读取失败").into());
    }
    Ok(ok_json(
        registry
            .bindings
            .iter()
            .map(|binding| Item {
                binding: binding.clone(),
                status: registry
                    .tasks
                    .get(&binding.id)
                    .map(|task| task.status.borrow().clone()),
            })
            .collect(),
    ))
}

fn bundle_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NVR_PLUGIN_DIR").filter(|v| !v.is_empty()) {
        return Some(dir.into());
    }
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    Some(bin.parent()?.join("plugins"))
}

async fn catalogue() -> Result<Vec<(String, PathBuf)>> {
    let Some(dir) = bundle_dir() else {
        return Ok(Vec::new());
    };
    let mut entries = match fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.ends_with(".wasm") && !name.starts_with('.') && entry.file_type().await?.is_file() {
            files.push((name, entry.path()));
        }
    }
    files.sort_unstable();
    Ok(files)
}

async fn bundled() -> ApiJsonResult<Vec<String>> {
    Ok(ok_json(
        catalogue()
            .await?
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
    ))
}

#[derive(Deserialize)]
struct Upload {
    name: String,
    device: String,
    input: Input,
    settings: serde_json::Value,
    wasm: Option<String>,
    bundled: Option<String>,
    #[serde(default)]
    permissions: super::inference::Permissions,
}

async fn validate(req: &Upload) -> Result<Vec<u8>> {
    ensure!(
        !req.name.trim().is_empty() && req.name.len() <= 128,
        "请输入插件名称（最多 128 字节）"
    );
    ensure!(
        req.settings.is_object() && req.settings.to_string().len() <= 8192,
        "配置必须是 8 KiB 以内的 JSON 对象"
    );
    ensure!(
        nvr_db::device::get(&req.device, &app_db_conn()?)
            .await?
            .is_some(),
        "设备不存在"
    );
    ensure!(
        !req.permissions.rknn || matches!(req.input, Input::Video),
        "RKNN 分类需要图像输入"
    );
    let bytes = match (&req.wasm, &req.bundled) {
        (Some(wasm), None) => STANDARD.decode(wasm)?,
        (None, Some(name)) => {
            let (_, path) = catalogue()
                .await?
                .into_iter()
                .find(|(n, _)| n == name)
                .ok_or_else(|| anyhow::anyhow!("随包插件不存在"))?;
            ensure!(
                fs::metadata(&path).await?.len() <= MAX_WASM as u64,
                "插件超过 8 MiB"
            );
            fs::read(path).await?
        }
        _ => anyhow::bail!("请选择一个随包插件或上传一个组件"),
    };
    ensure!(bytes.len() <= MAX_WASM, "插件超过 8 MiB");
    Ok(bytes)
}

async fn install(
    State(manager): State<Arc<Manager>>,
    Json(req): Json<Upload>,
) -> ApiJsonResult<Vec<nvr_plugin::Event>> {
    let _upload = manager
        .upload
        .try_lock()
        .map_err(|_| anyhow::anyhow!("已有插件正在校验"))?;
    let bytes = validate(&req).await?;
    let mut worker = Worker::start(&bytes, req.input, &req.settings).await?;
    let (sample, request) = worker.process(&vec![0; req.input.size()], true).await?;
    if let Some(request) = request {
        worker
            .complete(nvr_plugin::Completion {
                id: request.id,
                status: "preview".into(),
                body: serde_json::Value::Null,
            })
            .await?;
    }
    worker.finish().await?;
    let binding = Binding {
        id: uuid::Uuid::new_v4().to_string(),
        name: req.name.trim().into(),
        digest: digest(&bytes),
        device: req.device,
        input: req.input,
        settings: req.settings,
        permissions: req.permissions,
        enabled: false,
    };
    let mut registry = manager.registry.lock().await;
    if registry.bindings.len() >= 32 {
        return Err(anyhow::anyhow!("最多安装 32 个插件").into());
    }
    let path = manager.component_path(&binding.digest).await?;
    let temp = manager.dir.join(format!("{}.tmp", binding.id));
    let shared = registry.bindings.iter().any(|b| b.digest == binding.digest);
    fs::write(&temp, &bytes).await?;
    fs::rename(&temp, &path).await?;
    let mut next = registry.bindings.clone();
    next.push(binding);
    if let Err(error) = registry.save(next).await {
        if !shared {
            let _ = fs::remove_file(path).await;
        }
        return Err(error.into());
    }
    Ok(ok_json(sample))
}

#[derive(Deserialize)]
struct Enable {
    enabled: bool,
}

async fn enable(
    State(manager): State<Arc<Manager>>,
    Path(id): Path<String>,
    Json(req): Json<Enable>,
) -> ApiJsonResult<()> {
    let mut registry = manager.registry.lock().await;
    let mut next = registry.bindings.clone();
    let b = next
        .iter_mut()
        .find(|b| b.id == id)
        .ok_or_else(|| anyhow::anyhow!("插件不存在"))?;
    b.enabled = req.enabled;
    let binding = b.clone();
    registry.save(next).await?;
    registry.stop(&id, &manager.models).await;
    if binding.enabled {
        manager.start(&mut registry, binding);
    }
    Ok(ok_json(()))
}

async fn remove(State(manager): State<Arc<Manager>>, Path(id): Path<String>) -> ApiJsonResult<()> {
    let mut registry = manager.registry.lock().await;
    let mut next = registry.bindings.clone();
    let index = next
        .iter()
        .position(|b| b.id == id)
        .ok_or_else(|| anyhow::anyhow!("插件不存在"))?;
    let removed = next.remove(index);
    registry.save(next).await?;
    registry.stop(&id, &manager.models).await;
    if !registry.bindings.iter().any(|b| b.digest == removed.digest) {
        let path = manager.component_path(&removed.digest).await?;
        if let Err(e) = fs::remove_file(path).await {
            log::warn!("plugin cleanup: {e}");
        }
    }
    Ok(ok_json(()))
}

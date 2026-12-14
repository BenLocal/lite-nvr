//! A guest can request inference on its current sample, never a model path or another device.
use ffmpeg_bus::frame::RawVideoFrame;
use nvr_plugin::{Action, Completion, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::Mutex,
    task::JoinSet,
    time::{Instant, timeout},
};

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Permissions {
    pub rknn: bool,
    pub rkllm: bool,
}

#[derive(Default)]
pub(super) struct Models {
    classifier: Mutex<Option<nvr_rknn::Classifier>>,
    generator: Mutex<()>,
}

type Outcome = Result<Value, &'static str>;

impl Models {
    pub async fn shutdown(&self) {
        self.classifier.lock().await.take();
    }

    async fn classify(&self, frame: RawVideoFrame) -> Outcome {
        if std::env::var_os("NVR_RKNN_MODEL").is_none_or(|v| v.is_empty()) {
            return Err("unavailable");
        }
        let mut slot = self.classifier.try_lock().map_err(|_| "busy")?;
        // A cancelled or failed exchange must drop the worker, not leave an
        // unmatched response on the socket for another camera.
        let result: anyhow::Result<_> = async {
            let mut model = match slot.take() {
                Some(model) => model,
                None => nvr_rknn::Classifier::start().await?,
            };
            let (w, h) = model.dimensions();
            let (rgb, _, _) = crate::detect::convert::scaled_rgb(&frame, w, h)?;
            drop(frame);
            let prediction = model.predict(&rgb).await?;
            *slot = Some(model);
            Ok(json!(prediction))
        }
        .await;
        result.map_err(|e| {
            log::warn!("RKNN classification: {e}");
            "failed"
        })
    }

    async fn infer(&self, action: Action, frame: Option<RawVideoFrame>) -> Outcome {
        match action {
            Action::Classify => self.classify(frame.ok_or("invalid")?).await,
            Action::Chat(prompt) => {
                let _guard = self.generator.try_lock().map_err(|_| "busy")?;
                chat(prompt).await
            }
        }
    }
}

#[cfg(not(feature = "rockchip"))]
async fn chat(_: String) -> Outcome {
    Err("unavailable")
}

#[cfg(feature = "rockchip")]
async fn chat(prompt: String) -> Outcome {
    use crate::llm::{self, Llm};
    use futures::StreamExt;
    use nvr_rkllm::{ChatRequest, Delta, GenerateError, Message};
    let Llm::Enabled { engine, .. } = llm::get() else {
        return Err("unavailable");
    };
    let mut stream = engine
        .generate(ChatRequest {
            messages: vec![Message::user(prompt)],
            max_tokens: Some(128),
            enable_thinking: false,
            ..Default::default()
        })
        .map_err(|err| match err {
            GenerateError::Busy => "busy",
            GenerateError::NotReady(_) => "unavailable",
        })?;
    let mut text = String::new();
    while let Some(delta) = stream.next().await {
        match delta {
            Delta::Content(chunk) if text.len() + chunk.len() <= 4096 => text.push_str(&chunk),
            Delta::Reasoning(_) => {}
            Delta::Done { .. } => return Ok(json!({"text":text})),
            Delta::Error(_) | Delta::Content(_) => return Err("failed"),
        }
    }
    Err("failed")
}

pub(super) struct Session {
    models: Arc<Models>,
    permissions: Permissions,
    next_chat: Instant,
    pub jobs: JoinSet<Completion>,
}

impl Session {
    pub fn new(models: Arc<Models>, permissions: Permissions) -> Self {
        Self {
            models,
            permissions,
            next_chat: Instant::now(),
            jobs: JoinSet::new(),
        }
    }

    // A rejected request receives a callback immediately. At most one real
    // job runs per binding; dropping the session aborts its generation.
    pub fn submit(&mut self, req: Request, frame: Option<&RawVideoFrame>) -> Option<Completion> {
        let id = req.id;
        let reject = |status: &str| {
            Some(Completion {
                id,
                status: status.into(),
                body: Value::Null,
            })
        };
        let (frame, limit) = match &req.action {
            Action::Classify if !self.permissions.rknn => return reject("denied"),
            Action::Chat(_) if !self.permissions.rkllm => return reject("denied"),
            _ if !self.jobs.is_empty() => return reject("busy"),
            Action::Classify if frame.is_none() => return reject("invalid"),
            Action::Classify => (frame.cloned(), 10),
            Action::Chat(prompt) => {
                if prompt.trim().is_empty() || prompt.len() > 1024 {
                    return reject("invalid");
                }
                if Instant::now() < self.next_chat {
                    return reject("busy");
                }
                self.next_chat = Instant::now() + Duration::from_secs(10);
                (None, 60)
            }
        };
        let models = self.models.clone();
        self.jobs.spawn(async move {
            let result = timeout(Duration::from_secs(limit), models.infer(req.action, frame))
                .await
                .unwrap_or(Err("timeout"));
            let (status, body) = match result {
                Ok(body) => ("ok", body),
                Err(status) => (status, Value::Null),
            };
            Completion {
                id,
                status: status.into(),
                body,
            }
        });
        None
    }
}

#[cfg(test)]
#[path = "inference_test.rs"]
mod inference_test;

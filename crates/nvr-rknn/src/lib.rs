//! Single-model classifier with an isolated worker and private Unix socket.
mod model;

use anyhow::{Result, ensure};
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::Stdio,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
};

const WORKER: &str = "--nvr-rknn-worker";
#[derive(Debug, serde::Serialize)]
pub struct Prediction {
    pub index: u32,
    pub score: f32,
}

fn serve() -> Result<()> {
    let fd = std::os::fd::AsFd::as_fd(&std::io::stdin()).try_clone_to_owned()?;
    let mut socket = UnixStream::from(fd);
    let path =
        std::env::var_os("NVR_RKNN_MODEL").ok_or_else(|| anyhow::anyhow!("missing model"))?;
    let model = model::Model::load(Path::new(&path))?;
    socket.write_all(&model.width.to_be_bytes())?;
    socket.write_all(&model.height.to_be_bytes())?;
    let mut rgb = vec![0; (model.width * model.height * 3) as usize];
    loop {
        match socket.read_exact(&mut rgb) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        let result = model.classify(&mut rgb)?;
        socket.write_all(&result.index.to_be_bytes())?;
        socket.write_all(&result.score.to_be_bytes())?;
    }
}

pub fn run_worker_if_requested() {
    if std::env::args_os().nth(1).as_deref() == Some(WORKER.as_ref()) {
        if let Err(e) = serve() {
            eprintln!("RKNN: {e:#}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
}

pub struct Classifier {
    _child: Child,
    socket: tokio::net::UnixStream,
    width: u32,
    height: u32,
}

impl Classifier {
    pub async fn start() -> Result<Self> {
        let (parent, child) = UnixStream::pair()?;
        parent.set_nonblocking(true)?;
        let mut socket = tokio::net::UnixStream::from_std(parent)?;
        let process = Command::new(std::env::current_exe()?)
            .arg(WORKER)
            .stdin(Stdio::from(OwnedFd::from(child)))
            .kill_on_drop(true)
            .spawn()?;
        let width = socket.read_u32().await?;
        let height = socket.read_u32().await?;
        ensure!(
            (1..=2048).contains(&width) && (1..=2048).contains(&height),
            "Invalid model dimensions"
        );
        Ok(Self {
            _child: process,
            socket,
            width,
            height,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub async fn predict(&mut self, rgb: &[u8]) -> Result<Prediction> {
        ensure!(
            rgb.len() == (self.width * self.height * 3) as usize,
            "Invalid RGB frame"
        );
        self.socket.write_all(rgb).await?;
        Ok(Prediction {
            index: self.socket.read_u32().await?,
            score: self.socket.read_f32().await?,
        })
    }
}

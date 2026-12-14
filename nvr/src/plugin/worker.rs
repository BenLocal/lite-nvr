//! One isolated Wasmtime instance per binding. Frames are length-delimited raw bytes.
use anyhow::{Result, ensure};
use nvr_plugin::{Completion, Event, Input, MAX_REPLY, MAX_WASM, Processor, Request};
use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

const ARG: &str = "--nvr-plugin-worker";
type Reply = Result<(Vec<Event>, Option<Request>), String>;

fn read_packet(reader: &mut impl Read, max: usize) -> Result<Vec<u8>> {
    let mut size = [0; 4];
    reader.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    ensure!(len <= max, "packet too large");
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn send(reply: Reply) -> Result<()> {
    let bytes = serde_json::to_vec(&reply)?;
    ensure!(bytes.len() <= MAX_REPLY, "reply too large");
    let mut out = std::io::stdout().lock();
    out.write_all(&(bytes.len() as u32).to_be_bytes())?;
    out.write_all(&bytes)?;
    Ok(out.flush()?)
}

fn serve() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let old = getrlimit(Resource::As);
        // RK3588's native libraries can map more than 1 GiB before main.
        // Bound additional address space without relaxing a stricter parent limit.
        let status = std::fs::read_to_string("/proc/self/status")?;
        let kib: u64 = status
            .lines()
            .find_map(|line| line.strip_prefix("VmSize:"))
            .and_then(|line| line.split_whitespace().next())
            .ok_or_else(|| anyhow::anyhow!("missing VmSize"))?
            .parse()?;
        let budget = kib.saturating_mul(1024).saturating_add(768 << 20);
        let limit = Some(old.current.unwrap_or(u64::MAX).min(budget));
        setrlimit(
            Resource::As,
            Rlimit {
                current: limit,
                maximum: limit,
            },
        )?;
    }
    let mut reader = std::io::stdin().lock();
    let (kind, settings): (Input, String) =
        serde_json::from_slice(&read_packet(&mut reader, 65536)?)?;
    let mut processor = Processor::new(&read_packet(&mut reader, MAX_WASM)?, &settings)?;
    send(Ok((vec![], None)))?;
    let mut sequence = 0;
    loop {
        let packet = read_packet(&mut reader, (kind.size() + 1).max(MAX_REPLY))?;
        let Some((&gap, data)) = packet.split_first() else {
            return send(Ok((processor.flush()?, None)));
        };
        if gap == 2 {
            let events = processor.complete(serde_json::from_slice(data)?)?;
            send(Ok((events, None)))?;
            continue;
        }
        let time = chrono::Utc::now().timestamp_millis() as u64;
        let events = processor.process(kind, data.to_vec(), sequence, time, gap != 0)?;
        sequence += 1;
        send(Ok((events, processor.take_request()?)))?;
    }
}

pub fn run_if_requested() {
    if std::env::args_os().nth(1).as_deref() == Some(ARG.as_ref()) {
        if let Err(error) = serve() {
            let _ = send(Err(format!("{error:#}").chars().take(512).collect()));
            std::process::exit(1);
        }
        std::process::exit(0);
    }
}

pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
}

impl Worker {
    pub async fn start(bytes: &[u8], kind: Input, settings: &serde_json::Value) -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg(ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut worker = Self {
            input: child.stdin.take().expect("piped stdin"),
            output: child.stdout.take().expect("piped stdout"),
            child,
        };
        timeout(Duration::from_secs(15), async {
            worker
                .write(&serde_json::to_vec(&(kind, settings.to_string()))?)
                .await?;
            worker.write(bytes).await?;
            worker.read().await
        })
        .await??;
        Ok(worker)
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.input.write_u32(bytes.len() as u32).await?;
        self.input.write_all(bytes).await?;
        Ok(())
    }

    async fn read(&mut self) -> Result<(Vec<Event>, Option<Request>)> {
        let size = self.output.read_u32().await? as usize;
        ensure!(size <= MAX_REPLY, "插件输出过大");
        let mut bytes = vec![0; size];
        self.output.read_exact(&mut bytes).await?;
        serde_json::from_slice::<Reply>(&bytes)?.map_err(anyhow::Error::msg)
    }

    pub async fn process(
        &mut self,
        bytes: &[u8],
        gap: bool,
    ) -> Result<(Vec<Event>, Option<Request>)> {
        timeout(Duration::from_millis(500), async {
            self.input.write_u32((bytes.len() + 1) as u32).await?;
            self.input.write_u8(gap.into()).await?;
            self.input.write_all(bytes).await?;
            self.read().await
        })
        .await?
    }

    pub async fn complete(&mut self, result: Completion) -> Result<Vec<Event>> {
        timeout(Duration::from_millis(500), async {
            let mut data = vec![2];
            serde_json::to_writer(&mut data, &result)?;
            ensure!(data.len() <= MAX_REPLY, "模型结果超限");
            self.write(&data).await?;
            Ok(self.read().await?.0)
        })
        .await?
    }

    pub async fn finish(mut self) -> Result<Vec<Event>> {
        timeout(Duration::from_millis(500), async {
            self.write(&[]).await?;
            let events = self.read().await?.0;
            self.child.wait().await?;
            Ok(events)
        })
        .await?
    }
}

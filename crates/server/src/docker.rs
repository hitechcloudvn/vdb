//! Lớp mỏng trên Docker Engine API. Mỗi node trong đội máy là một Docker Engine.
use crate::{config::Config, models::Node};
use anyhow::{Context, Result, anyhow, bail};
use bollard::{
    ClientVersion, Docker,
    container::LogOutput,
    errors::Error as DockerError,
    exec::{CreateExecOptions, StartExecOptions, StartExecResults},
    models::{ContainerCreateBody, HostConfig, HostConfigLogConfig, NetworkCreateRequest, PortBinding, ResourcesUlimits, RestartPolicy, RestartPolicyNameEnum, VolumeCreateRequest},
    query_parameters as q,
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use std::{collections::HashMap, path::Path, time::Duration};
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub const NETWORK: &str = "vdb";

/// Bản cũ nhất mà Docker 25 tới nay đều nhận; dùng bản mặc định của thư viện sẽ đòi Docker mới nhất.
const API: &ClientVersion = &ClientVersion { major_version: 1, minor_version: 44 };

#[derive(Clone)]
pub struct Host {
    docker: Docker,
    pub address: String,
    volume_quota: bool,
    nofile: i64,
}

pub struct FileSpec {
    pub path: String,
    pub content: String,
    pub mode: u32,
    pub uid: u64,
}

pub struct ContainerSpec {
    pub image: String,
    pub entrypoint: Option<Vec<String>>,
    pub cmd: Vec<String>,
    pub env: Vec<String>,
    pub files: Vec<FileSpec>,
    /// `None`: engine không lưu gì xuống đĩa.
    pub data_path: Option<&'static str>,
    /// (cổng trong container, cổng trên node)
    pub ports: Vec<(u16, u16)>,
    pub vcpu: i32,
    pub ram_mb: i32,
    pub storage_gb: i32,
}

pub struct Stats {
    pub cpu_percent: f32,
    pub mem_bytes: i64,
    pub net_rx: i64,
    pub net_tx: i64,
}

fn is_status(e: &DockerError, code: u16) -> bool {
    matches!(e, DockerError::DockerResponseServerError { status_code, .. } if *status_code == code)
}

fn tar_header(path: &str, size: u64, mode: u32, uid: u64) -> Result<tar::Header> {
    let mut h = tar::Header::new_gnu();
    h.set_path(path.trim_start_matches('/'))?;
    h.set_size(size);
    h.set_mode(mode);
    h.set_uid(uid);
    h.set_gid(uid);
    h.set_mtime(chrono::Utc::now().timestamp() as u64);
    h.set_cksum();
    Ok(h)
}

fn archive(files: &[FileSpec]) -> Result<Bytes> {
    let mut b = tar::Builder::new(Vec::new());
    for f in files {
        b.append(&tar_header(&f.path, f.content.len() as u64, f.mode, f.uid)?, f.content.as_bytes())?;
    }
    Ok(b.into_inner()?.into())
}

impl Host {
    pub fn connect(node: &Node, cfg: &Config) -> Result<Self> {
        let docker = if let Some(sock) = node.endpoint.strip_prefix("unix://") {
            Docker::connect_with_unix(sock, 600, API)?
        } else if node.endpoint.starts_with("tcp://") {
            // Docker API qua mạng tương đương quyền root, nên luôn bắt buộc mTLS.
            let d = Path::new(&cfg.node_certs_dir).join(&node.name);
            Docker::connect_with_ssl(&node.endpoint, &d.join("key.pem"), &d.join("cert.pem"), &d.join("ca.pem"), 600, API)
                .with_context(|| format!("đọc chứng thư node tại {}", d.display()))?
        } else {
            bail!("endpoint node phải là unix:// hoặc tcp://");
        };
        Ok(Self { docker, address: node.address.clone(), volume_quota: node.volume_quota, nofile: cfg.nofile })
    }

    pub async fn ping(&self) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(10), self.docker.ping()).await.context("node không trả lời")??;
        Ok(())
    }

    async fn ensure_network(&self) -> Result<()> {
        if self.docker.inspect_network(NETWORK, None).await.is_ok() {
            return Ok(());
        }
        let r = self.docker.create_network(NetworkCreateRequest {
            name: NETWORK.into(),
            driver: Some("bridge".into()),
            // Container của các khách khác nhau không nói chuyện trực tiếp với nhau.
            options: Some(HashMap::from([("com.docker.network.bridge.enable_icc".into(), "false".into())])),
            ..Default::default()
        }).await;
        match r {
            Err(e) if !is_status(&e, 409) => Err(e.into()),
            _ => Ok(()),
        }
    }

    async fn ensure_image(&self, image: &str) -> Result<()> {
        if self.docker.inspect_image(image, None::<q::InspectImageOptions>).await.is_ok() {
            return Ok(());
        }
        let opts = q::CreateImageOptionsBuilder::default().from_image(image).build();
        self.docker.create_image(Some(opts), None, None).try_collect::<Vec<_>>().await
            .with_context(|| format!("kéo image {image}"))?;
        Ok(())
    }

    /// Tạo lại container theo đặc tả, giữ nguyên volume dữ liệu.
    pub async fn recreate(&self, name: &str, spec: &ContainerSpec) -> Result<()> {
        self.ensure_network().await?;
        self.ensure_image(&spec.image).await?;
        self.remove(name).await?;
        let mut binds = vec![];
        if let Some(path) = spec.data_path {
            let mut opts = HashMap::new();
            if self.volume_quota {
                opts.insert("size".to_string(), format!("{}G", spec.storage_gb.max(1)));
            }
            self.docker.create_volume(VolumeCreateRequest { name: Some(name.into()), driver_opts: Some(opts), ..Default::default() }).await?;
            binds.push(format!("{name}:{path}"));
        }
        let host_cpus = self.docker.info().await?.ncpu.unwrap_or(1).max(1);
        let ram = i64::from(spec.ram_mb) << 20;
        let body = ContainerCreateBody {
            image: Some(spec.image.clone()),
            entrypoint: spec.entrypoint.clone(),
            cmd: Some(spec.cmd.clone()),
            env: Some(spec.env.clone()),
            exposed_ports: Some(spec.ports.iter().map(|(c, _)| format!("{c}/tcp")).collect()),
            labels: Some(HashMap::from([("vn.hitechcloud.vdb".into(), "member".into())])),
            stop_timeout: Some(60),
            host_config: Some(HostConfig {
                binds: Some(binds),
                port_bindings: Some(spec.ports.iter().map(|(c, h)| {
                    (format!("{c}/tcp"), Some(vec![PortBinding { host_ip: Some(self.address.clone()), host_port: Some(h.to_string()) }]))
                }).collect()),
                network_mode: Some(NETWORK.into()),
                memory: Some(ram),
                memory_swap: Some(ram),
                nano_cpus: Some(i64::from(spec.vcpu).min(host_cpus) * 1_000_000_000),
                pids_limit: Some(8192),
                shm_size: Some((ram / 4).max(64 << 20)),
                cap_drop: Some(vec!["ALL".into()]),
                cap_add: Some(["CHOWN", "SETUID", "SETGID", "DAC_OVERRIDE", "FOWNER"].map(String::from).to_vec()),
                security_opt: Some(vec!["no-new-privileges:true".into()]),
                log_config: Some(HostConfigLogConfig {
                    typ: Some("json-file".into()),
                    config: Some(HashMap::from([("max-size".into(), "10m".into()), ("max-file".into(), "3".into())])),
                }),
                ulimits: (self.nofile > 0).then(|| vec![ResourcesUlimits { name: Some("nofile".into()), soft: Some(self.nofile), hard: Some(self.nofile) }]),
                restart_policy: Some(RestartPolicy { name: Some(RestartPolicyNameEnum::UNLESS_STOPPED), maximum_retry_count: None }),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.docker.create_container(Some(q::CreateContainerOptionsBuilder::default().name(name).build()), body).await?;
        self.upload(name, &spec.files).await?;
        self.start(name).await
    }

    pub async fn upload(&self, name: &str, files: &[FileSpec]) -> Result<()> {
        let opts = q::UploadToContainerOptionsBuilder::default().path("/").build();
        self.docker.upload_to_container(name, Some(opts), bollard::body_full(archive(files)?)).await?;
        Ok(())
    }

    /// Đưa một luồng dữ liệu lớn vào container mà không giữ trong bộ nhớ.
    pub async fn upload_stream<S>(&self, name: &str, path: &str, uid: u64, size: u64, data: S) -> Result<()>
    where
        S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
    {
        let head = Bytes::copy_from_slice(tar_header(path, size, 0o600, uid)?.as_bytes());
        let tail = Bytes::from(vec![0u8; ((512 - size % 512) % 512 + 1024) as usize]);
        let one = |b| futures_util::stream::once(async move { Ok(b) });
        let body = one(head).chain(data).chain(one(tail));
        let opts = q::UploadToContainerOptionsBuilder::default().path("/").build();
        self.docker.upload_to_container(name, Some(opts), bollard::body_try_stream(body)).await?;
        Ok(())
    }

    pub async fn start(&self, name: &str) -> Result<()> {
        self.docker.start_container(name, None).await?;
        Ok(())
    }
    pub async fn stop(&self, name: &str) -> Result<()> {
        match self.docker.stop_container(name, Some(q::StopContainerOptionsBuilder::default().t(60).build())).await {
            Err(e) if !is_status(&e, 304) && !is_status(&e, 404) => Err(e.into()),
            _ => Ok(()),
        }
    }
    pub async fn restart(&self, name: &str) -> Result<()> {
        Ok(self.docker.restart_container(name, Some(q::RestartContainerOptionsBuilder::default().t(60).build())).await?)
    }

    /// Xoá container, giữ volume.
    pub async fn remove(&self, name: &str) -> Result<()> {
        // Dừng êm trước để engine kịp ghi dữ liệu xuống đĩa.
        self.stop(name).await?;
        self.kill(name).await
    }
    async fn kill(&self, name: &str) -> Result<()> {
        match self.docker.remove_container(name, Some(q::RemoveContainerOptionsBuilder::default().force(true).build())).await {
            Err(e) if !is_status(&e, 404) => Err(e.into()),
            _ => Ok(()),
        }
    }
    pub async fn destroy(&self, name: &str) -> Result<()> {
        self.kill(name).await?;
        match self.docker.remove_volume(name, None::<q::RemoveVolumeOptions>).await {
            Err(e) if !is_status(&e, 404) => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub async fn running(&self, name: &str) -> Result<bool> {
        match self.docker.inspect_container(name, None::<q::InspectContainerOptions>).await {
            Ok(c) => Ok(c.state.and_then(|s| s.running).unwrap_or(false)),
            Err(e) if is_status(&e, 404) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn logs(&self, name: &str, tail: u32) -> Result<String> {
        let opts = q::LogsOptionsBuilder::default().stdout(true).stderr(true).tail(&tail.to_string()).build();
        let out: Vec<LogOutput> = self.docker.logs(name, Some(opts)).try_collect().await?;
        Ok(out.iter().map(|l| String::from_utf8_lossy(l.as_ref()).into_owned()).collect())
    }

    /// Chạy lệnh, chuyển stdout vào `sink`, trả về số byte. Lỗi khi mã thoát khác 0.
    async fn exec_with(&self, name: &str, cmd: &[String], env: &[String], sink: &mut (dyn AsyncWrite + Send + Unpin)) -> Result<i64> {
        let mut n = 0;
        let exec = self.docker.create_exec(name, CreateExecOptions {
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            cmd: Some(cmd.to_vec()),
            env: Some(env.to_vec()),
            ..Default::default()
        }).await?;
        let mut stderr = Vec::new();
        let StartExecResults::Attached { mut output, .. } = self.docker.start_exec(&exec.id, None::<StartExecOptions>).await? else {
            bail!("exec không gắn được đầu ra");
        };
        while let Some(chunk) = output.next().await {
            match chunk? {
                LogOutput::StdErr { message } => {
                    stderr.extend_from_slice(&message);
                    let excess = stderr.len().saturating_sub(4096);
                    stderr.drain(..excess);
                }
                other => {
                    let b = other.into_bytes();
                    n += b.len() as i64;
                    sink.write_all(&b).await?;
                }
            }
        }
        match self.docker.inspect_exec(&exec.id).await?.exit_code {
            Some(0) => Ok(n),
            code => Err(anyhow!("lệnh trong container thoát với mã {code:?}: {}", String::from_utf8_lossy(&stderr).trim())),
        }
    }

    pub async fn exec(&self, name: &str, cmd: &[String], env: &[String]) -> Result<String> {
        let mut out = Vec::new();
        self.exec_with(name, cmd, env, &mut out).await?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Chạy lệnh, ghi stdout vào object storage, trả về số byte.
    pub async fn exec_to_store(&self, name: &str, cmd: &[String], out: &mut object_store::buffered::BufWriter) -> Result<i64> {
        match self.exec_with(name, cmd, &[], out).await {
            // Chỉ shutdown() mới hoàn tất multipart, nên bản sao lưu dở dang không bao giờ hiện ra.
            Ok(n) => { out.shutdown().await?; Ok(n) }
            Err(e) => { let _ = out.abort().await; Err(e) }
        }
    }

    pub async fn stats(&self, name: &str) -> Result<Stats> {
        // Không dùng one_shot: Docker lấy hai mẫu cách nhau 1 giây để tính CPU.
        let opts = q::StatsOptionsBuilder::default().stream(false).build();
        let s = self.docker.stats(name, Some(opts)).next().await.context("không có số liệu")??;
        let cpu = |c: &Option<bollard::models::ContainerCpuStats>| {
            let c = c.as_ref()?;
            Some((c.cpu_usage.as_ref()?.total_usage?, c.system_cpu_usage?, c.online_cpus.unwrap_or(1)))
        };
        let cpu_percent = match (cpu(&s.cpu_stats), cpu(&s.precpu_stats)) {
            (Some((u1, s1, n)), Some((u0, s0, _))) if s1 > s0 =>
                (u1.saturating_sub(u0) as f64 / (s1 - s0) as f64 * f64::from(n) * 100.0) as f32,
            _ => 0.0,
        };
        let mem = s.memory_stats.unwrap_or_default();
        let cache = mem.stats.as_ref().and_then(|m| m.get("inactive_file").or(m.get("total_inactive_file"))).copied().unwrap_or(0);
        let (mut rx, mut tx) = (0, 0);
        for n in s.networks.unwrap_or_default().values() {
            rx += n.rx_bytes.unwrap_or(0) as i64;
            tx += n.tx_bytes.unwrap_or(0) as i64;
        }
        Ok(Stats { cpu_percent, mem_bytes: mem.usage.unwrap_or(0).saturating_sub(cache) as i64, net_rx: rx, net_tx: tx })
    }
}

/// `sh -c` với nội dung do hệ thống dựng; mọi giá trị chèn vào đều đã qua kiểm tra tập ký tự.
pub fn sh(script: impl Into<String>) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

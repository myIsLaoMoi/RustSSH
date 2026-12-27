//! One single-flight sampler per SSH session. Only a visible foreground
//! panel enables it. Configuration changes invalidate any in-flight sample.
mod linux;
#[cfg(test)]
pub(crate) mod tests;
mod ui;

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use linux::{Point, Sample};
use russh::{ChannelMsg, client};
use std::{collections::VecDeque, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until, timeout},
};

const HISTORY: usize = 60;
const MAX_RESPONSE: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);
type Connection = client::Handle<crate::ssh::Handler>;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Config {
    generation: u64,
    seconds: u64,
    processes: bool,
}
struct Report(u64, Result<Sample>);
pub struct Service {
    settings: watch::Receiver<Config>,
    tx: mpsc::Sender<Report>,
    ctx: egui::Context,
}
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Order {
    #[default]
    Cpu,
    Memory,
    Pid,
}
pub struct Panel {
    tx: watch::Sender<Config>,
    rx: mpsc::Receiver<Report>,
    pub visible: bool,
    active: bool,
    processes: bool,
    interval: u64,
    custom: u64,
    order: Order,
    sample: Option<Sample>,
    history: VecDeque<Point>,
    error: Option<String>,
}
pub fn pair(ctx: egui::Context) -> (Panel, Service) {
    let (tx, settings) = watch::channel(Config::default());
    let (out, rx) = mpsc::channel(1);
    (
        Panel {
            tx,
            rx,
            visible: false,
            active: false,
            processes: false,
            interval: 2,
            custom: 2,
            order: Order::Cpu,
            sample: None,
            history: VecDeque::new(),
            error: None,
        },
        Service {
            settings,
            tx: out,
            ctx,
        },
    )
}
impl Panel {
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        self.configure();
    }
    fn configure(&mut self) {
        self.sample = None;
        self.history.clear();
        self.change_view();
    }
    fn change_view(&mut self) {
        let generation = self.tx.borrow().generation.wrapping_add(1);
        self.tx.send_replace(Config {
            seconds: if self.active && self.visible {
                self.interval
            } else {
                0
            },
            processes: self.processes,
            generation,
        });
        self.error = None;
    }
    pub fn set_active(&mut self, active: bool) {
        if active != self.active {
            self.active = active;
            if self.visible {
                self.configure();
            }
        }
    }
    pub fn poll(&mut self) {
        while let Ok(Report(generation, result)) = self.rx.try_recv() {
            if generation != self.tx.borrow().generation {
                continue;
            }
            match result {
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    self.sample = None;
                    self.history.clear();
                }
                Ok(s) => {
                    if self
                        .sample
                        .as_ref()
                        .is_some_and(|old| old.seconds >= s.seconds)
                    {
                        self.history.clear();
                    }
                    if self.history.len() >= HISTORY {
                        self.history.pop_front();
                    }
                    self.history.push_back(s.point(self.sample.as_ref()));
                    self.sample = Some(s);
                    self.sort();
                }
            }
        }
    }
    fn sort(&mut self) {
        if let Some(s) = &mut self.sample {
            s.processes.sort_unstable_by(|a, b| {
                match self.order {
                    Order::Cpu => b.cpu.total_cmp(&a.cpu),
                    Order::Memory => b.rss.cmp(&a.rss),
                    Order::Pid => a.pid.cmp(&b.pid),
                }
                .then(a.pid.cmp(&b.pid))
            });
        }
    }
}

async fn collect(channel: &mut russh::Channel<client::Msg>, processes: bool) -> Result<Sample> {
    channel.exec(true, linux::command(processes)).await?;
    let mut output = Vec::with_capacity(4096);
    let mut size = 0;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Failure => bail!("服务器拒绝了监控命令，请检查 SSH exec 权限"),
            ChannelMsg::ExitStatus { exit_status } if exit_status != 0 => {
                bail!("采集命令退出，状态码 {exit_status}")
            }
            ChannelMsg::ExitSignal { .. } => bail!("远端中止了采集"),
            ChannelMsg::Close | ChannelMsg::Eof => break,
            ChannelMsg::Data { ref data } | ChannelMsg::ExtendedData { ref data, .. } => {
                size += data.len();
                ensure!(size <= MAX_RESPONSE, "监控响应超过 1 MiB，请减少采集项");
                if matches!(msg, ChannelMsg::Data { .. }) {
                    output.extend_from_slice(data);
                }
            }
            _ => (),
        }
    }
    linux::parse(&output)
}
impl Service {
    async fn request(&mut self, ssh: &Connection, cfg: Config) -> Option<Result<Sample>> {
        let deadline = Instant::now() + TIMEOUT;
        let mut channel = match timeout(TIMEOUT, ssh.channel_open_session()).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => return Some(Err(anyhow::Error::from(e).context("无法打开监控通道"))),
            Err(_) => return Some(Err(anyhow::anyhow!("监控通道打开超时"))),
        };
        let result = tokio::select! {
            biased;
            _=self.settings.changed()=>None,
            r=tokio::time::timeout_at(deadline,collect(&mut channel,cfg.processes))=>
                Some(r.context("监控采集超时").and_then(|s|s)),
        };
        let _ = timeout(Duration::from_secs(1), channel.close()).await;
        result
    }
    pub async fn serve(mut self, ssh: &Connection) {
        loop {
            let cfg = *self.settings.borrow_and_update();
            if cfg.seconds == 0 {
                if self.settings.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let start = Instant::now();
            let Some(result) = self.request(ssh, cfg).await else {
                continue;
            };
            let failed = result.is_err();
            if self.tx.send(Report(cfg.generation, result)).await.is_err() {
                return;
            }
            self.ctx.request_repaint();
            // Never overlap slow requests or replay missed ticks. Errors
            // require an explicit retry instead of repeatedly opening channels.
            let interval = Duration::from_secs(cfg.seconds);
            let next = if start.elapsed() >= interval {
                Instant::now() + interval
            } else {
                start + interval
            };
            tokio::select! {
                changed=self.settings.changed()=>if changed.is_err(){return},
                _=sleep_until(next),if !failed=>(),
            }
        }
    }
}

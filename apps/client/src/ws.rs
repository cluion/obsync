use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, RwLock};
use tokio_tungstenite::{connect_async, tungstenite};
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Deserialize)]
pub struct WsEvent {
    pub seq: i64,
    pub event_type: String,
    pub path: String,
    #[serde(default)]
    pub rev: String,
    #[serde(default)]
    pub old_path: String,
    pub device_id: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WsConnectionState {
    Connected,
    Connecting,
    Disconnected,
}

pub struct WsClient {
    server_url: String,
    vault_id: String,
    device_id: String,
    event_tx: mpsc::Sender<WsEvent>,
    state: Arc<RwLock<WsConnectionState>>,
    last_seen_seq: Arc<AtomicI64>,
    shutdown: Arc<AtomicBool>,
}

impl WsClient {
    pub fn new(
        server_url: String,
        vault_id: String,
        device_id: String,
        initial_seq: i64,
    ) -> (Self, mpsc::Receiver<WsEvent>) {
        let (tx, rx) = mpsc::channel(1000);
        let client = Self {
            server_url,
            vault_id,
            device_id,
            event_tx: tx,
            state: Arc::new(RwLock::new(WsConnectionState::Disconnected)),
            last_seen_seq: Arc::new(AtomicI64::new(initial_seq)),
            shutdown: Arc::new(AtomicBool::new(false)),
        };
        (client, rx)
    }

    pub async fn state(&self) -> WsConnectionState {
        self.state.read().await.clone()
    }

    pub fn update_seq(&self, seq: i64) {
        self.last_seen_seq.store(seq, Ordering::SeqCst);
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    pub async fn run(&self, access_token: String) {
        let mut backoff_secs: u64 = 1;

        while !self.shutdown.load(Ordering::SeqCst) {
            {
                let mut state = self.state.write().await;
                *state = WsConnectionState::Connecting;
            }

            match self.connect_and_listen(&access_token).await {
                Ok(()) => {
                    info!("WebSocket disconnected, reconnecting...");
                    backoff_secs = 1;
                }
                Err(e) => {
                    warn!("WebSocket error: {}", e);
                }
            }

            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }

            {
                let mut state = self.state.write().await;
                *state = WsConnectionState::Disconnected;
            }

            let jitter = (backoff_secs as f64 * 0.25
                * (rand_random() - 0.5)
                * 2.0) as u64;
            let delay = backoff_secs.saturating_add(jitter).max(1);
            debug!("reconnecting in {}s", delay);
            tokio::time::sleep(Duration::from_secs(delay)).await;

            backoff_secs = (backoff_secs * 2).min(60);
        }
    }

    async fn connect_and_listen(&self, access_token: &str) -> Result<()> {
        let seq = self.last_seen_seq.load(Ordering::SeqCst);
        let ws_url = format!(
            "{}/ws/vault/{}?token={}&last_seen_seq={}",
            self.server_url
                .replace("https://", "wss://")
                .replace("http://", "ws://"),
            self.vault_id,
            access_token,
            seq,
        );

        debug!("connecting to {}", ws_url.replace(access_token, "***"));

        let (ws_stream, _) = connect_async(&ws_url)
            .await
            .context("failed to connect WebSocket")?;

        {
            let mut state = self.state.write().await;
            *state = WsConnectionState::Connected;
        }
        info!("WebSocket connected");

        let (mut write, mut read) = ws_stream.split();

        let shutdown_clone = self.shutdown.clone();
        let ping_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                if shutdown_clone.load(Ordering::SeqCst) {
                    break;
                }
                if write.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        });

        while let Some(msg) = read.next().await {
            match msg {
                Ok(tungstenite::Message::Text(text)) => {
                    match serde_json::from_str::<WsEvent>(&text) {
                        Ok(event) => {
                            self.last_seen_seq.store(event.seq, Ordering::SeqCst);
                            if event.device_id != self.device_id {
                                if self.event_tx.send(event).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            debug!("failed to parse ws event: {}", e);
                        }
                    }
                }
                Ok(tungstenite::Message::Pong(_)) => {}
                Ok(tungstenite::Message::Close(_)) => break,
                Err(e) => {
                    debug!("ws read error: {}", e);
                    break;
                }
                _ => {}
            }

            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }
        }

        ping_handle.abort();
        Ok(())
    }
}

fn rand_random() -> f64 {
    use std::time::SystemTime;
    let t = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    ((t % 10000) as f64) / 10000.0
}

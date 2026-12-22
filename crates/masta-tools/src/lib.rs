use masta_core::{CoreError, ExecutionReceipt, ExecutionStatus, ToolName};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsPolicy {
    pub allowed_roots: Vec<PathBuf>,
    pub max_lines: usize,
    pub max_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetPolicy {
    pub allowed_hosts: Vec<String>,
    pub allowed_ports: Vec<u16>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Policy {
    pub fs: FsPolicy,
    pub net: NetPolicy,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            fs: FsPolicy {
                allowed_roots: vec![PathBuf::from("/var/log"), PathBuf::from("/tmp")],
                max_lines: 200,
                max_bytes: 65536,
            },
            net: NetPolicy {
                allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
                allowed_ports: vec![80, 443, 7331, 8080, 11434],
                timeout_ms: 1500,
            },
        }
    }
}

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("arguments invalides: {0}")]
    InvalidArgs(String),
    #[error("politique refusée: {0}")]
    PolicyDenied(String),
    #[error("erreur d'exécution: {0}")]
    Io(String),
}

impl From<ToolError> for CoreError {
    fn from(err: ToolError) -> Self {
        match err {
            ToolError::PolicyDenied(msg) => CoreError::PolicyDenied(msg),
            other => CoreError::InvalidContract(other.to_string()),
        }
    }
}

pub struct ToolExecutor {
    pub policy: Policy,
}

impl ToolExecutor {
    pub fn new(policy: Policy) -> Self {
        Self { policy }
    }

    pub fn execute(
        &self,
        proposal_id: Uuid,
        correlation_id: Uuid,
        tool: &ToolName,
        args: &Value,
    ) -> Result<ExecutionReceipt, ToolError> {
        let start = Instant::now();
        let result = match tool {
            ToolName::SysMetrics => self.sys_metrics(),
            ToolName::FsReadTail => self.fs_read_tail(args),
            ToolName::NetProbe => self.net_probe(args),
        };
        let duration_ms = start.elapsed().as_millis() as u64;

        match result {
            Ok(summary) => Ok(ExecutionReceipt {
                receipt_id: Uuid::new_v4(),
                proposal_id,
                correlation_id,
                status: ExecutionStatus::Ok,
                summary,
                output_ref: None,
                duration_ms,
                executed_at: chrono::Utc::now(),
            }),
            Err(ToolError::PolicyDenied(reason)) => Ok(ExecutionReceipt {
                receipt_id: Uuid::new_v4(),
                proposal_id,
                correlation_id,
                status: ExecutionStatus::Denied,
                summary: reason,
                output_ref: None,
                duration_ms,
                executed_at: chrono::Utc::now(),
            }),
            Err(err) => Ok(ExecutionReceipt {
                receipt_id: Uuid::new_v4(),
                proposal_id,
                correlation_id,
                status: ExecutionStatus::Error,
                summary: err.to_string(),
                output_ref: None,
                duration_ms,
                executed_at: chrono::Utc::now(),
            }),
        }
    }

    /// 1. sys.metrics : lecture rapide de /proc/loadavg et /proc/meminfo (Linux).
    fn sys_metrics(&self) -> Result<String, ToolError> {
        let loadavg = fs::read_to_string("/proc/loadavg")
            .map_err(|e| ToolError::Io(format!("lecture /proc/loadavg impossible: {e}")))?;

        let meminfo = fs::read_to_string("/proc/meminfo")
            .map_err(|e| ToolError::Io(format!("lecture /proc/meminfo impossible: {e}")))?;

        let mut mem_total_kb = None;
        let mut mem_avail_kb = None;
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                mem_total_kb = parse_kb(rest);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                mem_avail_kb = parse_kb(rest);
            }
        }

        let payload = serde_json::json!({
            "loadavg": loadavg.trim(),
            "mem_total_mib": mem_total_kb.map(|kb| kb / 1024),
            "mem_available_mib": mem_avail_kb.map(|kb| kb / 1024),
        });

        Ok(payload.to_string())
    }

    /// 2. fs.read_tail : lit les N dernières lignes d'un fichier dans un dossier autorisé.
    fn fs_read_tail(&self, args: &Value) -> Result<String, ToolError> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("champ 'path' requis".into()))?;

        let requested_lines = args
            .get("lines")
            .and_then(|v| v.as_u64())
            .unwrap_or(50) as usize;
        let lines_limit = requested_lines.min(self.policy.fs.max_lines);

        let canonical = fs::canonicalize(Path::new(raw_path))
            .map_err(|e| ToolError::Io(format!("chemin invalide ou introuvable: {e}")))?;

        let allowed = self.policy.fs.allowed_roots.iter().any(|root| {
            fs::canonicalize(root)
                .map(|canon_root| canonical.starts_with(canon_root))
                .unwrap_or(false)
        });

        if !allowed {
            return Err(ToolError::PolicyDenied(format!(
                "accès refusé hors des racines autorisées: {}",
                canonical.display()
            )));
        }

        let meta = fs::metadata(&canonical)
            .map_err(|e| ToolError::Io(format!("métadonnées impossibles: {e}")))?;
        if !meta.is_file() {
            return Err(ToolError::InvalidArgs("la cible n'est pas un fichier".into()));
        }

        let file = File::open(&canonical)
            .map_err(|e| ToolError::Io(format!("ouverture impossible: {e}")))?;
        let reader = BufReader::new(file);

        let mut ring: VecDeque<String> = VecDeque::with_capacity(lines_limit);
        let mut total_bytes = 0usize;

        for line in reader.lines() {
            let line = line.map_err(|e| ToolError::Io(format!("lecture ligne: {e}")))?;
            if ring.len() == lines_limit {
                if let Some(evicted) = ring.pop_front() {
                    total_bytes = total_bytes.saturating_sub(evicted.len());
                }
            }
            total_bytes += line.len();
            ring.push_back(line);
        }

        let mut excerpt: String = ring.into_iter().collect::<Vec<_>>().join("\n");
        if excerpt.len() > self.policy.fs.max_bytes {
            excerpt.truncate(self.policy.fs.max_bytes);
        }

        Ok(serde_json::json!({
            "path": canonical.display().to_string(),
            "bytes_approx": total_bytes.min(self.policy.fs.max_bytes),
            "tail": excerpt,
        })
        .to_string())
    }

    /// 3. net.probe : test TCP court sur un hôte et port autorisés.
    fn net_probe(&self, args: &Value) -> Result<String, ToolError> {
        let host = args
            .get("host")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ToolError::InvalidArgs("champ 'host' requis".into()))?;
        let port = args
            .get("port")
            .and_then(|v| v.as_u64())
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| ToolError::InvalidArgs("champ 'port' valide requis".into()))?;

        if !self.policy.net.allowed_hosts.iter().any(|h| h == host) {
            return Err(ToolError::PolicyDenied(format!(
                "hôte non autorisé par la politique: {host}"
            )));
        }

        if !self.policy.net.allowed_ports.contains(&port) {
            return Err(ToolError::PolicyDenied(format!(
                "port non autorisé par la politique: {port}"
            )));
        }

        let addr: SocketAddr = (host, port)
            .to_socket_addrs()
            .map_err(|e| ToolError::Io(format!("résolution DNS/adresse échouée: {e}")))?
            .next()
            .ok_or_else(|| ToolError::Io("aucune adresse résolue".into()))?;

        let timeout = Duration::from_millis(self.policy.net.timeout_ms);
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(_) => Ok(serde_json::json!({
                "target": addr.to_string(),
                "reachable": true
            })
            .to_string()),
            Err(e) => Ok(serde_json::json!({
                "target": addr.to_string(),
                "reachable": false,
                "error": e.to_string()
            })
            .to_string()),
        }
    }
}

fn parse_kb(rest: &str) -> Option<u64> {
    rest.split_whitespace().next()?.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn executor() -> ToolExecutor {
        ToolExecutor::new(Policy::default())
    }

    #[test]
    fn fs_read_tail_refuse_chemin_hors_racines() {
        let exec = executor();

        // Chemin direct en dehors des racines autorisées (/var/log, /tmp).
        let err = exec
            .fs_read_tail(&json!({"path": "/etc/hostname"}))
            .unwrap_err();
        assert!(matches!(err, ToolError::PolicyDenied(_)));

        // Traversée ".." : /tmp/../etc/hostname canonise vers /etc/hostname.
        let err = exec
            .fs_read_tail(&json!({"path": "/tmp/../etc/hostname"}))
            .unwrap_err();
        assert!(matches!(err, ToolError::PolicyDenied(_)));
    }

    #[test]
    fn net_probe_refuse_hote_ou_port_non_autorise() {
        let exec = executor();

        // Hôte non listé, même sur un port autorisé.
        let err = exec
            .net_probe(&json!({"host": "example.com", "port": 80}))
            .unwrap_err();
        assert!(matches!(err, ToolError::PolicyDenied(_)));

        // Hôte autorisé mais port hors liste.
        let err = exec
            .net_probe(&json!({"host": "127.0.0.1", "port": 22}))
            .unwrap_err();
        assert!(matches!(err, ToolError::PolicyDenied(_)));
    }
}

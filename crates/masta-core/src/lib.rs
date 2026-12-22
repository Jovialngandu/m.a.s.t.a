use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

/// Origine d'une entrée capturée par M.A.S.T.A.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    Cli,
    Microphone,
    Terminal,
    Mobile,
    SystemMonitor,
}

/// Type de représentation normalisée.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    UserPrompt,
    Transcription,
    SystemEvent,
    LogExcerpt,
}

/// Contrat 1 : événement normalisé entrant dans le moteur.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub event_id: Uuid,
    pub correlation_id: Uuid,
    pub source: EventSource,
    pub event_type: EventType,
    pub content: String,
    pub timestamp: DateTime<Utc>,
    pub metadata: Value,
}

impl EventEnvelope {
    pub fn from_cli_prompt(content: impl Into<String>) -> Self {
        let event_id = Uuid::new_v4();
        Self {
            event_id,
            correlation_id: event_id,
            source: EventSource::Cli,
            event_type: EventType::UserPrompt,
            content: content.into(),
            timestamp: Utc::now(),
            metadata: serde_json::json!({}),
        }
    }
}

/// Outils du Palier 0 (strictement en lecture seule).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    SysMetrics,
    FsReadTail,
    NetProbe,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
}

/// Contrat 2 : proposition d'action (jamais exécutée sans passage par la policy/validation).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionProposal {
    pub proposal_id: Uuid,
    pub correlation_id: Uuid,
    pub tool: ToolName,
    pub args: Value,
    pub rationale: String,
    pub risk_level: RiskLevel,
    pub requires_approval: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Ok,
    Denied,
    Error,
}

/// Contrat 3 : preuve d'exécution (ou de refus) pour l'audit et la mémoire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionReceipt {
    pub receipt_id: Uuid,
    pub proposal_id: Uuid,
    pub correlation_id: Uuid,
    pub status: ExecutionStatus,
    pub summary: String,
    pub output_ref: Option<String>,
    pub duration_ms: u64,
    pub executed_at: DateTime<Utc>,
}

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("validation du contrat invalide: {0}")]
    InvalidContract(String),
    #[error("action refusée par la politique: {0}")]
    PolicyDenied(String),
}
